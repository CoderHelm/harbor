//! Programs: seasons, what runs in them, and who is enrolled.
//!
//! An enrollment holds its offering's row while it finds a place, and gives a booking in every session it covers.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::bookings::{self, Refusal};
use super::offers::{self, Offer, Waits};
use super::patterns::{self, Gap, NewPattern, Pattern};
use super::sessions::{self, Assign, Heard, Make, SESSION, Session};
use super::{By, Said, begin, day, differences, event, filled, full, lock_schedule, optional, rules, site, teams, time, within};
use crate::access::{Club, blocked, member_of};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::places::{self, ProgramPrice, Seller, Selling, SoldPlace};
use crate::change::{self, Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

#[derive(Serialize, FromRow, ToSchema, Clone, Debug)]
pub struct Season {
    pub id: Uuid,
    pub club_id: Uuid,
    pub kind: String,
    pub kind_name: String,
    pub name: String,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub follows_id: Option<Uuid>,
    pub follows: Option<String>,
    /// Sign up opens first for people from the season before, then for members, then for everyone.
    pub returning_opens_at: Option<DateTime<Utc>>,
    pub members_open_at: Option<DateTime<Utc>>,
    pub everyone_opens_at: Option<DateTime<Utc>>,
    /// `planned`, `published` or `closed`.
    pub state: String,
    pub version: i32,
}

/// When an offering meets each week.
#[derive(Serialize, Deserialize, ToSchema, Clone, Debug)]
pub struct Meets {
    pub weekdays: Vec<i32>,
    pub at_time: String,
    pub minutes: i32,
    pub space: Option<String>,
    pub instructor: Option<String>,
    pub part_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug)]
pub struct ProgramPart {
    pub id: Uuid,
    pub name: String,
    /// Parts with the same choice name are alternatives, and one of them is picked.
    pub choice: Option<String>,
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    pub capacity: Option<i32>,
    pub taken: i32,
    /// Places in it that are kept for people on the waitlist.
    pub kept: i32,
}

#[derive(Serialize, FromRow, ToSchema, Clone)]
pub struct Offering {
    pub id: Uuid,
    pub season_id: Uuid,
    pub club_id: Uuid,
    pub activity_id: Uuid,
    pub activity: String,
    pub group_id: Uuid,
    pub kind: String,
    pub name: String,
    pub description: Option<String>,
    pub level_taught_id: Option<Uuid>,
    pub level_taught: Option<String>,
    pub level_needed_id: Option<Uuid>,
    pub level_needed: Option<String>,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub capacity: i32,
    pub waitlist_size: i32,
    pub taken: i32,
    /// Free places that are kept for people on the waitlist, until they take them or their time is up. Nobody else gets them.
    pub kept: i32,
    pub waiting: i32,
    /// `fixed` or `rolling`.
    pub timing: String,
    /// Set for a league: how many may play for one team.
    pub team_size: Option<i32>,
    pub win_points: i32,
    pub draw_points: i32,
    /// `planned`, `published` or `cancelled`.
    pub state: String,
    #[schema(value_type = Vec<ProgramPart>)]
    pub parts: sqlx::types::Json<Vec<ProgramPart>>,
    #[schema(value_type = Vec<Meets>)]
    pub meets: sqlx::types::Json<Vec<Meets>>,
    pub sessions: i64,
    pub planned_sessions: i64,
    /// `here` when whoever gets a place pays in Harbor, or gets it for free. `outside` when Harbor asks for no money.
    pub money: String,
    /// What the whole program costs today. Empty when Harbor asks for no money.
    #[schema(value_type = Option<ProgramPrice>)]
    pub price: Option<sqlx::types::Json<ProgramPrice>>,
    pub version: i32,
}

const SEASON: &str = "SELECT n.id, n.club_id, n.kind, k.name AS kind_name, n.name, n.starts_on, n.ends_on, n.follows_id, f.name AS follows, n.returning_opens_at, n.members_open_at,
     n.everyone_opens_at, n.state, n.version
   FROM bookings.season n JOIN bookings.season_kind k ON k.code = n.kind LEFT JOIN bookings.season f ON f.id = n.follows_id";
const OFFERING: &str = "SELECT o.id, o.season_id, n.club_id, o.activity_id, a.name AS activity, a.group_id, a.kind, o.name, o.description, o.level_taught_id, lt.name AS level_taught,
     o.level_needed_id, ln.name AS level_needed, o.min_age, o.max_age, o.capacity, o.waitlist_size, o.taken,
     (SELECT count(*)::int FROM bookings.offer f WHERE f.offering_id = o.id AND f.ended_at IS NULL) AS kept, o.waiting, o.timing, o.team_size, o.win_points, o.draw_points, o.state, o.version,
     coalesce((SELECT jsonb_agg(jsonb_build_object('id', p.id, 'name', p.name, 'choice', p.choice, 'starts_on', p.starts_on, 'ends_on', p.ends_on, 'capacity', p.capacity, 'taken', p.taken,
         'kept', (SELECT count(*) FROM bookings.offer f JOIN bookings.enrolment_part x ON x.enrolment_id = f.enrolment_id WHERE f.offering_id = o.id AND f.ended_at IS NULL AND x.part_id = p.id))
       ORDER BY p.choice NULLS FIRST, p.starts_on, p.id) FROM bookings.offering_part p WHERE p.offering_id = o.id), '[]') AS parts,
     coalesce((SELECT jsonb_agg(jsonb_build_object('weekdays', t.weekdays, 'at_time', to_char(t.at_time, 'HH24:MI'), 'minutes', t.minutes, 'space', sp.name, 'part_id', t.part_id,
         'instructor', (SELECT i.name FROM bookings.pattern_staff ps JOIN bookings.instructor i ON i.id = ps.instructor_id WHERE ps.pattern_id = t.id AND ps.live ORDER BY ps.role = 'assistant' LIMIT 1))
       ORDER BY t.weekdays, t.at_time) FROM bookings.pattern t LEFT JOIN bookings.space sp ON sp.id = t.space_id WHERE t.offering_id = o.id), '[]') AS meets,
     (SELECT count(*) FROM bookings.session WHERE offering_id = o.id AND state <> 'cancelled') AS sessions,
     (SELECT count(*) FROM bookings.session WHERE offering_id = o.id AND state = 'planned' AND starts_at > now()) AS planned_sessions, o.money,
     (SELECT jsonb_build_object('id', x.id, 'amount_minor', x.amount_minor, 'currency', c.currency, 'tax_category', x.tax_category, 'ledger_code', x.ledger_code)
       FROM billing.price x JOIN platform.club c ON c.id = n.club_id WHERE o.money = 'here' AND x.offering_id = o.id AND x.ended_at IS NULL AND x.covers = 'whole' AND x.for_whom = 'everyone'
         AND NOT x.desk_only AND daterange(x.sold_from, x.sold_to, '[]') @> platform.today(n.club_id)) AS price
   FROM bookings.offering o JOIN bookings.season n ON n.id = o.season_id JOIN bookings.activity a ON a.id = o.activity_id
   LEFT JOIN bookings.level lt ON lt.id = o.level_taught_id LEFT JOIN bookings.level ln ON ln.id = o.level_needed_id";

pub async fn season(db: &mut PgConnection, id: Uuid) -> Result<Season> {
    sqlx::query_as(fixed(format!("{SEASON} WHERE n.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("season"))
}

pub async fn offering(db: &mut PgConnection, id: Uuid) -> Result<Offering> {
    sqlx::query_as(fixed(format!("{OFFERING} WHERE o.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("program"))
}

/// The offering, held so that places in it are given out one after another.
pub async fn held(tx: &mut PgConnection, id: Uuid) -> Result<Offering> {
    sqlx::query("SELECT 1 FROM bookings.offering WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    offering(tx, id).await
}

/// The programs with a price that a club has published and that are not over yet.
pub async fn for_sale(db: &mut PgConnection, club: Uuid, today: NaiveDate) -> Result<Vec<Offering>> {
    let sql = format!(
        "{OFFERING} WHERE n.club_id = $1 AND n.state = 'published' AND o.state = 'published' AND o.money = 'here' AND n.ends_on >= $2 ORDER BY n.starts_on, lower(o.name), o.id"
    );
    let all: Vec<Offering> = sqlx::query_as(fixed(sql)).bind(club).bind(today).fetch_all(db).await?;
    Ok(all.into_iter().filter(|o| o.price.is_some()).collect())
}

/// Whether `for_sale` has any for the club `c` today.
pub const FOR_SALE: &str = "EXISTS (SELECT 1 FROM bookings.offering o JOIN bookings.season n ON n.id = o.season_id JOIN billing.price x ON x.offering_id = o.id
   WHERE n.club_id = c.id AND n.state = 'published' AND o.state = 'published' AND o.money = 'here' AND n.ends_on >= platform.today(c.id) AND x.ended_at IS NULL AND x.covers = 'whole'
     AND x.for_whom = 'everyone' AND NOT x.desk_only AND daterange(x.sold_from, x.sold_to, '[]') @> platform.today(c.id))";

/// The first and the last day of all of it.
pub fn dates(o: &Offering, season: &Season) -> (NaiveDate, NaiveDate) {
    let all: Vec<Uuid> = o.parts.iter().map(|p| p.id).collect();
    (first_day(o, season, &all), last_day(o, season, &all))
}

/// Why somebody can't get a place in it now, for the member who asks. Empty when nothing is in the way.
pub async fn why_not(db: &mut PgConnection, o: &Offering, season: &Season, person: Uuid) -> Result<Option<String>> {
    let refusals = ask(db, o, season, person, &[], true).await?;
    Ok((!refusals.is_empty()).then(|| refusals.iter().map(|r| told(r, o)).collect::<Vec<_>>().join(" ")))
}

/// What a member reads. Why staff blocked somebody stays with staff, and of the age it is enough for whom the program is.
fn told(r: &Refusal, o: &Offering) -> String {
    match (r.code.as_str(), o.min_age, o.max_age) {
        ("age", Some(min), Some(max)) => format!("For ages {min} to {max}."),
        ("age", Some(min), None) => format!("For ages {min} and older."),
        ("age", None, Some(max)) => format!("For ages up to {max}."),
        ("blocked", ..) => "This can't be booked online. Please see the front desk.".into(),
        ("others_wait", ..) => "Somebody else has been waiting longer for this place. You can join the waitlist.".into(),
        ("document", ..) => "There is a paper to sign first. You can find it under Papers.".into(),
        _ => r.text.clone(),
    }
}

#[derive(Serialize, ToSchema)]
pub struct SeasonOfferings {
    #[serde(flatten)]
    pub season: Season,
    pub offerings: Vec<Offering>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SeasonFind {
    pub club_id: Uuid,
}

/// A club's seasons with what runs in them, newest first.
#[utoipa::path(get, path = "/v1/seasons", operation_id = "listSeasons", tag = "Programs", params(SeasonFind), responses((status = 200, body = [SeasonOfferings])))]
pub async fn seasons(State(app): State<App>, caller: Caller, Query(q): Query<SeasonFind>) -> Result<Json<Vec<SeasonOfferings>>> {
    caller.need_at("schedule.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let seasons: Vec<Season> =
        sqlx::query_as(fixed(format!("{SEASON} WHERE n.club_id = $1 ORDER BY n.starts_on DESC, n.id"))).bind(q.club_id).fetch_all(&mut *db).await?;
    let all: Vec<Offering> =
        sqlx::query_as(fixed(format!("{OFFERING} WHERE n.club_id = $1 ORDER BY lower(o.name), o.id"))).bind(q.club_id).fetch_all(&mut *db).await?;
    let of = |id: Uuid| all.iter().filter(|o| o.season_id == id).cloned().collect();
    Ok(Json(seasons.into_iter().map(|s| SeasonOfferings { offerings: of(s.id), season: s }).collect()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SeasonForm {
    pub club_id: Uuid,
    pub kind: String,
    pub name: String,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    pub follows_id: Option<Uuid>,
    pub returning_opens_at: Option<DateTime<Utc>>,
    pub members_open_at: Option<DateTime<Utc>>,
    pub everyone_opens_at: Option<DateTime<Utc>>,
    /// `planned`, `published` or `closed`. Kept as it is when left out. Publishing a season publishes its planned programs too.
    pub state: Option<String>,
}

/// Add a season. Seasons may overlap.
#[utoipa::path(post, path = "/v1/seasons", operation_id = "addSeason", tag = "Programs", request_body = SeasonForm, responses((status = 201, body = Season), (status = 422, body = Problem)))]
pub async fn add_season(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SeasonForm>) -> Result<Answer> {
    save_season(app, caller, None, headers, body).await
}

/// Change or publish a season. Needs `If-Match`.
#[utoipa::path(put, path = "/v1/seasons/{id}", operation_id = "changeSeason", tag = "Programs", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = SeasonForm,
    responses((status = 200, body = Season), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_season(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SeasonForm>) -> Result<Answer> {
    save_season(app, caller, Some(id), headers, body).await
}

fn openings(returning: Option<DateTime<Utc>>, members: Option<DateTime<Utc>>, everyone: Option<DateTime<Utc>>) -> Result<()> {
    if returning.zip(members).is_some_and(|(a, b)| b < a) {
        return Err(Error::invalid("members_open_at", "Members cannot start before people from the season before."));
    }
    if members.or(returning).zip(everyone).is_some_and(|(a, b)| b < a) {
        return Err(Error::invalid("everyone_opens_at", "Everyone cannot start before members."));
    }
    Ok(())
}

async fn save_season(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<SeasonForm>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    let name = filled("name", &body.name)?;
    if body.ends_on < body.starts_on {
        return Err(Error::invalid("ends_on", "This is before the first day."));
    }
    openings(body.returning_opens_at, body.members_open_at, body.everyone_opens_at)?;
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("seasons {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let before = match id {
        Some(id) => {
            sqlx::query("SELECT 1 FROM bookings.season WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
            let was = season(tx, id).await?;
            caller.need_of("schedule.write", was.club_id, "season")?;
            Some(was)
        }
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    let state = body.state.clone().or(before.as_ref().map(|b| b.state.clone())).unwrap_or_else(|| "planned".into());
    if !["planned", "published", "closed"].contains(&state.as_str()) {
        return Err(Error::invalid("state", "A season is planned, published or closed."));
    }
    if before.as_ref().is_some_and(|b| b.club_id != body.club_id) {
        return Err(Error::invalid("club_id", "A season stays with its club."));
    }
    if body.follows_id.is_some() && body.follows_id == id {
        return Err(Error::invalid("follows_id", "A season cannot follow itself."));
    }
    let kind: Option<(String,)> = sqlx::query_as("SELECT code FROM bookings.season_kind WHERE code = $1").bind(&body.kind).fetch_optional(&mut **tx).await?;
    kind.ok_or_else(|| Error::invalid("kind", "Choose one from the list."))?;
    if let Some(follows) = body.follows_id
        && season(tx, follows).await?.club_id != body.club_id
    {
        return Err(Error::invalid("follows_id", "That season is at another club."));
    }
    let id = id.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.season (id, club_id, kind, name, starts_on, ends_on, follows_id, returning_opens_at, members_open_at, everyone_opens_at, state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, name = excluded.name, starts_on = excluded.starts_on, ends_on = excluded.ends_on, follows_id = excluded.follows_id,
           returning_opens_at = excluded.returning_opens_at, members_open_at = excluded.members_open_at, everyone_opens_at = excluded.everyone_opens_at, state = excluded.state,
           version = season.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(body.club_id)
    .bind(&body.kind)
    .bind(name)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .bind(body.follows_id)
    .bind(body.returning_opens_at)
    .bind(body.members_open_at)
    .bind(body.everyone_opens_at)
    .bind(&state)
    .execute(&mut **tx)
    .await?;
    if state == "published" && before.as_ref().is_none_or(|b| b.state != "published") {
        let out: Vec<(Uuid, i32)> = sqlx::query_as(
            "UPDATE bookings.offering SET state = 'published', version = version + 1, updated_at = now() WHERE season_id = $1 AND state = 'planned' RETURNING id, version",
        )
        .bind(id)
        .fetch_all(&mut **tx)
        .await?;
        for (offering, version) in out {
            event(tx, &actor, "program.published", ("offering", offering), version, json!({ "season_id": id })).await?;
        }
    }
    let after = season(tx, id).await?;
    let (old, new) = match &before {
        Some(b) => {
            let (old, new) = differences(b, &after)?;
            (Some(old), new)
        }
        None => (None, json!({ "name": after.name, "starts_on": after.starts_on, "ends_on": after.ends_on })),
    };
    let (word, kind, status) =
        if before.is_some() { ("season.changed", "season.updated", StatusCode::OK) } else { ("season.added", "season.created", StatusCode::CREATED) };
    audit(tx, &actor, word, ("season", id), None, old, Some(new)).await?;
    event(tx, &actor, kind, ("season", id), after.version, json!({ "club_id": after.club_id, "state": after.state })).await?;
    let answer = Answer::new(status, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct OfferingForm {
    pub season_id: Uuid,
    pub activity_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub level_taught_id: Option<Uuid>,
    pub level_needed_id: Option<Uuid>,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub capacity: i32,
    #[serde(default)]
    pub waitlist_size: i32,
    /// `fixed` starts with everyone together. `rolling` can be joined at any time.
    pub timing: Option<String>,
    pub team_size: Option<i32>,
    pub win_points: Option<i32>,
    pub draw_points: Option<i32>,
    /// `planned`, `published` or `cancelled`.
    pub state: Option<String>,
    /// Needed to cancel. Told to everyone enrolled.
    pub reason: Option<String>,
    /// When you cancel: tell each coach in one message which classes are cancelled. The reason is not in it. Nobody is told when it is left out.
    pub tell_coaches: Option<bool>,
}

/// Add a program to a season.
#[utoipa::path(post, path = "/v1/programs", operation_id = "addProgram", tag = "Programs", request_body = OfferingForm, responses((status = 201, body = Offering), (status = 422, body = Problem)))]
pub async fn add_offering(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<OfferingForm>) -> Result<Answer> {
    save_offering(app, caller, None, headers, body).await
}

/// Change, publish or cancel a program. Needs `If-Match`. Cancelling also cancels its sessions and enrollments.
#[utoipa::path(put, path = "/v1/programs/{id}", operation_id = "changeProgram", tag = "Programs", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = OfferingForm,
    responses((status = 200, body = Offering), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_offering(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<OfferingForm>) -> Result<Answer> {
    save_offering(app, caller, Some(id), headers, body).await
}

async fn save_offering(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<OfferingForm>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    within("capacity", body.capacity, 1, 10_000)?;
    within("waitlist_size", body.waitlist_size, 0, 10_000)?;
    for (field, value) in [("min_age", body.min_age), ("max_age", body.max_age)] {
        if let Some(value) = value {
            within(field, value, 0, 120)?;
        }
    }
    if body.min_age.zip(body.max_age).is_some_and(|(a, b)| b < a) {
        return Err(Error::invalid("max_age", "This is younger than the youngest age."));
    }
    let timing = body.timing.clone().unwrap_or_else(|| "fixed".into());
    if !["fixed", "rolling"].contains(&timing.as_str()) {
        return Err(Error::invalid("timing", "A program is fixed or rolling."));
    }
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("programs {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let within_season = season(tx, body.season_id).await?;
    caller.need_of("schedule.write", within_season.club_id, "season")?;
    // Whoever has a bill for a place that is about to end comes first, as wherever money is involved.
    let payers = match id.filter(|_| body.state.as_deref() == Some("cancelled")) {
        Some(id) => places::hold_payers(tx, id, None).await?,
        None => Vec::new(),
    };
    lock_schedule(tx, within_season.club_id).await?;
    let before = match id {
        Some(id) => {
            let was = held(tx, id).await?;
            caller.need_of("schedule.write", was.club_id, "program")?;
            Some(was)
        }
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    let state = body.state.clone().or(before.as_ref().map(|b| b.state.clone())).unwrap_or_else(|| "planned".into());
    if !["planned", "published", "cancelled"].contains(&state.as_str()) {
        return Err(Error::invalid("state", "A program is planned, published or cancelled."));
    }
    if let Some(b) = &before {
        if b.season_id != body.season_id {
            return Err(Error::invalid("season_id", "A program stays in its season."));
        }
        if b.state == "cancelled" {
            return Err(Error::conflict("This program was cancelled."));
        }
        if b.activity_id != body.activity_id && b.sessions > 0 {
            return Err(Error::invalid("activity_id", "It already has sessions, so its activity stays the same."));
        }
        if body.capacity < b.taken {
            return Err(Error::invalid("capacity", format!("{} people are enrolled.", b.taken)));
        }
        if body.capacity < b.taken + b.kept {
            return Err(Error::invalid("capacity", format!("{} people are enrolled, and {} more places are kept for the waitlist.", b.taken, b.kept)));
        }
        if body.waitlist_size < b.waiting {
            return Err(Error::invalid("waitlist_size", format!("{} people are waiting.", b.waiting)));
        }
    }
    let offered: Option<(Uuid,)> = sqlx::query_as("SELECT group_id FROM bookings.activity_at WHERE id = $1 AND club_id = $2 AND offered")
        .bind(body.activity_id)
        .bind(within_season.club_id)
        .fetch_optional(&mut **tx)
        .await?;
    let (group,) = offered.ok_or_else(|| Error::invalid("activity_id", "Choose an activity this club offers."))?;
    for (field, level) in [("level_taught_id", body.level_taught_id), ("level_needed_id", body.level_needed_id)] {
        if let Some(level) = level {
            let row: Option<(Uuid,)> =
                sqlx::query_as("SELECT id FROM bookings.level WHERE id = $1 AND group_id = $2").bind(level).bind(group).fetch_optional(&mut **tx).await?;
            row.ok_or_else(|| Error::invalid(field, "Choose a level of this activity's group."))?;
        }
    }
    let new_id = id.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.offering (id, season_id, activity_id, name, description, level_taught_id, level_needed_id, min_age, max_age, capacity, waitlist_size, timing, team_size,
           win_points, draw_points, state) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, coalesce($14, 3), coalesce($15, 1), $16)
         ON CONFLICT (id) DO UPDATE SET activity_id = excluded.activity_id, name = excluded.name, description = excluded.description, level_taught_id = excluded.level_taught_id,
           level_needed_id = excluded.level_needed_id, min_age = excluded.min_age, max_age = excluded.max_age, capacity = excluded.capacity, waitlist_size = excluded.waitlist_size,
           timing = excluded.timing, team_size = excluded.team_size, win_points = excluded.win_points, draw_points = excluded.draw_points, state = excluded.state,
           version = offering.version + 1, updated_at = now()",
    )
    .bind(new_id)
    .bind(body.season_id)
    .bind(body.activity_id)
    .bind(name)
    .bind(optional(&body.description))
    .bind(body.level_taught_id)
    .bind(body.level_needed_id)
    .bind(body.min_age)
    .bind(body.max_age)
    .bind(body.capacity)
    .bind(body.waitlist_size)
    .bind(&timing)
    .bind(body.team_size)
    .bind(body.win_points)
    .bind(body.draw_points)
    .bind(&state)
    .execute(&mut **tx)
    .await
    .said()?;
    let mut kind = if before.is_some() { "program.updated" } else { "program.created" };
    if state == "cancelled" {
        let reason = filled("reason", body.reason.as_deref().unwrap_or_default())?;
        call_off(tx, &actor, new_id, &reason, body.tell_coaches == Some(true)).await?;
        places::look_again(tx, within_season.club_id, &payers).await?;
        kind = "program.cancelled";
    } else if let Some(b) = &before
        && b.capacity != body.capacity
    {
        // Every session has room for everyone enrolled. A part with its own places keeps them.
        sqlx::query(
            "UPDATE bookings.session s SET capacity = $2 WHERE offering_id = $1 AND state <> 'cancelled' AND starts_at > now() AND home_team_id IS NULL
               AND NOT EXISTS (SELECT 1 FROM bookings.offering_part WHERE id = s.part_id AND capacity IS NOT NULL)",
        )
        .bind(new_id)
        .bind(body.capacity)
        .execute(&mut **tx)
        .await
        .said()?;
        sqlx::query("UPDATE bookings.pattern p SET capacity = $2 WHERE offering_id = $1 AND NOT EXISTS (SELECT 1 FROM bookings.offering_part WHERE id = p.part_id AND capacity IS NOT NULL)")
            .bind(new_id)
            .bind(body.capacity)
            .execute(&mut **tx)
            .await?;
        promote(tx, &actor, new_id).await?;
    }
    let after = offering(tx, new_id).await?;
    let (old, new) = match &before {
        Some(b) => {
            let (old, new) = differences(b, &after)?;
            (Some(old), new)
        }
        None => (None, json!({ "name": after.name, "season": within_season.name })),
    };
    audit(tx, &actor, if before.is_some() { "program.changed" } else { "program.added" }, ("offering", new_id), None, old, Some(new)).await?;
    event(tx, &actor, kind, ("offering", new_id), after.version, json!({ "season_id": after.season_id, "state": after.state })).await?;
    let answer = Answer::new(if before.is_some() { StatusCode::OK } else { StatusCode::CREATED }, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Ends everything about a program: its patterns, its sessions and its enrollments.
async fn call_off(tx: &mut PgConnection, actor: &By, id: Uuid, reason: &str, tell_coaches: bool) -> Result<()> {
    let actor = &actor.clone().at_once(Uuid::now_v7());
    sqlx::query("UPDATE bookings.pattern SET ends_on = greatest(starts_on, platform.today(club_id) - 1), version = version + 1 WHERE offering_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let ahead: Vec<(Uuid,)> = sqlx::query_as("SELECT id FROM bookings.session WHERE offering_id = $1 AND state <> 'cancelled' AND ends_at > now() ORDER BY id")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    let set = tell_coaches.then(Uuid::now_v7);
    for (session,) in &ahead {
        let s = sessions::held(tx, actor, *session).await?;
        sessions::call_off(tx, actor, &s, reason, set.map(|set| Heard { part_of: Some(set) })).await?;
    }
    if let Some(set) = set.filter(|_| !ahead.is_empty()) {
        event(tx, actor, "cover.settled", ("settling", set), 1, json!({ "part_of": set, "offering_id": id, "count": ahead.len() })).await?;
    }
    bookings::tell_together(tx, actor, true).await?;
    let all: Vec<(Uuid, Uuid, i32)> = sqlx::query_as(
        "UPDATE bookings.enrolment SET state = 'cancelled', reason = $2, version = version + 1, updated_at = now() WHERE offering_id = $1 AND state <> 'cancelled' RETURNING id, person_id, version",
    )
    .bind(id)
    .bind(reason)
    .fetch_all(&mut *tx)
    .await?;
    for (enrolment, person, version) in all {
        event(tx, actor, "enrolment.cancelled", ("enrolment", enrolment), version, json!({ "offering_id": id, "person_id": person, "by_club": true })).await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PartForm {
    pub name: String,
    /// Give alternatives the same choice name, such as "Afternoon". Leave it out for a camp week.
    pub choice: Option<String>,
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    pub capacity: Option<i32>,
}

/// Add a part, such as a camp week, or an alternative to choose from.
#[utoipa::path(post, path = "/v1/programs/{id}/parts", operation_id = "addProgramPart", tag = "Programs", params(("id" = Uuid, Path)), request_body = PartForm,
    responses((status = 201, body = Offering), (status = 422, body = Problem)))]
pub async fn add_part(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<PartForm>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    if body.starts_on.zip(body.ends_on).is_some_and(|(a, b)| b < a) {
        return Err(Error::invalid("ends_on", "This is before the first day."));
    }
    if let Some(n) = body.capacity {
        within("capacity", n, 1, 10_000)?;
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/programs/{id}/parts"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let o = held(tx, id).await?;
    caller.need_of("schedule.write", o.club_id, "program")?;
    let part = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.offering_part (id, offering_id, name, choice, starts_on, ends_on, capacity) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(part)
        .bind(id)
        .bind(&name)
        .bind(optional(&body.choice))
        .bind(body.starts_on)
        .bind(body.ends_on)
        .bind(body.capacity)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE bookings.offering SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let after = offering(tx, id).await?;
    audit(tx, &actor, "program.part_added", ("offering", id), None, None, Some(json!({ "name": o.name, "part": name }))).await?;
    event(tx, &actor, "program.updated", ("offering", id), after.version, json!({ "part_id": part })).await?;
    let answer = Answer::new(StatusCode::CREATED, after.version, &after)?;
    change.finish(&app, answer).await
}

/// How many places a session of this program has. Holds the program, so nobody enrolls while its session is made.
pub async fn places(tx: &mut PgConnection, id: Uuid, part: Option<Uuid>, activity: Uuid) -> Result<i32> {
    let o = held(tx, id).await?;
    if o.state == "cancelled" {
        return Err(Error::invalid("offering_id", "This program was cancelled."));
    }
    if o.activity_id != activity {
        return Err(Error::invalid("activity_id", format!("{} teaches {}.", o.name, o.activity)));
    }
    match part {
        None => Ok(o.capacity),
        Some(part) => {
            let p = o.parts.iter().find(|p| p.id == part).ok_or_else(|| Error::invalid("part_id", "This part belongs to another program."))?;
            Ok(p.capacity.unwrap_or(o.capacity))
        }
    }
}

const SEAT: &str = "INSERT INTO bookings.booking (id, session_id, person_id, booked_by_id, enrolment_id, state, covered_by)";
/// Who takes part in a session: those with its part, or in a game the two teams.
const TAKES_PART: &str = "e.offering_id = s.offering_id AND e.state = 'enrolled' AND s.state <> 'cancelled' AND s.starts_at > now() AND (e.starts_on IS NULL OR s.on_date >= e.starts_on)
     AND (s.part_id IS NULL OR EXISTS (SELECT 1 FROM bookings.enrolment_part WHERE enrolment_id = e.id AND part_id = s.part_id))
     AND (s.home_team_id IS NULL OR EXISTS (SELECT 1 FROM bookings.team_member WHERE team_id IN (s.home_team_id, s.away_team_id) AND person_id = e.person_id AND state = 'playing'))
     AND NOT EXISTS (SELECT 1 FROM bookings.booking WHERE session_id = s.id AND person_id = e.person_id AND state <> 'cancelled')";

/// Books everyone enrolled into a session that was just made.
pub async fn seat_in_session(tx: &mut PgConnection, session: Uuid) -> Result<()> {
    let sql = format!(
        "{SEAT} SELECT gen_random_uuid(), s.id, e.person_id, e.booked_by_id, e.id, 'booked', 'enrolment' FROM bookings.session s JOIN bookings.enrolment e ON true WHERE s.id = $1 AND {TAKES_PART}"
    );
    sqlx::query(fixed(sql)).bind(session).execute(tx).await.said()?;
    Ok(())
}

/// Books someone into every session of their program still to come. Sessions are held in the order of their ids.
pub async fn seat_person(tx: &mut PgConnection, enrolment: Uuid) -> Result<()> {
    sqlx::query(
        "SELECT 1 FROM bookings.session WHERE offering_id = (SELECT offering_id FROM bookings.enrolment WHERE id = $1) AND state <> 'cancelled' AND starts_at > now() ORDER BY id FOR UPDATE",
    )
    .bind(enrolment)
    .execute(&mut *tx)
    .await?;
    let sql = format!(
        "{SEAT} SELECT gen_random_uuid(), s.id, e.person_id, e.booked_by_id, e.id, 'booked', 'enrolment' FROM bookings.session s JOIN bookings.enrolment e ON true WHERE e.id = $1 AND {TAKES_PART}"
    );
    sqlx::query(fixed(sql)).bind(enrolment).execute(tx).await.said()?;
    Ok(())
}

/// Takes someone out of the sessions of their program still to come, or only out of one team's games.
pub async fn unseat(tx: &mut PgConnection, enrolment: Uuid, team: Option<Uuid>) -> Result<()> {
    sqlx::query(
        "SELECT 1 FROM bookings.session s WHERE id IN (SELECT session_id FROM bookings.booking WHERE enrolment_id = $1 AND state = 'booked') AND starts_at > now() ORDER BY id FOR UPDATE",
    )
    .bind(enrolment)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE bookings.booking b SET state = 'cancelled', cancelled_at = now(), version = b.version + 1, updated_at = now() FROM bookings.session s
         WHERE s.id = b.session_id AND b.enrolment_id = $1 AND b.state = 'booked' AND s.starts_at > now() AND ($2::uuid IS NULL OR $2 IN (s.home_team_id, s.away_team_id))",
    )
    .bind(enrolment)
    .bind(team)
    .execute(tx)
    .await?;
    Ok(())
}

#[derive(Serialize, FromRow, ToSchema, Clone, Debug)]
pub struct Enrolment {
    pub id: Uuid,
    pub offering_id: Uuid,
    pub person_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub birth_date: Option<NaiveDate>,
    pub booked_by: Option<String>,
    /// `enrolled`, `waiting` or `cancelled`.
    pub state: String,
    pub part_ids: Vec<Uuid>,
    pub starts_on: Option<NaiveDate>,
    pub reason: Option<String>,
    /// The highest level they passed in this group.
    pub level: Option<String>,
    pub came: i64,
    pub missed: i64,
    /// What was agreed about the money. Only for whoever may read the billing of the club, and empty when Harbor asked for none.
    #[schema(value_type = Option<SoldPlace>)]
    pub place: Option<sqlx::types::Json<SoldPlace>>,
    /// The place that is kept for them while they are on the waitlist. Only in the list of a program.
    #[sqlx(skip)]
    pub offer: Option<Offer>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
}

impl Enrolment {
    /// Without the money, for whoever may not see it.
    pub(super) fn seen_by(mut self, caller: &Caller, club: Uuid) -> Self {
        if caller.need_at("billing.read", club).is_err() {
            self.place = None;
        }
        self
    }
}

fn enrolment_sql() -> String {
    format!("{ENROLMENT}, {} AS place FROM bookings.enrolment e JOIN people.person p ON p.id = e.person_id", places::PLACE)
}

const ENROLMENT: &str = "SELECT e.id, e.offering_id, e.person_id, p.first_name, p.last_name, p.birth_date,
     (SELECT first_name || ' ' || last_name FROM people.person WHERE id = e.booked_by_id) AS booked_by, e.state,
     ARRAY(SELECT part_id FROM bookings.enrolment_part WHERE enrolment_id = e.id ORDER BY part_id) AS part_ids, e.starts_on, e.reason,
     (SELECT l.name FROM bookings.person_level pl JOIN bookings.level l ON l.id = pl.level_id JOIN bookings.offering o ON o.id = e.offering_id JOIN bookings.activity a ON a.id = o.activity_id
      WHERE pl.person_id = e.person_id AND l.group_id = a.group_id ORDER BY l.rank DESC LIMIT 1) AS level,
     (SELECT count(*) FROM bookings.booking WHERE enrolment_id = e.id AND state = 'attended') AS came, (SELECT count(*) FROM bookings.booking WHERE enrolment_id = e.id AND state = 'no_show') AS missed,
     e.created_at, e.version";

pub async fn enrolment(db: &mut PgConnection, id: Uuid) -> Result<Enrolment> {
    sqlx::query_as(fixed(format!("{} WHERE e.id = $1", enrolment_sql()))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("enrollment"))
}

/// The first and the last day of each picked part. Only parts with dates of their own count, and one with a single date takes the other from the season.
/// When no picked part has any, it is the season.
fn spans(o: &Offering, season: &Season, parts: &[Uuid]) -> Vec<(NaiveDate, NaiveDate)> {
    let own: Vec<_> = dated(o, parts).map(|p| (p.starts_on.unwrap_or(season.starts_on), p.ends_on.unwrap_or(season.ends_on))).collect();
    if own.is_empty() { vec![(season.starts_on, season.ends_on)] } else { own }
}

/// The picked parts that have dates of their own.
fn dated<'a>(o: &'a Offering, parts: &'a [Uuid]) -> impl Iterator<Item = &'a ProgramPart> {
    o.parts.iter().filter(|p| parts.contains(&p.id) && (p.starts_on.is_some() || p.ends_on.is_some()))
}

/// The first day someone with these parts takes part.
pub(super) fn first_day(o: &Offering, season: &Season, parts: &[Uuid]) -> NaiveDate {
    spans(o, season, parts).iter().map(|s| s.0).min().unwrap_or(season.starts_on)
}

/// The last day someone with these parts takes part.
pub(super) fn last_day(o: &Offering, season: &Season, parts: &[Uuid]) -> NaiveDate {
    spans(o, season, parts).iter().map(|s| s.1).max().unwrap_or(season.ends_on)
}

/// The days a place with these parts is sold for: from today on, and a part that is over does not count. The last is never before the first.
fn days(o: &Offering, season: &Season, parts: &[Uuid], today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = spans(o, season, parts).iter().filter(|s| s.1 >= today).map(|s| s.0).min().unwrap_or(today).max(today);
    (first, last_day(o, season, parts).max(first))
}

/// What has ended when none of the picked parts goes on, although the season does.
fn parts_over(o: &Offering, parts: &[Uuid]) -> String {
    let names: Vec<&str> = dated(o, parts).map(|p| p.name.as_str()).collect();
    match names.as_slice() {
        [one] => format!("{one} has ended."),
        [all @ .., last] => format!("{} and {last} have ended.", all.join(", ")),
        [] => format!("{} has ended.", o.name),
    }
}

async fn ask(db: &mut PgConnection, o: &Offering, season: &Season, person: Uuid, parts: &[Uuid], window: bool) -> Result<Vec<Refusal>> {
    let mut refusals = Vec::new();
    let mut no = |code: &str, staff_may: bool, text: String| refusals.push(Refusal { code: code.into(), text, staff_may });
    let who: Option<(String, Option<NaiveDate>)> =
        sqlx::query_as("SELECT first_name, birth_date FROM people.person WHERE id = $1").bind(person).fetch_optional(&mut *db).await?;
    let (name, born) = who.ok_or_else(|| Error::not_found("person"))?;
    let club = site(db, o.club_id).await?;
    let today = time::today(club.zone);
    let first = first_day(o, season, parts);
    if o.state != "published" || season.state != "published" {
        no("planned", false, "This program is not published yet.".into());
    }
    if season.ends_on < today {
        no("over", false, format!("{} has ended.", season.name));
    } else if last_day(o, season, parts) < today {
        no("over", false, parts_over(o, parts));
    } else if window && o.timing == "fixed" && first < today {
        no("started", true, format!("{} started on {}.", o.name, day(first)));
    }
    if window {
        let now = Utc::now();
        let open = |t: Option<DateTime<Utc>>| t.is_none_or(|t| now >= t);
        let returning: bool = match season.follows_id {
            Some(before) => {
                let (was,): (bool,) = sqlx::query_as(
                    "SELECT EXISTS (SELECT 1 FROM bookings.enrolment e JOIN bookings.offering o ON o.id = e.offering_id WHERE o.season_id = $1 AND e.person_id = $2 AND e.state = 'enrolled')",
                )
                .bind(before)
                .bind(person)
                .fetch_one(&mut *db)
                .await?;
                was
            }
            None => false,
        };
        let its = Club::read(db, o.club_id).await?;
        let member = !member_of(db, person, &its).await?.is_empty();
        // Each opening left empty is the same as the next one.
        let members_at = season.members_open_at.or(season.everyone_opens_at);
        let returning_at = season.returning_opens_at.or(members_at);
        let theirs = match (returning, member) {
            (true, _) => returning_at,
            (_, true) => members_at,
            _ => season.everyone_opens_at,
        };
        if !open(theirs)
            && let Some(at) = theirs
        {
            let at = time::local(club.zone, at);
            no("not_open", true, format!("Sign up for {name} opens on {} at {}.", at.date(), at.format("%H:%M")));
        }
    }
    let age = born.and_then(|b| first.years_since(b)).map(|a| a as i32);
    match (o.min_age, o.max_age, age) {
        (None, None, _) => {}
        (_, _, None) => no("no_birth_date", true, format!("This is for certain ages, and no birth date is recorded for {name}.")),
        (min, max, Some(age)) if min.is_some_and(|m| age < m) || max.is_some_and(|m| age > m) => {
            no("age", true, format!("{name} will be {age} on the first day, which is outside the ages for {}.", o.name));
        }
        _ => {}
    }
    if let (Some(level), Some(needed)) = (o.level_needed_id, &o.level_needed) {
        let (has,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM bookings.person_level p JOIN bookings.level l ON l.id = p.level_id JOIN bookings.level n ON n.id = $2
             WHERE p.person_id = $1 AND l.group_id = n.group_id AND l.rank >= n.rank)",
        )
        .bind(person)
        .bind(level)
        .fetch_one(&mut *db)
        .await?;
        if !has {
            no("level", true, format!("{name} has not passed {needed} yet."));
        }
    }
    for (_, reason) in blocked(db, o.club_id, &[person], "book", today).await? {
        no("blocked", false, format!("{name} may not book: {reason}"));
    }
    let (document,): (Option<String>,) =
        sqlx::query_as("SELECT document_needed FROM bookings.activity WHERE id = $1").bind(o.activity_id).fetch_one(&mut *db).await?;
    if let Some(document) = document
        && !rules::has_document(db, person, &document, first).await?
    {
        no("document", true, format!("{name} still needs to hand in: {document}."));
    }
    Ok(refusals)
}

/// Checks what was picked: one of each choice, and at least one part where the parts are not alternatives.
fn picked(o: &Offering, parts: &[Uuid]) -> Result<()> {
    if let Some(bad) = parts.iter().find(|id| !o.parts.iter().any(|p| p.id == **id)) {
        return Err(Error::invalid("part_ids", format!("{bad} is not a part of this program.")));
    }
    let mut choices: Vec<&str> = o.parts.iter().filter_map(|p| p.choice.as_deref()).collect();
    choices.sort();
    choices.dedup();
    for choice in choices {
        let n = o.parts.iter().filter(|p| p.choice.as_deref() == Some(choice) && parts.contains(&p.id)).count();
        if n != 1 {
            return Err(Error::invalid("part_ids", format!("Choose one for {choice}.")));
        }
    }
    let plain: Vec<&ProgramPart> = o.parts.iter().filter(|p| p.choice.is_none()).collect();
    if !plain.is_empty() && !plain.iter().any(|p| parts.contains(&p.id)) {
        return Err(Error::invalid("part_ids", "Choose at least one part."));
    }
    Ok(())
}

/// What has no place left for these parts, if anything. A place that is kept counts as taken, except for whoever it is kept for: `own`.
pub fn no_room(o: &Offering, parts: &[Uuid], own: bool) -> Option<String> {
    let own = i32::from(own);
    if o.taken + o.kept - own >= o.capacity {
        return Some(o.name.clone());
    }
    o.parts.iter().find(|p| parts.contains(&p.id) && p.capacity.is_some_and(|c| p.taken + p.kept - own >= c)).map(|p| p.name.clone())
}

/// Whether somebody on the waitlist could take a place now. What staff let them in for with a reason no longer counts.
pub(super) async fn may_join(db: &mut PgConnection, o: &Offering, season: &Season, w: &Waits) -> Result<bool> {
    Ok(ask(db, o, season, w.person_id, &w.part_ids, true).await?.iter().all(|r| r.staff_may && w.reason.is_some()))
}

#[derive(Serialize, Deserialize, ToSchema, Clone, Default)]
pub struct NewEnrolment {
    pub person_id: Uuid,
    /// The person enrolling, for themselves or for someone they hold the right to book for. Left out when staff do it.
    pub booked_by_id: Option<Uuid>,
    #[serde(default)]
    pub part_ids: Vec<Uuid>,
    /// Join the waitlist when it is full.
    #[serde(default)]
    pub or_wait: bool,
    /// Why staff let them in when the rules would not. Staff only.
    pub reason: Option<String>,
    /// Who pays, for a program with a price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer_id: Option<Uuid>,
    /// The `seen` of the quote that was shown. When the price has changed since, nobody is enrolled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    /// The payer agreed to what the quote says in `agreement`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agreed: bool,
    /// It is paid outside Harbor, so no bill is made. Needs the right to bill members, and `paid_how`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outside: bool,
    /// How it is paid outside Harbor. It is kept with the place once they have one, and lets nobody in whom the rules would not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_how: Option<String>,
}

/// Enrolls someone in a program for which Harbor asks for no money, or puts them on the waitlist. The caller holds the offering.
pub async fn put_in(tx: &mut PgConnection, actor: &By, o: &Offering, n: &NewEnrolment) -> Result<Uuid> {
    if o.money == "here" {
        return Err(Error::conflict(format!("{} has a price. Enroll them in the program first.", o.name)));
    }
    place_in(tx, actor, o, n, None).await
}

/// Whether somebody waits longer than this person for a place that is free now, and may still join. Whoever has a place kept waits for no other.
pub async fn passed_over(tx: &mut PgConnection, o: &Offering, own: Option<Uuid>) -> Result<bool> {
    if o.waiting <= o.kept || o.taken + o.kept >= o.capacity {
        return Ok(false);
    }
    let season = season(tx, o.season_id).await?;
    for w in offers::line(tx, o.id).await?.iter().take_while(|w| Some(w.id) != own) {
        if !w.offered && no_room(o, &w.part_ids, false).is_none() && may_join(tx, o, &season, w).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether only places that are kept for the waitlist stand in the way.
fn has_room_but_kept(o: &Offering, parts: &[Uuid]) -> bool {
    o.taken < o.capacity && !o.parts.iter().any(|p| parts.contains(&p.id) && p.capacity.is_some_and(|c| p.taken >= c))
}

/// The same, with the sale of the place for a program with a price. Whoever waits there already gets the place they wait for.
async fn place_in(tx: &mut PgConnection, actor: &By, o: &Offering, n: &NewEnrolment, sale: Option<(Seller<'_>, &Selling)>) -> Result<Uuid> {
    let reason = optional(&n.reason);
    if optional(&n.paid_how).is_some() && !(n.outside && sale.is_some()) {
        return Err(Error::invalid("paid_how", "Write this only for a place that has a price and is paid outside Harbor."));
    }
    if let Some(holder) = n.booked_by_id {
        if reason.is_some() {
            return Err(Error::forbidden("Only staff can let someone in with a reason."));
        }
        if !rules::books_for(tx, holder, n.person_id).await? {
            return Err(Error::forbidden("They do not hold the right to book for this person."));
        }
    }
    let mut parts = n.part_ids.clone();
    parts.sort();
    parts.dedup();
    picked(o, &parts)?;
    let season = season(tx, o.season_id).await?;
    let already: Option<(Uuid, String, i32, Option<String>)> =
        sqlx::query_as("SELECT id, state, version, reason FROM bookings.enrolment WHERE offering_id = $1 AND person_id = $2 AND state <> 'cancelled'")
            .bind(o.id)
            .bind(n.person_id)
            .fetch_optional(&mut *tx)
            .await?;
    let waited = match already {
        Some((id, state, version, let_in)) if state == "waiting" && sale.is_some() && !n.or_wait => {
            parts =
                sqlx::query_scalar("SELECT part_id FROM bookings.enrolment_part WHERE enrolment_id = $1 ORDER BY part_id").bind(id).fetch_all(&mut *tx).await?;
            Some((id, version, let_in))
        }
        Some((_, state, ..)) => {
            return Err(Error::conflict(if state == "waiting" { "They are already on the waitlist." } else { "They are already enrolled." }));
        }
        None => None,
    };
    let member = sale.is_some_and(|s| s.0.is_member());
    let kept = match &waited {
        Some((id, ..)) => offers::of(tx, o, *id).await?,
        None => None,
    };
    let mut refusals = ask(tx, o, &season, n.person_id, &parts, true).await?;
    // Staff said why they may join when they were put on the waitlist, and that is why the place was offered to them.
    if kept.is_some() && waited.as_ref().is_some_and(|w| w.2.is_some()) {
        refusals.retain(|r| !r.staff_may);
    }
    let mut blocked = no_room(o, &parts, kept.is_some());
    // Nobody moves up by itself where a place is sold, so staff say why they pass somebody over. Whoever would wait joins the line.
    if sale.is_some() && blocked.is_none() && kept.is_none() && passed_over(tx, o, waited.as_ref().map(|w| w.0)).await? {
        if n.or_wait && reason.is_none() {
            blocked = Some(o.name.clone());
        } else {
            refusals.push(Refusal { code: "others_wait".into(), text: "Somebody else has been waiting longer for this place.".into(), staff_may: true });
        }
    }
    // A member takes a place from the waitlist when it was offered to them. Shortly before the start that is for the desk to decide.
    if member && waited.is_some() && kept.is_none() && blocked.is_none() && refusals.is_empty() {
        refusals.push(Refusal { code: "desk".into(), text: "The front desk decides about this place now. Please call or come by.".into(), staff_may: true });
    }
    let stop: Vec<String> = refusals.iter().filter(|r| !(r.staff_may && reason.is_some())).map(|r| if member { told(r, o) } else { r.text.clone() }).collect();
    if !stop.is_empty() {
        return Err(Error::invalid("person_id", stop.join(" ")));
    }
    if let Some(what) = &blocked {
        // It would be free, and staff read for whom it is kept.
        if !n.or_wait
            && !member
            && has_room_but_kept(o, &parts)
            && let Some(f) = offers::open(tx, o).await?.iter().find(|f| o.taken + o.kept >= o.capacity || f.part_ids.iter().any(|p| parts.contains(p)))
        {
            return Err(full(&format!("The free place in {what} is kept for {}{}. Give it to the next person from the waitlist first.", f.name, f.until())));
        }
        if !n.or_wait || o.waitlist_size == 0 {
            return Err(full(&format!("{what} is full.")));
        }
        if o.waiting >= o.waitlist_size {
            return Err(full(&format!("{what} is full, and so is the waitlist.")));
        }
    }
    let state = if blocked.is_some() { "waiting" } else { "enrolled" };
    let today = time::today(site(tx, o.club_id).await?.zone);
    if let Some((id, version, _)) = waited {
        sqlx::query("UPDATE bookings.enrolment SET state = 'enrolled', starts_on = greatest(starts_on, $2), reason = coalesce($3, reason), version = version + 1, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(today)
            .bind(&reason)
            .execute(&mut *tx)
            .await
            .said()?;
        seat_person(tx, id).await?;
        if let Some((by, selling)) = sale {
            places::sell(tx, by, selling, o, id, n, days(o, &season, &parts, today)).await?;
        }
        event(tx, actor, "enrolment.promoted", ("enrolment", id), version + 1, json!({ "offering_id": o.id, "person_id": n.person_id })).await?;
        return Ok(id);
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.enrolment (id, offering_id, person_id, booked_by_id, state, starts_on, reason, waiting_since) VALUES ($1, $2, $3, $4, $5, $6, $7, clock_timestamp())",
    )
    .bind(id)
    .bind(o.id)
    .bind(n.person_id)
    .bind(n.booked_by_id.filter(|h| *h != n.person_id))
    .bind(state)
    .bind(today.max(season.starts_on))
    .bind(&reason)
    .execute(&mut *tx)
    .await
    .said()?;
    for part in &parts {
        sqlx::query("INSERT INTO bookings.enrolment_part (enrolment_id, offering_id, part_id, counts) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(o.id)
            .bind(part)
            .bind(blocked.is_none())
            .execute(&mut *tx)
            .await
            .said()?;
    }
    if blocked.is_none() {
        seat_person(tx, id).await?;
        if let Some((by, selling)) = sale {
            places::sell(tx, by, selling, o, id, n, days(o, &season, &parts, today)).await?;
        }
    }
    let kind = if blocked.is_none() { "enrolment.made" } else { "enrolment.waiting" };
    event(tx, actor, kind, ("enrolment", id), 1, json!({ "offering_id": o.id, "person_id": n.person_id })).await?;
    Ok(id)
}

/// Gives somebody a place in a program or on its waitlist, and bills it where the program has a price. Staff and members both come through here.
pub async fn take(app: &App, tx: &mut PgConnection, by: Seller<'_>, id: Uuid, n: &NewEnrolment) -> Result<Enrolment> {
    let actor = match by {
        Seller::Staff(caller) => By::of(caller),
        Seller::Member(me) => By::from(me.actor()),
    };
    let seen = offering(tx, id).await?;
    // The payer is held before the program, as wherever money is involved.
    let selling = if seen.money == "here" { Some(places::begin_sale(app, tx, by, &seen, n).await?) } else { None };
    let o = held(tx, id).await?;
    let made = match &selling {
        Some(selling) if o.money == "here" => place_in(tx, &actor, &o, n, Some((by, selling))).await?,
        None if o.money == "here" => return Err(Error::because(409, "price_changed", format!("{} has a price now. Look at it again.", o.name))),
        _ if by.is_member() => {
            return Err(Error::because(409, "price_changed", format!("{} can't be bought here any more. Please ask the front desk.", o.name)));
        }
        _ => put_in(tx, &actor, &o, n).await?,
    };
    let made = enrolment(tx, made).await?;
    let about = json!({ "name": o.name, "state": made.state, "reason": made.reason });
    audit(tx, &actor, "enrolment.made", ("enrolment", made.id), Some(n.person_id), None, Some(about)).await?;
    Ok(made)
}

/// Enroll a person in a program, with a place in every one of its sessions. In a program with a price the place is billed in the same step, to the
/// payer and at the price that the quote showed. Only a person can do that.
#[utoipa::path(post, path = "/v1/programs/{id}/enrolments", operation_id = "enroll", tag = "Programs", params(("id" = Uuid, Path)), request_body = NewEnrolment,
    responses((status = 201, body = Enrolment), (status = 403, body = Problem), (status = 409, description = "Full, or already enrolled", body = Problem), (status = 422, body = Problem)))]
pub async fn enrol(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewEnrolment>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/programs/{id}/enrolments"));
    let tx = &mut change.tx;
    let seen = offering(tx, id).await?;
    caller.need_of("bookings.write", seen.club_id, "program")?;
    body.person_id = people::seen(tx, &caller, "bookings.write", body.person_id).await?;
    if let Some(holder) = body.booked_by_id {
        body.booked_by_id = Some(people::seen(tx, &caller, "bookings.write", holder).await?);
    }
    let made = take(&app, tx, Seller::Staff(&caller), id, &body).await?.seen_by(&caller, seen.club_id);
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

/// Gives places that came free to the people waiting, in order. Someone waiting for a week that is
/// still full does not hold up the next person, who wants another. The caller holds the offering.
/// In a program with a price nobody moves up by itself, since nobody agreed to pay yet. There the place is offered to them and kept for a day.
pub async fn promote(tx: &mut PgConnection, actor: &By, id: Uuid) -> Result<()> {
    let o = offering(tx, id).await?;
    if o.money == "here" {
        return offers::make(tx, actor, id).await;
    }
    if o.kept > 0 {
        offers::none_kept(tx, id).await?;
    }
    let waiting: Vec<Enrolment> =
        sqlx::query_as(fixed(format!("{} WHERE e.offering_id = $1 AND e.state = 'waiting' ORDER BY e.waiting_since, e.id", enrolment_sql())))
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    for w in waiting {
        let o = offering(tx, id).await?;
        let season = season(tx, o.season_id).await?;
        let today = time::today(site(tx, o.club_id).await?.zone);
        // Once a fixed program has begun, staff decide who still joins.
        let begun = o.timing == "fixed" && first_day(&o, &season, &w.part_ids) < today;
        if begun || no_room(&o, &w.part_ids, false).is_some() {
            continue;
        }
        let refusals = ask(tx, &o, &season, w.person_id, &w.part_ids, false).await?;
        if refusals.iter().any(|r| !(r.staff_may && w.reason.is_some())) {
            continue;
        }
        sqlx::query(
            "UPDATE bookings.enrolment SET state = 'enrolled', starts_on = greatest(starts_on, $2), version = version + 1, updated_at = now() WHERE id = $1",
        )
        .bind(w.id)
        .bind(today)
        .execute(&mut *tx)
        .await
        .said()?;
        seat_person(tx, w.id).await?;
        event(tx, actor, "enrolment.promoted", ("enrolment", w.id), w.version + 1, json!({ "offering_id": id, "person_id": w.person_id })).await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CancelEnrolment {
    pub reason: Option<String>,
}

/// End an enrollment, or leave the waitlist. Their places in sessions still to come go to the next person waiting. A bill for the place stays, and nothing
/// more of it is charged automatically until somebody keeps it or takes an amount off.
#[utoipa::path(post, path = "/v1/enrolments/{id}/cancel", operation_id = "cancelEnrollment", tag = "Programs", params(("id" = Uuid, Path)), request_body = CancelEnrolment,
    responses((status = 200, body = Enrolment), (status = 409, body = Problem)))]
pub async fn cancel_enrolment(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CancelEnrolment>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/enrolments/{id}/cancel"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let program = enrolment(tx, id).await?.offering_id;
    let payers = places::hold_payers(tx, program, Some(id)).await?;
    let o = held(tx, program).await?;
    caller.need_of("bookings.write", o.club_id, "enrollment")?;
    let before = enrolment(tx, id).await?;
    if before.state == "cancelled" {
        return Err(Error::conflict("This enrollment has already ended."));
    }
    let after = end(tx, &actor, &o, &before, &payers, Ends::Cancelled(optional(&body.reason))).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after.seen_by(&caller, o.club_id))?;
    change.finish(&app, answer).await
}

/// Takes somebody off the waitlist who asks for it themselves. A place they have already is not given up here.
pub async fn leave_waitlist(tx: &mut PgConnection, actor: &By, id: Uuid) -> Result<()> {
    let of = enrolment(tx, id).await?.offering_id;
    let o = held(tx, of).await?;
    let before = enrolment(tx, id).await?;
    match before.state.as_str() {
        "waiting" => end(tx, actor, &o, &before, &[], Ends::Cancelled(None)).await.map(|_| ()),
        "enrolled" => Err(Error::conflict("To give up the place, please see the front desk.")),
        _ => Err(Error::conflict("This place has already ended.")),
    }
}

/// Why an enrollment ends.
pub(super) enum Ends {
    /// Somebody ended it or left the waitlist, for this reason.
    Cancelled(Option<String>),
    /// The place that was kept for them went on to the next: their time was up, or staff gave it on for this reason, which only staff read.
    WentOn(Option<String>),
}

/// Ends an enrollment. The payers and the program are held.
pub(super) async fn end(tx: &mut PgConnection, actor: &By, o: &Offering, before: &Enrolment, payers: &[Uuid], why: Ends) -> Result<Enrolment> {
    let id = before.id;
    let (reason, noted, word, went_on) = match why {
        Ends::Cancelled(reason) => (reason.clone(), reason, "enrolment.cancelled", false),
        Ends::WentOn(noted) => (None, noted, "enrolment.went_on", true),
    };
    unseat(tx, id, None).await?;
    sqlx::query("UPDATE bookings.team_member SET state = 'left', updated_at = now() WHERE offering_id = $1 AND person_id = $2 AND state = 'playing'")
        .bind(o.id)
        .bind(before.person_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE bookings.enrolment SET state = 'cancelled', reason = coalesce($2, reason), version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&reason)
        .execute(&mut *tx)
        .await?;
    let after = enrolment(tx, id).await?;
    let mut data = json!({ "offering_id": o.id, "person_id": after.person_id });
    if went_on {
        data["went_on"] = json!(true);
    }
    event(tx, actor, "enrolment.cancelled", ("enrolment", id), after.version, data).await?;
    audit(tx, actor, word, ("enrolment", id), Some(after.person_id), None, Some(json!({ "name": o.name, "reason": noted }))).await?;
    places::look_again(tx, o.club_id, payers).await?;
    promote(tx, actor, o.id).await?;
    Ok(after)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Passed {
    pub person_id: Uuid,
    pub level_id: Uuid,
    pub note: Option<String>,
}

/// Record that someone passed a level.
#[utoipa::path(post, path = "/v1/programs/{id}/levels", operation_id = "passLevel", tag = "Programs", params(("id" = Uuid, Path)), request_body = Passed,
    responses((status = 201, body = Enrolment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn pass_level(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Passed>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/programs/{id}/levels"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let o = offering(tx, id).await?;
    caller.need_of("bookings.write", o.club_id, "program")?;
    body.person_id = people::seen(tx, &caller, "bookings.write", body.person_id).await?;
    let row: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM bookings.enrolment WHERE offering_id = $1 AND person_id = $2 AND state = 'enrolled'")
        .bind(id)
        .bind(body.person_id)
        .fetch_optional(&mut **tx)
        .await?;
    let (enrolled,) = row.ok_or_else(|| Error::invalid("person_id", "They are not enrolled in this program."))?;
    let level: Option<(String,)> = sqlx::query_as("SELECT name FROM bookings.level WHERE id = $1 AND group_id = $2")
        .bind(body.level_id)
        .bind(o.group_id)
        .fetch_optional(&mut **tx)
        .await?;
    let (level,) = level.ok_or_else(|| Error::invalid("level_id", "Choose a level of this program's group."))?;
    let today = time::today(site(tx, o.club_id).await?.zone);
    let by = actor["name"].as_str().unwrap_or_default().to_string();
    let added = sqlx::query(
        "INSERT INTO bookings.person_level (id, person_id, level_id, offering_id, passed_on, recorded_by, note) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (person_id, level_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(body.person_id)
    .bind(body.level_id)
    .bind(id)
    .bind(today)
    .bind(by)
    .bind(optional(&body.note))
    .execute(&mut **tx)
    .await?;
    if added.rows_affected() == 0 {
        return Err(Error::conflict(format!("They already passed {level}.")));
    }
    audit(tx, &actor, "level.passed", ("person", body.person_id), Some(body.person_id), None, Some(json!({ "name": level }))).await?;
    event(tx, &actor, "person.level_passed", ("person", body.person_id), 1, json!({ "level_id": body.level_id, "offering_id": id })).await?;
    let after = enrolment(tx, enrolled).await?.seen_by(&caller, o.club_id);
    let answer = Answer::new(StatusCode::CREATED, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Someone who teaches in a program.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ProgramCoach {
    pub instructor_id: Uuid,
    pub name: String,
}

/// A program with everyone and everything in it.
#[derive(Serialize, ToSchema)]
pub struct OfferingDetail {
    #[serde(flatten)]
    pub offering: Offering,
    pub season: Season,
    pub enrolments: Vec<Enrolment>,
    pub waitlist: Vec<Enrolment>,
    pub next_sessions: Vec<Session>,
    /// Everyone who teaches a session or game still to come.
    pub coaches: Vec<ProgramCoach>,
    pub teams: Vec<teams::Team>,
    pub games: Vec<Session>,
}

/// A program with its roster, waitlist, sessions, teams and games.
#[utoipa::path(get, path = "/v1/programs/{id}", operation_id = "readProgram", tag = "Programs", params(("id" = Uuid, Path)),
    responses((status = 200, body = OfferingDetail), (status = 404, body = Problem)))]
pub async fn read_offering(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_any(&["schedule.read"])?;
    let mut db = app.pool.acquire().await?;
    let o = offering(&mut db, id).await?;
    caller.need_of("schedule.read", o.club_id, "program")?;
    let season = season(&mut db, o.season_id).await?;
    let sql = |rest: &str| fixed(format!("{} WHERE e.offering_id = $1 AND {rest}", enrolment_sql()));
    let enrolled: Vec<Enrolment> =
        sqlx::query_as(sql("e.state = 'enrolled' ORDER BY lower(p.last_name), lower(p.first_name), e.id")).bind(id).fetch_all(&mut *db).await?;
    let enrolments = enrolled.into_iter().map(|e| e.seen_by(&caller, o.club_id)).collect();
    let mut waitlist: Vec<Enrolment> = sqlx::query_as(sql("e.state = 'waiting' ORDER BY e.waiting_since, e.id")).bind(id).fetch_all(&mut *db).await?;
    for f in offers::for_staff(&mut db, &caller, &o, &season).await? {
        if let Some(w) = waitlist.iter_mut().find(|w| w.id == f.enrolment_id) {
            w.offer = Some(f.offer);
        }
    }
    let next = format!(
        "{SESSION} WHERE s.offering_id = $1 AND s.home_team_id IS NULL AND s.state <> 'cancelled' AND s.ends_at > now() ORDER BY s.starts_at, s.id LIMIT 12"
    );
    let next_sessions = sqlx::query_as(fixed(next)).bind(id).fetch_all(&mut *db).await?;
    let games = sqlx::query_as(fixed(format!(
        "{SESSION} WHERE s.offering_id = $1 AND s.home_team_id IS NOT NULL AND s.state <> 'cancelled' ORDER BY s.starts_at, s.id"
    )))
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let coaches = sqlx::query_as(
        "SELECT i.id AS instructor_id, i.name FROM bookings.instructor i WHERE EXISTS (SELECT 1 FROM bookings.session_staff st JOIN bookings.session s ON s.id = st.session_id
           WHERE st.instructor_id = i.id AND st.removed_at IS NULL AND s.offering_id = $1 AND s.state <> 'cancelled' AND s.starts_at > now()) ORDER BY lower(i.name), i.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let teams = teams::of(&mut db, &o).await?;
    let version = o.version;
    let detail = OfferingDetail { offering: o, season, enrolments, waitlist, next_sessions, coaches, teams, games };
    Ok(([(header::ETAG, change::etag(version)?)], Json(detail)).into_response())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RollSeason {
    pub name: String,
    pub starts_on: NaiveDate,
    pub returning_opens_at: Option<DateTime<Utc>>,
    pub members_open_at: Option<DateTime<Utc>>,
    pub everyone_opens_at: Option<DateTime<Utc>>,
    /// Only say what would be made.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Rolled {
    /// Empty when this was only a look at the effect.
    pub season: Option<Season>,
    pub programs: Vec<String>,
    pub sessions: i64,
    /// Dates that could not be filled as last time, and why.
    pub gaps: Vec<Gap>,
}

/// Copy a season forward: its programs, parts, patterns and single sessions, all planned and none public.
#[utoipa::path(post, path = "/v1/seasons/{id}/roll", operation_id = "rollSeason", tag = "Programs", params(("id" = Uuid, Path)), request_body = RollSeason,
    responses((status = 200, description = "What it would make", body = Rolled), (status = 201, body = Rolled), (status = 422, body = Problem)))]
pub async fn roll(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, mut headers: HeaderMap, body: Sent<RollSeason>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    openings(body.returning_opens_at, body.members_open_at, body.everyone_opens_at)?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/seasons/{id}/roll"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let old = season(tx, id).await?;
    caller.need_of("schedule.write", old.club_id, "season")?;
    if body.starts_on <= old.starts_on {
        return Err(Error::invalid("starts_on", format!("Start after {}, when {} began.", day(old.starts_on), old.name)));
    }
    lock_schedule(tx, old.club_id).await?;
    let site = site(tx, old.club_id).await?;
    let shift = body.starts_on - old.starts_on;
    let ends = old.ends_on + shift;
    let new = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.season (id, club_id, kind, name, starts_on, ends_on, follows_id, returning_opens_at, members_open_at, everyone_opens_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(new)
    .bind(old.club_id)
    .bind(&old.kind)
    .bind(&name)
    .bind(body.starts_on)
    .bind(ends)
    .bind(id)
    .bind(body.returning_opens_at)
    .bind(body.members_open_at)
    .bind(body.everyone_opens_at)
    .execute(&mut **tx)
    .await?;
    let from: Vec<Offering> =
        sqlx::query_as(fixed(format!("{OFFERING} WHERE o.season_id = $1 AND o.state <> 'cancelled' ORDER BY o.id"))).bind(id).fetch_all(&mut **tx).await?;
    let mut out = Rolled { season: None, programs: Vec::new(), sessions: 0, gaps: Vec::new() };
    // Far enough to plan the whole season at once.
    let weeks = ((ends - time::today(site.zone)).num_days() / 7 + 1).clamp(1, 52) as i32;
    for o in from {
        let copy = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO bookings.offering (id, season_id, activity_id, name, description, level_taught_id, level_needed_id, min_age, max_age, capacity, waitlist_size, timing, team_size, win_points, draw_points)
             SELECT $1, $2, activity_id, name, description, level_taught_id, level_needed_id, min_age, max_age, capacity, waitlist_size, timing, team_size, win_points, draw_points
             FROM bookings.offering WHERE id = $3",
        )
        .bind(copy)
        .bind(new)
        .bind(o.id)
        .execute(&mut **tx)
        .await?;
        places::copy_price(tx, o.id, copy, &actor).await?;
        let mut parts: Vec<(Uuid, Uuid)> = Vec::new();
        for p in o.parts.iter() {
            let part = Uuid::now_v7();
            sqlx::query("INSERT INTO bookings.offering_part (id, offering_id, name, choice, starts_on, ends_on, capacity) VALUES ($1, $2, $3, $4, $5, $6, $7)")
                .bind(part)
                .bind(copy)
                .bind(&p.name)
                .bind(&p.choice)
                .bind(p.starts_on.map(|d| d + shift))
                .bind(p.ends_on.map(|d| d + shift))
                .bind(p.capacity)
                .execute(&mut **tx)
                .await?;
            parts.push((p.id, part));
        }
        let part_of = |id: Option<Uuid>| id.and_then(|id| parts.iter().find(|p| p.0 == id)).map(|p| p.1);
        let running: Vec<Pattern> = patterns::of_offering(tx, o.id).await?;
        for p in running {
            let again = NewPattern {
                activity_id: p.activity_id,
                club_id: p.club_id,
                space_id: p.space_id,
                offering_id: Some(copy),
                part_id: part_of(p.part_id),
                weekdays: p.weekdays.clone(),
                at_time: p.at_time.clone(),
                minutes: Some(p.minutes),
                capacity: None,
                starts_on: p.starts_on + shift,
                ends_on: Some(p.ends_on.map_or(ends, |e| e + shift)),
                weeks_ahead: Some(weeks),
                publishes: false,
                // Whoever is not qualified by then is left off and listed, so no reason is carried over.
                staff: p.staff.iter().map(|t| Assign { instructor_id: t.instructor_id, role: Some(t.role.clone()), reason: None }).collect(),
                dry_run: false,
            };
            let (_, made, gaps) = patterns::add(tx, &actor, &site, &again, false).await?;
            out.sessions += made.len() as i64;
            out.gaps.extend(gaps.into_iter().map(|g| Gap { why: format!("{}: {}", o.name, g.why), ..g }));
        }
        let single: Vec<Session> = sqlx::query_as(fixed(format!(
            "{SESSION} WHERE s.offering_id = $1 AND s.pattern_id IS NULL AND s.home_team_id IS NULL AND s.state <> 'cancelled' ORDER BY s.starts_at, s.id"
        )))
        .bind(o.id)
        .fetch_all(&mut **tx)
        .await?;
        for s in single {
            // The same time on the club's clock, whatever the clock did in between.
            let at = time::local(site.zone, s.starts_at) + Duration::days(shift.num_days());
            let make = Make {
                space_id: s.space_id,
                minutes: Some(s.minutes),
                turnover_minutes: Some(s.turnover_minutes),
                offering_id: Some(copy),
                part_id: part_of(s.part_id),
                title: s.title.clone(),
                ..Make::new(s.activity_id, time::moment(site.zone, at))
            };
            match sessions::make(tx, &actor, &site, &make).await {
                Ok(_) => out.sessions += 1,
                Err(Error::Told(p)) if p.status == 409 || p.status == 422 => {
                    out.gaps.push(Gap { on_date: at.date(), why: format!("{}: {}", o.name, p.detail) })
                }
                Err(e) => return Err(e),
            }
        }
        out.programs.push(o.name);
    }
    out.gaps.sort_by_key(|g| g.on_date);
    if body.dry_run {
        return Answer::new(StatusCode::OK, 0, &out);
    }
    let made = season(tx, new).await?;
    audit(
        tx,
        &actor,
        "season.rolled",
        ("season", new),
        None,
        None,
        Some(json!({ "name": name, "from": old.name, "programs": out.programs.len(), "sessions": out.sessions })),
    )
    .await?;
    event(tx, &actor, "season.created", ("season", new), 1, json!({ "club_id": old.club_id, "follows_id": id })).await?;
    out.season = Some(made);
    let answer = Answer::new(StatusCode::CREATED, 1, &out)?;
    change.finish(&app, answer).await
}

/// Monday of the week a date is in.
pub fn monday(date: NaiveDate) -> NaiveDate {
    date - Days::new(time::weekday(date) as u64 - 1)
}
