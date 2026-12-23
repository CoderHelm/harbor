//! When data was seen or lost (Articles 33 and 34): whose data it was, as far as the audit log knows, and what the club
//! did about it. The 72 hours are counted from when the club knew.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::keeping::words;
use crate::moves::csv_file;

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Breach {
    pub id: Uuid,
    pub name: String,
    pub what: String,
    /// When the club knew. The authority has to be told within 72 hours, unless there is no risk for people.
    pub known_at: DateTime<Utc>,
    pub tell_by: DateTime<Utc>,
    /// Nobody wrote down yet that the authority was told, or that there is no risk.
    pub late: bool,
    pub began_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    /// The member of staff or the API key whose use is looked at. Empty for everyone.
    pub account_id: Option<Uuid>,
    pub account: Option<String>,
    /// How many people, as far as the club knows.
    pub people: Option<i32>,
    pub effects: Option<String>,
    pub measures: Option<String>,
    /// `none`, `some` or `high`. With a high risk the people have to be told too.
    pub risk: Option<String>,
    pub authority_told_at: Option<DateTime<Utc>>,
    pub late_why: Option<String>,
    pub people_told_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i32,
}
const ROWS: &str = "SELECT b.id, b.name, b.what, b.known_at, b.known_at + interval '72 hours' AS tell_by,
    b.authority_told_at IS NULL AND b.risk IS DISTINCT FROM 'none' AND b.closed_at IS NULL AND now() > b.known_at + interval '72 hours' AS late,
    b.began_at, b.ended_at, b.account_id, coalesce((SELECT name FROM platform.staff_user WHERE id = b.account_id), (SELECT name FROM platform.api_key WHERE id = b.account_id)) AS account,
    b.people, b.effects, b.measures, b.risk, b.authority_told_at, b.late_why, b.people_told_at, b.closed_at, b.version FROM privacy.breach b";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Breach> {
    let row = sqlx::query_as(fixed(format!("{ROWS} WHERE b.id = $1"))).bind(id).fetch_optional(db).await?;
    row.ok_or_else(|| Error::not_found("breach"))
}

fn may(caller: &Caller) -> Result<()> {
    caller.need("settings.manage")?;
    caller.need("audit.read")?;
    caller.person().map(drop)
}

/// Every breach the club wrote down, the newest first.
#[utoipa::path(get, path = "/v1/breaches", operation_id = "listBreaches", tag = "Privacy", responses((status = 200, body = [Breach])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Breach>>> {
    may(&caller)?;
    Ok(Json(sqlx::query_as(fixed(format!("{ROWS} ORDER BY b.known_at DESC, b.id"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BreachFields {
    /// A short name, such as "Lost laptop". No names of people.
    pub name: String,
    pub what: String,
    pub known_at: DateTime<Utc>,
    pub began_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub account_id: Option<Uuid>,
    pub people: Option<i32>,
    pub effects: Option<String>,
    pub measures: Option<String>,
    pub risk: Option<String>,
    pub authority_told_at: Option<DateTime<Utc>>,
    /// Why the authority was told after more than 72 hours.
    pub late_why: Option<String>,
    pub people_told_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub closed: bool,
}

/// What to write, looked at once for adding and changing.
fn check(body: &BreachFields) -> Result<()> {
    words("name", &body.name, "Give it a short name.")?;
    words("what", &body.what, "Say what happened, in up to 1,000 characters.")?;
    for (field, text) in [("effects", &body.effects), ("measures", &body.measures), ("late_why", &body.late_why)] {
        if text.as_ref().is_some_and(|t| t.chars().count() > 2_000) {
            return Err(Error::invalid(field, "This is longer than 2,000 characters."));
        }
    }
    let now = Utc::now();
    for (field, at) in [("known_at", Some(body.known_at)), ("authority_told_at", body.authority_told_at), ("people_told_at", body.people_told_at)] {
        if at.is_some_and(|at| at > now) {
            return Err(Error::invalid(field, "This is still to come."));
        }
    }
    if matches!((body.began_at, body.ended_at), (Some(b), Some(e)) if e < b) {
        return Err(Error::invalid("ended_at", "It ends before it begins."));
    }
    if body.risk.as_deref().is_some_and(|r| !["none", "some", "high"].contains(&r)) {
        return Err(Error::invalid("risk", "Choose none, some or high."));
    }
    if body.people.is_some_and(|p| p < 0) {
        return Err(Error::invalid("people", "Enter a number of people."));
    }
    let late = body.authority_told_at.is_some_and(|t| t > body.known_at + chrono::Duration::hours(72));
    if late && body.late_why.as_deref().is_none_or(|w| w.trim().is_empty()) {
        return Err(Error::invalid("late_why", "Say why it took longer than 72 hours. The authority asks for that."));
    }
    if body.closed {
        match body.risk.as_deref() {
            None => return Err(Error::invalid("risk", "Say how high the risk is for the people before you close it.")),
            Some("none") => {}
            Some(risk) => {
                if body.authority_told_at.is_none() {
                    return Err(Error::invalid("authority_told_at", "Tell the authority first, or say that there is no risk."));
                }
                if risk == "high" && body.people_told_at.is_none() {
                    return Err(Error::invalid("people_told_at", "With a high risk the people have to be told too."));
                }
            }
        }
    }
    Ok(())
}

async fn write(tx: &mut PgConnection, id: Uuid, b: &BreachFields) -> Result<()> {
    let text = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    sqlx::query(
        "UPDATE privacy.breach SET name = $2, what = $3, known_at = $4, began_at = $5, ended_at = $6, account_id = $7, people = $8, effects = $9, measures = $10, risk = $11,
           authority_told_at = $12, late_why = $13, people_told_at = $14, closed_at = CASE WHEN $15 THEN coalesce(closed_at, now()) END, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(b.name.trim())
    .bind(b.what.trim())
    .bind(b.known_at)
    .bind(b.began_at)
    .bind(b.ended_at)
    .bind(b.account_id)
    .bind(b.people)
    .bind(text(&b.effects))
    .bind(text(&b.measures))
    .bind(&b.risk)
    .bind(b.authority_told_at)
    .bind(text(&b.late_why))
    .bind(b.people_told_at)
    .bind(b.closed)
    .execute(tx)
    .await?;
    Ok(())
}

/// Write down a breach. The 72 hours run from when the club knew.
#[utoipa::path(post, path = "/v1/breaches", operation_id = "addBreach", tag = "Privacy", request_body = BreachFields, responses((status = 201, body = Breach), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<BreachFields>) -> Result<Answer> {
    may(&caller)?;
    check(&body)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/breaches");
    let tx = &mut change.tx;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO privacy.breach (id, name, what, known_at, made_by) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(body.name.trim())
        .bind(body.what.trim())
        .bind(body.known_at)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    write(tx, id, &body).await?;
    let made = one(tx, id).await?;
    audit(tx, &actor, "breach.added", ("breach", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "breach.added", ("breach", id), made.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, made.version, &made)?).await
}

/// Change what is written down about a breach.
#[utoipa::path(put, path = "/v1/breaches/{id}", operation_id = "changeBreach", tag = "Privacy", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = BreachFields,
    responses((status = 200, body = Breach), (status = 404, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<BreachFields>) -> Result<Answer> {
    may(&caller)?;
    check(&body)?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/breaches/{id} {expected}"));
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM privacy.breach WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let was = one(tx, id).await?;
    if was.version != expected {
        return Err(Error::stale());
    }
    write(tx, id, &body).await?;
    sqlx::query("UPDATE privacy.breach SET version = version + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let (now, actor) = (one(tx, id).await?, caller.actor());
    audit(tx, &actor, "breach.changed", ("breach", id), None, Some(serde_json::to_value(&was)?), Some(serde_json::to_value(&now)?)).await?;
    event(tx, &actor, "breach.changed", ("breach", id), now.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Concerned {
    pub person_id: Uuid,
    pub name: String,
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    /// What was done, such as `person.updated`.
    pub actions: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct WhoWasSeen {
    pub count: i64,
    /// The first 200.
    pub people: Vec<Concerned>,
    /// Files with everybody in them that were made in that time by that account. Count everybody in Harbor then.
    pub whole_exports: i64,
    /// When the account signed in during that time.
    pub sign_ins: i64,
}

const LINES: &str = "FROM platform.audit_log l WHERE l.occurred_at >= $1 AND l.occurred_at <= $2 AND ($3::uuid IS NULL OR l.actor->>'id' = $3::text)";

fn time(b: &Breach) -> Result<(DateTime<Utc>, DateTime<Utc>)> {
    let began = b.began_at.ok_or_else(|| Error::conflict("Write down when it began. Then Harbor can look."))?;
    Ok((began, b.ended_at.unwrap_or_else(Utc::now)))
}

async fn concerned(db: &mut PgConnection, b: &Breach, most: i64) -> Result<Vec<Concerned>> {
    let (began, ended) = time(b)?;
    Ok(sqlx::query_as(fixed(format!(
        "SELECT p.id AS person_id, p.first_name || ' ' || p.last_name AS name, x.first_at, x.last_at, x.actions FROM (
           SELECT l.person_id, min(l.occurred_at) AS first_at, max(l.occurred_at) AS last_at, array_agg(DISTINCT l.action ORDER BY l.action) AS actions {LINES} AND l.person_id IS NOT NULL GROUP BY l.person_id) x
         JOIN people.person p ON p.id = x.person_id WHERE p.erased_at IS NULL ORDER BY lower(p.last_name), lower(p.first_name), p.id LIMIT $4"
    )))
    .bind(began)
    .bind(ended)
    .bind(b.account_id)
    .bind(most)
    .fetch_all(db)
    .await?)
}

/// Whose data an account or a key changed or opened in that time. Harbor writes a line when something is changed and when
/// a paper, a health answer or an export is opened. A list or a page of a person that was only looked at leaves none.
#[utoipa::path(get, path = "/v1/breaches/{id}/people", operation_id = "readWhoWasSeen", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 200, body = WhoWasSeen), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn people(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<WhoWasSeen>> {
    may(&caller)?;
    let mut db = app.pool.acquire().await?;
    let b = one(&mut db, id).await?;
    let (began, ended) = time(&b)?;
    let count = |what: &str| fixed(format!("SELECT {what} {LINES}"));
    let (total, exports, sign_ins): (i64, i64, i64) = sqlx::query_as(count(
        "count(DISTINCT l.person_id), count(*) FILTER (WHERE l.action = 'export.started' AND l.person_id IS NULL), count(*) FILTER (WHERE l.action = 'session.started')",
    ))
    .bind(began)
    .bind(ended)
    .bind(b.account_id)
    .fetch_one(&mut *db)
    .await?;
    Ok(Json(WhoWasSeen { count: total, people: concerned(&mut db, &b, 200).await?, whole_exports: exports, sign_ins }))
}

/// The people concerned, with an address to write to. For a child it is the one of a parent or guardian.
#[utoipa::path(get, path = "/v1/breaches/{id}/people.csv", operation_id = "peopleToTellFile", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "text/csv", body = String), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    may(&caller)?;
    caller.proved_person()?;
    let mut tx = app.pool.begin().await?;
    let b = one(&mut tx, id).await?;
    let people = concerned(&mut tx, &b, 100_000).await?;
    let mut rows = Vec::with_capacity(people.len());
    for p in people {
        let (_, email) = crate::messages::reader(&mut tx, p.person_id, "email", None).await?;
        let (_, phone) = crate::messages::reader(&mut tx, p.person_id, "sms", None).await?;
        rows.push(vec![p.name, email.unwrap_or_default(), phone.unwrap_or_default(), p.first_at.to_rfc3339(), p.last_at.to_rfc3339()]);
    }
    audit(&mut tx, &caller.actor(), "breach.people_downloaded", ("breach", id), None, None, Some(json!({ "people": rows.len() }))).await?;
    tx.commit().await?;
    csv_file("people-to-tell.csv", &["name", "email", "phone", "first", "last"], rows.into_iter())
}
