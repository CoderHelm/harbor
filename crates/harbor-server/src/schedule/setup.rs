//! What a club offers and where: activities and their groups, spaces, booking rules, qualifications and levels.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{By, Said, begin, differences, event, filled, minutes, optional, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, FromRow, ToSchema)]
pub struct Group {
    pub id: Uuid,
    pub name: String,
    pub version: i32,
}

/// A kind the club can choose from.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ScheduleKind {
    pub code: String,
    pub name: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ActivityKind {
    pub code: String,
    pub name: String,
    /// `place` among others, or an instructor's `time`.
    pub books: String,
}

/// What one club does differently. An empty value is the same as everywhere.
#[derive(Serialize, Deserialize, ToSchema, Clone, Debug)]
pub struct ClubDifference {
    pub club_id: Uuid,
    pub offered: bool,
    pub minutes: Option<i32>,
    pub capacity: Option<i32>,
    pub waitlist_size: Option<i32>,
    pub turnover_minutes: Option<i32>,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub rule_id: Option<Uuid>,
}

#[derive(Serialize, FromRow, ToSchema, Clone)]
pub struct Activity {
    pub id: Uuid,
    pub group_id: Uuid,
    pub kind: String,
    /// Empty when it is offered at every club.
    pub club_id: Option<Uuid>,
    pub name: String,
    pub description: Option<String>,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub minutes: i32,
    pub capacity: i32,
    pub waitlist_size: i32,
    pub turnover_minutes: i32,
    pub rule_id: Uuid,
    pub qualification_id: Option<Uuid>,
    pub qualification_level: i32,
    pub entitlement: Option<String>,
    pub document_needed: Option<String>,
    pub picks_spot: bool,
    /// `offered` or `retired`.
    pub state: String,
    #[schema(value_type = Vec<ClubDifference>)]
    pub clubs: sqlx::types::Json<Vec<ClubDifference>>,
    pub version: i32,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct SpotPlace {
    pub label: String,
    pub row_no: i32,
    pub col_no: i32,
    pub open: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Space {
    pub id: Uuid,
    pub club_id: Uuid,
    pub kind: String,
    pub name: String,
    /// How many people it holds.
    pub holds: Option<i32>,
    /// `open` or `closed`.
    pub state: String,
    #[schema(value_type = Vec<SpotPlace>)]
    pub spots: sqlx::types::Json<Vec<SpotPlace>>,
    /// Minutes it is kept free before each use, to set it up, and after each use, to clear it.
    pub setup_minutes: i32,
    pub clearing_minutes: i32,
    /// The space this one is a part of.
    pub floor_id: Option<Uuid>,
    /// Only for a space that has parts: how many squares its picture has from top to bottom, and across.
    pub rows: Option<i32>,
    pub across: Option<i32>,
    /// Only for a part: the squares it covers, counted from 1, row by row.
    pub cells: Vec<i32>,
    /// Every other space that cannot be used while this one is.
    pub touches: Vec<Uuid>,
    pub version: i32,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Rule {
    pub id: Uuid,
    pub name: String,
    /// `members`, `everyone` or `staff`. A member has a plan that opens the club as the class begins.
    pub who: String,
    pub opens_days: i32,
    /// On top of the days.
    pub opens_hours: i32,
    pub closes_minutes: i32,
    pub cancel_minutes: i32,
    pub waitlist_cutoff_minutes: i32,
    /// `none`, `lose_session` or `fee`.
    pub late_cancel: String,
    pub no_show: String,
    pub fee_minor: Option<i64>,
    pub is_default: bool,
    pub version: i32,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Qualification {
    pub id: Uuid,
    pub name: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Level {
    pub id: Uuid,
    pub group_id: Uuid,
    pub name: String,
    pub rank: i32,
}

/// Everything a schedule is put together from.
#[derive(Serialize, ToSchema)]
pub struct ScheduleSetup {
    pub groups: Vec<Group>,
    pub activity_kinds: Vec<ActivityKind>,
    pub activities: Vec<Activity>,
    pub space_kinds: Vec<ScheduleKind>,
    pub spaces: Vec<Space>,
    pub hold_kinds: Vec<ScheduleKind>,
    pub season_kinds: Vec<ScheduleKind>,
    pub rules: Vec<Rule>,
    pub entitlements: Vec<ScheduleKind>,
    pub qualifications: Vec<Qualification>,
    pub levels: Vec<Level>,
    /// The names of the published documents a class can ask for.
    pub documents: Vec<String>,
    /// The club with the most classes today. A schedule opens there for someone who has not chosen a club.
    pub busiest_club_id: Option<Uuid>,
}

const ACTIVITY: &str = "SELECT id, group_id, kind, club_id, name, description, min_age, max_age, minutes, capacity, waitlist_size, turnover_minutes, rule_id,
     qualification_id, qualification_level, entitlement, document_needed, picks_spot, state, version,
     coalesce((SELECT jsonb_agg(to_jsonb(c) - 'activity_id' - 'version' - 'updated_at' ORDER BY c.club_id) FROM bookings.activity_club c WHERE c.activity_id = a.id), '[]') AS clubs
   FROM bookings.activity a";
const SIGNED: &str = "SELECT name FROM documents.template t WHERE retired_at IS NULL AND kind <> 'letter' AND documents.live_version(id, platform.today(NULL)) IS NOT NULL ORDER BY lower(name), id";
const SPACE: &str = "SELECT id, club_id, kind, name, holds, state, version, setup_minutes, clearing_minutes,
     coalesce((SELECT jsonb_agg(jsonb_build_object('label', label, 'row_no', row_no, 'col_no', col_no, 'open', open) ORDER BY row_no, col_no) FROM bookings.spot WHERE space_id = s.id), '[]') AS spots,
     (SELECT floor_id FROM spaces.part WHERE space_id = s.id) AS floor_id, (SELECT rows::int FROM spaces.floor WHERE space_id = s.id) AS rows,
     (SELECT across::int FROM spaces.floor WHERE space_id = s.id) AS across, coalesce((SELECT cells::int[] FROM spaces.part WHERE space_id = s.id), '{}') AS cells,
     ARRAY(SELECT t FROM spaces.touching(s.id) t WHERE t <> s.id ORDER BY t) AS touches
   FROM bookings.space s";
const RULE: &str = "SELECT id, name, who, opens_days, opens_hours, closes_minutes, cancel_minutes, waitlist_cutoff_minutes, late_cancel, no_show, fee_minor, is_default, version FROM bookings.booking_rule";

/// Activities, spaces, rules and every list the schedule chooses from.
#[utoipa::path(get, path = "/v1/schedule/setup", operation_id = "readScheduleSetup", tag = "Schedule", responses((status = 200, body = ScheduleSetup)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<ScheduleSetup>> {
    let clubs = caller.clubs("schedule.read")?;
    let mut db = app.pool.acquire().await?;
    let kinds = |table: &str| crate::db::fixed(format!("SELECT code, name FROM bookings.{table} ORDER BY name"));
    let busiest_club_id = sqlx::query_scalar(
        "SELECT c.id FROM platform.club c LEFT JOIN bookings.session s ON s.club_id = c.id AND s.on_date = (now() AT TIME ZONE c.time_zone)::date AND s.state <> 'cancelled'
         WHERE $1::uuid[] IS NULL OR c.id = ANY($1) GROUP BY c.id, c.name ORDER BY count(s.id) DESC, c.name, c.id LIMIT 1",
    )
    .bind(&clubs)
    .fetch_optional(&mut *db)
    .await?;
    Ok(Json(ScheduleSetup {
        busiest_club_id,
        groups: sqlx::query_as("SELECT id, name, version FROM bookings.activity_group ORDER BY name").fetch_all(&mut *db).await?,
        activity_kinds: sqlx::query_as("SELECT code, name, books FROM bookings.activity_kind ORDER BY name").fetch_all(&mut *db).await?,
        activities: sqlx::query_as(crate::db::fixed(format!("{ACTIVITY} ORDER BY state, lower(name), id"))).fetch_all(&mut *db).await?,
        space_kinds: sqlx::query_as(kinds("space_kind")).fetch_all(&mut *db).await?,
        spaces: sqlx::query_as(crate::db::fixed(format!("{SPACE} WHERE $1::uuid[] IS NULL OR club_id = ANY($1) ORDER BY state DESC, lower(name), id")))
            .bind(clubs)
            .fetch_all(&mut *db)
            .await?,
        hold_kinds: sqlx::query_as(kinds("hold_kind")).fetch_all(&mut *db).await?,
        season_kinds: sqlx::query_as(kinds("season_kind")).fetch_all(&mut *db).await?,
        rules: sqlx::query_as(crate::db::fixed(format!("{RULE} ORDER BY is_default DESC, lower(name), id"))).fetch_all(&mut *db).await?,
        entitlements: sqlx::query_as(kinds("entitlement")).fetch_all(&mut *db).await?,
        qualifications: sqlx::query_as("SELECT id, name FROM bookings.qualification_kind ORDER BY lower(name)").fetch_all(&mut *db).await?,
        levels: sqlx::query_as("SELECT id, group_id, name, rank FROM bookings.level ORDER BY group_id, rank").fetch_all(&mut *db).await?,
        documents: sqlx::query_scalar(SIGNED).fetch_all(&mut *db).await?,
    }))
}

/// Everything else about a change to the setup: its audit entry, its event and its answer.
pub(super) async fn record(tx: &mut PgConnection, actor: &By, what: &str, id: Uuid, before: Option<Value>, after: &impl Serialize, version: i32) -> Result<()> {
    let done = if before.is_some() { "changed" } else { "added" };
    let (old, new) = match &before {
        Some(b) => {
            let (old, new) = differences(b, after)?;
            (Some(old), Some(new))
        }
        None => (None, Some(serde_json::to_value(after)?)),
    };
    audit(tx, actor, &format!("{what}.{done}"), (what, id), None, old, new).await?;
    event(tx, actor, &format!("{what}.{}", if before.is_some() { "updated" } else { "created" }), (what, id), version, json!({})).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct GroupForm {
    pub name: String,
}

async fn group(db: &mut PgConnection, id: Uuid) -> Result<Group> {
    sqlx::query_as("SELECT id, name, version FROM bookings.activity_group WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("group"))
}

/// Add a group of activities.
#[utoipa::path(post, path = "/v1/activity-groups", operation_id = "addActivityGroup", tag = "Schedule", request_body = GroupForm, responses((status = 201, body = Group), (status = 422, body = Problem)))]
pub async fn add_group(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<GroupForm>) -> Result<Answer> {
    save_group(app, caller, None, headers, body).await
}

/// Change a group. Needs `If-Match`.
#[utoipa::path(put, path = "/v1/activity-groups/{id}", operation_id = "changeActivityGroup", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = GroupForm,
    responses((status = 200, body = Group), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_group(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<GroupForm>) -> Result<Answer> {
    save_group(app, caller, Some(id), headers, body).await
}

async fn save_group(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<GroupForm>) -> Result<Answer> {
    caller.need("schedule.write")?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("activity-groups {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = match id {
        Some(id) => Some(group(tx, id).await?),
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    let id = id.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.activity_group (id, name) VALUES ($1, $2)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, version = activity_group.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(name)
    .execute(&mut **tx)
    .await
    .said()?;
    let after = group(tx, id).await?;
    let status = if before.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    record(tx, &actor, "activity_group", id, before.map(serde_json::to_value).transpose()?, &after, after.version).await?;
    let answer = Answer::new(status, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ActivityForm {
    pub group_id: Uuid,
    pub kind: String,
    /// Left out when it is offered at every club.
    pub club_id: Option<Uuid>,
    pub name: String,
    pub description: Option<String>,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub minutes: i32,
    pub capacity: i32,
    #[serde(default)]
    pub waitlist_size: i32,
    #[serde(default)]
    pub turnover_minutes: i32,
    /// The usual rule when it is left out.
    pub rule_id: Option<Uuid>,
    /// What an instructor must hold, and at least which level.
    pub qualification_id: Option<Uuid>,
    pub qualification_level: Option<i32>,
    /// What a plan or a pack must include. Nothing is needed when it is left out.
    pub entitlement: Option<String>,
    /// The name of a published document that has to be signed before somebody books.
    pub document_needed: Option<String>,
    /// People choose their seat, bike or mat.
    #[serde(default)]
    pub picks_spot: bool,
    #[serde(default)]
    pub retired: bool,
}

async fn activity(db: &mut PgConnection, id: Uuid) -> Result<Activity> {
    let sql = crate::db::fixed(format!("{ACTIVITY} WHERE id = $1"));
    sqlx::query_as(sql).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("activity"))
}

/// Add an activity, for every club or for one.
#[utoipa::path(post, path = "/v1/activities", operation_id = "addActivity", tag = "Schedule", request_body = ActivityForm,
    responses((status = 201, body = Activity), (status = 422, body = Problem)))]
pub async fn add_activity(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<ActivityForm>) -> Result<Answer> {
    save_activity(app, caller, None, headers, body).await
}

/// Change an activity. Sessions already on the schedule keep what they were made with. Needs `If-Match`.
#[utoipa::path(put, path = "/v1/activities/{id}", operation_id = "changeActivity", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ActivityForm,
    responses((status = 200, body = Activity), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_activity(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ActivityForm>) -> Result<Answer> {
    save_activity(app, caller, Some(id), headers, body).await
}

fn ages(min: Option<i32>, max: Option<i32>) -> Result<()> {
    for (field, age) in [("min_age", min), ("max_age", max)] {
        if let Some(age) = age {
            within(field, age, 0, 120)?;
        }
    }
    if min.zip(max).is_some_and(|(a, b)| b < a) {
        return Err(Error::invalid("max_age", "This is younger than the youngest age."));
    }
    Ok(())
}

/// Whether a row with this id or code is there, so a wrong one is said and not thrown.
async fn known(db: &mut PgConnection, field: &str, table: &str, column: &str, value: &str) -> Result<()> {
    let sql = crate::db::fixed(format!("SELECT 1 FROM bookings.{table} WHERE {column}::text = $1"));
    let row: Option<(i32,)> = sqlx::query_as(sql).bind(value).fetch_optional(db).await?;
    row.map(|_| ()).ok_or_else(|| Error::invalid(field, "Choose one from the list."))
}

async fn save_activity(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<ActivityForm>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    match body.club_id {
        Some(club) => caller.need_at("schedule.write", club)?,
        None => caller.need("schedule.write")?,
    }
    let name = filled("name", &body.name)?;
    within("minutes", body.minutes, 5, 1440)?;
    within("capacity", body.capacity, 1, 10_000)?;
    within("waitlist_size", body.waitlist_size, 0, 10_000)?;
    within("turnover_minutes", body.turnover_minutes, 0, 240)?;
    within("qualification_level", body.qualification_level.unwrap_or(1), 1, 9)?;
    ages(body.min_age, body.max_age)?;
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("activities {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = match id {
        Some(id) => {
            sqlx::query("SELECT 1 FROM bookings.activity WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
            let was = activity(tx, id).await?;
            // What every club offers cannot be made into something of one club by someone who has only that one.
            match was.club_id {
                Some(club) => caller.need_of("schedule.write", club, "activity")?,
                None => caller.need("schedule.write")?,
            }
            Some(was)
        }
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    known(tx, "group_id", "activity_group", "id", &body.group_id.to_string()).await?;
    known(tx, "kind", "activity_kind", "code", &body.kind).await?;
    if let Some(rule) = body.rule_id {
        known(tx, "rule_id", "booking_rule", "id", &rule.to_string()).await?;
    }
    if let Some(q) = body.qualification_id {
        known(tx, "qualification_id", "qualification_kind", "id", &q.to_string()).await?;
    }
    let entitlement = optional(&body.entitlement);
    if let Some(e) = &entitlement {
        known(tx, "entitlement", "entitlement", "code", e).await?;
    }
    let document = optional(&body.document_needed);
    // What was saved before is kept as it is, so that everything else can still be changed.
    if let Some(d) = &document
        && before.as_ref().is_none_or(|b| b.document_needed.as_ref() != Some(d))
        && !sqlx::query_scalar::<_, String>(SIGNED).fetch_all(&mut **tx).await?.iter().any(|n| n.to_lowercase() == d.to_lowercase())
    {
        return Err(Error::invalid("document_needed", "Choose a published document."));
    }
    let id = id.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.activity (id, group_id, kind, club_id, name, description, min_age, max_age, minutes, capacity, waitlist_size, turnover_minutes, rule_id,
           qualification_id, qualification_level, entitlement, document_needed, picks_spot, state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, coalesce($13, (SELECT id FROM bookings.booking_rule WHERE is_default)), $14, $15, $16, $17, $18, $19)
         ON CONFLICT (id) DO UPDATE SET group_id = excluded.group_id, kind = excluded.kind, club_id = excluded.club_id, name = excluded.name, description = excluded.description,
           min_age = excluded.min_age, max_age = excluded.max_age, minutes = excluded.minutes, capacity = excluded.capacity, waitlist_size = excluded.waitlist_size,
           turnover_minutes = excluded.turnover_minutes, rule_id = excluded.rule_id, qualification_id = excluded.qualification_id, qualification_level = excluded.qualification_level,
           entitlement = excluded.entitlement, document_needed = excluded.document_needed, picks_spot = excluded.picks_spot, state = excluded.state,
           version = activity.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(body.group_id)
    .bind(&body.kind)
    .bind(body.club_id)
    .bind(name)
    .bind(optional(&body.description))
    .bind(body.min_age)
    .bind(body.max_age)
    .bind(body.minutes)
    .bind(body.capacity)
    .bind(body.waitlist_size)
    .bind(body.turnover_minutes)
    .bind(body.rule_id)
    .bind(body.qualification_id)
    .bind(body.qualification_level.unwrap_or(1))
    .bind(entitlement)
    .bind(document)
    .bind(body.picks_spot)
    .bind(if body.retired { "retired" } else { "offered" })
    .execute(&mut **tx)
    .await
    .said()?;
    let after = activity(tx, id).await?;
    let status = if before.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    record(tx, &actor, "activity", id, before.map(serde_json::to_value).transpose()?, &after, after.version).await?;
    let answer = Answer::new(status, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Say what one club does differently. Leave a value out where it is the same.
#[utoipa::path(put, path = "/v1/activities/{id}/club", operation_id = "setActivityClub", tag = "Schedule", params(("id" = Uuid, Path)), request_body = ClubDifference,
    responses((status = 200, body = Activity), (status = 422, body = Problem)))]
pub async fn set_activity_club(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ClubDifference>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    for (field, value, from, to) in [
        ("minutes", body.minutes, 5, 1440),
        ("capacity", body.capacity, 1, 10_000),
        ("waitlist_size", body.waitlist_size, 0, 10_000),
        ("turnover_minutes", body.turnover_minutes, 0, 240),
    ] {
        if let Some(value) = value {
            within(field, value, from, to)?;
        }
    }
    ages(body.min_age, body.max_age)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/activities/{id}/club"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = activity(tx, id).await?;
    if let Some(rule) = body.rule_id {
        known(tx, "rule_id", "booking_rule", "id", &rule.to_string()).await?;
    }
    super::site(tx, body.club_id).await?;
    sqlx::query(
        "INSERT INTO bookings.activity_club (activity_id, club_id, offered, minutes, capacity, waitlist_size, turnover_minutes, min_age, max_age, rule_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (activity_id, club_id) DO UPDATE SET offered = excluded.offered, minutes = excluded.minutes, capacity = excluded.capacity,
           waitlist_size = excluded.waitlist_size, turnover_minutes = excluded.turnover_minutes, min_age = excluded.min_age, max_age = excluded.max_age,
           rule_id = excluded.rule_id, version = activity_club.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(body.club_id)
    .bind(body.offered)
    .bind(body.minutes)
    .bind(body.capacity)
    .bind(body.waitlist_size)
    .bind(body.turnover_minutes)
    .bind(body.min_age)
    .bind(body.max_age)
    .bind(body.rule_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE bookings.activity SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let after = activity(tx, id).await?;
    record(tx, &actor, "activity", id, Some(serde_json::to_value(&before)?), &after, after.version).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SpaceForm {
    pub club_id: Uuid,
    pub kind: String,
    pub name: String,
    pub holds: Option<i32>,
    #[serde(default)]
    pub closed: bool,
    /// Every seat, bike or mat. Left as they are when this is left out.
    pub spots: Option<Vec<SpotPlace>>,
    /// Minutes to keep it free before each use, to set it up, 240 at most. Left as they are when this is left out.
    /// What is booked already keeps its own. `GET /v1/spaces/{id}/ahead` tells what that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    /// The same after each use, to clear it. When an activity asks for longer, that counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearing_minutes: Option<i32>,
}

pub(super) async fn space(db: &mut PgConnection, id: Uuid) -> Result<Space> {
    let sql = crate::db::fixed(format!("{SPACE} WHERE id = $1"));
    sqlx::query_as(sql).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("space"))
}

/// Add a room, a court, a rink or a pool.
#[utoipa::path(post, path = "/v1/spaces", operation_id = "addSpace", tag = "Schedule", request_body = SpaceForm, responses((status = 201, body = Space), (status = 422, body = Problem)))]
pub async fn add_space(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SpaceForm>) -> Result<Answer> {
    save_space(app, caller, None, headers, body).await
}

/// Change a space. Needs `If-Match`.
#[utoipa::path(put, path = "/v1/spaces/{id}", operation_id = "changeSpace", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = SpaceForm,
    responses((status = 200, body = Space), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_space(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SpaceForm>) -> Result<Answer> {
    save_space(app, caller, Some(id), headers, body).await
}

async fn save_space(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<SpaceForm>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    let name = filled("name", &body.name)?;
    if let Some(n) = body.holds {
        within("holds", n, 1, 100_000)?;
    }
    for (field, minutes) in [("setup_minutes", body.setup_minutes), ("clearing_minutes", body.clearing_minutes)] {
        within(field, minutes.unwrap_or(0), 0, minutes::MOST)?;
    }
    if body
        .spots
        .as_ref()
        .is_some_and(|s| s.len() > 400 || s.iter().any(|p| p.label.trim().is_empty() || !(1..=40).contains(&p.row_no) || !(1..=40).contains(&p.col_no)))
    {
        return Err(Error::invalid("spots", "Give every spot a label, and use at most 40 rows and 40 columns."));
    }
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("spaces {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = match id {
        Some(id) => {
            // What is booked meanwhile would not see new minutes, and would not be seen here.
            super::lock_schedule(tx, body.club_id).await?;
            sqlx::query("SELECT 1 FROM bookings.space WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
            let was = space(tx, id).await?;
            caller.need_of("schedule.write", was.club_id, "space")?;
            Some(was)
        }
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    if before.as_ref().is_some_and(|b| b.club_id != body.club_id) {
        return Err(Error::invalid("club_id", "A space stays with its club."));
    }
    super::site(tx, body.club_id).await?;
    known(tx, "kind", "space_kind", "code", &body.kind).await?;
    let id = id.unwrap_or_else(Uuid::now_v7);
    let was = before.as_ref().map_or((0, 0), |b| (b.setup_minutes, b.clearing_minutes));
    let around = (body.setup_minutes.unwrap_or(was.0), body.clearing_minutes.unwrap_or(was.1));
    if before.is_some() && around != was {
        minutes::keep_weekly(tx, id, was, around).await?;
    }
    sqlx::query(
        "INSERT INTO bookings.space (id, club_id, kind, name, holds, state, setup_minutes, clearing_minutes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, name = excluded.name, holds = excluded.holds, state = excluded.state,
           setup_minutes = excluded.setup_minutes, clearing_minutes = excluded.clearing_minutes, version = space.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(body.club_id)
    .bind(&body.kind)
    .bind(name)
    .bind(body.holds)
    .bind(if body.closed { "closed" } else { "open" })
    .bind(around.0)
    .bind(around.1)
    .execute(&mut **tx)
    .await
    .said()?;
    if let Some(spots) = &body.spots {
        // A spot someone booked is never removed. One that is gone from the plan is closed.
        sqlx::query("UPDATE bookings.spot SET open = false WHERE space_id = $1").bind(id).execute(&mut **tx).await?;
        for p in spots {
            sqlx::query(
                "INSERT INTO bookings.spot (id, space_id, label, row_no, col_no, open) VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (space_id, label) DO UPDATE SET row_no = excluded.row_no, col_no = excluded.col_no, open = excluded.open",
            )
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(p.label.trim())
            .bind(p.row_no)
            .bind(p.col_no)
            .bind(p.open)
            .execute(&mut **tx)
            .await?;
        }
    }
    let after = space(tx, id).await?;
    let status = if before.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    record(tx, &actor, "space", id, before.map(serde_json::to_value).transpose()?, &after, after.version).await?;
    let answer = Answer::new(status, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RuleForm {
    pub name: String,
    pub who: String,
    pub opens_days: i32,
    /// On top of the days.
    #[serde(default)]
    #[schema(minimum = 0, maximum = 23)]
    pub opens_hours: i32,
    pub closes_minutes: i32,
    pub cancel_minutes: i32,
    pub waitlist_cutoff_minutes: i32,
    pub late_cancel: String,
    pub no_show: String,
    pub fee_minor: Option<i64>,
}

async fn rule(db: &mut PgConnection, id: Uuid) -> Result<Rule> {
    let sql = crate::db::fixed(format!("{RULE} WHERE id = $1"));
    sqlx::query_as(sql).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("booking rule"))
}

/// Add a booking rule.
#[utoipa::path(post, path = "/v1/booking-rules", operation_id = "addBookingRule", tag = "Schedule", request_body = RuleForm, responses((status = 201, body = Rule), (status = 422, body = Problem)))]
pub async fn add_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<RuleForm>) -> Result<Answer> {
    save_rule(app, caller, None, headers, body).await
}

/// Change a booking rule, for every booking from now on. Needs `If-Match`.
#[utoipa::path(put, path = "/v1/booking-rules/{id}", operation_id = "changeBookingRule", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RuleForm,
    responses((status = 200, body = Rule), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_rule(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RuleForm>) -> Result<Answer> {
    save_rule(app, caller, Some(id), headers, body).await
}

async fn save_rule(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<RuleForm>) -> Result<Answer> {
    caller.need("schedule.write")?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    let one_of = |field: &str, value: &str, from: &[&str]| if from.contains(&value) { Ok(()) } else { Err(Error::invalid(field, "Choose one from the list.")) };
    one_of("who", &body.who, &["members", "everyone", "staff"])?;
    one_of("late_cancel", &body.late_cancel, &["none", "lose_session", "fee"])?;
    one_of("no_show", &body.no_show, &["none", "lose_session", "fee"])?;
    within("opens_days", body.opens_days, 0, 730)?;
    within("opens_hours", body.opens_hours, 0, 23)?;
    for (field, minutes) in
        [("closes_minutes", body.closes_minutes), ("cancel_minutes", body.cancel_minutes), ("waitlist_cutoff_minutes", body.waitlist_cutoff_minutes)]
    {
        within(field, minutes, 0, 60 * 24 * 60)?;
    }
    let charges = body.late_cancel == "fee" || body.no_show == "fee";
    if charges && body.fee_minor.is_none_or(|f| f <= 0) {
        return Err(Error::invalid("fee_minor", "Say how much the fee is."));
    }
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("booking-rules {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = match id {
        Some(id) => Some(rule(tx, id).await?),
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    let id = id.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.booking_rule (id, name, who, opens_days, closes_minutes, cancel_minutes, waitlist_cutoff_minutes, late_cancel, no_show, fee_minor, opens_hours)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, who = excluded.who, opens_days = excluded.opens_days, closes_minutes = excluded.closes_minutes,
           cancel_minutes = excluded.cancel_minutes, waitlist_cutoff_minutes = excluded.waitlist_cutoff_minutes, late_cancel = excluded.late_cancel,
           no_show = excluded.no_show, fee_minor = excluded.fee_minor, opens_hours = excluded.opens_hours, version = booking_rule.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(name)
    .bind(&body.who)
    .bind(body.opens_days)
    .bind(body.closes_minutes)
    .bind(body.cancel_minutes)
    .bind(body.waitlist_cutoff_minutes)
    .bind(&body.late_cancel)
    .bind(&body.no_show)
    .bind(body.fee_minor.filter(|_| charges))
    .bind(body.opens_hours)
    .execute(&mut **tx)
    .await?;
    let after = rule(tx, id).await?;
    let status = if before.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    record(tx, &actor, "booking_rule", id, before.map(serde_json::to_value).transpose()?, &after, after.version).await?;
    let answer = Answer::new(status, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct QualificationForm {
    pub name: String,
}

/// Add a qualification instructors can hold.
#[utoipa::path(post, path = "/v1/qualifications", operation_id = "addQualificationKind", tag = "Instructors", request_body = QualificationForm,
    responses((status = 201, body = Qualification), (status = 422, body = Problem)))]
pub async fn add_qualification(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<QualificationForm>) -> Result<Answer> {
    caller.need("schedule.write")?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/qualifications");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let made: Qualification = sqlx::query_as("INSERT INTO bookings.qualification_kind (id, name) VALUES ($1, $2) RETURNING id, name")
        .bind(Uuid::now_v7())
        .bind(name)
        .fetch_one(&mut **tx)
        .await
        .said()?;
    record(tx, &actor, "qualification", made.id, None, &made, 1).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LevelForm {
    pub group_id: Uuid,
    pub name: String,
}

/// Add the next level of a group, above the ones it has.
#[utoipa::path(post, path = "/v1/levels", operation_id = "addLevel", tag = "Programs", request_body = LevelForm, responses((status = 201, body = Level), (status = 422, body = Problem)))]
pub async fn add_level(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<LevelForm>) -> Result<Answer> {
    caller.need("schedule.write")?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/levels");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    known(tx, "group_id", "activity_group", "id", &body.group_id.to_string()).await?;
    let made: Level = sqlx::query_as(
        "INSERT INTO bookings.level (id, group_id, name, rank) SELECT $1, $2, $3, coalesce(max(rank), 0) + 1 FROM bookings.level WHERE group_id = $2 RETURNING id, group_id, name, rank",
    )
    .bind(Uuid::now_v7())
    .bind(body.group_id)
    .bind(name)
    .fetch_one(&mut **tx)
    .await
    .said()?;
    record(tx, &actor, "level", made.id, None, &made, 1).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}
