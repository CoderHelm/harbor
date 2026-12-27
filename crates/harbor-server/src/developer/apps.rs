//! The websites and apps a club lets in, for staff to look after.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use url::Url;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{self, Answer, Begin, audit, event, expected_version};
use crate::error::{Error, Problem, Result, Sent};

/// What an app may ask a member for, and how that reads on the sign-in page.
pub const SCOPES: &[(&str, &str)] = &[
    ("profile", "Your name, contact details and children"),
    ("bookings", "Your bookings, and booking for you"),
    ("membership", "Your membership, and changes to it"),
    ("documents", "Documents you still have to sign"),
    ("billing", "Your balance and receipts"),
];

/// A website or phone app the club lets in.
#[derive(Serialize, FromRow, ToSchema)]
pub struct RegisteredApp {
    pub id: Uuid,
    pub name: String,
    /// The publishable key, which is also the `client_id` for signing members in. It is not a secret.
    #[schema(example = "hbp_Zk3v9Jq0cYw1")]
    pub key: String,
    /// The sites that may use the key from a browser.
    pub origins: Vec<String>,
    /// Where members come back to after signing in.
    pub redirects: Vec<String>,
    /// What it may ask members for.
    pub scopes: Vec<String>,
    /// The clubs it shows. Null is every club.
    pub clubs: Option<Vec<Uuid>>,
    /// Whether somebody new can join through it.
    pub may_join: bool,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    /// Members signed in through it now.
    pub signed_in: i64,
    /// Those of them whose sign-in is not tied to their device, so a copy of it works elsewhere.
    pub not_tied: i64,
}
const ROW: &str = "SELECT a.id, a.name, a.key, a.origins, a.redirects, a.scopes, a.clubs, a.may_join, a.version, a.created_at,
    (SELECT count(*) FROM members.live_sign_in l WHERE l.app_id = a.id) AS signed_in,
    (SELECT count(*) FROM members.live_sign_in l WHERE l.app_id = a.id AND l.key_point IS NULL) AS not_tied
  FROM members.app a WHERE a.ended_at IS NULL";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<RegisteredApp> {
    sqlx::query_as(crate::db::fixed(format!("{ROW} AND a.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("app"))
}

/// The websites and apps that may use Harbor.
#[utoipa::path(get, path = "/v1/apps", operation_id = "listApps", tag = "Developers", responses((status = 200, body = [RegisteredApp])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<RegisteredApp>>> {
    caller.need("settings.manage")?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY lower(a.name), a.id"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AppFields {
    #[schema(example = "Tidewater website")]
    pub name: String,
    /// Each site's scheme, host and port, with nothing after them.
    #[schema(example = json!(["https://www.example.com"]))]
    #[serde(default)]
    pub origins: Vec<String>,
    /// Compared letter by letter with what the app sends.
    #[schema(example = json!(["https://www.example.com/account"]))]
    #[serde(default)]
    pub redirects: Vec<String>,
    /// Any of `profile`, `bookings`, `membership`, `documents`, `billing`.
    #[schema(example = json!(["profile", "bookings"]))]
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Leave out for every club.
    pub clubs: Option<Vec<Uuid>>,
    #[serde(default)]
    pub may_join: bool,
}

/// This machine, where plain http is safe.
fn is_here(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// An origin exactly as a browser sends it.
fn origin(text: &str) -> Result<String> {
    let bad = |why: &str| Error::invalid("origins", format!("{text}: {why}"));
    if text.contains('*') {
        return Err(bad("name each site. A star is not allowed."));
    }
    let url = Url::parse(text).map_err(|_| bad("write it like https://www.example.com."))?;
    if url.scheme() != "https" && !(url.scheme() == "http" && is_here(&url)) {
        return Err(bad("it has to start with https."));
    }
    let exact = url.origin().ascii_serialization();
    if text.trim_end_matches('/') != exact {
        return Err(bad(&format!("leave out everything after the host. Write {exact}.")));
    }
    Ok(exact)
}

/// An address members come back to: https, this machine, or a phone app's own scheme.
fn redirect(text: &str) -> Result<String> {
    let bad = |why: &str| Error::invalid("redirects", format!("{text}: {why}"));
    let url = Url::parse(text).map_err(|_| bad("write the whole address, like https://www.example.com/account."))?;
    if url.fragment().is_some() || text.contains('*') {
        return Err(bad("an address with # or * cannot be used."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("leave out the name and password."));
    }
    match url.scheme() {
        "https" => {}
        "http" if is_here(&url) => {}
        "http" => return Err(bad("it has to start with https.")),
        // A scheme named after a domain, as RFC 8252 asks, so no other app can guess to take it.
        own if own.contains('.') => {}
        _ => return Err(bad("a phone app's address has to start with its own domain turned round, like com.example.app:/account.")),
    }
    Ok(text.to_string())
}

async fn checked(db: &mut PgConnection, body: AppFields) -> Result<AppFields> {
    let name = body.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(Error::invalid("name", "Give it a name of up to 100 characters. Members see it when they sign in."));
    }
    if body.origins.len() > 50 || body.redirects.len() > 50 {
        return Err(Error::invalid("origins", "Use up to 50 of each."));
    }
    let mut origins = body.origins.iter().map(|o| origin(o.trim())).collect::<Result<Vec<_>>>()?;
    let mut redirects = body.redirects.iter().map(|r| redirect(r.trim())).collect::<Result<Vec<_>>>()?;
    origins.sort();
    origins.dedup();
    redirects.sort();
    redirects.dedup();
    if let Some(bad) = body.scopes.iter().find(|s| !SCOPES.iter().any(|k| k.0 == s.as_str())) {
        return Err(Error::invalid("scopes", format!("{bad} is not something an app can ask for.")));
    }
    if body.may_join && !(body.scopes.iter().any(|s| s == "membership") && body.scopes.iter().any(|s| s == "profile")) {
        return Err(Error::invalid("scopes", "To let people join, it has to ask for profile and membership."));
    }
    let scopes = SCOPES.iter().filter(|k| body.scopes.iter().any(|s| s == k.0)).map(|k| k.0.to_string()).collect();
    if let Some(clubs) = &body.clubs {
        let known: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.club WHERE id = ANY($1)").bind(clubs).fetch_one(db).await?;
        if clubs.is_empty() || known != clubs.len() as i64 {
            return Err(Error::invalid("clubs", "Choose at least one club, or every club."));
        }
    }
    Ok(AppFields { name, origins, redirects, scopes, clubs: body.clubs, may_join: body.may_join })
}

/// Let a website or app in. The answer has its publishable key. Once Harbor's own address is saved, a new app has to tie
/// every sign-in to the device. See `changeAppProof` for one that cannot.
#[utoipa::path(post, path = "/v1/apps", operation_id = "addApp", tag = "Developers", request_body = AppFields,
    responses((status = 201, body = RegisteredApp), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<AppFields>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/apps").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let body = checked(tx, body).await?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    let needs_key: bool = sqlx::query_scalar(
        "INSERT INTO members.app (id, name, key, origins, redirects, scopes, clubs, may_join, made_by, needs_key)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, s.address IS NOT NULL FROM members.setting s RETURNING needs_key",
    )
    .bind(id)
    .bind(&body.name)
    .bind(format!("hbp_{}", &auth::secret()[..24]))
    .bind(&body.origins)
    .bind(&body.redirects)
    .bind(&body.scopes)
    .bind(&body.clubs)
    .bind(body.may_join)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await?;
    let mut after = serde_json::to_value(&body)?;
    after["needs_key"] = json!(needs_key);
    audit(tx, &actor, "app.added", ("app", id), None, None, Some(after)).await?;
    event(tx, &actor, "app.added", ("app", id), 1, json!({})).await?;
    let made = one(tx, id).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

/// Change an app. Send every field. Taking something away from what it may ask for also takes it from members signed in now.
#[utoipa::path(put, path = "/v1/apps/{id}", operation_id = "changeApp", tag = "Developers", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AppFields,
    responses((status = 200, body = RegisteredApp), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AppFields>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/apps/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM members.app WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let before = one(tx, id).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    let body = checked(tx, body).await?;
    sqlx::query(
        "UPDATE members.app SET name = $2, origins = $3, redirects = $4, scopes = $5, clubs = $6, may_join = $7, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.origins)
    .bind(&body.redirects)
    .bind(&body.scopes)
    .bind(&body.clubs)
    .bind(body.may_join)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE members.session SET scopes = ARRAY(SELECT s FROM unnest(scopes) s WHERE s = ANY($2)) WHERE app_id = $1 AND ended_at IS NULL")
        .bind(id)
        .bind(&body.scopes)
        .execute(&mut **tx)
        .await?;
    let (after, actor) = (one(tx, id).await?, caller.actor());
    audit(tx, &actor, "app.changed", ("app", id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&after)?)).await?;
    event(tx, &actor, "app.changed", ("app", id), after.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// Switch an app off for good. Its key stops working and every member signed in through it is signed out.
#[utoipa::path(delete, path = "/v1/apps/{id}", operation_id = "endApp", tag = "Developers", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let mut change = match change::begin(&app, &caller, &headers, &id, "DELETE /v1/apps").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let was = one(tx, id).await?;
    let ended =
        sqlx::query("UPDATE members.app SET ended_at = now(), version = version + 1 WHERE id = $1 AND ended_at IS NULL").bind(id).execute(&mut **tx).await?;
    if ended.rows_affected() == 0 {
        return Err(Error::not_found("app"));
    }
    let signed_out = sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'app_ended' WHERE app_id = $1 AND ended_at IS NULL")
        .bind(id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    let actor = caller.actor();
    audit(tx, &actor, "app.ended", ("app", id), None, Some(json!({ "name": was.name })), Some(json!({ "count": signed_out }))).await?;
    event(tx, &actor, "app.ended", ("app", id), was.version + 1, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &())?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_exact_and_safe() {
        for good in ["https://www.example.com", "https://example.com:8443", "http://localhost:5173", "http://127.0.0.1:4620"] {
            assert_eq!(origin(good).unwrap(), good);
        }
        for bad in [
            "*",
            "https://*.example.com",
            "http://example.com",
            "https://example.com/shop",
            "https://EXAMPLE.com",
            "example.com",
            "null",
            "file:///x",
            "https://a@example.com",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
        for good in ["https://example.com/account?x=1", "http://127.0.0.1:4620/", "com.example.app:/account"] {
            assert_eq!(redirect(good).unwrap(), good);
        }
        for bad in [
            "http://example.com/",
            "https://example.com/#x",
            "https://*.example.com/",
            "javascript:alert(1)",
            "data:text/html,x",
            "myapp:/x",
            "https://a:b@example.com/",
            "/account",
        ] {
            assert!(redirect(bad).is_err(), "{bad}");
        }
    }
}
