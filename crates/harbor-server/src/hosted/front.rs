//! What stands in front of Harbor when it runs as the demo. It gives each visitor a copy of
//! their own and hands every request to the copy its cookie opens.
//!
//! None of this is in the program's path on an install that is not a demo.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{MatchedPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::OnceCell;
use tower::ServiceExt;

use super::{Limits, Place, Places, ROLES, Staff, ask_keeper, member};
use crate::address::Address;
use crate::app::{App, NOBODYS, dress, on, routes};
use crate::auth::{self, Cookie, SAME_SITE_HEADER};
use crate::developer::door::Invented;
use crate::error::{Error, Result};
use crate::{connectors, db, demo, demo_desk, signin, web};

/// How long the first request waits for a sleeping database before it says so.
const PATIENCE: Duration = Duration::from_secs(3);

pub struct Demo {
    main: App,
    places: Places,
    routes: Router<App>,
    outside: Router,
    limits: Limits,
    sound: OnceCell<()>,
    ready: crate::ready::Last,
}

impl Demo {
    pub fn new(main: App, limits: Limits, connections: u32, open: usize) -> Arc<Self> {
        if let Err(e) = connectors::add_the_pretend_one() {
            tracing::error!(error = %e, "the invented app is not in the list");
        }
        let places = Places::new(main.clone(), connections, open);
        Arc::new(Self { outside: outside(main.clone()), main, places, routes: routes(), limits, sound: OnceCell::new(), ready: Default::default() })
    }

    /// Nothing is served from a database that holds a real club.
    async fn sound(&self) -> Result<()> {
        self.sound.get_or_try_init(|| demo::only_invented(&self.main.pool)).await.copied()
    }

    /// The copy this caller's cookie opens.
    async fn find(&self, headers: &HeaderMap) -> Result<Option<Place>> {
        let Some(secret) = cookie_named(headers, self.cookie()) else { return Ok(None) };
        self.sound().await?;
        self.places.find(&secret).await
    }

    fn cookie(&self) -> &'static str {
        if self.main.secure_cookie { "__Host-harbor-visit" } else { "harbor-visit" }
    }

    /// Harbor for the place a job file is for. None when its time was up.
    pub async fn of_job(&self, key: &str) -> Result<Option<App>> {
        self.sound().await?;
        Ok(self.places.of_job(key).await?.map(|p| self.places.app(p)))
    }
}

async fn ready(State(demo): State<Arc<Demo>>) -> Response {
    crate::ready::answer(&demo.main.pool, &demo.ready).await
}

pub fn router(demo: Arc<Demo>) -> Router {
    let calls = demo.main.may_call.clone();
    let own = Router::new()
        .route("/v1/demo", get(read).post(start))
        .route("/v1/demo/staff", post(switch))
        .route("/v1/demo/old-system.zip", get(old_system))
        .route("/v1/demo/member", post(as_member))
        .route("/v1/demo/pictures/{word}", get(member::picture))
        // Without a look at the database, so that asking does not wake it.
        .route("/v1/health", get(|| async { Json(json!({ "version": crate::version() })) }))
        // This one does look, once in a few seconds. A check from outside each minute keeps a sleeping database awake.
        .route("/v1/ready", get(ready))
        .fallback(pass_on)
        .with_state(demo);
    dress(own, &calls)
}

pub(super) fn cookie_named(headers: &HeaderMap, name: &str) -> Option<String> {
    let all = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
    all.filter_map(|c| c.trim().split_once('=')).find(|c| c.0 == name).map(|c| c.1.to_string())
}

/// Who comes in, what they may do, how messages leave, how long papers are kept and which release
/// runs can be looked at and never changed. So can the steps of setting Harbor up.
/// The database of each copy refuses it as well.
fn is_off(method: &Method, path: &str) -> bool {
    let area = path.strip_prefix("/v1/").and_then(|p| p.split('/').next()).unwrap_or_default();
    !method.is_safe()
        && (matches!(area, "staff" | "roles" | "regions" | "keys" | "sign-in" | "help" | "updates" | "setup")
            || matches!(area, "message-adapters" | "message-setup" | "message-rules" | "document-keeping" | "document-rules")
            || area == "people" && (path.contains("/hold") || path.contains("/papers/forget"))
            // Signing out stays, and so does ending one of your own sessions.
            || area == "session" && *method != Method::DELETE)
}

/// Answers whoever has no copy: an address that nobody has is not there for them either, and every other one asks
/// them to come in first. Nothing behind it is reached.
fn outside(app: App) -> Router {
    let say = |path: MatchedPath, _: Request, _: Next| async move { if path.as_str() == NOBODYS { Error::not_found("page") } else { Error::signed_out() } };
    routes().route_layer(from_fn(say)).with_state(app)
}

async fn pass_on(State(demo): State<Arc<Demo>>, mut request: Request) -> Result<Response> {
    let path = request.uri().path();
    if is_off(request.method(), path) {
        return Err(Error::forbidden("This is switched off in the demo. It works in your own Harbor."));
    }
    if !path.starts_with("/v1/") {
        return Ok(web::demo_page(request.uri()));
    }
    // Here and not as a route: a route would add the part of the address it matched to the ids the member's own routes read.
    if path == "/v1/demo/me" || path.starts_with("/v1/demo/me/") {
        return of_member(&demo, request).await;
    }
    let app = if matches!(path, "/v1/openapi.json" | "/v1/reference") || path.starts_with("/v1/pages/") {
        // The same for everyone, and read from no database.
        demo.main.clone()
    } else {
        let Some(place) = demo.find(request.headers()).await? else {
            return Ok(demo.outside.clone().oneshot(request).await.unwrap_or_else(|never| match never {}));
        };
        let app = demo.places.app(place);
        if matches!(path, "/v1/desk/floor" | "/v1/access/machines") {
            hear_machines(&app).await?;
        }
        app
    };
    request.extensions_mut().insert(app.clone());
    // The answer is always one, because a router turns every failure into an answer.
    Ok(on(demo.routes.clone(), app).oneshot(request).await.unwrap_or_else(|never| match never {}))
}

/// Nobody runs the invented machines, so those that worked when the copy was made are heard from as long as somebody looks.
async fn hear_machines(app: &App) -> Result<()> {
    sqlx::query(
        "UPDATE access.machine SET last_seen_at = now() WHERE key_hash IS NOT NULL AND last_seen_at < now() - interval '1 minute'
           AND last_seen_at > (SELECT max(last_seen_at) FROM access.machine WHERE key_hash IS NOT NULL) - interval '1 hour'",
    )
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[derive(Serialize)]
struct Visit {
    ends_at: DateTime<Utc>,
    /// Whom the visitor can be.
    staff: Vec<Staff>,
}

async fn read(State(demo): State<Arc<Demo>>, headers: HeaderMap) -> Result<Json<Visit>> {
    let place = demo.find(&headers).await?.ok_or_else(Error::signed_out)?;
    Ok(Json(Visit { ends_at: place.ends_at, staff: place.staff }))
}

fn same_site(headers: &HeaderMap) -> Result<()> {
    if headers.contains_key(SAME_SITE_HEADER) {
        return Ok(());
    }
    Err(Error::forbidden("Send the X-Harbor-Request header."))
}

/// How a visit stands: `ready`, `waking`, `making`, `full` or `enough`.
fn standing(status: StatusCode, state: &str, next: Option<DateTime<Utc>>) -> Response {
    (status, Json(json!({ "state": state, "next_at": next }))).into_response()
}

/// Lets a visitor in. Asked again every few seconds until it says `ready`.
async fn start(State(demo): State<Arc<Demo>>, Query(be): Query<Be>, address: Address, headers: HeaderMap) -> Result<Response> {
    same_site(&headers)?;
    let role = be.role()?;
    let main = &demo.main;
    match tokio::time::timeout(PATIENCE, main.pool.acquire()).await {
        Ok(Ok(_)) => {}
        // Asking is what wakes it.
        Err(_) | Ok(Err(sqlx::Error::PoolTimedOut | sqlx::Error::Io(_))) => return Ok(standing(StatusCode::ACCEPTED, "waking", None)),
        Ok(Err(sqlx::Error::Database(e))) if e.code().as_deref() == Some("57P03") => return Ok(standing(StatusCode::ACCEPTED, "waking", None)),
        Ok(Err(e)) => return Err(e.into()),
    }
    demo.sound().await?;
    if let Some(place) = demo.find(&headers).await? {
        return enter(&demo, &headers, place, role, None).await;
    }

    let from = from(&address.0);
    let secret = auth::secret();
    let ends_at = Utc::now() + demo.limits.lasts;
    let mut tx = main.pool.begin().await?;
    // One at a time, so the counts hold.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(db::lock_key("demo visit")).execute(&mut *tx).await?;
    let (all, theirs, next, their_next): (i64, i64, Option<DateTime<Utc>>, Option<DateTime<Utc>>) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE address_hash = $1), min(ends_at), min(ends_at) FILTER (WHERE address_hash = $1)
         FROM platform.place WHERE state = 'taken' AND ends_at > now()",
    )
    .bind(&from)
    .fetch_one(&mut *tx)
    .await?;
    if theirs >= demo.limits.from_one_address {
        return Ok(standing(StatusCode::TOO_MANY_REQUESTS, "enough", their_next));
    }
    if all >= demo.limits.copies {
        return Ok(standing(StatusCode::SERVICE_UNAVAILABLE, "full", next));
    }
    let taken: Option<(String, serde_json::Value)> = sqlx::query_as(
        "UPDATE platform.place SET state = 'taken', token_hash = $1, address_hash = $2, ends_at = $3
         WHERE name = (SELECT name FROM platform.place WHERE state = 'spare' ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING name, staff",
    )
    .bind(auth::hash(&secret))
    .bind(&from)
    .bind(ends_at)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    if let Err(e) = ask_keeper(main, &demo.limits).await {
        // The visitor who has a copy goes in all the same. The clock asks again.
        tracing::error!(error = %e, "nobody was asked for new copies");
    }
    let Some((name, staff)) = taken else { return Ok(standing(StatusCode::ACCEPTED, "making", None)) };
    let place = Place { name, ends_at, staff: serde_json::from_value(staff)? };
    enter(&demo, &headers, place, role, Some(&secret)).await
}

/// Signs the visitor in to their copy as the one who has this role. Whoever they were before is signed out.
async fn enter(demo: &Demo, headers: &HeaderMap, place: Place, role: &str, secret: Option<&str>) -> Result<Response> {
    let ends_at = place.ends_at;
    let left = (ends_at - Utc::now()).num_seconds().max(0);
    let who =
        place.staff.iter().find(|s| s.role == role).map(|s| s.id).ok_or_else(|| Error::Broken(anyhow::anyhow!("a copy of the demo has nobody for {role}")))?;
    let app = demo.places.app(place);
    if secret.is_some()
        && let Err(e) = demo_desk::up_to_now(&app.pool, Utc::now()).await
    {
        // The visitor goes in all the same, to a desk where it has been quiet.
        tracing::error!(error = %e, "nobody came in since this copy was made");
    }
    let mut tx = app.pool.begin().await?;
    if let Some(old) = Cookie::Session.read(&app, headers) {
        sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE token_hash = $1 AND ended_at IS NULL")
            .bind(auth::hash(&old))
            .execute(&mut *tx)
            .await?;
    }
    let (token, _) = signin::start(&app, &mut tx, who, None, Some(Utc::now()), &signin::device(headers)).await?;
    // A visitor has nothing to prove who they are with, so they are never asked to do it again.
    sqlx::query("UPDATE platform.staff_session SET proved_at = $2 WHERE token_hash = $1").bind(auth::hash(&token)).bind(ends_at).execute(&mut *tx).await?;
    tx.commit().await?;
    let mut reply = standing(StatusCode::OK, "ready", None);
    reply.headers_mut().append(header::SET_COOKIE, Cookie::Session.set(&app, &token, left)?);
    if let Some(secret) = secret {
        let secure = if demo.main.secure_cookie { "; Secure" } else { "" };
        let cookie = format!("{}={secret}; Path=/; HttpOnly; SameSite=Strict; Max-Age={left}{secure}", demo.cookie());
        reply.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(&cookie).map_err(|e| Error::Broken(e.into()))?);
    }
    Ok(reply)
}

/// The role to come in with.
#[derive(Deserialize)]
struct Be {
    #[serde(rename = "as")]
    role: Option<String>,
}

impl Be {
    fn role(&self) -> Result<&'static str> {
        let Some(role) = &self.role else { return Ok(ROLES[0].0) };
        ROLES.iter().map(|r| r.0).find(|r| r == role).ok_or_else(|| Error::not_found("role"))
    }
}

/// Become another of the invented staff: a new session of that person, with what their role allows.
async fn switch(State(demo): State<Arc<Demo>>, headers: HeaderMap, Json(body): Json<Be>) -> Result<Response> {
    same_site(&headers)?;
    let place = demo.find(&headers).await?.ok_or_else(Error::signed_out)?;
    enter(&demo, &headers, place, body.role()?, None).await
}

/// The copy this caller's cookie opens, with the secret in that cookie.
async fn visited(demo: &Demo, headers: &HeaderMap) -> Result<(App, String)> {
    same_site(headers)?;
    let place = demo.find(headers).await?.ok_or_else(Error::signed_out)?;
    let secret = cookie_named(headers, demo.cookie()).ok_or_else(Error::signed_out)?;
    Ok((demo.places.app(place), secret))
}

/// Shows the visitor their copy as one of its members sees it. Whoever they are among the staff stays as it is.
async fn as_member(State(demo): State<Arc<Demo>>, headers: HeaderMap) -> Result<Json<member::Visit>> {
    let (app, secret) = visited(&demo, &headers).await?;
    Ok(Json(member::enter(&app, &secret).await?))
}

/// What that member reads and does. The cookie says which copy it is, and the token that it is the member who asks.
async fn of_member(demo: &Demo, mut request: Request) -> Result<Response> {
    let (app, secret) = visited(demo, request.headers()).await?;
    let me = member::known(&app, &secret, request.headers()).await?;
    request.extensions_mut().insert(app.clone());
    request.extensions_mut().insert(Invented(me));
    Ok(on(member::routes(), app).oneshot(request).await.unwrap_or_else(|never| match never {}))
}

/// Files as another system might write them, to try a move with. Nobody in them is real.
async fn old_system() -> Result<Response> {
    let zip = crate::imports::zip_up(&demo::old_system(demo::day_at(Utc::now())))?;
    let headers = [(header::CONTENT_TYPE, "application/zip"), (header::CONTENT_DISPOSITION, "attachment; filename=\"saltmarsh-export.zip\"")];
    Ok((headers, zip).into_response())
}

/// An address as it is kept: hashed, and for the long kind only the part one home or office shares.
pub(super) fn from(address: &str) -> String {
    let shared = match address.parse::<IpAddr>().map(|a| a.to_canonical()) {
        Ok(IpAddr::V6(a)) => format!("{:x?}", &a.segments()[..4]),
        Ok(IpAddr::V4(a)) => a.to_string(),
        Err(_) => "unknown".into(),
    };
    auth::hash(&format!("demo visitor {shared}"))
}

#[cfg(test)]
mod tests {
    use super::from;

    #[test]
    fn an_address_counts_as_one_home() {
        assert_eq!(from("2001:db8:1:2::9"), from("2001:db8:1:2:ffff::1"));
        assert_ne!(from("2001:db8:1:2::9"), from("2001:db8:1:3::9"));
        assert_eq!(from("::ffff:192.0.2.7"), from("192.0.2.7"));
        assert_ne!(from("192.0.2.7"), from("192.0.2.8"));
        assert_eq!(from("nonsense"), from(""));
    }
}
