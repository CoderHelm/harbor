//! A stop on one person: what it covers, why, and until when.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};
use crate::people;

const SCOPE: &[(&str, &str)] = &[("enter", "coming in"), ("book", "booking"), ("buy", "buying"), ("sign_in", "signing in")];

#[derive(Serialize, FromRow, ToSchema)]
pub struct Block {
    pub id: Uuid,
    pub version: i32,
    pub club_id: Option<Uuid>,
    /// None is every club.
    pub club: Option<String>,
    /// Any of `enter`, `book`, `buy` and `sign_in`.
    pub scope: Vec<String>,
    pub reason: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub by: String,
    pub lifted_at: Option<DateTime<Utc>>,
}

const ROWS: &str =
    "SELECT b.id, b.version, b.club_id, c.name AS club, b.scope, b.reason, b.starts_on, b.ends_on, coalesce(b.made_by->>'name', '') AS by, b.lifted_at
    FROM people.block b LEFT JOIN platform.club c ON c.id = b.club_id";

/// The day it is where the block holds. For every club it is the earliest of theirs, so a block made now holds now at each of them.
const TODAY: &str =
    "(SELECT least(current_date, min((now() AT TIME ZONE t.time_zone)::date)) FROM platform.club t WHERE b.club_id IS NULL OR t.id = b.club_id)";

/// The blocks that hold now or are still to come.
pub async fn of(db: &mut PgConnection, person: Uuid) -> Result<Vec<Block>> {
    let sql = format!("{ROWS} WHERE b.person_id = $1 AND b.lifted_at IS NULL AND (b.ends_on IS NULL OR b.ends_on >= {TODAY}) ORDER BY b.starts_on, b.id");
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(person).fetch_all(db).await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewBlock {
    /// Any of `enter`, `book`, `buy` and `sign_in`.
    pub scope: Vec<String>,
    pub reason: String,
    /// Leave out for every club.
    pub club_id: Option<Uuid>,
    /// The last day. Leave out to hold until someone lifts it.
    pub ends_on: Option<NaiveDate>,
}

/// Stop a person from coming in, booking, buying or signing in.
#[utoipa::path(post, path = "/v1/people/{id}/blocks", operation_id = "blockPerson", tag = "People", params(("id" = Uuid, Path)), request_body = NewBlock,
    responses((status = 201, body = Block), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewBlock>) -> Result<Answer> {
    match body.club_id {
        Some(club) => caller.need_at("people.write", club)?,
        None => caller.need("people.write")?,
    }
    let scope: Vec<&str> = SCOPE.iter().filter(|s| body.scope.iter().any(|b| b == s.0)).map(|s| s.0).collect();
    if scope.is_empty() || body.scope.iter().any(|b| !scope.contains(&b.as_str())) {
        return Err(Error::invalid("scope", "Choose what to stop: coming in, booking, buying or signing in."));
    }
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(Error::invalid("reason", "Say why, in up to 500 characters. The desk sees it."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/people/{id}/blocks")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let person = people::known_at(tx, id, &caller.clubs("people.write")?).await?;
    if let Some(club) = body.club_id {
        let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.club WHERE id = $1").bind(club).fetch_optional(&mut **tx).await?;
        known.ok_or_else(|| Error::invalid("club_id", "There is no such club."))?;
    }
    let (from,): (NaiveDate,) =
        sqlx::query_as(crate::db::fixed(format!("SELECT {TODAY} FROM (SELECT $1::uuid AS club_id) b"))).bind(body.club_id).fetch_one(&mut **tx).await?;
    if body.ends_on.is_some_and(|d| d < from) {
        return Err(Error::invalid("ends_on", "Choose today or a later day."));
    }
    let (block, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO people.block (id, person_id, club_id, scope, reason, starts_on, ends_on, made_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(block)
        .bind(person)
        .bind(body.club_id)
        .bind(&scope)
        .bind(reason)
        .bind(from)
        .bind(body.ends_on)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let made: Block = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE b.id = $1"))).bind(block).fetch_one(&mut **tx).await?;
    let what: Vec<&str> = SCOPE.iter().filter(|s| scope.contains(&s.0)).map(|s| s.1).collect();
    let until = made.ends_on.map_or(String::new(), |d| format!(" until {d}"));
    let says = format!("No {}{until}, at {}.", what.join(", "), made.club.as_deref().unwrap_or("every club"));
    audit(
        tx,
        &actor,
        "block.added",
        ("block", block),
        Some(person),
        None,
        Some(json!({ "title": "Blocked", "says": says, "reason": reason, "club_id": body.club_id })),
    )
    .await?;
    event(
        tx,
        &actor,
        "person.blocked",
        ("person", person),
        made.version,
        json!({ "block_id": block, "scope": scope, "club_id": body.club_id, "ends_on": body.ends_on }),
    )
    .await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

/// Lift a block now.
#[utoipa::path(post, path = "/v1/blocks/{id}/lift", operation_id = "liftBlock", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Block), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn lift(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &json!({}), &format!("POST /v1/blocks/{id}/lift {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let row: Option<(Uuid, Option<Uuid>, i32, bool)> =
        sqlx::query_as("SELECT person_id, club_id, version, lifted_at IS NOT NULL FROM people.block WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (person, club, version, lifted) = row.ok_or_else(|| Error::not_found("block"))?;
    people::known_at(tx, person, &clubs).await.map_err(|e| if matches!(e, Error::Told(_)) { Error::not_found("block") } else { e })?;
    // It is on the page of someone they see, so here they learn why not.
    match club {
        Some(club) => caller.need_at("people.write", club)?,
        None => caller.need("people.write")?,
    }
    if lifted {
        return Err(Error::conflict("This block was lifted already."));
    }
    if version != expected {
        return Err(Error::stale());
    }
    let actor = caller.actor();
    sqlx::query("UPDATE people.block SET lifted_at = now(), lifted_by = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let made: Block = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE b.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    audit(
        tx,
        &actor,
        "block.lifted",
        ("block", id),
        Some(person),
        None,
        Some(json!({ "title": "Block lifted", "says": format!("It was: {}", made.reason), "club_id": club })),
    )
    .await?;
    event(tx, &actor, "person.unblocked", ("person", person), made.version, json!({ "block_id": id })).await?;
    let answer = Answer::new(StatusCode::OK, made.version, &made)?;
    change.finish(&app, answer).await
}
