//! Keys other programs use.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{self, Answer, Begin, Secret, audit, event};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ApiKey {
    pub id: Uuid,
    pub name: String,
    /// How the key begins, to tell it from others.
    pub key_prefix: String,
    pub permissions: Vec<String>,
    /// Null is every club.
    pub clubs: Option<Vec<Uuid>>,
    #[schema(value_type = Option<Object>)]
    pub made_by: Option<Value>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// When a copy of everything was last fetched with it.
    pub last_copy_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct MadeKey {
    #[serde(flatten)]
    pub about: ApiKey,
    /// The key itself, only in the first answer. Harbor does not keep it.
    pub key: Option<Secret>,
}

const ROW: &str =
    "SELECT id, name, key_prefix, permissions, clubs, made_by, created_at, expires_at, last_used_at, last_copy_at, revoked_at FROM platform.api_key";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<ApiKey> {
    sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE id = $1 FOR UPDATE"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("key"))
}

#[utoipa::path(get, path = "/v1/keys", operation_id = "listKeys", tag = "Administration", responses((status = 200, body = [ApiKey])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ApiKey>>> {
    caller.need("settings.manage")?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY revoked_at IS NOT NULL, created_at DESC, id"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, ToSchema)]
pub struct KeyPermission {
    pub name: String,
    /// Give it only to a program that needs it.
    pub sensitive: bool,
    /// A key with it needs a last day, at most one year ahead.
    pub needs_last_day: bool,
    /// What a key needs as well to see what it changes. Nothing adds it.
    pub seen_with: Vec<String>,
}

/// What a key can be given. What is missing here is only for people.
#[utoipa::path(get, path = "/v1/keys/permissions", operation_id = "listKeyPermissions", tag = "Administration", responses((status = 200, body = [KeyPermission])))]
pub async fn permissions(caller: Caller) -> Result<Json<Vec<KeyPermission>>> {
    caller.need("settings.manage")?;
    let for_keys = auth::PERMISSIONS.iter().filter(|p| !auth::NEVER_FOR_A_KEY.contains(p));
    Ok(Json(
        for_keys
            .map(|p| KeyPermission {
                name: p.to_string(),
                sensitive: auth::SENSITIVE.contains(p),
                needs_last_day: auth::needs_a_last_day(p),
                seen_with: auth::key_seen_with(p).iter().map(|r| r.to_string()).collect(),
            })
            .collect(),
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewKey {
    /// What it is for.
    pub name: String,
    /// Not `memberships.sell`, `memberships.write`, `memberships.except`, `billing.refund`, `schedule.own` or `schedule.away`, which are for people.
    pub permissions: Vec<String>,
    /// Left out for every club.
    pub clubs: Option<Vec<Uuid>>,
    /// Left out for a key that does not expire. A key that can change something or see something sensitive needs it, at most one year ahead.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Make a key. It is in this answer and nowhere else.
#[utoipa::path(post, path = "/v1/keys", operation_id = "makeKey", tag = "Administration", request_body = NewKey,
    responses((status = 201, body = MadeKey), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn make(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewKey>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(Error::invalid("name", "Say what the key is for, in up to 100 characters."));
    }
    if body.permissions.is_empty() {
        return Err(Error::invalid("permissions", "Choose at least one thing the key can do."));
    }
    if body.expires_at.is_some_and(|e| e <= Utc::now()) {
        return Err(Error::invalid("expires_at", "Choose a day in the future."));
    }
    auth::fit_for_a_key(&body.permissions, body.expires_at)?;
    caller.may_give(false, &body.permissions, body.clubs.as_deref())?;
    // Nobody stands behind a key to say why it looked.
    if body.permissions.iter().any(|p| p == "health.read") && caller.may_give(true, &[], None).is_err() {
        return Err(Error::forbidden("Only someone who may do everything can make a key that reads about health."));
    }
    let mut c = match change::begin(&app, &caller, &headers, &body, "makeKey").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let (id, key) =
        auth::make_key(&mut c.tx, name, &body.permissions, body.clubs.as_deref(), body.expires_at, &caller.actor()).await.map_err(|e| match &e {
            Error::Broken(b) if b.downcast_ref::<sqlx::Error>().and_then(|e| e.as_database_error()).is_some_and(|d| d.is_check_violation()) => {
                Error::invalid("clubs", "Choose at least one club, or every club.")
            }
            _ => e,
        })?;
    let after = json!({ "name": name, "permissions": body.permissions, "clubs": body.clubs, "expires_at": body.expires_at });
    audit(&mut c.tx, &caller.actor(), "key.made", ("api_key", id), None, None, Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "key.made", ("api_key", id), 1, json!({})).await?;
    let made = MadeKey { about: one(&mut c.tx, id).await?, key: Some(Secret(key)) };
    let answer = Answer::unversioned(StatusCode::CREATED, &made)?;
    c.finish(&app, answer).await
}

/// Stop a key from working, at once and for good.
#[utoipa::path(delete, path = "/v1/keys/{id}", operation_id = "revokeKey", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200, body = ApiKey), (status = 404, body = Problem)))]
pub async fn revoke(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    let mut c = match change::begin(&app, &caller, &headers, &id, "revokeKey").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = one(&mut c.tx, id).await?;
    if was.revoked_at.is_none() {
        sqlx::query("UPDATE platform.api_key SET revoked_at = now() WHERE id = $1").bind(id).execute(&mut *c.tx).await?;
        audit(&mut c.tx, &caller.actor(), "key.revoked", ("api_key", id), None, None, Some(json!({ "name": was.name }))).await?;
        event(&mut c.tx, &caller.actor(), "key.revoked", ("api_key", id), 2, json!({})).await?;
    }
    let now = one(&mut c.tx, id).await?;
    let answer = Answer::unversioned(StatusCode::OK, &now)?;
    c.finish(&app, answer).await
}
