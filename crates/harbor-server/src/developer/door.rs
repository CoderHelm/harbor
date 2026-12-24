//! Who comes in from another website: which origins are answered, which app a publishable key
//! belongs to, and which member a token belongs to. Staff never come through here.

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::limits::{self, Slot};
use super::proof::{self, Own};
use crate::address::Address;
use crate::app::App;
use crate::auth;
use crate::error::{Error, Problem, Result};

pub fn refuse(status: u16, kind: &str, detail: impl Into<String>) -> Error {
    Error::Told(Box::new(Problem { kind: kind.into(), status, detail: detail.into(), field: None }))
}

/// Where Harbor says how to sign in, which any website may read before it has a key.
pub const ABOUT: &str = "/.well-known/oauth-authorization-server";

/// The routes other websites may call. Harbor's own sign-in pages are not among them.
fn is_open(path: &str) -> bool {
    path.starts_with("/v1/public/") || path == "/v1/me" || path.starts_with("/v1/me/") || path == "/v1/oauth/token" || path == "/v1/oauth/revoke"
}

fn origin(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::ORIGIN).map(|o| o.to_str().unwrap_or("null"))
}

const EXPOSED: &str = "etag, ratelimit, ratelimit-policy, retry-after, deprecation, sunset, dpop-nonce, www-authenticate";
/// How long ago a member may have signed in for what costs money or cannot be taken back.
const PROOF_LASTS: Duration = Duration::minutes(10);

/// Answers other origins, but only those an app names, and adds what every open route answers with.
pub async fn stand(State(app): State<App>, mut request: Request, next: Next) -> Response {
    if request.uri().path() == ABOUT {
        // The same for everybody, and it says nothing about anybody. A star never comes with cookies.
        let mut response = next.run(request).await;
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        return response;
    }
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
    let own = match request.headers().contains_key("dpop") {
        true => match Own::read(&app.pool).await {
            Ok(own) => Some(own),
            Err(e) => return e.into_response(),
        },
        false => None,
    };
    request.extensions_mut().extend(
        own.clone()
            .map(|own| {
                let mut with = axum::http::Extensions::new();
                with.insert(own);
                with
            })
            .unwrap_or_default(),
    );
    let slot = Slot::default();
    request.extensions_mut().insert(slot.clone());
    let mut response = if asks_first { StatusCode::NO_CONTENT.into_response() } else { plain(next.run(request).await).await };
    slot.write_to(&mut response);
    if response.status() == StatusCode::UNAUTHORIZED {
        response = challenge(response).await;
    }
    if let Some(own) = own.and_then(|own| HeaderValue::from_str(&own.nonce()).ok()) {
        response.headers_mut().insert("dpop-nonce", own);
    }
    let headers = response.headers_mut();
    headers.append(header::VARY, HeaderValue::from_static("origin"));
    if let Some(from) = from.and_then(|f| HeaderValue::from_str(&f).ok()) {
        // The one origin that asked, never every origin, and never with cookies.
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, from);
        headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static(EXPOSED));
        if asks_first {
            headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PATCH, DELETE"));
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("authorization, content-type, dpop, idempotency-key, if-match, x-harbor-key"),
            );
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

/// Says how to come back, as RFC 6750 and RFC 9449 ask.
async fn challenge(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 10_000).await.unwrap_or_default();
    let kind = serde_json::from_slice::<Value>(&bytes).ok().and_then(|b| b["type"].as_str().map(String::from)).unwrap_or_default();
    let error = match kind.as_str() {
        "use_dpop_nonce" | "invalid_dpop_proof" => format!(", error=\"{kind}\""),
        "signed_out" => ", error=\"invalid_token\"".into(),
        _ => String::new(),
    };
    if let Ok(value) = HeaderValue::from_str(&format!("DPoP algs=\"{}\"{error}", proof::ALGORITHM)) {
        parts.headers.insert(header::WWW_AUTHENTICATE, value);
    }
    Response::from_parts(parts, bytes.into())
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
    /// The company that runs it, when that is not the club.
    pub run_by: Option<String>,
    pub needs_key: bool,
    /// Whether it has a server that keeps a secret.
    pub has_secret: bool,
}
const SITE: &str = "SELECT id, name, key, origins, redirects, scopes, clubs, may_join, run_by, needs_key, secret_hash IS NOT NULL AS has_secret FROM members.app WHERE ended_at IS NULL AND";

impl Site {
    pub async fn by_key(app: &App, key: &str) -> Result<Option<Site>> {
        Ok(sqlx::query_as(crate::db::fixed(format!("{SITE} key = $1"))).bind(key).fetch_optional(&app.pool).await?)
    }

    pub async fn by_id(app: &App, id: Uuid) -> Result<Option<Site>> {
        Ok(sqlx::query_as(crate::db::fixed(format!("{SITE} id = $1"))).bind(id).fetch_optional(&app.pool).await?)
    }

    pub async fn with(db: &mut PgConnection, id: Uuid) -> Result<Option<Site>> {
        Ok(sqlx::query_as(crate::db::fixed(format!("{SITE} id = $1"))).bind(id).fetch_optional(db).await?)
    }

    /// The app as it is now, and as it stays until this transaction is over.
    pub async fn held(db: &mut PgConnection, id: Uuid) -> Result<Option<Site>> {
        // The lock may have waited for a change, so it is read again after it.
        sqlx::query("SELECT 1 FROM members.app WHERE id = $1 FOR SHARE").bind(id).execute(&mut *db).await?;
        Self::with(db, id).await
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

    /// The clubs it is for, as a query or another module takes them. None is every club.
    pub fn at(&self) -> Option<&[Uuid]> {
        self.clubs.as_deref()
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
        let key = key.ok_or_else(|| refuse(401, "site_key_needed", "Send the publishable key of your app in X-Harbor-Key."))?;
        let site = Site::by_key(app, key).await?.ok_or_else(|| refuse(401, "key_unknown", "This publishable key does not work. Copy it again from Harbor."))?;
        site.check_origin(&parts.headers)?;
        let slot = parts.extensions.get::<Slot>();
        limits::count(&app.pool, slot, &limits::KEY, &site.key).await?;
        limits::count(&app.pool, slot, &limits::SITE, &format!("{} {}", site.key, Address::of(parts).counted())).await?;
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
    pub proved_at: DateTime<Utc>,
}

impl Member {
    pub fn asks(&self, scope: &str) -> Result<()> {
        if self.scopes.iter().any(|s| s == scope) {
            return Ok(());
        }
        Err(refuse(403, "scope_needed", format!("This sign-in was not given {scope}. Ask for it when signing in.")))
    }

    /// For what costs money, changes a membership or says who acts for whom: signed in a moment ago, and
    /// no other email that nobody has signed in with yet.
    pub async fn sure(&self, app: &App) -> Result<()> {
        if self.proved_at < Utc::now() - PROOF_LASTS {
            return Err(Error::because(403, "prove_again", "Sign in once more to do this. It keeps somebody who has your phone from doing it."));
        }
        let waits: bool = sqlx::query_scalar("SELECT members.email_waits($1)").bind(self.id).fetch_one(&app.pool).await?;
        if waits {
            return Err(Error::because(403, "email_unproven", "The club has a new email for you. Sign in with that one first."));
        }
        let strong: bool = sqlx::query_scalar("SELECT members.strong(person_id, email, ways) FROM members.session WHERE id = $1")
            .bind(self.session)
            .fetch_one(&app.pool)
            .await?;
        if !strong {
            return Err(Error::because(
                403,
                "prove_better",
                "Sign in with your passkey, your password or a code by email to do this. When others share your email, a code is not enough.",
            ));
        }
        Ok(())
    }

    pub fn actor(&self) -> Value {
        json!({ "kind": "member", "id": self.id, "name": self.name, "app_id": self.site.id })
    }

    /// Who keeps an idempotency key. The prefix keeps it apart from staff who are the same person, and the app keeps
    /// what one app was told from another.
    pub fn key(&self) -> String {
        format!("member:{}:{}", self.id, self.site.id)
    }
}

/// Who a token is for: the person, the name, the sign-in, what it may be used for, the app, when they last proved who
/// they are, and the key it is tied to.
type Holder = (Uuid, String, Uuid, Vec<String>, Uuid, DateTime<Utc>, Option<String>);

impl FromRequestParts<App> for Member {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let sent = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.split_once(' '));
        let (scheme, token) = sent.ok_or_else(Error::signed_out)?;
        let tied = scheme.eq_ignore_ascii_case("dpop");
        if !tied && !scheme.eq_ignore_ascii_case("bearer") {
            return Err(Error::signed_out());
        }
        let row: Option<Holder> = sqlx::query_as(
            "SELECT p.id, p.first_name || ' ' || p.last_name, s.id, s.scopes, s.app_id, s.proved_at, s.key_print
             FROM members.token t JOIN members.session s ON s.id = t.session_id JOIN people.person p ON p.id = s.person_id
             WHERE t.hash = $1 AND t.kind = 'access' AND t.expires_at > now() AND s.ended_at IS NULL AND s.expires_at > now() AND people.may_sign_in(p)",
        )
        .bind(auth::hash(token))
        .fetch_optional(&app.pool)
        .await?;
        let (id, name, session, scopes, site, proved_at, print) = row.ok_or_else(Error::signed_out)?;
        // A token that is tied to a key is never taken without it, however it is sent.
        match print {
            None if !tied => {}
            Some(print) if tied => {
                let own = match parts.extensions.get::<Own>() {
                    Some(own) => own.clone(),
                    None => return Err(proof::bad("there is none")),
                };
                let proof = proof::check(&app.pool, &own, &parts.headers, parts.method.as_str(), parts.uri.path(), Some(token)).await?;
                if proof.is_none_or(|p| p.print != print) {
                    return Err(proof::bad("it was made with another key"));
                }
            }
            _ => return Err(Error::signed_out()),
        }
        let site = Site::by_id(app, site).await?.ok_or_else(Error::signed_out)?;
        site.check_origin(&parts.headers)?;
        limits::count(&app.pool, parts.extensions.get::<Slot>(), &limits::MEMBER, &id.to_string()).await?;
        sqlx::query("UPDATE members.session SET last_used_at = now() WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '5 minutes')")
            .bind(session)
            .execute(&app.pool)
            .await?;
        Ok(Member { id, name, session, scopes, site, proved_at })
    }
}
