//! Packs of sessions: what is left, what happened to each session, and putting one right.
//!
//! The numbers of a pack and its lines change together. The database refuses a pack whose numbers are not what its lines come to.

use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, NaiveTime, Timelike, Utc};
use harbor_core::access::{Hold, Hours};
use harbor_core::format::WEEKDAYS;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::{By, begin, event, filled};
use crate::app::App;
use crate::auth::Caller;
use crate::catalog;
use crate::change::{Answer, audit, expected_version};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::people;

/// Somebody is told this many days before a pack ends.
const SOON: i32 = 14;

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(read))
        .routes(routes!(adjust))
        .routes(routes!(of_person))
        .routes(routes!(covers))
        .routes(routes!(set_cover))
}

/// The pack a session would come from.
#[derive(Serialize, FromRow, ToSchema, Clone, Debug, PartialEq)]
pub struct Usable {
    pub id: Uuid,
    pub name: String,
    pub left: i32,
    pub ends_on: Option<NaiveDate>,
    /// Whose it is, when somebody in the household shares it.
    pub shared_by: Option<String>,
    /// Another system runs this pack and counts its sessions.
    pub runs_elsewhere: bool,
}

/// Everybody whose packs this person may use: their own, and what somebody in the household shares.
const MINE: &str = "p.person_id IN (SELECT $1::uuid UNION SELECT o.person_id FROM people.household_member me JOIN people.household_member o ON o.household_id = me.household_id AND o.left_on IS NULL
       WHERE me.person_id = $1 AND me.left_on IS NULL) AND (p.shared OR p.person_id = $1)";

/// The pack with a session for this at this club on this day. The one that ends first is used first.
pub async fn usable(db: &mut PgConnection, person: Uuid, needs: &str, club: Uuid, date: NaiveDate) -> Result<Option<Usable>> {
    let sql = format!(
        "SELECT p.id, p.name, p.sessions - p.used AS \"left\", p.expires_on AS ends_on, CASE WHEN p.person_id <> $1 THEN (SELECT first_name || ' ' || last_name FROM people.person WHERE id = p.person_id) END AS shared_by,
           coalesce(bookings.pack_runner(p.club_id, p.person_id) = 'there', false) AS runs_elsewhere
         FROM bookings.pack p WHERE {MINE} AND p.entitlement = $2 AND p.used < p.sessions AND p.ended_on IS NULL AND (p.expires_on IS NULL OR p.expires_on >= $4)
           AND (p.every_club OR p.club_id = $3 OR EXISTS (SELECT 1 FROM bookings.pack_club WHERE pack_id = p.id AND club_id = $3))
         ORDER BY p.expires_on NULLS LAST, p.person_id <> $1, p.id LIMIT 1"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(person).bind(needs).bind(club).bind(date).fetch_optional(db).await?)
}

/// Takes one session for a booking. Answers whether there was one left.
pub async fn take(tx: &mut PgConnection, by: &By, pack: Uuid, booking: Uuid) -> Result<bool> {
    let taken: Option<(i32, Uuid, Option<Uuid>, i32)> = sqlx::query_as(
        "UPDATE bookings.pack SET used = used + 1, version = version + 1, updated_at = now() WHERE id = $1 AND used < sessions AND ended_on IS NULL
         RETURNING sessions - used, person_id, club_id, version",
    )
    .bind(pack)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((left, person, club, version)) = taken else { return Ok(false) };
    line(tx, by, pack, Line { used: 1, booking: Some(booking), ..Line::new("taken") }).await?;
    if left == 0 {
        event(tx, by, "pack.used_up", ("pack", pack), version, json!({ "person_id": person, "club_id": club, "booking_id": booking })).await?;
    }
    Ok(true)
}

/// Gives the session of a booking back, also when the pack has ended since.
pub async fn give_back(tx: &mut PgConnection, by: &By, pack: Uuid, booking: Uuid, why: &str) -> Result<()> {
    sqlx::query("UPDATE bookings.pack SET used = used - 1, version = version + 1, updated_at = now() WHERE id = $1").bind(pack).execute(&mut *tx).await?;
    line(tx, by, pack, Line { used: -1, booking: Some(booking), reason: Some(why), ..Line::new("given_back") }).await
}

/// What published packs open at the door of a club, for many people at once. Coming in takes no session.
/// A pack opens it while a session is left, and on the day its last one is booked for.
pub async fn holds(db: &mut PgConnection, club: Uuid, people: &[Uuid], today: NaiveDate) -> Result<Vec<(Uuid, Hold)>> {
    type Row = (Uuid, Uuid, String, NaiveDate, Option<NaiveDate>, bool, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "WITH mine AS (SELECT w AS who, p.id FROM unnest($1::uuid[]) w JOIN bookings.pack p ON p.person_id = w
           UNION SELECT me.person_id, p.id FROM people.household_member me JOIN people.household_member o ON o.household_id = me.household_id AND o.left_on IS NULL
             JOIN bookings.pack p ON p.person_id = o.person_id AND p.shared WHERE me.person_id = ANY($1) AND me.left_on IS NULL)
         SELECT m.who, p.product_id, p.name, coalesce(p.bought_on, p.created_at::date), p.expires_on, coalesce(p.club_id = $2, false),
           p.every_club OR p.club_id = $2 OR EXISTS (SELECT 1 FROM bookings.pack_club WHERE pack_id = p.id AND club_id = $2)
         FROM mine m JOIN bookings.pack p ON p.id = m.id
         WHERE p.product_id IS NOT NULL AND p.ended_on IS NULL AND (p.expires_on IS NULL OR p.expires_on >= $3 - 60)
           AND (p.used < p.sessions OR EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
             WHERE b.pack_id = p.id AND b.person_id = m.who AND b.state IN ('booked', 'attended') AND s.club_id = $2 AND s.on_date = $3 AND s.state <> 'cancelled'))
         ORDER BY m.who, p.expires_on NULLS LAST, p.id",
    )
    .bind(people)
    .bind(club)
    .bind(today)
    .fetch_all(&mut *db)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let opens: Vec<catalog::Version> =
        catalog::in_effect(db, &["entitlement"], Some(club), today).await?.into_iter().filter(|v| v.text("allows") == Some("enter")).collect();
    let hold = |(who, product, plan, from, to, bought_here, good_here): Row| {
        let mut any = false;
        let mut hours = Vec::new();
        for v in opens.iter().filter(|v| v.ids("products").contains(&product)) {
            any = true;
            if good_here && (bought_here || !v.yes("home_only")) {
                let minute = |field: &str| v.text(field).and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok()).map(|t| t.hour() * 60 + t.minute());
                let days: Vec<u32> = v.words("days").iter().filter_map(|d| WEEKDAYS.iter().position(|w| w == d)).map(|n| n as u32 + 1).collect();
                let days = if days.is_empty() { (1..=7).collect() } else { days };
                hours.push(Hours { days, opens: minute("from_time").unwrap_or(0), closes: minute("to_time").filter(|m| *m > 0).unwrap_or(1440) });
            }
        }
        any.then_some((who, Hold { plan, from, to, frozen: false, freezes: vec![], hours }))
    };
    Ok(rows.into_iter().filter_map(hold).collect())
}

#[derive(Default)]
struct Line<'a> {
    kind: &'a str,
    sessions: i32,
    used: i32,
    booking: Option<Uuid>,
    sale_line: Option<Uuid>,
    ends: (Option<NaiveDate>, Option<NaiveDate>),
    reason: Option<&'a str>,
}
impl<'a> Line<'a> {
    fn new(kind: &'a str) -> Self {
        Self { kind, ..Self::default() }
    }
}

async fn line(tx: &mut PgConnection, by: &Value, pack: Uuid, l: Line<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO bookings.pack_line (pack_id, kind, sessions, used, booking_id, sale_line_id, ends_was, ends_now, reason, actor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(pack)
    .bind(l.kind)
    .bind(l.sessions)
    .bind(l.used)
    .bind(l.booking)
    .bind(l.sale_line)
    .bind(l.ends.0)
    .bind(l.ends.1)
    .bind(l.reason)
    .bind(by)
    .execute(tx)
    .await?;
    Ok(())
}

/// A pack that still has sessions.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PackLeft {
    pub id: Uuid,
    pub name: String,
    pub sessions: i32,
    pub used: i32,
    pub expires_on: Option<NaiveDate>,
    /// Whose it is, when somebody in the household shares it.
    pub shared_by: Option<String>,
}

/// The day it is where a pack was bought.
const TODAY: &str = "platform.today(coalesce(p.club_id, (SELECT home_club_id FROM people.person WHERE id = p.person_id)))";

/// What this person can still use.
pub async fn left(db: &mut PgConnection, person: Uuid) -> Result<Vec<PackLeft>> {
    let sql = format!(
        "SELECT p.id, p.name, p.sessions, p.used, p.expires_on, CASE WHEN p.person_id <> $1 THEN (SELECT first_name || ' ' || last_name FROM people.person WHERE id = p.person_id) END AS shared_by
         FROM bookings.pack p WHERE {MINE} AND p.used < p.sessions AND p.ended_on IS NULL AND (p.expires_on IS NULL OR p.expires_on >= {TODAY}) ORDER BY p.expires_on NULLS LAST, p.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(person).fetch_all(db).await?)
}

/// A pack of sessions.
#[derive(Serialize, FromRow, ToSchema, Clone)]
pub struct Pack {
    pub id: Uuid,
    pub person_id: Uuid,
    pub person: String,
    pub name: String,
    /// What its sessions are for, such as `classes`.
    pub good_for: String,
    pub sessions: i32,
    pub used: i32,
    pub left: i32,
    pub bought_on: NaiveDate,
    /// The last day it can be used. Empty has no end.
    pub ends_on: Option<NaiveDate>,
    /// The day it was given back or ended.
    pub ended_on: Option<NaiveDate>,
    /// `usable`, `used_up`, `past` its last day, or `ended`.
    pub state: String,
    /// Where it was bought.
    pub club_id: Option<Uuid>,
    pub club: Option<String>,
    pub every_club: bool,
    /// The other clubs it is good at.
    pub other_clubs: Vec<String>,
    /// Others in the household may use it.
    pub shared: bool,
    /// `sale`, `import`, or `before` for one that was there already.
    pub source: String,
    /// The sale it was sold in.
    pub sale_id: Option<Uuid>,
    /// Another system runs this pack and counts its sessions.
    pub runs_elsewhere: bool,
    pub version: i32,
}

fn pack_sql(rest: &str) -> sqlx::AssertSqlSafe<String> {
    fixed(format!(
        "SELECT p.id, p.person_id, q.first_name || ' ' || q.last_name AS person, p.name, p.entitlement AS good_for, p.sessions, p.used, p.sessions - p.used AS \"left\",
           coalesce(p.bought_on, (p.created_at AT TIME ZONE coalesce(c.time_zone, 'UTC'))::date) AS bought_on, p.expires_on AS ends_on, p.ended_on,
           CASE WHEN p.ended_on IS NOT NULL THEN 'ended' WHEN p.used >= p.sessions THEN 'used_up' WHEN p.expires_on < {TODAY} THEN 'past' ELSE 'usable' END AS state,
           p.club_id, c.name AS club, p.every_club,
           ARRAY(SELECT o.name FROM bookings.pack_club k JOIN platform.club o ON o.id = k.club_id WHERE k.pack_id = p.id AND k.club_id IS DISTINCT FROM p.club_id ORDER BY o.name) AS other_clubs,
           p.shared, p.source, (SELECT sale_id FROM desk.sale_line WHERE id = p.sale_line_id) AS sale_id,
           coalesce(bookings.pack_runner(p.club_id, p.person_id) = 'there', false) AS runs_elsewhere, p.version
         FROM bookings.pack p JOIN people.person q ON q.id = p.person_id LEFT JOIN platform.club c ON c.id = p.club_id {rest}"
    ))
}

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<Pack> {
    sqlx::query_as(pack_sql("WHERE p.id = $1")).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("pack"))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PackFind {
    /// Packs bought at this club. Leave out for every club you may see.
    pub club_id: Option<Uuid>,
    /// Only those that can still be used.
    #[serde(default)]
    pub usable: bool,
    /// 1 to 200. Leave out for 50.
    pub limit: Option<i64>,
    /// The `next` of the page before.
    pub after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct PackPage {
    pub packs: Vec<Pack>,
    /// Send it as `after` for more. Empty at the end.
    pub next: Option<Uuid>,
}

/// Packs by the club they were bought at.
#[utoipa::path(get, path = "/v1/packs", operation_id = "listPacks", tag = "Bookings", params(PackFind),
    responses((status = 200, body = PackPage), (status = 403, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<PackFind>) -> Result<Json<PackPage>> {
    let clubs = match q.club_id {
        Some(club) => {
            caller.need_at("schedule.read", club)?;
            Some(vec![club])
        }
        None => caller.clubs("schedule.read")?,
    };
    let size = q.limit.unwrap_or(50).clamp(1, 200) as usize;
    let rest = format!(
        "WHERE ($1::uuid[] IS NULL OR p.club_id = ANY($1)) AND ($2::uuid IS NULL OR p.id > $2)
           AND (NOT $3 OR (p.used < p.sessions AND p.ended_on IS NULL AND (p.expires_on IS NULL OR p.expires_on >= {TODAY}))) ORDER BY p.id LIMIT $4"
    );
    let mut db = app.pool.acquire().await?;
    let mut packs: Vec<Pack> = sqlx::query_as(pack_sql(&rest)).bind(clubs).bind(q.after).bind(q.usable).bind(size as i64 + 1).fetch_all(&mut *db).await?;
    let next = (packs.len() > size).then(|| packs[size - 1].id);
    packs.truncate(size);
    Ok(Json(PackPage { packs, next }))
}

/// Every pack of a person and what the household shares with them: first what can be used, then the newest.
#[utoipa::path(get, path = "/v1/people/{id}/packs", operation_id = "listPersonPacks", tag = "Bookings", params(("id" = Uuid, Path)),
    responses((status = 200, body = [Pack]), (status = 404, body = Problem)))]
pub async fn of_person(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Pack>>> {
    let mut db = app.pool.acquire().await?;
    caller.need_any(&["schedule.read"])?;
    let id = people::seen(&mut db, &caller, "schedule.read", id).await?;
    Ok(Json(all_of(&mut db, id).await?))
}

pub async fn all_of(db: &mut PgConnection, person: Uuid) -> Result<Vec<Pack>> {
    let rest = format!(
        "WHERE {MINE} ORDER BY (p.used < p.sessions AND p.ended_on IS NULL AND (p.expires_on IS NULL OR p.expires_on >= {TODAY})) DESC,
           CASE WHEN p.expires_on >= {TODAY} THEN p.expires_on END NULLS LAST, p.id DESC LIMIT 200"
    );
    Ok(sqlx::query_as(pack_sql(&rest)).bind(person).fetch_all(db).await?)
}

/// One thing that happened to a pack.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PackLine {
    pub number: i64,
    /// `before`, `bought`, `brought`, `followed`, `taken`, `given_back`, `added`, `taken_away`, `end_moved`, `returned` or `ended`.
    pub kind: String,
    /// How many sessions the pack got or lost.
    pub sessions: i32,
    /// How many more or fewer were used.
    pub used: i32,
    pub booking_id: Option<Uuid>,
    /// The class it was used for.
    pub class: Option<String>,
    pub starts_local: Option<String>,
    /// Who came with it.
    pub used_by: Option<String>,
    pub ends_was: Option<NaiveDate>,
    pub ends_now: Option<NaiveDate>,
    pub reason: Option<String>,
    /// Who did it.
    pub done_by: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct PackHistory {
    pub pack: Pack,
    /// Newest first, 500 at most.
    pub lines: Vec<PackLine>,
    /// Whether you may put it right.
    pub may_adjust: bool,
}

async fn seen(db: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid) -> Result<Pack> {
    caller.need_any(&[permission])?;
    let pack = one(db, id).await?;
    people::seen(db, caller, permission, pack.person_id).await.map_err(|_| Error::not_found("pack"))?;
    Ok(pack)
}

/// The club whose terms a pack goes by: where it was bought, or else the home club of its owner.
async fn club_of(db: &mut PgConnection, pack: &Pack) -> Result<Option<Uuid>> {
    match pack.club_id {
        Some(club) => Ok(Some(club)),
        None => Ok(sqlx::query_scalar("SELECT home_club_id FROM people.person WHERE id = $1").bind(pack.person_id).fetch_one(db).await?),
    }
}

/// More sessions or a later end are worth money, so it takes somebody who may go against the terms.
async fn may_adjust(db: &mut PgConnection, caller: &Caller, pack: &Pack) -> Result<()> {
    caller.person()?;
    let may = match club_of(db, pack).await? {
        Some(club) => caller.may_except(club),
        None => caller.need_any(&["memberships.except"]),
    };
    may.map_err(|_| Error::forbidden("A manager can change this."))
}

async fn history(db: &mut PgConnection, caller: &Caller, pack: Pack) -> Result<PackHistory> {
    let lines = sqlx::query_as(
        "SELECT l.number, l.kind, l.sessions, l.used, l.booking_id, coalesce(s.title, a.name) AS class, to_char(s.starts_at AT TIME ZONE c.time_zone, 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local,
           (SELECT first_name || ' ' || last_name FROM people.person WHERE id = b.person_id) AS used_by, l.ends_was, l.ends_now, l.reason, l.actor ->> 'name' AS done_by, l.created_at
         FROM bookings.pack_line l LEFT JOIN bookings.booking b ON b.id = l.booking_id LEFT JOIN bookings.session s ON s.id = b.session_id
         LEFT JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN platform.club c ON c.id = s.club_id WHERE l.pack_id = $1 ORDER BY l.number DESC LIMIT 500",
    )
    .bind(pack.id)
    .fetch_all(&mut *db)
    .await?;
    let may_adjust = !pack.runs_elsewhere && pack.ended_on.is_none() && may_adjust(db, caller, &pack).await.is_ok();
    Ok(PackHistory { pack, lines, may_adjust })
}

/// A pack and everything that happened to its sessions.
#[utoipa::path(get, path = "/v1/packs/{id}", operation_id = "readPack", tag = "Bookings", params(("id" = Uuid, Path)),
    responses((status = 200, body = PackHistory), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PackHistory>> {
    let mut db = app.pool.acquire().await?;
    let pack = seen(&mut db, &caller, "schedule.read", id).await?;
    Ok(Json(history(&mut db, &caller, pack).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AdjustPack {
    /// How many sessions to add, or to take away with a minus.
    pub sessions: Option<i32>,
    /// The new last day. Send it empty for no end.
    pub ends_on: Option<String>,
    /// Ends the pack today. What was used stays in its history.
    #[serde(default)]
    pub end: bool,
    /// Why. It stays in the pack's history.
    pub reason: String,
}

/// Put a pack right: add or take away sessions, move its last day, or end it.
/// Only a person who may go against the terms can do this, never a key.
#[utoipa::path(post, path = "/v1/packs/{id}/adjustments", operation_id = "adjustPack", tag = "Bookings", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AdjustPack,
    responses((status = 200, body = PackHistory), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn adjust(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<AdjustPack>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["memberships.except"]).map_err(|_| Error::forbidden("A manager can change this."))?;
    let expected = expected_version(&headers)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/packs/{id}/adjustments"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = seen(tx, &caller, "memberships.except", id).await?;
    may_adjust(tx, &caller, &before).await?;
    let reason = filled("reason", &body.reason)?;
    sqlx::query("SELECT 1 FROM bookings.pack WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let now = one(tx, id).await?;
    if now.runs_elsewhere {
        return Err(Error::conflict("The current system still runs this pack. Change it there."));
    }
    if now.ended_on.is_some() {
        return Err(Error::conflict("This pack has ended."));
    }
    if now.version != expected {
        return Err(Error::stale());
    }
    let sessions = body.sessions.unwrap_or(0);
    let today = today_of(tx, id).await?;
    if body.end {
        if sessions != 0 || body.ends_on.is_some() {
            return Err(Error::invalid("end", "End the pack, or change it. Not both at once."));
        }
        end(tx, &actor, id, today, "ended", &reason, None).await?;
    } else {
        let ends = match body.ends_on.as_deref().map(str::trim) {
            None => now.ends_on,
            Some("") => None,
            Some(day) => Some(day.parse::<NaiveDate>().map_err(|_| Error::invalid("ends_on", "Write the day like 2030-01-31."))?),
        };
        if sessions == 0 && ends == now.ends_on {
            return Err(Error::invalid("sessions", "Nothing would change."));
        }
        if !(-1000..=1000).contains(&sessions) {
            return Err(Error::invalid("sessions", "Add or take away 1000 at most."));
        }
        if now.sessions + sessions < now.used.max(1) {
            let words = if now.used == 0 {
                "This would leave no sessions. End the pack instead.".into()
            } else {
                format!("{} of its sessions are used, so it cannot have fewer.", now.used)
            };
            return Err(Error::invalid("sessions", words));
        }
        if ends != now.ends_on && ends.is_some_and(|e| e < today) {
            return Err(Error::invalid("ends_on", "Choose today or a later day. To stop it now, end the pack."));
        }
        sqlx::query("UPDATE bookings.pack SET sessions = sessions + $2, expires_on = $3, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(sessions)
            .bind(ends)
            .execute(&mut **tx)
            .await?;
        if sessions != 0 {
            let kind = if sessions > 0 { "added" } else { "taken_away" };
            line(tx, &actor, id, Line { sessions, reason: Some(&reason), ..Line::new(kind) }).await?;
        }
        if ends != now.ends_on {
            line(tx, &actor, id, Line { ends: (now.ends_on, ends), reason: Some(&reason), ..Line::new("end_moved") }).await?;
        }
    }
    let after = one(tx, id).await?;
    let told = |p: &Pack| json!({ "name": p.name, "sessions": p.sessions, "used": p.used, "ends_on": p.ends_on, "ended_on": p.ended_on });
    let mut now_is = told(&after);
    now_is["reason"] = json!(reason);
    audit(tx, &actor, "pack.corrected", ("pack", id), Some(after.person_id), Some(told(&now)), Some(now_is)).await?;
    let data = json!({ "person_id": after.person_id, "club_id": after.club_id, "sessions": after.sessions, "used": after.used, "ends_on": after.ends_on, "ended_on": after.ended_on });
    event(tx, &actor, "pack.corrected", ("pack", id), after.version, data).await?;
    let version = after.version;
    let answer = Answer::new(StatusCode::OK, version, &history(tx, &caller, after).await?)?;
    change.finish(&app, answer).await
}

async fn today_of(db: &mut PgConnection, pack: Uuid) -> Result<NaiveDate> {
    Ok(sqlx::query_scalar(fixed(format!("SELECT {TODAY} FROM bookings.pack p WHERE p.id = $1"))).bind(pack).fetch_one(db).await?)
}

/// Ends a pack for good. Answers false when it had ended already.
pub async fn end(tx: &mut PgConnection, by: &Value, pack: Uuid, on: NaiveDate, kind: &str, reason: &str, sale_line: Option<Uuid>) -> Result<bool> {
    let ended = sqlx::query("UPDATE bookings.pack SET ended_on = $2, version = version + 1, updated_at = now() WHERE id = $1 AND ended_on IS NULL")
        .bind(pack)
        .bind(on)
        .execute(&mut *tx)
        .await?;
    if ended.rows_affected() == 0 {
        return Ok(false);
    }
    line(tx, by, pack, Line { reason: Some(reason), sale_line, ends: (None, Some(on)), ..Line::new(kind) }).await?;
    Ok(true)
}

/// Says once for each last day that a pack with sessions left is about to end.
pub async fn warn_of_end(app: &App, deadline: Option<Instant>) -> Result<()> {
    let actor = By::from(json!({ "kind": "system", "name": "Harbor" }));
    while deadline.is_none_or(|d| Instant::now() < d) {
        let mut tx = app.pool.begin().await?;
        let soon: Vec<(Uuid, Uuid, Option<Uuid>, NaiveDate, i32, i32)> = sqlx::query_as(fixed(format!(
            "UPDATE bookings.pack SET told_of = expires_on WHERE id IN (SELECT p.id FROM bookings.pack p
               WHERE p.ended_on IS NULL AND p.used < p.sessions AND p.expires_on BETWEEN current_date - 1 AND current_date + {SOON} + 1 AND p.told_of IS DISTINCT FROM p.expires_on
                 AND p.expires_on BETWEEN {TODAY} AND {TODAY} + {SOON} AND bookings.pack_runner(p.club_id, p.person_id) IS DISTINCT FROM 'there'
               ORDER BY p.expires_on, p.id LIMIT 500 FOR UPDATE OF p SKIP LOCKED)
             RETURNING id, person_id, club_id, expires_on, sessions - used, version"
        )))
        .fetch_all(&mut *tx)
        .await?;
        for (id, person, club, ends, left, version) in &soon {
            event(&mut tx, &actor, "pack.ends_soon", ("pack", *id), *version, json!({ "person_id": person, "club_id": club, "ends_on": ends, "left": left }))
                .await?;
        }
        tx.commit().await?;
        if soon.len() < 500 {
            break;
        }
    }
    Ok(())
}

/// What the sessions of a published pack are for.
#[derive(Serialize, ToSchema)]
pub struct PackCover {
    pub product_id: Uuid,
    pub name: String,
    /// Empty until somebody has chosen. Until then the desk cannot sell it.
    pub good_for: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct SessionKind {
    pub code: String,
    pub name: String,
}

#[derive(Serialize, ToSchema)]
pub struct PackCovers {
    pub packs: Vec<PackCover>,
    /// What sessions can be for.
    pub kinds: Vec<SessionKind>,
}

async fn covers_now(db: &mut PgConnection) -> Result<PackCovers> {
    let today = crate::db::today(db, None).await?;
    let chosen: Vec<(Uuid, String)> = sqlx::query_as("SELECT product_id, entitlement FROM bookings.pack_covers").fetch_all(&mut *db).await?;
    let packs = catalog::in_effect(db, &["pack"], None, today).await?.into_iter();
    Ok(PackCovers {
        packs: packs
            .map(|v| PackCover { product_id: v.item_id, good_for: chosen.iter().find(|c| c.0 == v.item_id).map(|c| c.1.clone()), name: v.title })
            .collect(),
        kinds: sqlx::query_as("SELECT code, name FROM bookings.entitlement ORDER BY name").fetch_all(db).await?,
    })
}

/// What the sessions of each published pack are for.
#[utoipa::path(get, path = "/v1/schedule/pack-covers", operation_id = "listPackCovers", tag = "Schedule", responses((status = 200, body = PackCovers)))]
pub async fn covers(State(app): State<App>, caller: Caller) -> Result<Json<PackCovers>> {
    caller.need_any(&["schedule.read"])?;
    let mut db = app.pool.acquire().await?;
    Ok(Json(covers_now(&mut db).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SetPackCover {
    /// One of the kinds, such as `classes`.
    pub good_for: String,
}

/// Choose what the sessions of a published pack are for. It counts for packs sold from now on.
#[utoipa::path(put, path = "/v1/schedule/pack-covers/{product_id}", operation_id = "setPackCover", tag = "Schedule", params(("product_id" = Uuid, Path)), request_body = SetPackCover,
    responses((status = 200, body = PackCovers), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn set_cover(
    State(app): State<App>,
    caller: Caller,
    Path(product): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<SetPackCover>,
) -> Result<Answer> {
    caller.need("schedule.write")?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/schedule/pack-covers/{product}"));
    let tx = &mut change.tx;
    let now = covers_now(tx).await?;
    let pack = now.packs.iter().find(|p| p.product_id == product).ok_or_else(|| Error::not_found("pack"))?;
    if !now.kinds.iter().any(|k| k.code == body.good_for) {
        return Err(Error::invalid("good_for", "Choose one of the kinds of sessions."));
    }
    sqlx::query(
        "INSERT INTO bookings.pack_covers (product_id, entitlement) VALUES ($1, $2)
         ON CONFLICT (product_id) DO UPDATE SET entitlement = excluded.entitlement, version = pack_covers.version + 1, updated_at = now()",
    )
    .bind(product)
    .bind(&body.good_for)
    .execute(&mut **tx)
    .await?;
    let (before, after) = (json!({ "name": pack.name, "good_for": pack.good_for }), json!({ "name": pack.name, "good_for": body.good_for }));
    audit(tx, &caller.actor(), "pack.good_for_chosen", ("product", product), None, Some(before), Some(after)).await?;
    let answer = Answer::unversioned(StatusCode::OK, &covers_now(tx).await?)?;
    change.finish(&app, answer).await
}
