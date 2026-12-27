//! One club, and what somebody may change of it: its name and its address.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::billing::settings;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ClubCard {
    pub id: Uuid,
    pub name: String,
    /// The address on its invoices.
    pub address: Option<String>,
    /// `planned`, `open` or `closed`.
    pub state: String,
    /// Fixed since the club was added, as the two after it.
    pub country: String,
    pub time_zone: String,
    pub currency: String,
    /// Changes with the club and with its billing settings, which hold the address.
    pub version: i32,
}

/// Only the fields you send are changed. Send an empty address to clear it.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClubChange {
    pub name: Option<String>,
    pub address: Option<String>,
}

async fn one(db: &mut PgConnection, id: Uuid) -> Result<ClubCard> {
    sqlx::query_as(
        "SELECT c.id, c.name, s.address, c.state, c.country::text AS country, c.time_zone, c.currency::text AS currency, c.version + coalesce(s.version, 0) AS version
         FROM platform.club c LEFT JOIN billing.club_settings s ON s.club_id = c.id WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::not_found("club"))
}

/// One club, with its address.
#[utoipa::path(get, path = "/v1/clubs/{id}", operation_id = "readClub", tag = "Clubs", params(("id" = Uuid, Path)),
    responses((status = 200, body = ClubCard), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_at("settings.manage", id)?;
    let club = one(&mut *app.pool.acquire().await?, id).await?;
    Ok(([(header::ETAG, change::etag(club.version)?)], Json(club)).into_response())
}

/// Change the name or the address of a club. Its country, time zone and currency stay as they are, because its bills and its days are counted by them.
/// Only a person who signed in can do this. Needs `If-Match` with the version you read.
#[utoipa::path(patch, path = "/v1/clubs/{id}", operation_id = "changeClub", tag = "Clubs", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ClubChange,
    responses((status = 200, body = ClubCard), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ClubChange>) -> Result<Answer> {
    caller.person()?;
    caller.need_at("settings.manage", id)?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let name = body.name.as_deref().map(str::trim);
    if name.is_some_and(|n| n.is_empty() || n.chars().count() > 200) {
        return Err(Error::invalid("name", "Give the club a name."));
    }
    let address = body.address.as_deref().map(str::trim);
    if address.is_some_and(|a| a.chars().count() > 500) {
        return Err(Error::invalid("address", "Keep it to 500 characters."));
    }
    let mut c = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/clubs/{id} {expected}")).await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    // As for a new club, so that two do not take one name at the same moment.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key("clubs")).execute(&mut *c.tx).await?;
    sqlx::query("SELECT 1 FROM platform.club WHERE id = $1 FOR NO KEY UPDATE").bind(id).execute(&mut *c.tx).await?;
    sqlx::query("SELECT 1 FROM billing.club_settings WHERE club_id = $1 FOR UPDATE").bind(id).execute(&mut *c.tx).await?;
    let before = one(&mut c.tx, id).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    let actor = caller.actor();
    if let Some(name) = name.filter(|n| *n != before.name) {
        let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.club WHERE lower(name) = lower($1) AND id <> $2)")
            .bind(name)
            .bind(id)
            .fetch_one(&mut *c.tx)
            .await?;
        if taken {
            return Err(Error::conflict("There is already a club with that name."));
        }
        sqlx::query("UPDATE platform.club SET name = $2, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(name)
            .execute(&mut *c.tx)
            .await?;
    }
    if let Some(address) = address.filter(|a| *a != before.address.as_deref().unwrap_or("")) {
        // A club that decided nothing about its bills yet gets the settings a club starts with.
        settings::club(&mut c.tx, id).await?;
        sqlx::query("UPDATE billing.club_settings SET address = nullif($2, ''), version = version + 1, updated_at = now() WHERE club_id = $1")
            .bind(id)
            .bind(address)
            .execute(&mut *c.tx)
            .await?;
    }
    let after = one(&mut c.tx, id).await?;
    if after.version != before.version {
        let of = |club: &ClubCard| json!({ "name": club.name, "address": club.address });
        audit(&mut c.tx, &actor, "club.changed", ("club", id), None, Some(of(&before)), Some(of(&after))).await?;
        event(&mut c.tx, &actor, "club.changed", ("club", id), after.version, json!({})).await?;
    }
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    c.finish(&app, answer).await
}
