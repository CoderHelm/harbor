//! Who comes in from another website: which origins are answered, which app a publishable key
//! belongs to, and which member a token belongs to. Staff never come through here.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::limits::{self, Slot};
use crate::app::App;
use crate::auth;
use crate::error::{Error, Problem, Result};
use crate::hosted::front::Address;

/// Where the caller is, on AWS. The edge writes the caller's address after anything the caller wrote, and
/// the gateway writes the edge's after that, so it is the last but one and cannot be made up.
pub fn viewer(headers: &HeaderMap) -> String {
    let all: Vec<&str> = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).map(str::trim).collect();
    all.iter().rev().nth(1).map_or_else(|| "unknown".into(), |a| a.to_string())
}

fn address(parts: &Parts) -> String {
    let known = parts.extensions.get::<Address>().map(|a| a.0.clone());
    let direct = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|a| a.0.ip().to_string());
    known.or_else(direct).unwrap_or_else(|| "unknown".into())
}

impl FromRequestParts<App> for Address {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        Ok(Address(address(parts)))
    }
}

pub fn refuse(status: u16, kind: &str, detail: impl Into<String>) -> Error {
    Error::Told(Box::new(Problem { kind: kind.into(), status, detail: detail.into(), field: None }))
}

/// The routes other websites may call. Harbor's own sign-in pages are not among them.
fn is_open(path: &str) -> bool {
    path.starts_with("/v1/public/") || path == "/v1/me" || path.starts_with("/v1/me/") || path == "/v1/oauth/token" || path == "/v1/oauth/revoke"
}

fn origin(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::ORIGIN).map(|o| o.to_str().unwrap_or("null"))
}

const EXPOSED: &str = "etag, harbor-as-of, ratelimit, ratelimit-policy, retry-after, deprecation, sunset";

/// Answers other origins, but only those an app names, and adds what every open route answers with.
pub async fn stand(State(app): State<App>, mut request: Request, next: Next) -> Response {
    if !is_open(request.uri().path()) {
        return next.run(request).await;
    }
    let from = origin(request.headers()).map(String::from);
    if let Some(from) = &from {
        let known = sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM members.app WHERE origins @> ARRAY[$1] AND ended_at IS NULL)")
            .bind(from)
            .fetch_one(&app.pool)
            .await;
        match known {
            Ok(true) => {}
            Ok(false) => return no_origin(from).into_response(),
            Err(e) => return Error::from(e).into_response(),
        }
    }
    let asks_first = request.method() == Method::OPTIONS;
    let slot = Slot::default();
    request.extensions_mut().insert(slot.clone());
    let mut response = if asks_first { StatusCode::NO_CONTENT.into_response() } else { plain(next.run(request).await).await };
    slot.write_to(&mut response);
    let headers = response.headers_mut();
    headers.append(header::VARY, HeaderValue::from_static("origin"));
    if let Some(from) = from.and_then(|f| HeaderValue::from_str(&f).ok()) {
        // The one origin that asked, never every origin, and never with cookies.
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, from);
        headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static(EXPOSED));
        if asks_first {
            headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE"));
            headers
                .insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type, idempotency-key, if-match, x-harbor-key"));
            headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
        }
    }
    response
}

impl Slot {
    fn write_to(&self, response: &mut Response) {
        let refused = response.status() == StatusCode::TOO_MANY_REQUESTS;
        self.write(response.headers_mut(), refused);
    }
}

/// A request that could not be read is told so in the same shape as every other problem.
async fn plain(response: Response) -> Response {
    let is_text = response.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/plain"));
    let status = response.status();
    if !status.is_client_error() || (!is_text && status != StatusCode::METHOD_NOT_ALLOWED) {
        return response;
    }
    let text = axum::body::to_bytes(response.into_body(), 2000).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let detail = if text.is_empty() { "This address does not answer that method.".into() } else { text.into_owned() };
    refuse(status.as_u16(), "invalid", detail).into_response()
}

fn no_origin(from: &str) -> Error {
    refuse(403, "origin_refused", format!("{from} is not an allowed origin. Add it to the app in Harbor, under Settings, Developers."))
}

/// An app, as the routes it calls need it.
#[derive(Clone, FromRow)]
pub struct Site {
    pub id: Uuid,
    pub name: String,
    pub key: String,
    pub origins: Vec<String>,
    pub redirects: Vec<String>,
    pub scopes: Vec<String>,
    pub clubs: Option<Vec<Uuid>>,
    pub may_join: bool,
}
const SITE: &str = "SELECT id, name, key, origins, redirects, scopes, clubs, may_join FROM members.app WHERE ended_at IS NULL AND";

impl Site {
    pub async fn by_key(app: &App, key: &str) -> Result<Option<Site>> {
        Ok(sqlx::query_as(crate::db::fixed(format!("{SITE} key = $1"))).bind(key).fetch_optional(&app.pool).await?)
    }

    pub async fn by_id(app: &App, id: Uuid) -> Result<Option<Site>> {
        Ok(sqlx::query_as(crate::db::fixed(format!("{SITE} id = $1"))).bind(id).fetch_optional(&app.pool).await?)
    }

    /// A browser says which site it is on. That site has to be one of this app's own.
    pub fn check_origin(&self, headers: &HeaderMap) -> Result<()> {
        match origin(headers) {
            Some(from) if !self.origins.iter().any(|o| o == from) => Err(no_origin(from)),
            _ => Ok(()),
        }
    }

    pub fn shows(&self, club: Uuid) -> Result<()> {
        if self.clubs.as_ref().is_none_or(|c| c.contains(&club)) { Ok(()) } else { Err(Error::not_found("club")) }
    }

    /// Whether the member may be sent to this address: a page of one of the app's own sites, or one of its ways back.
    pub fn may_return_to(&self, address: &str) -> bool {
        self.redirects.iter().any(|r| r == address)
            || url::Url::parse(address)
                .is_ok_and(|u| u.username().is_empty() && u.password().is_none() && self.origins.contains(&u.origin().ascii_serialization()))
    }
}

impl FromRequestParts<App> for Site {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let key = parts.headers.get("x-harbor-key").and_then(|v| v.to_str().ok());
        let key = key.ok_or_else(|| refuse(401, "key_needed", "Send the publishable key of your app in X-Harbor-Key."))?;
        let site = Site::by_key(app, key).await?.ok_or_else(|| refuse(401, "key_unknown", "This publishable key does not work. Copy it again from Harbor."))?;
        site.check_origin(&parts.headers)?;
        let slot = parts.extensions.get::<Slot>();
        limits::count(&app.pool, slot, &limits::KEY, &site.key).await?;
        limits::count(&app.pool, slot, &limits::SITE, &format!("{} {}", site.key, address(parts))).await?;
        Ok(site)
    }
}

/// An adult with a sign-in that still stands. No route for staff takes one.
pub struct Member {
    pub id: Uuid,
    pub name: String,
    pub session: Uuid,
    pub scopes: Vec<String>,
    pub site: Site,
}

impl Member {
    pub fn asks(&self, scope: &str) -> Result<()> {
        if self.scopes.iter().any(|s| s == scope) {
            return Ok(());
        }
        Err(refuse(403, "scope_needed", format!("This sign-in was not given {scope}. Ask for it when signing in.")))
    }

    pub fn actor(&self) -> Value {
        json!({ "kind": "member", "id": self.id, "name": self.name, "app_id": self.site.id })
    }

    /// Who keeps an idempotency key. The prefix keeps it apart from staff who are the same person.
    pub fn key(&self) -> String {
        format!("member:{}", self.id)
    }
}

impl FromRequestParts<App> for Member {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let token = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
        let token = token.ok_or_else(Error::signed_out)?;
        let row: Option<(Uuid, String, Uuid, Vec<String>, Uuid)> = sqlx::query_as(
            "SELECT p.id, p.first_name || ' ' || p.last_name, s.id, s.scopes, s.app_id
             FROM members.token t JOIN members.session s ON s.id = t.session_id JOIN people.person p ON p.id = s.person_id
             WHERE t.hash = $1 AND t.kind = 'access' AND t.expires_at > now() AND s.ended_at IS NULL AND s.expires_at > now() AND people.may_sign_in(p)",
        )
        .bind(auth::hash(token))
        .fetch_optional(&app.pool)
        .await?;
        let (id, name, session, scopes, site) = row.ok_or_else(Error::signed_out)?;
        let site = Site::by_id(app, site).await?.ok_or_else(Error::signed_out)?;
        site.check_origin(&parts.headers)?;
        limits::count(&app.pool, parts.extensions.get::<Slot>(), &limits::MEMBER, &id.to_string()).await?;
        sqlx::query("UPDATE members.session SET last_used_at = now() WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '5 minutes')")
            .bind(session)
            .execute(&app.pool)
            .await?;
        Ok(Member { id, name, session, scopes, site })
    }
}
