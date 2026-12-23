//! People whose data is kept and not used (Article 18), and people who object to news (Article 21).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ids;
use super::requests::{self, PrivacyRequest};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::today;
use crate::error::{Error, Problem, Result};
use crate::keeping::words;

/// What can go on for somebody whose data is not used, when they agreed to it.
const GOES_ON: &[&str] = &["billing", "entry", "classes"];

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Limit {
    pub id: Uuid,
    /// `use`: their data is kept and not used. `news`: they object to news and offers.
    pub what: String,
    pub why: String,
    /// What goes on for a running membership: any of `billing`, `entry` and `classes`.
    pub goes_on: Vec<String>,
    /// How they agreed to that.
    pub agreed_how: Option<String>,
    pub by: Option<String>,
    pub made_at: DateTime<Utc>,
    /// The day they were told that it ends.
    pub told_on: Option<NaiveDate>,
    pub ended_at: Option<DateTime<Utc>>,
}
const ROWS: &str = "SELECT id, what, why, goes_on, agreed_how, made_by->>'name' AS by, made_at, told_on, ended_at FROM privacy.limit_on";

#[derive(Serialize, ToSchema)]
pub struct PersonPrivacy {
    /// The newest first, with the ones that ended.
    pub limits: Vec<Limit>,
    pub requests: Vec<PrivacyRequest>,
    /// Harbor bills a membership of theirs, so billing has to go on or the membership has to end first.
    pub billed_here: bool,
}

/// A membership they pay for that Harbor bills and that is not over.
async fn billed(db: &mut PgConnection, person: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1 AND m.state <> 'ended' AND platform.runner(m.club_id, 'memberships', a.person_id) IS DISTINCT FROM 'there')",
    )
    .bind(person)
    .fetch_one(db)
    .await?)
}

/// What a person asked about their data, and what Harbor does not do with it.
#[utoipa::path(get, path = "/v1/people/{id}/privacy", operation_id = "readPersonPrivacy", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 200, body = PersonPrivacy), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PersonPrivacy>> {
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = crate::people::known_at(&mut db, id, &clubs).await?;
    let limits = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE person_id = $1 ORDER BY made_at DESC, id"))).bind(id).fetch_all(&mut *db).await?;
    let people = ids(&mut db, id).await?;
    Ok(Json(PersonPrivacy { limits, requests: requests::of(&mut db, &people).await?, billed_here: billed(&mut db, id).await? }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewLimit {
    /// `use` or `news`.
    pub what: String,
    /// Such as "Says the birth date is wrong".
    pub why: String,
    /// What goes on: any of `billing`, `entry` and `classes`. Only what they agreed to.
    #[serde(default)]
    pub goes_on: Vec<String>,
    /// How they agreed to it.
    pub agreed_how: Option<String>,
}

/// Keep a person's data and stop using it, or stop news for good.
#[utoipa::path(post, path = "/v1/people/{id}/limits", operation_id = "limitUse", tag = "Privacy", params(("id" = Uuid, Path)), request_body = NewLimit,
    responses((status = 201, body = Limit), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewLimit>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let why = words("why", &body.why, "Say why, in a few words.")?;
    if !["use", "news"].contains(&body.what.as_str()) {
        return Err(Error::invalid("what", "Choose what stops."));
    }
    let agreed = body.agreed_how.as_deref().map(str::trim).filter(|a| !a.is_empty());
    if body.what == "news" && !body.goes_on.is_empty() || body.goes_on.iter().any(|g| !GOES_ON.contains(&g.as_str())) {
        return Err(Error::invalid("goes_on", "Choose billing, entry or classes."));
    }
    if !body.goes_on.is_empty() && agreed.is_none() {
        return Err(Error::invalid("agreed_how", "Say how they agreed to what continues."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/limits"));
    let tx = &mut change.tx;
    let id = crate::people::known_at(tx, id, &clubs).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let actor = caller.actor();
    let made = if body.what == "news" {
        no_news(tx, &actor, id, &why).await?
    } else {
        if billed(tx, id).await? && !body.goes_on.iter().any(|g| g == "billing") {
            return Err(Error::conflict("Harbor bills a membership of theirs. Agree with them that billing continues, or end the membership first."));
        }
        let made = Uuid::now_v7();
        let new = sqlx::query(
            "INSERT INTO privacy.limit_on (id, person_id, what, why, goes_on, agreed_how, made_by) VALUES ($1, $2, 'use', $3, $4, $5, $6) ON CONFLICT (person_id, what) WHERE ended_at IS NULL DO NOTHING",
        )
        .bind(made)
        .bind(id)
        .bind(&why)
        .bind(&body.goes_on)
        .bind(agreed)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
        if new.rows_affected() == 0 {
            return Err(Error::conflict("Their data is not used already."));
        }
        audit(tx, &actor, "person.use_stopped", ("person", id), Some(id), None, Some(json!({ "goes_on": body.goes_on }))).await?;
        event(tx, &actor, "person.use_stopped", ("person", id), 1, json!({ "person_id": id })).await?;
        made
    };
    let limit: Limit = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE id = $1"))).bind(made).fetch_one(&mut **tx).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &limit)?).await
}

/// No more news or offers, on any channel. It holds at once, also for a message that is waiting to go out.
pub async fn no_news(tx: &mut PgConnection, actor: &Value, person: Uuid, why: &str) -> Result<Uuid> {
    sqlx::query("INSERT INTO privacy.limit_on (id, person_id, what, why, made_by) VALUES ($1, $2, 'news', $3, $4) ON CONFLICT (person_id, what) WHERE ended_at IS NULL DO NOTHING")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(why)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    for channel in ["email", "sms"] {
        sqlx::query("INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor) VALUES ($1, $2, $3, 'news', false, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(person)
            .bind(channel)
            .bind(why)
            .bind(actor)
            .execute(&mut *tx)
            .await?;
    }
    audit(tx, actor, "person.news_stopped", ("person", person), Some(person), None, None).await?;
    event(tx, actor, "person.news_stopped", ("person", person), 1, json!({ "person_id": person })).await?;
    Ok(sqlx::query_scalar("SELECT id FROM privacy.limit_on WHERE person_id = $1 AND what = 'news' AND ended_at IS NULL").bind(person).fetch_one(tx).await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EndLimit {
    /// The day they were told, before it ends. For news: the day they said that they want it again.
    pub told_on: NaiveDate,
}

/// Use a person's data again. They have to be told before.
#[utoipa::path(post, path = "/v1/limits/{id}/end", operation_id = "endLimit", tag = "Privacy", params(("id" = Uuid, Path)), request_body = EndLimit,
    responses((status = 204), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<EndLimit>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    caller.person()?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/limits/{id}/end"));
    let tx = &mut change.tx;
    let found: Option<(Uuid, String)> =
        sqlx::query_as("SELECT person_id, what FROM privacy.limit_on WHERE id = $1 AND ended_at IS NULL FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    let (person, what) = found.ok_or_else(|| Error::not_found("limit"))?;
    crate::people::known_at(tx, person, &clubs).await?;
    if body.told_on > today(tx, None).await? {
        return Err(Error::invalid("told_on", "Tell them first. Then write down the day."));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE privacy.limit_on SET ended_at = now(), ended_by = $2, told_on = $3 WHERE id = $1")
        .bind(id)
        .bind(&actor)
        .bind(body.told_on)
        .execute(&mut **tx)
        .await?;
    let action = if what == "use" { "person.use_resumed" } else { "person.news_allowed" };
    audit(tx, &actor, action, ("person", person), Some(person), None, Some(json!({ "told_on": body.told_on }))).await?;
    event(tx, &actor, action, ("person", person), 1, json!({ "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}
