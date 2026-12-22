//! Who is calling, and what they may do.

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, http};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::error::{Error, Problem, Result};

/// Everything a role or a key can be allowed to do.
pub const PERMISSIONS: &[&str] = &[
    "people.read",
    "people.write",
    "imports.run",
    "imports.deliver",
    "export.read",
    "audit.read",
    "staff.manage",
    "settings.manage",
    "content.read",
    "content.write",
    "content.publish",
    "memberships.read",
    "memberships.write",
    "billing.read",
    "billing.write",
    "billing.refund",
    "schedule.read",
    "schedule.write",
    "bookings.write",
    "desk.use",
    "access.manage",
    "documents.read",
    "documents.write",
    "messages.send",
    "webhooks.manage",
];
const SESSION_HOURS: i64 = 12;
/// A header another site's page cannot send, asked for on every change made with a session.
pub const SAME_SITE_HEADER: &str = "x-harbor-request";

#[derive(Debug, Clone)]
pub enum Caller {
    Staff { id: Uuid, name: String, email: String },
    Key { id: Uuid, name: String, permissions: Vec<String> },
}

impl Caller {
    pub fn need(&self, permission: &str) -> Result<()> {
        match self {
            Caller::Staff { .. } => Ok(()),
            Caller::Key { permissions, .. } if permissions.iter().any(|p| p == permission) => Ok(()),
            Caller::Key { .. } => Err(Error::forbidden(format!("This key does not have the permission {permission}."))),
        }
    }

    /// The same, for something that belongs to one club.
    pub fn need_at(&self, permission: &str, _club: Uuid) -> Result<()> {
        self.need(permission)
    }

    /// The clubs this caller may do it in. None is every club.
    pub fn clubs(&self, permission: &str) -> Result<Option<Vec<Uuid>>> {
        self.need(permission)?;
        Ok(None)
    }

    pub fn actor(&self) -> Value {
        match self {
            Caller::Staff { id, name, .. } => json!({ "kind": "staff", "id": id, "name": name }),
            Caller::Key { id, name, .. } => json!({ "kind": "key", "id": id, "name": name }),
        }
    }

    pub fn id(&self) -> Uuid {
        match self {
            Caller::Staff { id, .. } | Caller::Key { id, .. } => *id,
        }
    }
}

pub fn secret() -> String {
    let bytes: [u8; 32] = rand::random();
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

fn cookie_name(secure: bool) -> &'static str {
    // The prefix makes a browser refuse the cookie unless it is secure and for this host only.
    if secure { "__Host-harbor" } else { "harbor" }
}

fn session_cookie(headers: &HeaderMap, secure: bool) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(name, _)| *name == cookie_name(secure))
        .map(|(_, value)| value.to_string())
}

pub async fn identify(app: &App, method: &Method, headers: &HeaderMap) -> Result<Caller> {
    if let Some(key) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        let row: Option<(Uuid, String, Vec<String>)> = sqlx::query_as(
            "SELECT id, name, permissions FROM platform.api_key
             WHERE key_hash = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(hash(key))
        .fetch_optional(&app.pool)
        .await?;
        let (id, name, permissions) = row.ok_or_else(Error::signed_out)?;
        return Ok(Caller::Key { id, name, permissions });
    }
    let token = session_cookie(headers, app.secure_cookie).ok_or_else(Error::signed_out)?;
    if !method.is_safe() && !headers.contains_key(SAME_SITE_HEADER) {
        return Err(Error::forbidden("Changes made with a session need the X-Harbor-Request header."));
    }
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT u.id, u.name, u.email FROM platform.staff_session s JOIN platform.staff_user u ON u.id = s.staff_user_id
         WHERE s.token_hash = $1 AND s.ended_at IS NULL AND s.expires_at > now() AND u.disabled_at IS NULL",
    )
    .bind(hash(&token))
    .fetch_optional(&app.pool)
    .await?;
    let (id, name, email) = row.ok_or_else(Error::signed_out)?;
    Ok(Caller::Staff { id, name, email })
}

impl FromRequestParts<App> for Caller {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        identify(app, &parts.method, &parts.headers).await
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Session {
    pub name: String,
    pub email: String,
}

/// How this install signs staff in.
#[derive(Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SignInOptions {
    /// The sign-in page of the staff directory. Empty when links are used.
    pub authorize_url: Option<String>,
    pub token_url: Option<String>,
    pub sign_out_url: Option<String>,
    pub client_id: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct LinkSignIn {
    /// The code from the link.
    pub token: String,
}

#[utoipa::path(get, path = "/v1/session/options", operation_id = "signInOptions", tag = "Session", responses((status = 200, body = SignInOptions)))]
pub async fn options(State(app): State<App>) -> Json<SignInOptions> {
    Json((*app.sign_in).clone())
}

/// Sign in with a link that works once.
#[utoipa::path(post, path = "/v1/session", operation_id = "signInWithLink", tag = "Session", request_body = LinkSignIn,
    responses((status = 200, body = Session), (status = 401, body = Problem)))]
pub async fn sign_in(State(app): State<App>, Json(body): Json<LinkSignIn>) -> Result<Response> {
    let staff: Option<(Uuid,)> = sqlx::query_as(
        "UPDATE platform.sign_in_link SET used_at = now()
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() RETURNING staff_user_id",
    )
    .bind(hash(&body.token))
    .fetch_optional(&app.pool)
    .await?;
    let Some((staff,)) = staff else {
        return Err(Error::Told(Box::new(Problem {
            kind: "link_used".into(),
            status: 401,
            detail: "This link was already used or has expired. Ask for a new one.".into(),
            field: None,
        })));
    };
    start(&app, staff).await
}

/// Starts a session for a staff member whose identity has been proven.
pub async fn start(app: &App, staff: Uuid) -> Result<Response> {
    let token = secret();
    let mut tx = app.pool.begin().await?;
    let row: Option<(String, String)> =
        sqlx::query_as("UPDATE platform.staff_user SET last_sign_in_at = now() WHERE id = $1 AND disabled_at IS NULL RETURNING name, email")
            .bind(staff)
            .fetch_optional(&mut *tx)
            .await?;
    let (name, email) = row.ok_or_else(Error::signed_out)?;
    sqlx::query("DELETE FROM platform.staff_session WHERE expires_at < now() - interval '7 days'").execute(&mut *tx).await?;
    sqlx::query("INSERT INTO platform.staff_session (token_hash, staff_user_id, expires_at) VALUES ($1, $2, $3)")
        .bind(hash(&token))
        .bind(staff)
        .bind(Utc::now() + Duration::hours(SESSION_HOURS))
        .execute(&mut *tx)
        .await?;
    let actor = json!({ "kind": "staff", "id": staff, "name": name });
    crate::change::audit(&mut tx, &actor, "session.started", ("staff_user", staff), None, None, None).await?;
    tx.commit().await?;
    Ok((StatusCode::OK, [(header::SET_COOKIE, cookie(app, &token, SESSION_HOURS * 3600)?)], Json(Session { name, email })).into_response())
}

fn cookie(app: &App, token: &str, seconds: i64) -> Result<HeaderValue> {
    let secure = if app.secure_cookie { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}", cookie_name(app.secure_cookie)))
        .map_err(|e| Error::Broken(e.into()))
}

#[utoipa::path(get, path = "/v1/session", operation_id = "readSession", tag = "Session", responses((status = 200, body = Session), (status = 401, body = Problem)))]
pub async fn current(caller: Caller) -> Result<Json<Session>> {
    match caller {
        Caller::Staff { name, email, .. } => Ok(Json(Session { name, email })),
        Caller::Key { name, .. } => Ok(Json(Session { name, email: String::new() })),
    }
}

#[utoipa::path(delete, path = "/v1/session", operation_id = "signOut", tag = "Session", responses((status = 204)))]
pub async fn sign_out(State(app): State<App>, headers: http::HeaderMap, _caller: Caller) -> Result<Response> {
    if let Some(token) = session_cookie(&headers, app.secure_cookie) {
        sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE token_hash = $1").bind(hash(&token)).execute(&app.pool).await?;
    }
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie(&app, "", 0)?)]).into_response())
}

/// The staff member with this email, made if there is none.
pub async fn ensure_staff(pool: &PgPool, email: &str, name: &str) -> Result<Uuid> {
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO platform.staff_user (id, email, name) VALUES ($1, $2, $3)
         ON CONFLICT (lower(email)) DO UPDATE SET updated_at = now() RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(email.trim())
    .bind(name)
    .fetch_one(pool)
    .await?;
    Ok(id)
}

/// Makes a link code that signs this person in once.
pub async fn sign_in_link(pool: &PgPool, email: &str, name: &str) -> Result<(String, DateTime<Utc>)> {
    let staff = ensure_staff(pool, email, name).await?;
    let token = secret();
    let expires = Utc::now() + Duration::minutes(15);
    sqlx::query("INSERT INTO platform.sign_in_link (token_hash, staff_user_id, expires_at) VALUES ($1, $2, $3)")
        .bind(hash(&token))
        .bind(staff)
        .bind(expires)
        .execute(pool)
        .await?;
    Ok((token, expires))
}

pub async fn create_key(pool: &PgPool, name: &str, permissions: &[String]) -> Result<String> {
    if let Some(bad) = permissions.iter().find(|p| !PERMISSIONS.contains(&p.as_str())) {
        return Err(Error::invalid("permissions", format!("{bad} is not a permission. Use any of {}.", PERMISSIONS.join(", "))));
    }
    let key = format!("hbr_{}", secret());
    sqlx::query("INSERT INTO platform.api_key (id, name, key_prefix, key_hash, permissions) VALUES ($1, $2, $3, $4, $5)")
        .bind(Uuid::now_v7())
        .bind(name)
        .bind(&key[..8])
        .bind(hash(&key))
        .bind(permissions)
        .execute(pool)
        .await?;
    Ok(key)
}

/// Who the staff directory says is calling. Only the code in front of the API that
/// has checked a signed token may put this on a request. It is never read from a header.
#[derive(Clone, Debug)]
pub struct Verified {
    pub email: String,
    pub name: String,
}

/// Sign in with a token from the staff directory.
#[utoipa::path(post, path = "/v1/session/directory", operation_id = "signInWithDirectory", tag = "Session",
    responses((status = 200, body = Session), (status = 401, body = Problem)))]
pub async fn sign_in_with_directory(State(app): State<App>, who: Option<axum::Extension<Verified>>) -> Result<Response> {
    let axum::Extension(who) = who.ok_or_else(Error::signed_out)?;
    let name = if who.name.trim().is_empty() { &who.email } else { &who.name };
    let staff = ensure_staff(&app.pool, &who.email, name).await?;
    start(&app, staff).await
}
