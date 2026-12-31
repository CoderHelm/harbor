//! Clubs kept under one name, such as those with a pool. For finding and for reports only: no role can name one.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct ClubSet {
    pub id: Uuid,
    pub name: String,
    /// Its clubs that you see.
    pub clubs: Vec<Uuid>,
    /// False when there are clubs in it that you do not see.
    pub whole: bool,
    pub version: i32,
}

/// `$1` is the clubs the caller sees, and null for every club.
const SEEN: &str = "SELECT s.id, s.name, s.version, ARRAY(SELECT c.id FROM unnest(a.clubs) x JOIN platform.club c ON c.id = x
      WHERE $1::uuid[] IS NULL OR c.id = ANY($1) ORDER BY c.name, c.id) AS clubs, $1 IS NULL OR a.clubs <@ $1 AS whole
    FROM platform.club_set s CROSS JOIN LATERAL (SELECT ARRAY(SELECT club_id FROM platform.club_in_set WHERE set_id = s.id) AS clubs) a
    WHERE ($1 IS NULL OR a.clubs && $1)";

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ClubSetTerms {
    pub name: String,
    /// All the clubs it should have.
    pub clubs: Vec<Uuid>,
}

async fn one(db: &mut PgConnection, id: Uuid) -> Result<ClubSet> {
    let row = sqlx::query_as(crate::db::fixed(format!("{SEEN} AND s.id = $2"))).bind(None::<Vec<Uuid>>).bind(id).fetch_optional(db).await?;
    row.ok_or_else(|| Error::not_found("set of clubs"))
}

async fn as_told(db: &mut PgConnection, set: &ClubSet) -> Result<Value> {
    let clubs: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = ANY($1) ORDER BY name").bind(&set.clubs).fetch_all(db).await?;
    Ok(json!({ "name": set.name, "clubs": clubs }))
}

fn clean(body: &ClubSetTerms) -> Result<&str> {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(Error::invalid("name", "Give it a name of up to 80 characters."));
    }
    if body.clubs.is_empty() {
        return Err(Error::invalid("clubs", "Choose at least one club."));
    }
    Ok(name)
}

fn refused(e: sqlx::Error) -> Error {
    match e.as_database_error() {
        Some(d) if d.is_unique_violation() => Error::invalid("name", "There is already a set of clubs with that name."),
        Some(d) if d.is_foreign_key_violation() => Error::invalid("clubs", "One of these clubs is not there any more. Load the page again."),
        _ => e.into(),
    }
}

async fn fill(db: &mut PgConnection, id: Uuid, clubs: &[Uuid]) -> Result<()> {
    sqlx::query("DELETE FROM platform.club_in_set WHERE set_id = $1 AND club_id <> ALL($2)").bind(id).bind(clubs).execute(&mut *db).await?;
    sqlx::query("INSERT INTO platform.club_in_set (set_id, club_id) SELECT $1, * FROM unnest($2::uuid[]) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(clubs)
        .execute(db)
        .await
        .map_err(refused)?;
    Ok(())
}

/// The sets of clubs with a club you may do anything in.
#[utoipa::path(get, path = "/v1/club-sets", operation_id = "listClubSets", tag = "Clubs", responses((status = 200, body = [ClubSet])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ClubSet>>> {
    let sql = format!("{SEEN} ORDER BY lower(s.name), s.id");
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(caller.any_clubs()).fetch_all(&app.pool).await?))
}

/// Keep some clubs under one name.
#[utoipa::path(post, path = "/v1/club-sets", operation_id = "addClubSet", tag = "Clubs", request_body = ClubSetTerms,
    responses((status = 201, body = ClubSet), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<ClubSetTerms>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let Json(body) = body?;
    let name = clean(&body)?;
    let mut c = begin_change!(app, caller, headers, body, "addClubSet");
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club_set (id, name) VALUES ($1, $2)").bind(id).bind(name).execute(&mut *c.tx).await.map_err(refused)?;
    fill(&mut c.tx, id, &body.clubs).await?;
    let made = one(&mut c.tx, id).await?;
    let after = as_told(&mut c.tx, &made).await?;
    audit(&mut c.tx, &caller.actor(), "club_set.added", ("club_set", id), None, None, Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "club_set.added", ("club_set", id), 1, json!({})).await?;
    c.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

/// Change the name or the clubs of a set.
#[utoipa::path(put, path = "/v1/club-sets/{id}", operation_id = "changeClubSet", tag = "Clubs", request_body = ClubSetTerms,
    params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = ClubSet), (status = 404, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ClubSetTerms>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let Json(body) = body?;
    let name = clean(&body)?;
    let expected = change::expected_version(&headers)?;
    let mut c = begin_change!(app, caller, headers, (id, &body, expected), "changeClubSet");
    sqlx::query("SELECT 1 FROM platform.club_set WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *c.tx).await?;
    let was = one(&mut c.tx, id).await?;
    if was.version != expected {
        return Err(Error::stale());
    }
    sqlx::query("UPDATE platform.club_set SET name = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(name)
        .execute(&mut *c.tx)
        .await
        .map_err(refused)?;
    fill(&mut c.tx, id, &body.clubs).await?;
    let now = one(&mut c.tx, id).await?;
    let (before, after) = (as_told(&mut c.tx, &was).await?, as_told(&mut c.tx, &now).await?);
    audit(&mut c.tx, &caller.actor(), "club_set.changed", ("club_set", id), None, Some(before), Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "club_set.changed", ("club_set", id), now.version, json!({})).await?;
    c.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

/// Remove a set. Its clubs stay as they are.
#[utoipa::path(delete, path = "/v1/club-sets/{id}", operation_id = "removeClubSet", tag = "Clubs", params(("id" = Uuid, Path)),
    responses((status = 200), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    let mut c = begin_change!(app, caller, headers, id, "removeClubSet");
    let was = one(&mut c.tx, id).await?;
    let before = as_told(&mut c.tx, &was).await?;
    sqlx::query("DELETE FROM platform.club_set WHERE id = $1").bind(id).execute(&mut *c.tx).await?;
    audit(&mut c.tx, &caller.actor(), "club_set.removed", ("club_set", id), None, Some(before), None).await?;
    event(&mut c.tx, &caller.actor(), "club_set.removed", ("club_set", id), was.version + 1, json!({})).await?;
    c.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await
}
