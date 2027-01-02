//! What Harbor passes on to a club's current system, and how doors behave meanwhile.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, TimeDelta, Utc};
use harbor_core::acting::find;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::area::{self, always_not};
use super::door::copy_as_of;
use super::{ends, rehearsal};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, etag, event, expected_version};
use crate::connectors::AppFound;
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::moves::owner::AREAS;
use crate::moves::{MOVE, MoveRow, joins, steps};

/// What Harbor can pass on. Payments are not among them until a double charge is ruled out.
const PASSED_ON: [&str; 4] = ["access", "classes", "memberships", "people"];

/// No connector can say this yet, so a person has to look.
const UNSEEN: &str = "Harbor cannot see whether a payment or a bank debit is still pending in your current system. After the switch, Harbor asks you about each payer who does not pay by card, and does not bill them until you have answered.";

/// The connection between Harbor and the current system of a club.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClubFront {
    pub club_id: Uuid,
    pub club: String,
    /// The plain name of the current system.
    pub system: String,
    pub areas: Vec<FrontArea>,
    pub doors: FrontDoors,
    /// Whether the booking rules in Harbor say when booking for a class opens. The current system says so only when somebody tries
    /// to book, and its refusal counts all the same.
    pub opens_by_rules: bool,
    /// The desks and doors of the club, and which ones they are there.
    pub places: Vec<PlaceThere>,
    /// The current system says who may come in only for a desk or door it knows. Without an id a desk lets nobody in by itself,
    /// so no club can send entry there while one of its desks has none.
    pub needs_ids: bool,
    /// What Harbor cannot confirm about that system, in sentences.
    pub unknown: Vec<String>,
    /// Requests without a confirmed result.
    pub checking: i64,
    /// Visits in Harbor that may be missing in the current system, by reason. Empty when there are none.
    pub visits_not_sent: Vec<VisitsNotSent>,
    /// New requests wait until then, because a switch is under way.
    pub holding_until: Option<DateTime<Utc>>,
    /// The move this belongs to. Its `turns` switch the club and go back.
    pub move_id: Uuid,
    /// What a switch would be refused for now. Empty when it can happen.
    pub in_the_way: Vec<BeforeSwitch>,
    /// When what Harbor has from the current system was true.
    pub copy_as_of: Option<DateTime<Utc>>,
    /// It is older than the club allows. This is no reason for a refusal, and worth a look before a switch.
    pub copy_old: bool,
    /// The switch that Harbor runs this club by, once there was one.
    pub turn_id: Option<Uuid>,
    pub switched_at: Option<DateTime<Utc>>,
    /// Harbor has billed or taken money since the switch. Going back is then a handover with a list, and no longer one press.
    pub money_since: bool,
    /// Send it in `If-Match` to change this. 0 before the first time.
    pub version: i32,
}

/// People who came in and whom the current system may not have among its visits.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct VisitsNotSent {
    /// `not_known`: nobody knows whether that system counts Harbor's question at the door as a visit. `not_asked`: it did not say
    /// yes, and somebody was let in without that. `not_possible`: the connection cannot record visits there.
    pub why: String,
    pub count: i64,
    /// When the first of them came in.
    pub since: DateTime<Utc>,
}

/// Something that has to be settled before the club can switch.
#[derive(Debug, Serialize, ToSchema)]
pub struct BeforeSwitch {
    /// `differences`, `requests`, `payers`, `bills`, `import`, `staff` or `rehearsal`: where it is settled.
    pub key: String,
    /// How many there are, where that can be counted.
    pub count: Option<i64>,
    /// The question before the switch, or whom it is about.
    pub what: String,
    /// What is missing, in a sentence.
    pub detail: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FrontArea {
    /// `people`, `memberships`, `payments`, `classes`, `documents` or `access`.
    pub area: String,
    pub name: String,
    /// `followed`: changes are made in the current system. `connected`: Harbor passes them on. `harbor`: Harbor decides.
    pub state: String,
    /// What the connection does there, in a sentence.
    pub can: String,
    /// Why it cannot be connected. Empty when it can.
    pub why_not: Option<String>,
    /// Rights that Harbor's key does not have there. It cannot be connected without them.
    pub lacks: Vec<String>,
    /// How often Harbor's own rules gave another result and nobody looked at it. Null where nothing is compared.
    pub differ: Option<i64>,
    /// When the current system last answered a request about this.
    pub heard_at: Option<DateTime<Utc>>,
}

/// How a door decides while the other system does.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrontDoors {
    /// The longest a door waits for the other system.
    #[schema(minimum = 200, maximum = 3000, example = 3000)]
    pub door_ms: i32,
    /// How long an answer that was asked ahead is used.
    #[schema(minimum = 1, maximum = 60, example = 10)]
    pub fresh_minutes: i32,
    /// A copy older than this opens no door.
    #[schema(minimum = 1, maximum = 336, example = 48)]
    pub copy_hours: i32,
    /// Who decides when the other system does not answer: `desk`, where nobody is let in without somebody looking, or `copy`, the
    /// data in Harbor. By that data somebody can come in whose membership was frozen or ended there since, so only an
    /// administrator who signed in a moment ago can choose it. Each such entry is in the audit log as `entry.without_answer`.
    #[schema(example = "desk")]
    pub without_answer: String,
    /// Whether a gate that nobody watches opens by the data in Harbor when it has no id in the current system. It is chosen as
    /// `copy` is.
    #[serde(default)]
    pub gates_without_id: bool,
}

impl Default for FrontDoors {
    fn default() -> Self {
        Self { door_ms: 3000, fresh_minutes: 10, copy_hours: 48, without_answer: "desk".into(), gates_without_id: false }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClubFrontChoice {
    /// What Harbor sends to the current system, out of `access`, `classes`, `memberships` and `people`.
    pub areas: Vec<String>,
    pub doors: FrontDoors,
    /// Whether the booking rules in Harbor say when booking for a class opens. Left out, it stays as it is.
    #[serde(default)]
    pub opens_by_rules: Option<bool>,
    /// Which desk or door is which there. Any that is left out stays as it is.
    #[serde(default)]
    pub places: Vec<ChosenPlace>,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct PlaceThere {
    pub point_id: Uuid,
    pub name: String,
    /// `desk` or `door`.
    pub kind: String,
    /// The id it has in the current system. Null when nobody has given it.
    pub id_there: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ChosenPlace {
    pub point_id: Uuid,
    /// Empty takes it away again.
    pub id_there: Option<String>,
}

#[derive(FromRow)]
struct Row {
    club: String,
    source: String,
    move_id: Uuid,
    connection_id: Uuid,
    connector: String,
    #[sqlx(json(nullable))]
    found: Option<AppFound>,
    areas: Option<Vec<String>>,
    door_ms: Option<i32>,
    fresh_minutes: Option<i32>,
    copy_hours: Option<i32>,
    without_answer: Option<String>,
    gates_without_id: Option<bool>,
    opens_by_rules: Option<bool>,
    holding_until: Option<DateTime<Utc>>,
    version: Option<i32>,
}

async fn row(db: &mut PgConnection, club: Uuid) -> Result<Row> {
    let found: Option<Row> = sqlx::query_as(
        "SELECT b.name AS club, m.source, m.id AS move_id, a.id AS connection_id, a.connector, a.found, c.areas, c.door_ms, c.gates_without_id, c.opens_by_rules, c.fresh_minutes, c.copy_hours, c.without_answer, c.holding_until, c.version
         FROM platform.club b JOIN platform.move m ON m.club_id = b.id AND m.state IN ('preparing', 'switched') JOIN platform.feed f ON f.source = m.source
         JOIN platform.app_connection a ON a.feed_id = f.id LEFT JOIN platform.connected c ON c.club_id = b.id WHERE b.id = $1",
    )
    .bind(club)
    .fetch_optional(db)
    .await?;
    found.ok_or_else(|| Error::because(404, "not_found", "This club has no current system that Harbor imports from automatically. Connect that system first."))
}

/// Whether Harbor has billed or taken any money at this club since then. A sale at the desk and a booking fee count.
async fn money(db: &mut PgConnection, club: Uuid, since: DateTime<Utc>) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.invoice WHERE club_id = $1 AND created_at >= $2) OR EXISTS (SELECT 1 FROM billing.payment WHERE club_id = $1 AND created_at >= $2)
           OR EXISTS (SELECT 1 FROM desk.sale WHERE club_id = $1 AND created_at >= $2)",
    )
    .bind(club)
    .bind(since)
    .fetch_one(db)
    .await?)
}

fn counted(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Names a gate by what is still open, because its own title says what is true once it is done.
async fn open_item(db: &mut PgConnection, about: &MoveRow, steps: &[steps::StepNow], gate: &str) -> Result<(String, Option<i64>)> {
    let done = |key: &str| steps.iter().any(|s| s.key == key && s.state == "done");
    let (listed, rehearsed, months): (bool, bool, i64) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.move_staff WHERE move_id = $1 AND ended_at IS NULL),
           EXISTS (SELECT 1 FROM platform.move_turn WHERE move_id = $1 AND rehearsal AND what = 'club' AND state = 'back'),
           (SELECT count(DISTINCT month) FROM platform.move_proof WHERE move_id = $1)",
    )
    .bind(about.id)
    .fetch_one(&mut *db)
    .await?;
    let mut count = None;
    let what: String = match gate {
        "data" if !done("trial") => "Data does not match yet".into(),
        "data" if !done("check") => "Refused rows not reviewed".into(),
        "data" => "Final import not finished".into(),
        "billing" if months == 0 => "Billing not compared".into(),
        "billing" => "Billing comparison not finished".into(),
        "payments" => {
            let payers = match about.club_id {
                Some(club) => joins::payers(&mut *db, club, about.id).await?,
                None => Vec::new(),
            };
            match payers.iter().filter(|p| !p.ready()).count() as i64 {
                0 => "Payers not checked yet".into(),
                n => {
                    count = Some(n);
                    counted(n, "payer without a confirmed payment method", "payers without a confirmed payment method")
                }
            }
        }
        "staff" if !listed => "Desk staff not listed".into(),
        "staff" => "Desk staff not ready".into(),
        "back" if !rehearsed => "Return not rehearsed".into(),
        _ => "Rehearsal changes not entered".into(),
    };
    Ok((what, count))
}

/// Everything a switch of the whole club is refused for, as far as it is known now. The switch looks again itself.
async fn in_the_way(db: &mut PgConnection, club: Uuid, move_id: Uuid) -> Result<Vec<BeforeSwitch>> {
    let one = |key: &str, count: Option<i64>, what: &str, detail: &str| BeforeSwitch { key: key.into(), count, what: what.into(), detail: detail.into() };
    let about: MoveRow = sqlx::query_as(fixed(format!("{MOVE} WHERE id = $1"))).bind(move_id).fetch_one(&mut *db).await?;
    let (steps, gates) = steps::now(&mut *db, &about).await?;
    let mut all = Vec::new();
    for g in gates.iter().filter(|g| !g.passed && g.passed_over.is_none()) {
        let key = match g.key.as_str() {
            "data" => "import",
            "billing" => "bills",
            "payments" => "payers",
            "staff" => "staff",
            _ => "rehearsal",
        };
        let (what, count) = open_item(&mut *db, &about, &steps, &g.key).await?;
        all.push(one(key, count, &what, &g.evidence));
    }
    let payers: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT p.first_name || ' ' || p.last_name FROM platform.command c JOIN people.person p ON p.id = c.payer_id
         WHERE c.club_id = $1 AND c.state IN ('saved', 'sent', 'not_known') ORDER BY 1 LIMIT 20",
    )
    .bind(club)
    .fetch_all(&mut *db)
    .await?;
    all.extend(
        payers.iter().map(|name| one("requests", Some(1), &format!("Open request for {name}"), "A payment or membership request has no confirmed result.")),
    );
    let to_end: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE club_id = $1 AND to_end_there").bind(club).fetch_one(&mut *db).await?;
    if to_end > 0 {
        let what = counted(to_end, "membership to end in your current system", "memberships to end in your current system");
        all.push(one("requests", Some(to_end), &what, "Your current system refused to end them, and still charges for them."));
    }
    let checking: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE club_id = $1 AND payer_id IS NULL AND state IN ('saved', 'sent', 'not_known')")
            .bind(club)
            .fetch_one(&mut *db)
            .await?;
    if checking > 0 {
        all.push(one("requests", Some(checking), &counted(checking, "open request", "open requests"), "No confirmed result in your current system yet."));
    }
    if let Err(Error::Told(no)) = rehearsal::no_open(&mut *db, club, None).await {
        let count = rehearsal::open(&mut *db, club, None).await?;
        all.push(one("differences", Some(count), "Rule differences not reviewed", &no.detail));
    }
    Ok(all)
}

pub async fn front(db: &mut PgConnection, club: Uuid) -> Result<ClubFront> {
    let row = row(&mut *db, club).await?;
    let connector =
        find(&row.connector).ok_or_else(|| Error::because(404, "not_found", "Harbor can import from this system but cannot send changes to it."))?;
    let about = connector.about();
    let runs: Vec<(String, String)> =
        sqlx::query_as("SELECT area, runner FROM platform.run_by WHERE club_id = $1 AND activity_id IS NULL").bind(club).fetch_all(&mut *db).await?;
    let on = row.areas.unwrap_or_default();
    let heard: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT area, max(decided_at) FROM platform.command WHERE club_id = $1 AND sent_at IS NOT NULL AND decided_at IS NOT NULL AND settled_by IS NULL AND NOT here
           AND reason IS DISTINCT FROM 'not_reachable' GROUP BY 1
         UNION ALL SELECT 'access', max(asked_at) FROM access.asked WHERE club_id = $1 HAVING count(*) > 0",
    )
    .bind(club)
    .fetch_all(&mut *db)
    .await?;
    let differ = rehearsal::open(&mut *db, club, None).await?;
    let areas = AREAS
        .iter()
        .map(|(area, name)| {
            let there = runs.iter().any(|(a, r)| a == area && r == "there");
            let state = match there {
                false => "harbor",
                true if on.iter().any(|a| a == area) => "connected",
                true => "followed",
            };
            let its = area::of(area, &about, row.found.as_ref());
            FrontArea {
                area: (*area).into(),
                name: (*name).into(),
                differ: (state == "connected" && *area == "classes").then_some(differ),
                heard_at: heard.iter().filter(|(a, _)| a == area).map(|(_, at)| *at).max(),
                state: state.into(),
                can: its.can,
                why_not: its.why_not.filter(|_| there),
                lacks: if there { its.lacks } else { Vec::new() },
            }
        })
        .collect();
    let set = FrontDoors::default();
    let checking = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE club_id = $1 AND state IN ('held', 'saved', 'sent', 'not_known')")
        .bind(club)
        .fetch_one(&mut *db)
        .await?;
    let visits_not_sent = sqlx::query_as(
        "SELECT v.why, count(*) AS count, min(e.happened_at) AS since FROM access.visit_not_sent v JOIN access.entry e ON e.id = v.entry_id
         WHERE v.club_id = $1 AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id) GROUP BY 1 ORDER BY 1",
    )
    .bind(club)
    .fetch_all(&mut *db)
    .await?;
    let places =
        sqlx::query_as("SELECT id AS point_id, name, kind, id_there FROM access.point WHERE club_id = $1 AND closed_at IS NULL ORDER BY kind, created_at, id")
            .bind(club)
            .fetch_all(&mut *db)
            .await?;
    let turn: Option<(Uuid, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, switched_at FROM platform.move_turn WHERE move_id = $1 AND what = 'club' AND state = 'switched' AND NOT rehearsal ORDER BY switched_at DESC LIMIT 1",
    )
    .bind(row.move_id)
    .fetch_optional(&mut *db)
    .await?;
    let money_since = match turn {
        None => false,
        Some((_, since)) => money(&mut *db, club, since).await?,
    };
    let copy_as_of = copy_as_of(&mut *db, &row.source).await?;
    let in_the_way = if turn.is_some() { Vec::new() } else { Box::pin(in_the_way(&mut *db, club, row.move_id)).await? };
    Ok(ClubFront {
        move_id: row.move_id,
        in_the_way,
        copy_as_of,
        copy_old: copy_as_of.is_none_or(|t| Utc::now() - t > TimeDelta::hours(row.copy_hours.unwrap_or(set.copy_hours).into())),
        turn_id: turn.map(|t| t.0),
        switched_at: turn.map(|t| t.1),
        money_since,
        club_id: club,
        club: row.club,
        system: about.name.into(),
        areas,
        doors: FrontDoors {
            door_ms: row.door_ms.unwrap_or(set.door_ms),
            fresh_minutes: row.fresh_minutes.unwrap_or(set.fresh_minutes),
            copy_hours: row.copy_hours.unwrap_or(set.copy_hours),
            without_answer: row.without_answer.unwrap_or(set.without_answer),
            gates_without_id: row.gates_without_id.unwrap_or(set.gates_without_id),
        },
        opens_by_rules: row.opens_by_rules.unwrap_or_default(),
        unknown: about.unknown.iter().copied().chain([UNSEEN]).chain(ends::may_end(&mut *db, club, &about).await?).map(Into::into).collect(),
        checking,
        places,
        needs_ids: about.needs_door,
        visits_not_sent,
        holding_until: row.holding_until.filter(|t| *t > Utc::now()),
        version: row.version.unwrap_or(0),
    })
}

/// The connection between Harbor and the current system of a club.
#[utoipa::path(get, path = "/v1/clubs/{id}/front", operation_id = "readClubFront", tag = "Connected systems", params(("id" = Uuid, Path)),
    responses((status = 200, body = ClubFront), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>) -> Result<Response> {
    caller.need_any(&["imports.run"])?;
    caller.need_of("imports.run", club, "club")?;
    let it = front(&mut *app.pool.acquire().await?, club).await?;
    let tag: HeaderValue = etag(it.version)?;
    Ok(([(header::ETAG, tag)], Json(it)).into_response())
}

/// Choose what Harbor sends to the current system. Everything else is only imported from it, as before.
#[utoipa::path(put, path = "/v1/clubs/{id}/front", operation_id = "saveClubFront", tag = "Connected systems", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    request_body = ClubFrontChoice, responses((status = 200, body = ClubFront), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>, headers: HeaderMap, body: Sent<ClubFrontChoice>) -> Result<Answer> {
    caller.need_any(&["imports.run"])?;
    caller.need_of("imports.run", club, "club")?;
    let Json(body) = body?;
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
    if let Some(unknown) = body.areas.iter().find(|a| !PASSED_ON.contains(&a.as_str()) && *a != "payments") {
        return bad("areas", always_not(unknown).unwrap_or("Harbor does not know this kind of data."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/clubs/{club}/front"));
    let tx = &mut change.tx;
    // Nothing new begins while what is passed on changes.
    sqlx::query("SELECT platform.changing_hands()").execute(&mut **tx).await?;
    let Row { connection_id: connection, connector, .. } = row(tx, club).await?;
    // A visitor's copy of the demo acts in the invented system and in no other.
    if app.place.is_some() && connector != harbor_core::acting::pretend::CODE {
        return Err(Error::conflict("The demo connects only to a sample system."));
    }
    let before = front(tx, club).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    // More than was allowed before, and somebody could come in who may not. Older data is more as well.
    let was = &before.doors;
    let by_data = d.without_answer == "copy" || d.gates_without_id;
    let more = (d.without_answer == "copy" && was.without_answer != "copy") || (d.gates_without_id && !was.gates_without_id) || d.copy_hours > was.copy_hours;
    if by_data && more {
        if !caller.is_administrator() {
            return Err(Error::forbidden("Only an administrator can let people in without an answer from the current system."));
        }
        caller.proved_person()?;
    }
    for a in before.areas.iter().filter(|a| body.areas.contains(&a.area)) {
        if let Some(why) = &a.why_not {
            return bad("areas", &format!("{}: {why}", a.name));
        }
        if !a.lacks.is_empty() && a.state != "connected" {
            return bad(
                "areas",
                &format!(
                    "{}: Harbor's key does not have the right to {}. Add it in your current system and test the connection again.",
                    a.name,
                    a.lacks.join(", ")
                ),
            );
        }
        if a.state == "harbor" {
            return bad("areas", &format!("{}: already managed in Harbor.", a.name));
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
        return Err(Error::conflict("Some requests have no confirmed result yet. Wait until none is open, or check them in the other system."));
    }
    sqlx::query(
        "INSERT INTO platform.connected (club_id, connection_id, areas, door_ms, fresh_minutes, copy_hours, without_answer, gates_without_id, opens_by_rules) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (club_id) DO UPDATE SET connection_id = excluded.connection_id, areas = excluded.areas, door_ms = excluded.door_ms, fresh_minutes = excluded.fresh_minutes,
           copy_hours = excluded.copy_hours, without_answer = excluded.without_answer, gates_without_id = excluded.gates_without_id, opens_by_rules = excluded.opens_by_rules, version = platform.connected.version + 1, updated_at = now()",
    )
    .bind(club)
    .bind(connection)
    .bind(&body.areas)
    .bind(d.door_ms)
    .bind(d.fresh_minutes)
    .bind(d.copy_hours)
    .bind(&d.without_answer)
    .bind(d.gates_without_id)
    .bind(body.opens_by_rules.unwrap_or(before.opens_by_rules))
    .execute(&mut **tx)
    .await?;
    for p in &body.places {
        let id_there = p.id_there.as_deref().map(str::trim).filter(|t| !t.is_empty());
        if id_there.is_some_and(|t| t.chars().count() > 100) {
            return bad("places", "Use at most 100 characters.");
        }
        let its = sqlx::query("UPDATE access.point SET id_there = $3, version = version + 1 WHERE id = $1 AND club_id = $2 AND closed_at IS NULL AND id_there IS DISTINCT FROM $3")
            .bind(p.point_id)
            .bind(club)
            .bind(id_there)
            .execute(&mut **tx)
            .await?;
        if its.rows_affected() == 0 && !before.places.iter().any(|b| b.point_id == p.point_id) {
            return bad("places", "That desk or door is not at this club.");
        }
    }
    // Forgetting the app or its key is refused while Harbor acts there.
    sqlx::query("UPDATE platform.app_connection SET acts = EXISTS (SELECT 1 FROM platform.connected WHERE connection_id = $1 AND areas <> '{}') WHERE id = $1")
        .bind(connection)
        .execute(&mut **tx)
        .await?;
    let after = front(tx, club).await?;
    let entry_on = |f: &ClubFront| f.areas.iter().any(|a| a.area == "access" && a.state == "connected");
    let without = |f: &ClubFront, kind: &str| f.places.iter().filter(|p| p.kind == kind && p.id_there.is_none()).map(|p| p.name.clone()).collect::<Vec<_>>();
    let (desks, gates) = (without(&after, "desk"), without(&after, "door"));
    // A desk made later must not be in the way of another change. It lets nobody in by itself, and stands in the list.
    let lost = desks.iter().any(|d| !without(&before, "desk").contains(d));
    if after.needs_ids && entry_on(&after) && !desks.is_empty() && (lost || !entry_on(&before)) {
        let also = if gates.is_empty() { String::new() } else { format!(" These doors have none either and stay closed: {}.", gates.join(", ")) };
        return bad("places", &format!("Enter the ID from {} for each desk first. Without one: {}.{also}", after.system, desks.join(", ")));
    }
    let actor = caller.actor();
    let on = |f: &ClubFront| f.areas.iter().filter(|a| a.state == "connected").map(|a| a.area.clone()).collect::<Vec<_>>();
    audit(
        tx,
        &actor,
        "front.changed",
        ("club", club),
        None,
        Some(json!({ "areas": on(&before), "doors": before.doors, "places": before.places })),
        Some(json!({ "areas": on(&after), "doors": after.doors, "places": after.places })),
    )
    .await?;
    event(tx, &actor, "front.changed", ("club", club), after.version, json!({ "club_id": club, "areas": on(&after) })).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}
