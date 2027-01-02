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
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower::ServiceExt;
use tracing::Instrument;
use uuid::Uuid;

use super::address::Host;
use super::making::New;
use super::{Found, Teams, own, person};
use crate::address::Address;
use crate::app::{App, dress, on, routes};
use crate::auth::{self, SAME_SITE_HEADER, hash, secret};
use crate::error::{Error, Result};
use crate::hosted::front::{cookie_named, from};
use crate::mail::{self, Mail};
use crate::web;

/// The host name a request was sent to. Only the code in front of this may put it on a request.
#[derive(Clone, Debug)]
pub struct Hostname(pub String);

/// The areas of the API a team has here. One that is not in either list is closed, and a test
/// asks for a decision about it.
pub const OPEN: &[&str] = &[
    "access",
    "activities",
    "activity-groups",
    "appointments",
    "attachments",
    "audit",
    "audit-log",
    "billing",
    "blocks",
    "booking-rules",
    "bookings",
    "bulk",
    "club-hours",
    "club-sets",
    "clubs",
    "companies",
    "company-agreements",
    "company-contacts",
    "company-people",
    "connected-apps",
    "connections",
    "connectors",
    "content",
    "cover",
    "desk",
    "document-approval",
    "document-keeping",
    "document-requirements",
    "document-rules",
    "document-templates",
    "documents",
    "endless-freezes",
    "enrolments",
    "event-types",
    "exports",
    "feeds",
    "find",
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
    "jobs",
    "keys",
    "letter-rules",
    "levels",
    "list-exports",
    "machine",
    "membership-changes",
    "membership-choices",
    "membership-exceptions",
    "memberships",
    "message-adapters",
    "message-kinds",
    "message-rules",
    "message-setup",
    "message-stops",
    "messages",
    "method-links",
    "moves",
    "my-day",
    "old-payments",
    "openapi.json",
    "overview",
    "payments",
    "payroll",
    "payroll.csv",
    "people",
    "plans",
    "plans-for-sale",
    "price-increases",
    "prices",
    "prices-for-new-members",
    "programs",
    "published",
    "qualifications",
    "ready",
    "regions",
    "relationships",
    "rental-agreements",
    "rentals",
    "reports",
    "requests",
    "roles",
    "rules",
    "run-by",
    "schedule",
    "seasons",
    "session",
    "setup",
    "sign",
    "sign-in",
    "spaces",
    "staff",
    "staff-passkeys",
    "stock",
    "switch-exceptions",
    "team-members",
    "teams",
    "terminals",
    "unpaid",
    "unsubscribe",
    "views",
    "webhook-deliveries",
    "webhooks",
];
/// Whoever runs the server updates it, for all teams at once. What members and websites use without staff is
/// closed until somebody from outside has looked at it, and so is what a club sets for the pages of its members.
pub const CLOSED: &[&str] = &["apps", "email-changes", "me", "member-sign-in", "members", "oauth", "public", "updates"];

const LINK_LASTS: Duration = Duration::minutes(20);
const STAYS: Duration = Duration::hours(12);
/// Wrong codes before a new one is needed.
const TRIES: i32 = 5;
/// Links sent in an hour to one email, and asked for from one address.
const LINKS_TO_ONE: i64 = 5;
const LINKS_FROM_ONE: i64 = 20;

struct Front {
    ready: crate::ready::Last,
    teams: Arc<Teams>,
    routes: Router<App>,
}
type Shared = State<Arc<Front>>;

/// Whether the database that knows the teams answers.
async fn ready(State(front): Shared) -> Response {
    crate::ready::answer(&front.teams.parts.main.pool, &front.ready).await
}

pub fn router(teams: Arc<Teams>) -> Router {
    let calls = teams.parts.main.may_call.clone();
    let front = Arc::new(Front { ready: Default::default(), teams, routes: routes() });
    let own = Router::new()
        .route("/v1/health", get(|| async { Json(json!({ "version": crate::version() })) }))
        .route("/v1/ready", get(ready))
        .route("/v1/hosting/start", get(start))
        .route("/v1/hosting/links", post(ask_link))
        .route("/v1/hosting/codes", post(ask_code))
        .route("/v1/hosting/session", get(read).post(come_in).merge(delete(leave)))
        .route("/v1/hosting/addresses/{name}", get(free))
        .route("/v1/hosting/teams", post(make))
        .route("/v1/hosting/teams/{id}", get(progress))
        .route("/v1/hosting/teams/{id}/enter", post(enter))
        .route("/v1/hosting/teams/{id}/open", post(open_again))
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
async fn pass_on(front: &Front, host: &str, mut request: Request) -> Result<Response> {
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
                Found::Not("closed") => (410, "closed", "This organization is closed."),
                Found::Not("updating") => {
                    teams.ask_keeper().await?;
                    (503, "updating", "Harbor is updating. It takes a few minutes.")
                }
                Found::Not(_) => (503, "making", "This organization is being made. It takes a minute."),
                _ => (404, "no_team", "There is no organization at this address."),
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
    if area == "team" {
        let span = tracing::info_span!("request", team = %team.address);
        return own::answer(teams, team, request).instrument(span).await;
    }
    if !OPEN.contains(&area) {
        return Err(match area {
            "updates" => Error::forbidden("Harbor is kept up to date for you here, for everybody at once."),
            _ => Error::not_found("page"),
        });
    }
    let people_may_change = !request.method().is_safe() && (area == "staff" || path == "/v1/session/return");
    let span = tracing::info_span!("request", team = %team.address);
    let id = team.id;
    async move {
        let app = teams.app(team).await?;
        request.extensions_mut().insert(app.clone());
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

/// Whether this server takes new teams, for the page that makes one.
async fn start(State(front): Shared) -> Json<serde_json::Value> {
    let parts = &front.teams.parts;
    Json(json!({ "open": parts.sign_up, "terms": parts.terms, "base": front.teams.base().host() }))
}

/// Sends a link that proves an email. The answer and the email are the same whether we know it or not.
async fn ask_link(State(front): Shared, address: Option<Extension<Address>>, headers: HeaderMap, Json(body): Json<AskLink>) -> Result<StatusCode> {
    let token = secret();
    // After the #, so the code never reaches a server log.
    let url = format!("{}/#{token}", front.teams.base().front());
    let subject = "Your link to Harbor".into();
    let text = format!(
        "Open Harbor with this link. It works once, for {} minutes.\n\n{url}\n\nIf you did not ask for it, leave it. Nobody gets in without it.\n",
        LINK_LASTS.num_minutes()
    );
    prove(&front, address.as_deref(), &headers, &body.email, (&token, None), subject, text).await?;
    Ok(StatusCode::ACCEPTED)
}

/// The same with a code to type in, for somebody who makes a team and has the page open. The page
/// is given the other half, so a code is of no use to anybody else.
async fn ask_code(
    State(front): Shared,
    address: Option<Extension<Address>>,
    headers: HeaderMap,
    Json(body): Json<AskLink>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    if !front.teams.parts.sign_up {
        return Err(closed());
    }
    let (id, code) = (secret(), format!("{:06}", rand::random::<u64>() % 1_000_000));
    let text = format!(
        "{code} is your code for Harbor. Type it on the page that is open. It works for {} minutes.\n\nIf you did not ask for it, leave it. Never give it to anybody.\n",
        LINK_LASTS.num_minutes()
    );
    prove(&front, address.as_deref(), &headers, &body.email, (&id, Some(&code)), format!("{code} is your code for Harbor"), text).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))))
}

fn closed() -> Error {
    Error::because(403, "sign_up_closed", "New organizations come here by invitation.")
}

fn code_hash(id: &str, code: &str) -> String {
    hash(&format!("{id}\n{code}"))
}

/// Writes down a link or a code, and mails it unless too many were asked for.
async fn prove(
    front: &Front,
    address: Option<&Address>,
    headers: &HeaderMap,
    email: &str,
    (token, code): (&str, Option<&str>),
    subject: String,
    text: String,
) -> Result<()> {
    same_site(headers)?;
    let email = email.trim().to_lowercase();
    if !mail::good_address(&email) {
        return Err(Error::invalid("email", "That does not look like an email address."));
    }
    let main = &front.teams.parts.main;
    let caller = from(address.map_or("", |a| &a.0));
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
    // Somebody whose inbox another person fills is not told more often, and the other person is not told that.
    let told = to_one < LINKS_TO_ONE;
    // A code is short enough to guess, so one that is not sent must not work either.
    let code = code.map(|c| if told { code_hash(token, c) } else { hash(&secret()) });
    sqlx::query("INSERT INTO platform.front_link (token_hash, code_hash, email, address_hash, expires_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(hash(token))
        .bind(code)
        .bind(&email)
        .bind(&caller)
        .bind(Utc::now() + LINK_LASTS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if told {
        mail::send(&main.files, &Mail { to: email, subject, text }).await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Token {
    Link { token: String },
    Code { id: String, code: String },
}

async fn come_in(State(front): Shared, headers: HeaderMap, Json(body): Json<Token>) -> Result<Response> {
    same_site(&headers)?;
    let mut tx = front.teams.main().begin().await?;
    let email = match body {
        Token::Link { token } => {
            let found: Option<String> = sqlx::query_scalar(
                "UPDATE platform.front_link SET used_at = now() WHERE token_hash = $1 AND code_hash IS NULL AND used_at IS NULL AND expires_at > now() RETURNING email",
            )
            .bind(hash(&token))
            .fetch_optional(&mut *tx)
            .await?;
            found.ok_or_else(|| Error::because(401, "link_used", "This link was already used or has expired. Ask for a new one."))?
        }
        Token::Code { id, code } => {
            let found: Option<(String, bool)> = sqlx::query_as(
                "UPDATE platform.front_link SET tries = tries + 1, used_at = CASE WHEN code_hash = $2 THEN now() END
                 WHERE token_hash = $1 AND code_hash IS NOT NULL AND used_at IS NULL AND expires_at > now() AND tries < $3 RETURNING email, code_hash = $2",
            )
            .bind(hash(&id))
            .bind(code_hash(&id, code.trim()))
            .bind(TRIES)
            .fetch_optional(&mut *tx)
            .await?;
            match found {
                None => return Err(Error::because(401, "code_over", "This code no longer works. Ask for a new one.")),
                Some((_, false)) => {
                    // The try counts.
                    tx.commit().await?;
                    return Err(Error::invalid("code", "That is not the code. Look at the newest email from Harbor."));
                }
                Some((email, true)) => email,
            }
        }
    };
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
    /// What a team that is being made waits for: `database`, `accounts` or `rest`.
    step: Option<String>,
    /// Harbor is having trouble with it, and goes on trying.
    slow: bool,
    /// When a closed team is thrown away. Until then its administrator can open it again.
    ends_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
struct Standing {
    email: String,
    /// The address every team's own is made from.
    base: String,
    teams: Vec<Mine>,
    /// Whether they can make another.
    may_make: bool,
    terms: Option<String>,
}

const MINE: &str = "SELECT t.id, t.name, t.address, t.state, t.ends_at, t.problem IS NOT NULL AS slow,
      CASE WHEN t.state <> 'making' THEN NULL WHEN t.database IS NULL THEN 'database' WHEN t.sign_in IS NULL THEN 'accounts' ELSE 'rest' END AS step
    FROM platform.team t WHERE t.state <> 'ending'
      AND (t.owner_email = $1 AND t.state = 'making' OR EXISTS (SELECT 1 FROM platform.team_person p WHERE p.team_id = t.id AND p.email_hash = $2))";

#[derive(sqlx::FromRow)]
struct OfMine {
    id: Uuid,
    name: String,
    address: String,
    state: String,
    ends_at: Option<DateTime<Utc>>,
    slow: bool,
    step: Option<String>,
}

fn mine(front: &Front, row: OfMine) -> Mine {
    let host = format!("{}.{}", row.address, front.teams.base().host());
    Mine { id: row.id, name: row.name, host, state: row.state, step: row.step, slow: row.slow, ends_at: row.ends_at }
}

async fn read(State(front): Shared, headers: HeaderMap) -> Result<Json<Standing>> {
    let email = who(&front, &headers).await?;
    let rows = sqlx::query_as(crate::db::fixed(format!("{MINE} ORDER BY lower(t.name), t.address")))
        .bind(&email)
        .bind(person(&email))
        .fetch_all(front.teams.main())
        .await?;
    let teams = rows.into_iter().map(|r| mine(&front, r)).collect();
    let may_make = front.teams.may_make(&email).await?;
    Ok(Json(Standing { email, base: front.teams.base().host().into(), teams, may_make, terms: front.teams.parts.terms.clone() }))
}

async fn one(front: &Front, email: &str, id: Uuid) -> Result<Mine> {
    let row =
        sqlx::query_as(crate::db::fixed(format!("{MINE} AND t.id = $3"))).bind(email).bind(person(email)).bind(id).fetch_optional(front.teams.main()).await?;
    // The same answer for a team that is not theirs and one that is not there.
    Ok(mine(front, row.ok_or_else(|| Error::not_found("organization"))?))
}

/// Whether an address can be had. While sign up is open anybody may ask, and learns no more than from going there.
async fn free(State(front): Shared, headers: HeaderMap, Path(name): Path<String>) -> Result<Json<serde_json::Value>> {
    if !front.teams.parts.sign_up {
        who(&front, &headers).await?;
    }
    Ok(Json(json!({ "address": front.teams.free(&name).await? })))
}

#[derive(Deserialize)]
struct NewTeam {
    name: String,
    country: String,
    address: String,
    your_name: String,
    /// Agrees to the terms of this server, where it has any.
    #[serde(default)]
    agreed: bool,
}

async fn make(State(front): Shared, address: Option<Extension<Address>>, headers: HeaderMap, Json(body): Json<NewTeam>) -> Result<(StatusCode, Json<Mine>)> {
    same_site(&headers)?;
    let email = who(&front, &headers).await?;
    if !front.teams.may_make(&email).await? {
        return Err(closed());
    }
    let terms = front.teams.parts.terms.as_deref();
    if terms.is_some() && !body.agreed {
        return Err(Error::invalid("agreed", "Read the terms and agree to them first."));
    }
    let made_from = from(address.as_ref().map_or("", |a| &a.0.0));
    let new = New {
        name: &body.name,
        country: &body.country,
        address: &body.address,
        owner_email: &email,
        owner_name: &body.your_name,
        terms,
        made_from: &made_from,
    };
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

/// Opens a closed team again, for its administrator.
async fn open_again(State(front): Shared, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<Mine>> {
    same_site(&headers)?;
    let email = who(&front, &headers).await?;
    one(&front, &email, id).await?;
    front.teams.open_again(id, &email).await?;
    Ok(Json(one(&front, &email, id).await?))
}

/// Where to send the browser to be in this team.
async fn enter(State(front): Shared, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<serde_json::Value>> {
    same_site(&headers)?;
    let email = who(&front, &headers).await?;
    one(&front, &email, id).await?;
    let team = front
        .teams
        .open(id)
        .await?
        .ok_or_else(|| Error::because(503, "updating", "This organization cannot be opened right now. Try again in a few minutes."))?;
    Ok(Json(json!({ "url": front.teams.way_in(team, &email).await? })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_area_of_the_api_is_open_or_closed_on_purpose() {
        // What is outside /v1 is closed before its area is looked at.
        for path in crate::app::openapi().paths.paths.keys().filter(|p| p.starts_with("/v1/")) {
            let area = path.trim_start_matches("/v1/").split('/').next().unwrap();
            assert!(
                OPEN.contains(&area) != CLOSED.contains(&area),
                "{area} is new: say in OPEN or CLOSED whether hosted teams have it, and why in docs/hosted-doors.md"
            );
        }
    }
}
