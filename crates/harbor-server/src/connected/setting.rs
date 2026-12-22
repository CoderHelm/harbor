//! What Harbor passes on to a club's current system, and how doors behave meanwhile.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use harbor_core::acting::{About, Kind, find};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, etag, event, expected_version};
use crate::error::{Error, Problem, Result};
use crate::moves::owner::AREAS;

/// What Harbor can pass on. Payments are not among them until a double charge is ruled out.
const PASSED_ON: [&str; 4] = ["access", "classes", "memberships", "people"];

/// Harbor in front of the system a club has today.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClubFront {
    pub club_id: Uuid,
    pub club: String,
    /// The plain name of the current system.
    pub system: String,
    pub areas: Vec<FrontArea>,
    pub doors: FrontDoors,
    /// What nobody knows about that system, in sentences.
    pub unknown: Vec<String>,
    /// Requests nobody knows the end of yet.
    pub checking: i64,
    /// New requests wait until then, because a switch is under way.
    pub holding_until: Option<DateTime<Utc>>,
    /// Send it in `If-Match` to change this. 0 before the first time.
    pub version: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FrontArea {
    /// `people`, `memberships`, `payments`, `classes`, `documents` or `access`.
    pub area: String,
    pub name: String,
    /// `followed`: changes are made in the current system. `connected`: Harbor passes them on. `harbor`: Harbor decides.
    pub state: String,
    /// Why it cannot be connected. Empty when it can.
    pub why_not: Option<String>,
}

/// How a door decides while the other system does.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrontDoors {
    /// The longest a door waits for the other system.
    #[schema(minimum = 200, maximum = 3000, example = 1200)]
    pub door_ms: i32,
    /// How long an answer that was asked ahead is used.
    #[schema(minimum = 1, maximum = 60, example = 10)]
    pub fresh_minutes: i32,
    /// A copy older than this opens no door.
    #[schema(minimum = 1, maximum = 336, example = 48)]
    pub copy_hours: i32,
    /// Who decides when the other system does not answer: `copy` or `desk`.
    #[schema(example = "copy")]
    pub without_answer: String,
}

impl Default for FrontDoors {
    fn default() -> Self {
        Self { door_ms: 1200, fresh_minutes: 10, copy_hours: 48, without_answer: "copy".into() }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClubFrontChoice {
    /// What Harbor passes on, out of `access`, `classes`, `memberships` and `people`.
    pub areas: Vec<String>,
    pub doors: FrontDoors,
}

#[derive(FromRow)]
struct Row {
    club: String,
    connection_id: Uuid,
    connector: String,
    areas: Option<Vec<String>>,
    door_ms: Option<i32>,
    fresh_minutes: Option<i32>,
    copy_hours: Option<i32>,
    without_answer: Option<String>,
    holding_until: Option<DateTime<Utc>>,
    version: Option<i32>,
}

async fn row(db: &mut PgConnection, club: Uuid) -> Result<Row> {
    let found: Option<Row> = sqlx::query_as(
        "SELECT b.name AS club, a.id AS connection_id, a.connector, c.areas, c.door_ms, c.fresh_minutes, c.copy_hours, c.without_answer, c.holding_until, c.version
         FROM platform.club b JOIN platform.move m ON m.club_id = b.id AND m.state IN ('preparing', 'switched') JOIN platform.feed f ON f.source = m.source
         JOIN platform.app_connection a ON a.feed_id = f.id LEFT JOIN platform.connected c ON c.club_id = b.id WHERE b.id = $1",
    )
    .bind(club)
    .fetch_optional(db)
    .await?;
    found.ok_or_else(|| Error::because(404, "not_found", "This club is not moving from a system that Harbor reads by itself. Connect that system first."))
}

/// Why no system gets this from Harbor.
fn always_not(area: &str) -> Option<&'static str> {
    match area {
        "payments" => Some("Payments stay with your current system until Harbor can rule out that somebody is charged by both."),
        "documents" => Some("Documents move with the switch."),
        _ => None,
    }
}

/// Why this cannot be passed on to that system, when it cannot.
fn why_not(area: &str, about: &About) -> Option<&'static str> {
    if let Some(never) = always_not(area) {
        return Some(never);
    }
    let any = |kinds: &[Kind]| kinds.iter().any(|k| about.can(*k).is_some());
    let can = match area {
        "access" => about.knows_codes || about.knows_entry,
        "classes" => any(&[Kind::Book, Kind::CancelBooking]),
        "memberships" => any(&[Kind::Join, Kind::Freeze, Kind::EndFreeze, Kind::CancelMembership]),
        _ => any(&[Kind::AddPerson, Kind::ChangePerson]),
    };
    (!can).then_some("Harbor does not know how to do this in your current system.")
}

pub async fn front(db: &mut PgConnection, club: Uuid) -> Result<ClubFront> {
    let row = row(&mut *db, club).await?;
    let connector = find(&row.connector).ok_or_else(|| Error::because(404, "not_found", "Harbor can read this system, and cannot act in it."))?;
    let about = connector.about();
    let runs: Vec<(String, String)> =
        sqlx::query_as("SELECT area, runner FROM platform.run_by WHERE club_id = $1 AND activity_id IS NULL").bind(club).fetch_all(&mut *db).await?;
    let on = row.areas.unwrap_or_default();
    let areas = AREAS
        .iter()
        .map(|(area, name)| {
            let there = runs.iter().any(|(a, r)| a == area && r == "there");
            let state = match there {
                false => "harbor",
                true if on.iter().any(|a| a == area) => "connected",
                true => "followed",
            };
            FrontArea {
                area: (*area).into(),
                name: (*name).into(),
                state: state.into(),
                why_not: there.then(|| why_not(area, &about)).flatten().map(Into::into),
            }
        })
        .collect();
    let set = FrontDoors::default();
    let checking = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE club_id = $1 AND state IN ('held', 'saved', 'sent', 'not_known')")
        .bind(club)
        .fetch_one(db)
        .await?;
    Ok(ClubFront {
        club_id: club,
        club: row.club,
        system: about.name.into(),
        areas,
        doors: FrontDoors {
            door_ms: row.door_ms.unwrap_or(set.door_ms),
            fresh_minutes: row.fresh_minutes.unwrap_or(set.fresh_minutes),
            copy_hours: row.copy_hours.unwrap_or(set.copy_hours),
            without_answer: row.without_answer.unwrap_or(set.without_answer),
        },
        unknown: about.unknown.iter().map(|u| (*u).into()).collect(),
        checking,
        holding_until: row.holding_until.filter(|t| *t > Utc::now()),
        version: row.version.unwrap_or(0),
    })
}

/// What Harbor passes on to a club's current system.
#[utoipa::path(get, path = "/v1/clubs/{id}/front", operation_id = "readClubFront", tag = "Working in front", params(("id" = Uuid, Path)),
    responses((status = 200, body = ClubFront), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>) -> Result<Response> {
    caller.need_of("imports.run", club, "club")?;
    let it = front(&mut *app.pool.acquire().await?, club).await?;
    let tag: HeaderValue = etag(it.version)?;
    Ok(([(header::ETAG, tag)], Json(it)).into_response())
}

/// Choose what Harbor passes on. What is left out is only followed, as before.
#[utoipa::path(put, path = "/v1/clubs/{id}/front", operation_id = "saveClubFront", tag = "Working in front", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    request_body = ClubFrontChoice, responses((status = 200, body = ClubFront), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>, headers: HeaderMap, Json(body): Json<ClubFrontChoice>) -> Result<Answer> {
    caller.need_of("imports.run", club, "club")?;
    let expected = expected_version(&headers)?;
    let d = &body.doors;
    let bad = |field: &str, words: &str| Err(Error::invalid(field, words));
    if !(200..=3000).contains(&d.door_ms) {
        return bad("door_ms", "A door can wait between 0.2 and 3 seconds.");
    }
    if !(1..=60).contains(&d.fresh_minutes) {
        return bad("fresh_minutes", "Choose between 1 and 60 minutes.");
    }
    if !(1..=336).contains(&d.copy_hours) {
        return bad("copy_hours", "Choose between 1 hour and 14 days.");
    }
    if !matches!(d.without_answer.as_str(), "copy" | "desk") {
        return bad("without_answer", "Choose copy or desk.");
    }
    if let Some(unknown) = body.areas.iter().find(|a| !PASSED_ON.contains(&a.as_str())) {
        return bad("areas", always_not(unknown).unwrap_or("Harbor does not know this kind of data."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/clubs/{club}/front"));
    let tx = &mut change.tx;
    // Nothing new begins while what is passed on changes.
    sqlx::query("SELECT platform.changing_hands()").execute(&mut **tx).await?;
    let Row { connection_id: connection, connector, .. } = row(tx, club).await?;
    // A visitor's copy of the demo acts in the invented system and in no other.
    if app.place.is_some() && connector != harbor_core::acting::pretend::CODE {
        return Err(Error::conflict("The demo works with an invented system only."));
    }
    let before = front(tx, club).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    for a in before.areas.iter().filter(|a| body.areas.contains(&a.area)) {
        if let Some(why) = &a.why_not {
            return bad("areas", &format!("{}: {why}", a.name));
        }
        if a.state == "harbor" {
            return bad("areas", &format!("{}: Harbor decides here already.", a.name));
        }
    }
    let open: Option<String> = sqlx::query_scalar(
        "SELECT area FROM platform.command WHERE club_id = $1 AND state IN ('held', 'saved', 'sent', 'not_known') AND area <> ALL ($2) LIMIT 1",
    )
    .bind(club)
    .bind(&body.areas)
    .fetch_optional(&mut **tx)
    .await?;
    if open.is_some() {
        return Err(Error::conflict("Harbor is still finding out how some requests ended. Wait until none is open, or look them up in the other system."));
    }
    sqlx::query(
        "INSERT INTO platform.connected (club_id, connection_id, areas, door_ms, fresh_minutes, copy_hours, without_answer) VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (club_id) DO UPDATE SET connection_id = excluded.connection_id, areas = excluded.areas, door_ms = excluded.door_ms, fresh_minutes = excluded.fresh_minutes,
           copy_hours = excluded.copy_hours, without_answer = excluded.without_answer, version = platform.connected.version + 1, updated_at = now()",
    )
    .bind(club)
    .bind(connection)
    .bind(&body.areas)
    .bind(d.door_ms)
    .bind(d.fresh_minutes)
    .bind(d.copy_hours)
    .bind(&d.without_answer)
    .execute(&mut **tx)
    .await?;
    // Forgetting the app or its key is refused while Harbor acts there.
    sqlx::query("UPDATE platform.app_connection SET acts = EXISTS (SELECT 1 FROM platform.connected WHERE connection_id = $1 AND areas <> '{}') WHERE id = $1")
        .bind(connection)
        .execute(&mut **tx)
        .await?;
    let after = front(tx, club).await?;
    let actor = caller.actor();
    let on = |f: &ClubFront| f.areas.iter().filter(|a| a.state == "connected").map(|a| a.area.clone()).collect::<Vec<_>>();
    audit(
        tx,
        &actor,
        "front.changed",
        ("club", club),
        None,
        Some(json!({ "areas": on(&before), "doors": before.doors })),
        Some(json!({ "areas": on(&after), "doors": after.doors })),
    )
    .await?;
    event(tx, &actor, "front.changed", ("club", club), after.version, json!({ "club_id": club, "areas": on(&after) })).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}
