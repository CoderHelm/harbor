//! What stands in front of Harbor on a server with many teams. The host name says which team a
//! request is for, and this hands it to that team's Harbor. The address all teams share is the
//! front door: prove your email, see your teams, make a new one.
//!
//! None of this is in the program's path on an install that holds one team.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower::ServiceExt;
use tracing::Instrument;
use uuid::Uuid;

use super::address::Host;
use super::making::New;
use super::{Found, Teams, person};
use crate::app::{App, dress, on, routes};
use crate::auth::{self, SAME_SITE_HEADER, hash, secret};
use crate::error::{Error, Result};
use crate::hosted::front::{Address, cookie_named, from};
use crate::mail::{self, Mail};
use crate::web;

/// The host name a request was sent to. Only the code in front of this may put it on a request.
#[derive(Clone, Debug)]
pub struct Hostname(pub String);

/// The areas of the API a team has here. One that is not in either list is closed, and a test
/// asks for a decision about it.
pub const OPEN: &[&str] = &[
    "activities",
    "activity-groups",
    "appointments",
    "audit-log",
    "billing",
    "blocks",
    "booking-rules",
    "bookings",
    "clubs",
    "companies",
    "company-agreements",
    "company-people",
    "cover",
    "endless-freezes",
    "enrolments",
    "exports",
    "games",
    "health",
    "help",
    "household-people",
    "households",
    "imports",
    "instructor-away",
    "instructor-qualifications",
    "instructors",
    "invoices",
    "keys",
    "levels",
    "membership-changes",
    "membership-choices",
    "memberships",
    "my-day",
    "openapi.json",
    "overview",
    "payments",
    "payroll",
    "payroll.csv",
    "people",
    "plans",
    "price-increases",
    "programs",
    "qualifications",
    "relationships",
    "rentals",
    "roles",
    "schedule",
    "seasons",
    "session",
    "sign-in",
    "spaces",
    "staff",
    "team-members",
    "teams",
];
/// Whoever runs the server updates it, for all teams at once.
pub const CLOSED: &[&str] = &["updates"];

const LINK_LASTS: Duration = Duration::minutes(20);
const STAYS: Duration = Duration::hours(12);
/// Links sent in an hour to one email, and asked for from one address.
const LINKS_TO_ONE: i64 = 5;
const LINKS_FROM_ONE: i64 = 20;

struct Front {
    teams: Arc<Teams>,
    routes: Router<App>,
}
type Shared = State<Arc<Front>>;

pub fn router(teams: Arc<Teams>) -> Router {
    let calls = teams.parts.main.may_call.clone();
    let front = Arc::new(Front { teams, routes: routes() });
    let own = Router::new()
        .route("/v1/health", get(|| async { Json(json!({ "version": crate::version() })) }))
        .route("/v1/hosting/links", post(ask_link))
        .route("/v1/hosting/session", get(read).post(come_in).merge(delete(leave)))
        .route("/v1/hosting/addresses/{name}", get(free))
        .route("/v1/hosting/teams", post(make))
        .route("/v1/hosting/teams/{id}", get(progress))
        .route("/v1/hosting/teams/{id}/enter", post(enter))
        .route("/v1/{*rest}", axum::routing::any(|| async { Error::not_found("page") }))
        .fallback(|uri: Uri| async move { web::marked_page(&uri, "front") })
        .with_state(front.clone());
    let split = Router::new().fallback(move |request: Request| {
        let (front, own) = (front.clone(), own.clone());
        async move {
            let host = request.extensions().get::<Hostname>().map(|h| h.0.to_ascii_lowercase()).unwrap_or_default();
            match front.teams.base().read(&host) {
                Host::Front => own.oneshot(request).await.unwrap_or_else(|never| match never {}),
                _ => pass_on(&front, &host, request).await.unwrap_or_else(IntoResponse::into_response),
            }
        }
    });
    dress(split, &calls)
}

/// Hands a request to the Harbor of the team at its host name.
async fn pass_on(front: &Front, host: &str, request: Request) -> Result<Response> {
    let path = request.uri().path().to_string();
    if path.starts_with("/assets/") {
        // The same files for everybody, with a fingerprint in their name.
        return Ok(web::marked_page(request.uri(), ""));
    }
    let teams = &front.teams;
    let team = match teams.at(host).await? {
        Found::Team(team) => team,
        found => {
            let (status, kind, says) = match found {
                Found::Not("closed") => (410, "closed", "This team is closed."),
                Found::Not("updating") => {
                    teams.ask_keeper().await?;
                    (503, "updating", "Harbor is updating this team. It takes a few minutes.")
                }
                Found::Not(_) => (503, "making", "This team is being made. It takes a minute."),
                _ => (404, "no_team", "There is no team at this address."),
            };
            if path.starts_with("/v1/") {
                return Err(Error::because(status, kind, says));
            }
            let mut page = web::marked_page(request.uri(), kind);
            if page.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/html")) {
                *page.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::NOT_FOUND);
            }
            return Ok(page);
        }
    };
    let Some(area) = path.strip_prefix("/v1/").map(|p| p.split('/').next().unwrap_or_default()) else { return Ok(web::marked_page(request.uri(), "team")) };
    if !OPEN.contains(&area) {
        return Err(if CLOSED.contains(&area) {
            Error::forbidden("Harbor is kept up to date for you here, for all teams at once.")
        } else {
            Error::not_found("page")
        });
    }
    let people_may_change = !request.method().is_safe() && (area == "staff" || path == "/v1/session/return");
    let span = tracing::info_span!("request", team = %team.address);
    let id = team.id;
    async move {
        let app = teams.app(team).await?;
        // The answer is always one, because a router turns every failure into an answer.
        let answer = on(front.routes.clone(), app.clone()).oneshot(request).await.unwrap_or_else(|never| match never {});
        if answer.status().is_success() {
            teams.used(id).await?;
            if people_may_change && let Err(e) = teams.note_people(&app).await {
                // The change itself is done. The next one, or the hourly look, catches up.
                tracing::error!(error = %e, "the front door does not know the staff of a team yet");
            }
        }
        Ok(answer)
    }
    .instrument(span)
    .await
}

// ------------------------------------------------------------------ the front door

fn same_site(headers: &HeaderMap) -> Result<()> {
    if headers.contains_key(SAME_SITE_HEADER) { Ok(()) } else { Err(Error::forbidden("Send the X-Harbor-Request header.")) }
}

fn cookie(front: &Front) -> &'static str {
    if front.teams.parts.main.secure_cookie { "__Host-harbor-front" } else { "harbor-front" }
}

fn set_cookie(front: &Front, value: &str, lasts: Duration) -> Result<HeaderValue> {
    let secure = if front.teams.parts.main.secure_cookie { "; Secure" } else { "" };
    let text = format!("{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{secure}", cookie(front), lasts.num_seconds());
    HeaderValue::from_str(&text).map_err(|e| Error::Broken(e.into()))
}

#[derive(Deserialize)]
struct AskLink {
    email: String,
}

/// Sends a link that proves an email. The answer and the email are the same whether we know it or not.
async fn ask_link(State(front): Shared, address: Option<Extension<Address>>, headers: HeaderMap, Json(body): Json<AskLink>) -> Result<StatusCode> {
    same_site(&headers)?;
    let email = body.email.trim().to_lowercase();
    if !mail::good_address(&email) {
        return Err(Error::invalid("email", "That does not look like an email address."));
    }
    let main = &front.teams.parts.main;
    let caller = from(address.as_ref().map_or("", |a| &a.0.0));
    let mut tx = main.pool.begin().await?;
    // One at a time, so the counts hold.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key("front links")).execute(&mut *tx).await?;
    let (to_one, from_one): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE email = $1), count(*) FILTER (WHERE address_hash = $2) FROM platform.front_link
         WHERE (email = $1 OR address_hash = $2) AND created_at > now() - interval '1 hour'",
    )
    .bind(&email)
    .bind(&caller)
    .fetch_one(&mut *tx)
    .await?;
    if from_one >= LINKS_FROM_ONE {
        return Err(Error::because(429, "enough", "That is enough for now. Try again in an hour."));
    }
    let token = secret();
    sqlx::query("INSERT INTO platform.front_link (token_hash, email, address_hash, expires_at) VALUES ($1, $2, $3, $4)")
        .bind(hash(&token))
        .bind(&email)
        .bind(&caller)
        .bind(Utc::now() + LINK_LASTS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    // Somebody whose inbox another person fills is not told more often, and the other person is not told that.
    if to_one < LINKS_TO_ONE {
        // After the #, so the code never reaches a server log.
        let url = format!("{}/#{token}", front.teams.base().front());
        let text = format!(
            "Open Harbor with this link. It works once, for {} minutes.\n\n{url}\n\nIf you did not ask for it, leave it. Nobody gets in without it.\n",
            LINK_LASTS.num_minutes()
        );
        mail::send(&main.files, &Mail { to: email, subject: "Your link to Harbor".into(), text }).await?;
    }
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

async fn come_in(State(front): Shared, headers: HeaderMap, Json(body): Json<Token>) -> Result<Response> {
    same_site(&headers)?;
    let mut tx = front.teams.main().begin().await?;
    let email: Option<(String,)> =
        sqlx::query_as("UPDATE platform.front_link SET used_at = now() WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() RETURNING email")
            .bind(hash(&body.token))
            .fetch_optional(&mut *tx)
            .await?;
    let (email,) = email.ok_or_else(|| Error::because(401, "link_used", "This link was already used or has expired. Ask for a new one."))?;
    if let Some(old) = cookie_named(&headers, cookie(&front)) {
        sqlx::query("DELETE FROM platform.front_session WHERE token_hash = $1").bind(hash(&old)).execute(&mut *tx).await?;
    }
    let token = secret();
    sqlx::query("INSERT INTO platform.front_session (token_hash, email, expires_at) VALUES ($1, $2, $3)")
        .bind(hash(&token))
        .bind(&email)
        .bind(Utc::now() + STAYS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, set_cookie(&front, &token, STAYS)?)]).into_response())
}

async fn leave(State(front): Shared, headers: HeaderMap) -> Result<Response> {
    same_site(&headers)?;
    if let Some(token) = cookie_named(&headers, cookie(&front)) {
        sqlx::query("DELETE FROM platform.front_session WHERE token_hash = $1").bind(hash(&token)).execute(front.teams.main()).await?;
    }
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, set_cookie(&front, "", Duration::zero())?)]).into_response())
}

/// The proven email of whoever is at the front door.
async fn who(front: &Front, headers: &HeaderMap) -> Result<String> {
    let token = cookie_named(headers, cookie(front)).ok_or_else(Error::signed_out)?;
    let found: Option<(String,)> = sqlx::query_as("SELECT email FROM platform.front_session WHERE token_hash = $1 AND expires_at > now()")
        .bind(auth::hash(&token))
        .fetch_optional(front.teams.main())
        .await?;
    found.map(|f| f.0).ok_or_else(Error::signed_out)
}

#[derive(Serialize)]
struct Mine {
    id: Uuid,
    name: String,
    /// Its host name.
    host: String,
    /// `making`, `open` or `closed`.
    state: String,
}

#[derive(Serialize)]
struct Standing {
    email: String,
    /// The address every team's own is made from.
    base: String,
    teams: Vec<Mine>,
}

const MINE: &str = "SELECT t.id, t.name, t.address, t.state FROM platform.team t
    WHERE (t.owner_email = $1 AND t.state = 'making' OR EXISTS (SELECT 1 FROM platform.team_person p WHERE p.team_id = t.id AND p.email_hash = $2))";

fn mine(front: &Front, (id, name, address, state): (Uuid, String, String, String)) -> Mine {
    Mine { id, name, host: format!("{address}.{}", front.teams.base().host()), state }
}

async fn read(State(front): Shared, headers: HeaderMap) -> Result<Json<Standing>> {
    let email = who(&front, &headers).await?;
    let rows = sqlx::query_as(crate::db::fixed(format!("{MINE} ORDER BY lower(t.name), t.address")))
        .bind(&email)
        .bind(person(&email))
        .fetch_all(front.teams.main())
        .await?;
    let teams = rows.into_iter().map(|r| mine(&front, r)).collect();
    Ok(Json(Standing { email, base: front.teams.base().host().into(), teams }))
}

async fn one(front: &Front, email: &str, id: Uuid) -> Result<Mine> {
    let row =
        sqlx::query_as(crate::db::fixed(format!("{MINE} AND t.id = $3"))).bind(email).bind(person(email)).bind(id).fetch_optional(front.teams.main()).await?;
    // The same answer for a team that is not theirs and one that is not there.
    Ok(mine(front, row.ok_or_else(|| Error::not_found("team"))?))
}

/// Whether an address can be had. Only for somebody whose email is proven, so nobody reads the list of teams this way at will.
async fn free(State(front): Shared, headers: HeaderMap, Path(name): Path<String>) -> Result<Json<serde_json::Value>> {
    who(&front, &headers).await?;
    Ok(Json(json!({ "address": front.teams.free(&name).await? })))
}

#[derive(Deserialize)]
struct NewTeam {
    name: String,
    country: String,
    address: String,
    your_name: String,
}

async fn make(State(front): Shared, headers: HeaderMap, Json(body): Json<NewTeam>) -> Result<(StatusCode, Json<Mine>)> {
    same_site(&headers)?;
    let email = who(&front, &headers).await?;
    let new = New { name: &body.name, country: &body.country, address: &body.address, owner_email: &email, owner_name: &body.your_name };
    let id = front.teams.begin(&new).await?;
    carry_on(&front, id).await;
    Ok((StatusCode::CREATED, Json(one(&front, &email, id).await?)))
}

/// The team is written down, so what fails here is done by the keeper.
async fn carry_on(front: &Front, id: Uuid) {
    if let Err(e) = front.teams.carry_on(id).await {
        tracing::error!(team = %id, error = %e, "a team could not be carried on");
    }
}

/// How far a new team is. Asked every few seconds until it is open.
async fn progress(State(front): Shared, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<Mine>> {
    let email = who(&front, &headers).await?;
    let team = one(&front, &email, id).await?;
    if team.state != "making" {
        return Ok(Json(team));
    }
    carry_on(&front, id).await;
    Ok(Json(one(&front, &email, id).await?))
}

/// Where to send the browser to be in this team.
async fn enter(State(front): Shared, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<serde_json::Value>> {
    same_site(&headers)?;
    let email = who(&front, &headers).await?;
    one(&front, &email, id).await?;
    let team =
        front.teams.open(id).await?.ok_or_else(|| Error::because(503, "updating", "This team cannot be opened right now. Try again in a few minutes."))?;
    Ok(Json(json!({ "url": front.teams.way_in(team, &email).await? })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_area_of_the_api_is_open_or_closed_on_purpose() {
        for path in crate::app::openapi().paths.paths.keys() {
            let area = path.trim_start_matches("/v1/").split('/').next().unwrap();
            assert!(
                OPEN.contains(&area) != CLOSED.contains(&area),
                "{area} is new: say in OPEN or CLOSED whether hosted teams have it, and why in docs/hosted-doors.md"
            );
        }
    }
}
