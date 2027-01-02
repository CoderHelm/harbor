//! How staff come in, and how long they stay.
//!
//! A trip to a sign-in page starts and ends in the same browser. What comes back is turned
//! into a person by `directory`. Who that is comes from the issuer and its own id for them. An
//! email alone never opens an existing account.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use std::collections::BTreeMap;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::address::Address;
use crate::app::App;
use crate::auth::{self, Caller, Came, Cookie, PROOF_LASTS, Someone, hash, secret};
use crate::change::audit;
use crate::developer::{limits, open};
use crate::directory::{self, Answer, PASSWORD, Question, TroubleKind, Who};
use crate::error::{Error, Problem, Result, Sent};
use crate::list_kinds::KINDS;
use crate::providers;
use crate::setup;
use crate::sign_in_rule::{self, EMERGENCY_HOURS, EmergencyNotice, Entry};
use crate::staff_passkeys::{self, PasskeyNotice, StaffPasskey};

/// When the directory is asked again about someone who is signed in, and when an old answer no longer counts.
const ASK_AFTER: Duration = Duration::minutes(40);
const ANSWER_LASTS: Duration = Duration::minutes(60);
const TRIP_LASTS: Duration = Duration::minutes(10);
/// How long the first to come back waits for the directory before it says so. After that the page asks again.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(3);
/// A provider has to say when somebody signed in only when it is told how old that may be. Coming in may be on a sign in
/// that it remembers, however old, so there this asks for nothing but the time.
const ANY_AGE: i64 = 365 * 24 * 60 * 60;
/// Sent with requests a page makes by itself, so that an open screen nobody uses still locks.
const QUIET_HEADER: &str = "x-harbor-quiet";

/// What the install itself offers, besides the providers an administrator adds.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Install {
    /// The sign-in page for password accounts, where there are any.
    pub password: Option<PasswordPage>,
    /// One time links from the command line.
    #[serde(default)]
    pub links: bool,
    /// Who becomes the administrator of a new install by signing in first.
    pub first_admin: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PasswordPage {
    pub authorize_url: String,
    pub sign_out_url: String,
    /// Where someone signed in there adds a passkey.
    pub add_passkey_url: String,
    pub client_id: String,
}

#[derive(Serialize, ToSchema)]
pub struct SignInOptions {
    /// The ways that are on, in the order to show them.
    pub ways: Vec<Way>,
    /// Whether one time links are used here.
    pub links: bool,
    /// How the emergency administrator comes in, where staff use the company directory only: `password` or `link`.
    pub emergency: Option<String>,
    /// The names of directories that do not answer at the moment.
    pub not_answering: Vec<String>,
    /// The name of the team, on a server that holds many.
    pub team: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Way {
    /// `password`, or the id of a provider.
    pub id: String,
    pub name: String,
    /// `password`, `microsoft`, `okta`, `google` or `openid`.
    pub kind: String,
}

fn password_way() -> Way {
    Way { id: PASSWORD.into(), name: "Email and password".into(), kind: PASSWORD.into() }
}

#[utoipa::path(get, path = "/v1/session/options", operation_id = "signInOptions", tag = "Session", security(()), responses((status = 200, body = SignInOptions)))]
pub async fn options(State(app): State<App>) -> Result<Json<SignInOptions>> {
    let (only, needed): (bool, bool) =
        sqlx::query_as("SELECT directory_only, directory_only OR EXISTS (SELECT 1 FROM platform.role WHERE needs_directory) FROM platform.sign_in_setting")
            .fetch_one(&app.pool)
            .await?;
    if needed {
        look(&app).await?;
    }
    let on: Vec<(Uuid, String, String, bool)> =
        sqlx::query_as("SELECT id, name, kind, silent_since IS NOT NULL FROM platform.sign_in_provider WHERE on_at IS NOT NULL ORDER BY on_at, id")
            .fetch_all(&app.pool)
            .await?;
    let not_answering = on.iter().filter(|p| p.3).map(|p| p.1.clone()).collect();
    let mut ways: Vec<Way> = on.into_iter().map(|(id, name, kind, _)| Way { id: id.to_string(), name, kind }).collect();
    let password = app.sign_in.password.is_some();
    if password && !only {
        ways.push(password_way());
    }
    let emergency = only.then(|| if password { PASSWORD } else { "link" }.to_string());
    Ok(Json(SignInOptions { ways, links: app.sign_in.links && !only, emergency, not_answering, team: app.team.as_ref().map(|t| t.name.clone()) }))
}

/// Finds out whether the directories answer, at most once a minute however many ask. The answer is there for the next one.
async fn look(app: &App) -> Result<()> {
    let waiting: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, looked FROM platform.sign_in_provider WHERE on_at IS NOT NULL AND looked IS NOT NULL").fetch_all(&app.pool).await?;
    for (id, looked) in waiting {
        if let Some(answer) = directory::answer_to(&app.files, looked).await? {
            sqlx::query("UPDATE platform.sign_in_provider SET looked = NULL WHERE id = $1 AND looked = $2").bind(id).bind(looked).execute(&app.pool).await?;
            heard(app, Some(id), &answer).await?;
            directory::forget_answer(&app.files, looked).await?;
        }
    }
    let due: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE platform.sign_in_provider SET looked = gen_random_uuid(), looked_at = now()
         WHERE on_at IS NOT NULL AND (looked_at IS NULL OR looked_at < now() - interval '1 minute') RETURNING id, looked",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, looked) in due {
        app.ask(looked, Question::Reach { way: id.to_string() }).await?;
    }
    Ok(())
}

/// Keeps since when a directory is silent. Any answer of it ends that, also one that refuses.
async fn heard(app: &App, provider: Option<Uuid>, answer: &Answer) -> Result<()> {
    let silent = answer.trouble.as_ref().is_some_and(|t| t.kind == TroubleKind::Unreachable);
    sqlx::query("UPDATE platform.sign_in_provider SET silent_since = CASE WHEN $2 THEN now() END WHERE id = $1 AND (silent_since IS NOT NULL) <> $2")
        .bind(provider)
        .bind(silent)
        .execute(&app.pool)
        .await?;
    Ok(())
}

// ------------------------------------------------------------------ the trip

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Come in.
    SignIn,
    /// Prove who you are once more, or open a locked screen.
    Again,
    /// Try a provider before it is switched on.
    Try,
    /// Add another way to sign in to your own account.
    Link,
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Purpose::SignIn => "sign_in",
            Purpose::Again => "again",
            Purpose::Try => "try",
            Purpose::Link => "link",
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct Begin {
    pub purpose: Purpose,
    /// `password` or the id of a provider. Left out when proving who you are again.
    pub way: Option<String>,
    /// The address Harbor is open at, such as https://harbor.example.com
    pub address: String,
}

#[derive(Serialize, ToSchema)]
pub struct Trip {
    /// The sign-in page to send the browser to.
    pub url: String,
}

#[derive(FromRow)]
struct Provider {
    id: Uuid,
    kind: String,
    client_id: String,
    address: String,
    domains: Vec<String>,
    groups_claim: Option<String>,
    proof_claim: Option<String>,
    proof_values: Vec<String>,
    authorize_url: Option<String>,
    scopes: String,
    checked: bool,
    is_on: bool,
}

async fn provider(db: &mut PgConnection, id: Uuid) -> Result<Provider> {
    sqlx::query_as(
        "SELECT id, kind, client_id, address, domains, groups_claim, proof_claim, proof_values, authorize_url, scopes,
           checked_at IS NOT NULL AS checked, on_at IS NOT NULL AS is_on FROM platform.sign_in_provider WHERE id = $1 AND removed_at IS NULL",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::because(404, "way_off", "This way to sign in is not on any more. Choose another."))
}

/// Where a directory sends people back to: the address this install knows as its own, which can change after a
/// directory was connected. Where it knows none, the one that was saved then.
pub fn back_at<'a>(app: &'a App, saved: &'a str) -> &'a str {
    app.address.as_deref().unwrap_or(saved)
}

/// An address Harbor can be opened at: https, or this machine.
pub fn origin(address: &str) -> Result<String> {
    let bad = || Error::invalid("address", "Send the address Harbor is open at, such as https://harbor.example.com.");
    let url = url::Url::parse(address).map_err(|_| bad())?;
    let here = url.scheme() == "http" && url.host_str().is_some_and(|h| matches!(h, "localhost" | "127.0.0.1") || h.ends_with(".localhost"));
    let plain = url.path() == "/" && url.query().is_none() && url.fragment().is_none() && url.username().is_empty() && url.password().is_none();
    if (url.scheme() == "https" || here) && plain && url.has_host() { Ok(url.origin().ascii_serialization()) } else { Err(bad()) }
}

/// The same, and on a server with many teams only the address of this team.
pub fn own_origin(app: &App, address: &str) -> Result<String> {
    let given = origin(address)?;
    match &app.team {
        Some(team) if team.origin != given => Err(Error::invalid("address", format!("Your organization is open at {}. Use that address.", team.origin))),
        _ => Ok(given),
    }
}

fn link_used_up(app: &App) -> &'static str {
    if app.team.is_some() {
        "You came in with a link from your email. Sign out, and sign in with your password to continue."
    } else {
        "You came in with a one time link. Make a new one to continue."
    }
}

/// Said to somebody who has to wait before the next try, in the words of the page and in `Retry-After`.
pub(crate) fn wait_first(what: &str, seconds: i32) -> Response {
    let time = match seconds {
        ..=1 => "1 second".into(),
        2..=90 => format!("{seconds} seconds"),
        _ => format!("{} minutes", (seconds + 59) / 60),
    };
    let problem = Error::because(429, "too_many", format!("{what} Try again in {time}."));
    ([(header::RETRY_AFTER, seconds.to_string())], problem).into_response()
}
const FROM_HERE: &str = "Too many people are signing in from this address at once.";
pub(crate) const TOO_OFTEN: &str = "This was tried too often.";

/// Where the sign ins from one address are counted. The password page has a count of its own, so that the emergency
/// administrator does not wait behind everybody who uses the directory.
fn counted(from: &Address, way: &str) -> String {
    format!("{} {}", from.network(), if way == PASSWORD { PASSWORD } else { "directory" })
}

/// Go to a sign-in page. The browser is remembered, and only it can come back.
#[utoipa::path(post, path = "/v1/session/begin", operation_id = "beginSignIn", tag = "Session", security(()), request_body = Begin,
    responses((status = 200, body = Trip), (status = 401, body = Problem), (status = 404, body = Problem), (status = 429, body = Problem)))]
pub async fn begin(State(app): State<App>, method: Method, headers: HeaderMap, from: Address, Json(body): Json<Begin>) -> Result<Response> {
    auth::same_site(&method, &headers)?;
    let mut db = app.pool.acquire().await?;
    if body.purpose == Purpose::SignIn
        && let Some(seconds) = limits::full(&mut db, &limits::STAFF_BEGIN, &counted(&from, body.way.as_deref().unwrap_or_default())).await?
    {
        return Ok(wait_first(FROM_HERE, seconds));
    }
    let mut way = body.way;
    let session = match body.purpose {
        Purpose::SignIn => None,
        Purpose::Again => {
            // A locked session is good enough to open that same session again.
            let found = here(&mut db, &app, &headers).await?;
            way = Some(found.way.ok_or_else(|| Error::because(409, "link_needed", link_used_up(&app)))?);
            Some(found.id)
        }
        Purpose::Try | Purpose::Link => {
            let caller = auth::identify(&app, &method, &headers).await?;
            if body.purpose == Purpose::Try {
                caller.need("settings.manage")?;
            }
            caller.person()?;
            caller.just_proved()?;
            if body.purpose == Purpose::Link && caller.in_an_emergency() {
                return Err(sign_in_rule::not_in_an_emergency());
            }
            providers::settle(&app).await?;
            Some(here(&mut db, &app, &headers).await?.id)
        }
    };
    // Whoever is in already is counted as themselves, and never waits for the others in the building.
    if let Some(session) = session
        && let Some(seconds) = limits::full(&mut db, &limits::STAFF_AGAIN, &session.to_string()).await?
    {
        return Ok(wait_first(TOO_OFTEN, seconds));
    }
    let way = way.ok_or_else(|| Error::invalid("way", "Choose how to sign in."))?;
    let (nonce, verifier, state) = (secret(), secret(), secret());
    let challenge = {
        use base64::Engine;
        base64::prelude::BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    };
    let (id, provider_id, address, page) = if way == PASSWORD {
        let page = app.sign_in.password.as_ref().ok_or_else(|| Error::because(404, "way_off", "There are no password accounts here."))?;
        // The sign-in page itself only sends people back to addresses it knows.
        (
            page.client_id.clone(),
            None,
            own_origin(&app, &body.address)?,
            (page.authorize_url.clone(), "openid email profile".to_string(), PASSWORD.to_string(), false),
        )
    } else {
        let p = provider(&mut db, way.parse().map_err(|_| Error::invalid("way", "Choose how to sign in."))?).await?;
        if !(p.is_on || (body.purpose == Purpose::Try && p.checked)) {
            return Err(Error::because(404, "way_off", "This way to sign in is not on. Choose another."));
        }
        let url = p.authorize_url.ok_or_else(|| Error::conflict("Check this provider first."))?;
        // Never taken from the request.
        let address = back_at(&app, &p.address).to_string();
        (p.client_id, Some(p.id), address, (url, p.scopes, p.kind, p.proof_claim.is_some()))
    };
    let (authorize_url, scopes, kind, proof) = page;
    let mut url = url::Url::parse(&authorize_url).map_err(|e| Error::Broken(e.into()))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code").append_pair("client_id", &id).append_pair("redirect_uri", &format!("{address}/sign-in"));
        q.append_pair("scope", &scopes).append_pair("state", &state).append_pair("nonce", &nonce);
        q.append_pair("code_challenge", &challenge).append_pair("code_challenge_method", "S256");
        if kind == "google" {
            q.append_pair("access_type", "offline");
            // Google gives the pass for later checks only when it asks for consent.
            q.append_pair("prompt", if body.purpose == Purpose::SignIn { "select_account" } else { "consent" });
            if proof {
                q.append_pair("claims", r#"{"id_token":{"amr":{"essential":true},"auth_time":{"essential":true}}}"#);
            }
        } else if body.purpose != Purpose::SignIn {
            q.append_pair("prompt", "login");
        }
        if kind == "openid" {
            let oldest = if body.purpose == Purpose::SignIn { ANY_AGE } else { PROOF_LASTS.num_seconds() };
            q.append_pair("max_age", &oldest.to_string());
        }
    }
    let door = Cookie::Door.read(&app, &headers).filter(|d| d.len() == 43).unwrap_or_else(secret);
    sqlx::query(
        "INSERT INTO platform.sign_in_attempt (id, state_hash, browser_hash, provider_id, purpose, session_id, address, nonce, verifier, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(hash(&state))
    .bind(hash(&door))
    .bind(provider_id)
    .bind(body.purpose.name())
    .bind(session)
    .bind(&address)
    .bind(&nonce)
    .bind(&verifier)
    .bind(Utc::now() + TRIP_LASTS)
    .execute(&mut *db)
    .await?;
    Ok(([(header::SET_COOKIE, Cookie::Door.set(&app, &door, TRIP_LASTS.num_seconds())?)], Json(Trip { url: url.into() })).into_response())
}

#[derive(Deserialize, ToSchema)]
pub struct Return {
    /// What the sign-in page sent back in the address.
    pub state: String,
    pub code: Option<String>,
    pub error: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Arrived {
    /// False while the directory has not answered. Send the same request again.
    pub done: bool,
    /// What the trip was for.
    pub purpose: String,
    /// The provider that was tried.
    pub provider: Option<Uuid>,
}

#[derive(FromRow)]
struct Attempt {
    id: Uuid,
    provider_id: Option<Uuid>,
    purpose: String,
    session_id: Option<Uuid>,
    address: String,
    nonce: String,
    verifier: String,
    created_at: DateTime<Utc>,
    returned_at: Option<DateTime<Utc>>,
}

/// Come back from a sign-in page.
#[utoipa::path(post, path = "/v1/session/return", operation_id = "finishSignIn", tag = "Session", security(()), request_body = Return,
    responses((status = 200, body = Arrived), (status = 202, body = Arrived), (status = 401, body = Problem), (status = 403, body = Problem), (status = 429, body = Problem)))]
pub async fn come_back(State(app): State<App>, method: Method, headers: HeaderMap, from: Address, Json(body): Json<Return>) -> Result<Response> {
    auth::same_site(&method, &headers)?;
    let lost = || Error::because(401, "trip_over", "This sign in was already used, took too long, or began in another browser. Start again.");
    let door = Cookie::Door.read(&app, &headers).ok_or_else(lost)?;
    let attempt: Attempt = sqlx::query_as(
        "SELECT id, provider_id, purpose, session_id, address, nonce, verifier, created_at, returned_at FROM platform.sign_in_attempt
         WHERE state_hash = $1 AND browser_hash = $2 AND finished_at IS NULL AND expires_at > now()",
    )
    .bind(hash(&body.state))
    .bind(hash(&door))
    .fetch_optional(&app.pool)
    .await?
    .ok_or_else(lost)?;
    let way = attempt.provider_id.map_or(PASSWORD.to_string(), |p| p.to_string());
    if let Some(seconds) = limits::full(&mut *app.pool.acquire().await?, &limits::STAFF_TRIP, &attempt.id.to_string()).await? {
        return Ok(wait_first(TOO_OFTEN, seconds));
    }

    let mut asked = false;
    if attempt.returned_at.is_none() {
        // Before the code is used, so that the same request can be sent again later.
        if attempt.session_id.is_none()
            && let Some(seconds) = limits::full(&mut *app.pool.acquire().await?, &limits::STAFF_BACK, &counted(&from, &way)).await?
        {
            return Ok(wait_first(FROM_HERE, seconds));
        }
        // Only the first to come back asks, so a code is never sent twice.
        let first = sqlx::query("UPDATE platform.sign_in_attempt SET returned_at = now() WHERE id = $1 AND returned_at IS NULL")
            .bind(attempt.id)
            .execute(&app.pool)
            .await?
            .rows_affected();
        if first == 1 {
            let Some(code) = body.code.filter(|c| !c.is_empty() && c.len() < 8000 && body.error.is_none()) else {
                let why = body.error.unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || "_-. ".contains(*c)).take(60).collect::<String>();
                let told = if why == "access_denied" {
                    "The sign-in page did not let you through. If you did not cancel it yourself, ask whoever runs your directory to give you access to Harbor."
                        .into()
                } else {
                    format!("The sign-in page sent you back without signing you in ({why}). Try again, or ask an administrator.")
                };
                return Err(turn_away(&app, &from, &attempt, &way, "", "sent_back", Error::because(403, "refused", told)).await?);
            };
            let groups_claim = match attempt.provider_id {
                Some(id) => provider(&mut *app.pool.acquire().await?, id).await?.groups_claim,
                None => None,
            };
            let back_to = format!("{}/sign-in", attempt.address);
            let ask = Question::Exchange { way: way.clone(), code, verifier: attempt.verifier.clone(), back_to, nonce: attempt.nonce.clone(), groups_claim };
            app.ask(attempt.id, ask).await?;
            asked = true;
        }
    }
    let arrived = |done| Arrived { done, purpose: attempt.purpose.clone(), provider: attempt.provider_id };
    // One request at a time waits for each trip. Any other looks once, and the page asks again a moment later.
    let answer = if asked { wait(&app, attempt.id).await? } else { directory::answer_to(&app.files, attempt.id).await? };
    let Some(answer) = answer else {
        return Ok((StatusCode::ACCEPTED, Json(arrived(false))).into_response());
    };
    heard(&app, attempt.provider_id, &answer).await?;
    let done = arrive(&app, &headers, &from, &attempt, &way, answer).await;
    directory::forget_answer(&app.files, attempt.id).await?;
    let session = done?;
    let mut response = Json(arrived(true)).into_response();
    response.headers_mut().append(header::SET_COOKIE, Cookie::Door.set(&app, "", 0)?);
    if let Some((token, seconds)) = session {
        response.headers_mut().append(header::SET_COOKIE, Cookie::Session.set(&app, &token, seconds)?);
    }
    Ok(response)
}

/// Waits a little for an answer.
pub(crate) async fn wait(app: &App, id: Uuid) -> Result<Option<Answer>> {
    let until = std::time::Instant::now() + PATIENCE;
    loop {
        if let Some(answer) = directory::answer_to(&app.files, id).await? {
            return Ok(Some(answer));
        }
        if std::time::Instant::now() > until {
            return Ok(None);
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
}

/// Writes a refusal down and gives it back. One that names nobody can come from anybody, so in Activity there is one line
/// an hour for each kind and address. The others are in the program's own log.
async fn turn_away(app: &App, from: &Address, attempt: &Attempt, way: &str, email: &str, kind: &str, why: Error) -> Result<Error> {
    let Error::Told(problem) = &why else { return Ok(why) };
    let unnamed = attempt.session_id.is_none() && email.is_empty();
    let told_already =
        unnamed && limits::full(&mut *app.pool.acquire().await?, &[limits::STAFF_REFUSED], &format!("{} {kind}", from.network())).await?.is_some();
    let mut tx = app.pool.begin().await?;
    sqlx::query("UPDATE platform.sign_in_attempt SET finished_at = now() WHERE id = $1").bind(attempt.id).execute(&mut *tx).await?;
    let actor = json!({ "kind": "harbor", "name": "Sign-in" });
    let after = json!({ "why": problem.detail, "way": way, "email": email, "purpose": attempt.purpose });
    if told_already {
        tracing::info!(kind, way, "a sign in was refused");
    } else {
        audit(&mut tx, &actor, "sign_in.refused", ("sign_in_attempt", attempt.id), None, None, Some(after)).await?;
    }
    if attempt.purpose == "try" {
        let trial = json!({ "at": Utc::now(), "problem": problem.detail, "email": email });
        sqlx::query("UPDATE platform.sign_in_provider SET trial = $2, tried_at = CASE WHEN on_at IS NULL THEN NULL ELSE tried_at END WHERE id = $1")
            .bind(attempt.provider_id)
            .bind(trial)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(why)
}

/// Whether what the provider says is good enough to come in with.
fn admit(p: &Provider, who: &Who) -> Result<()> {
    let no = |why: String| Err(Error::because(403, "refused", why));
    if who.email.is_empty() {
        return no("The provider did not send an email address for you. An administrator can add the email claim there.".into());
    }
    if !who.email_verified {
        return no(format!("The provider does not say that {} is a verified address, so it cannot be used here.", who.email));
    }
    let domain = who.email.rsplit('@').next().unwrap_or_default();
    if !p.domains.iter().any(|d| d == domain) {
        return no(format!("Harbor is not set up for addresses at {domain}. Use your work account."));
    }
    // Anyone can put a company address on a personal Google account. Only `hd` says it is the company's.
    if p.kind == "google" && !who.hosted_domain.as_ref().is_some_and(|hd| p.domains.contains(hd)) {
        return no("This is a personal Google account. Use the one your company gave you.".into());
    }
    let shown = match p.proof_claim.as_deref() {
        Some("amr") => who.amr.iter().any(|a| p.proof_values.contains(a)),
        Some(_) => p.proof_values.contains(&who.acr),
        None => true,
    };
    if !shown {
        return no(
            "Harbor needs a second step, such as a code or a key, and the provider did not say you used one. Set one up with your provider and try again."
                .into(),
        );
    }
    Ok(())
}

type NewSession = Option<(String, i64)>;

async fn arrive(app: &App, headers: &HeaderMap, from: &Address, attempt: &Attempt, way: &str, answer: Answer) -> Result<NewSession> {
    let mut tx = app.pool.begin().await?;
    // Two tabs waiting for the same answer: one of them gets it.
    let mine = sqlx::query("UPDATE platform.sign_in_attempt SET finished_at = now() WHERE id = $1 AND finished_at IS NULL")
        .bind(attempt.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if mine == 0 {
        return Err(Error::because(401, "trip_over", "This sign in was already used. Start again."));
    }
    let (who, sealed) = match answer {
        Answer { trouble: Some(t), .. } => {
            drop(tx);
            let status = if t.kind == TroubleKind::Unreachable { 503 } else { 403 };
            let kind = match t.kind {
                TroubleKind::Gone => "gone",
                TroubleKind::Refused => "refused",
                TroubleKind::Setup => "setup",
                TroubleKind::Unreachable => "unreachable",
            };
            return Err(turn_away(app, from, attempt, way, "", kind, Error::because(status, "refused", t.text)).await?);
        }
        Answer { who: Some(who), sealed, .. } => (who, sealed),
        _ => return Err(Error::Broken(anyhow::anyhow!("the directory answered nothing"))),
    };
    match settle_arrival(app, &mut tx, headers, attempt, way, &who, sealed).await {
        Ok(session) => {
            tx.commit().await?;
            app.publish().await;
            Ok(session)
        }
        Err(e @ Error::Told(_)) => {
            tx.rollback().await?;
            Err(turn_away(app, from, attempt, way, &who.email, "no_email", e).await?)
        }
        Err(e) => Err(e),
    }
}

async fn settle_arrival(
    app: &App,
    db: &mut PgConnection,
    headers: &HeaderMap,
    attempt: &Attempt,
    way: &str,
    who: &Who,
    sealed: Option<String>,
) -> Result<NewSession> {
    let p = match attempt.provider_id {
        Some(id) => Some(provider(db, id).await?),
        None => None,
    };
    match &p {
        Some(p) => {
            // It may have been switched off while the person was away.
            if !p.is_on && attempt.purpose != "try" {
                return Err(Error::because(403, "refused", "This way to sign in was just switched off. Choose another."));
            }
            admit(p, who)?;
        }
        None if !who.email_verified => return Err(Error::because(403, "refused", "Confirm your email address first, then sign in again.")),
        None => {}
    }
    // Google cannot be made to ask again, so what it says about the time is never held against anybody.
    let google = p.as_ref().is_some_and(|p| p.kind == "google");
    if attempt.purpose != "sign_in" && !google && who.auth_time.is_some_and(|t| t < (attempt.created_at - Duration::minutes(1)).timestamp()) {
        return Err(Error::because(403, "refused", "The sign-in page let you through without asking who you are. Sign out there and try again."));
    }
    let known: Option<(Uuid, Uuid)> = sqlx::query_as("SELECT id, staff_user_id FROM platform.staff_identity WHERE issuer = $1 AND subject = $2 FOR UPDATE")
        .bind(&who.issuer)
        .bind(&who.subject)
        .fetch_optional(&mut *db)
        .await?;

    if attempt.purpose == "sign_in" {
        let (staff, new) = match known {
            Some((_, staff)) => (staff, false),
            None => (newcomer(app, db, way, who).await?, true),
        };
        let identity = keep_identity(db, staff, attempt.provider_id, who, sealed).await?;
        if new {
            let name: (String,) = sqlx::query_as("SELECT name FROM platform.staff_user WHERE id = $1").bind(staff).fetch_one(&mut *db).await?;
            let actor = json!({ "kind": "staff", "id": staff, "name": name.0 });
            audit(db, &actor, "staff.way_added", ("staff_user", staff), None, None, Some(json!({ "way": way, "email": who.email }))).await?;
        }
        // Whoever was signed in here before is not any more.
        if let Some(old) = Cookie::Session.read(app, headers) {
            sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE token_hash = $1 AND ended_at IS NULL")
                .bind(hash(&old))
                .execute(&mut *db)
                .await?;
        }
        // Coming in on a sign in that the provider remembered proves no more than that one did, and one that does not say
        // when it was proves nothing.
        let said = who.auth_time.and_then(|t| DateTime::from_timestamp(t, 0));
        return start(app, db, staff, Some(identity), said, &device(headers)).await.map(Some);
    }

    // Everything else happens inside a session that is still there, in this same browser.
    let session = here(db, app, headers).await?;
    if Some(session.id) != attempt.session_id {
        return Err(Error::because(401, "trip_over", "You signed in again in the meantime. Start over."));
    }
    let actor = json!({ "kind": "staff", "id": session.staff, "name": session.name });
    if attempt.purpose == "link" {
        may_add(db, &session, attempt, who).await?;
    }
    match attempt.purpose.as_str() {
        "again" => {
            if known.is_none_or(|(id, _)| Some(id) != session.identity) {
                return Err(Error::because(403, "refused", format!("That was another account. Use the one {} came in with.", session.name)));
            }
            keep_identity(db, session.staff, attempt.provider_id, who, sealed).await?;
            // It opens the screen either way. For more, the provider has to say that it asked just now.
            let began = (attempt.created_at - Duration::minutes(1)).timestamp();
            let (token, left) = proved(db, session.id, who.auth_time.is_some_and(|t| t >= began)).await?;
            audit(db, &actor, "session.proved_again", ("staff_user", session.staff), None, None, None).await?;
            Ok(Some((token, left)))
        }
        "link" => {
            if known.is_some_and(|(_, staff)| staff != session.staff) {
                return Err(Error::because(403, "refused", "That account already belongs to someone else in Harbor."));
            }
            keep_identity(db, session.staff, attempt.provider_id, who, sealed).await?;
            audit(db, &actor, "staff.way_added", ("staff_user", session.staff), None, None, Some(json!({ "way": way, "email": who.email }))).await?;
            Ok(None)
        }
        _ => {
            // Trying a provider also gives the administrator that way in, so they are never locked out by it. Not where
            // that would open more than the way they came in with.
            let free = known.is_some() || may_add(db, &session, attempt, who).await.is_ok();
            if free && known.is_none_or(|(_, staff)| staff == session.staff) {
                keep_identity(db, session.staff, attempt.provider_id, who, sealed.clone()).await?;
            }
            let trial = json!({
                "at": Utc::now(), "problem": null, "email": who.email, "name": who.name, "groups": who.groups, "amr": who.amr, "acr": who.acr,
                "says_when": who.auth_time.is_some(), "can_check_again": sealed.is_some(),
            });
            sqlx::query("UPDATE platform.sign_in_provider SET trial = $2, tried_at = now(), updated_at = now() WHERE id = $1")
                .bind(attempt.provider_id)
                .bind(&trial)
                .execute(&mut *db)
                .await?;
            audit(db, &actor, "provider.tried", ("sign_in_provider", attempt.provider_id.unwrap_or_default()), None, None, None).await?;
            Ok(None)
        }
    }
}

/// Whether a new directory account may be added from this session. A role that counts only with the directory would be worth
/// nothing if whoever has the password could bring an account of their own.
async fn may_add(db: &mut PgConnection, session: &Here, attempt: &Attempt, who: &Who) -> Result<()> {
    if session.came == Came::Emergency {
        return Err(sign_in_rule::not_in_an_emergency());
    }
    if session.came == Came::Directory || attempt.provider_id.is_none() || who.email.eq_ignore_ascii_case(&session.email) {
        return Ok(());
    }
    let (waits,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id WHERE h.staff_user_id = $1 AND h.identity_id IS NULL AND r.needs_directory)",
    )
    .bind(session.staff)
    .fetch_one(db)
    .await?;
    if !waits {
        return Ok(());
    }
    Err(Error::because(
        403,
        "refused",
        format!("Your role needs the company directory, so only the account of {} can be added here. Use that one, or ask an administrator.", session.email),
    ))
}

/// The staff member for someone this directory has not sent before.
async fn newcomer(app: &App, db: &mut PgConnection, way: &str, who: &Who) -> Result<Uuid> {
    let found: Option<(Uuid, Option<String>)> = sqlx::query_as("SELECT id, invited_to FROM platform.staff_user WHERE lower(email) = lower($1) FOR UPDATE")
        .bind(&who.email)
        .fetch_optional(&mut *db)
        .await?;
    if let Some((id, invited_to)) = found {
        // The invitation names the one way in. The same email from anywhere else proves nothing.
        if invited_to.as_deref() != Some(way) {
            return Err(Error::because(
                403,
                "refused",
                "Someone with this email already signs in to Harbor another way. Sign in that way, then add this one under your profile.",
            ));
        }
        sqlx::query("UPDATE platform.staff_user SET invited_to = NULL WHERE id = $1").bind(id).execute(&mut *db).await?;
        return Ok(id);
    }
    let name = if who.name.is_empty() { who.email.split('@').next().unwrap_or_default() } else { &who.name };
    if way != PASSWORD {
        // Known to the company, and without a role until someone gives one.
        return auth::ensure_staff(db, &who.email, name).await;
    }
    // One at a time, so that only one person can be the first.
    let unused: Option<(bool,)> = sqlx::query_as("UPDATE platform.sign_in_setting SET first_admin_at = now() WHERE first_admin_at IS NULL RETURNING true")
        .fetch_optional(&mut *db)
        .await?;
    if unused.is_some() && app.sign_in.first_admin.as_ref().is_some_and(|a| a.eq_ignore_ascii_case(&who.email)) {
        let staff = auth::ensure_staff(db, &who.email, name).await?;
        if auth::first_administrator(db, staff).await? {
            return Ok(staff);
        }
    }
    // The change above is undone with the rest.
    Err(Error::because(403, "refused", "Nobody has invited this address to Harbor. Ask an administrator."))
}

/// Opens the same session again under a new token, so one that was copied while the screen was locked is worth nothing.
/// Gives it and how long it still lasts.
pub(crate) async fn proved(db: &mut PgConnection, session: Uuid, just_now: bool) -> Result<(String, i64)> {
    let token = secret();
    let (left,): (i64,) = sqlx::query_as(
        "UPDATE platform.staff_session SET token_hash = $2, proved_at = CASE WHEN $3 THEN now() ELSE proved_at END, last_seen_at = now(), locked_at = NULL WHERE id = $1
         RETURNING GREATEST(extract(epoch FROM expires_at - now())::bigint, 0)",
    )
    .bind(session)
    .bind(hash(&token))
    .bind(just_now)
    .fetch_one(db)
    .await?;
    Ok((token, left))
}

async fn keep_identity(db: &mut PgConnection, staff: Uuid, provider: Option<Uuid>, who: &Who, sealed: Option<String>) -> Result<Uuid> {
    // A password account always has a second step. A directory may say so, or insist on it for Harbor.
    let two_step = provider.is_none() || who.amr.iter().any(|a| a == "mfa");
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO platform.staff_identity (id, staff_user_id, provider_id, issuer, subject, email, groups, sealed, two_step, says_when)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9 OR EXISTS (SELECT 1 FROM platform.sign_in_provider WHERE id = $3 AND proof_claim IS NOT NULL) OR NULL,
           $10 AND NOT EXISTS (SELECT 1 FROM platform.sign_in_provider WHERE id = $3 AND kind = 'google'))
         ON CONFLICT (issuer, subject) DO UPDATE SET says_when = excluded.says_when, provider_id = excluded.provider_id, email = excluded.email, groups = excluded.groups, two_step = excluded.two_step,
           -- some providers give a pass only the first time
           sealed = COALESCE(excluded.sealed, platform.staff_identity.sealed), checked_at = now(), asked = NULL, last_sign_in_at = now()
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(staff)
    .bind(provider)
    .bind(&who.issuer)
    .bind(&who.subject)
    .bind(&who.email)
    .bind(&who.groups)
    .bind(sealed)
    .bind(two_step)
    .bind(who.auth_time.is_some())
    .fetch_one(db)
    .await?;
    Ok(id)
}

// ------------------------------------------------------------------ sessions

/// "Safari on a Mac". No version and no address is kept.
pub(crate) fn device(headers: &HeaderMap) -> String {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let first = |list: &[(&str, &'static str)]| list.iter().find(|(mark, _)| agent.contains(mark)).map(|(_, name)| *name);
    let browser = first(&[("Edg", "Edge"), ("Firefox", "Firefox"), ("Chrome", "Chrome"), ("CriOS", "Chrome"), ("Safari", "Safari")]);
    let system = first(&[
        ("iPhone", "an iPhone"),
        ("iPad", "an iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS", "a Mac"),
        ("CrOS", "a Chromebook"),
        ("Linux", "Linux"),
    ]);
    match (browser, system) {
        (Some(b), Some(s)) => format!("{b} on {s}"),
        (Some(one), None) | (None, Some(one)) => one.into(),
        (None, None) => "A browser".into(),
    }
}

/// Starts a session for a staff member. `proved` is when they showed who they are, and none when nobody said. Gives its
/// token and how long it lasts.
pub(crate) async fn start(
    app: &App,
    db: &mut PgConnection,
    staff: Uuid,
    identity: Option<Uuid>,
    proved: Option<DateTime<Utc>>,
    device: &str,
) -> Result<(String, i64)> {
    let token = secret();
    let row: Option<(String,)> = sqlx::query_as("UPDATE platform.staff_user SET last_sign_in_at = now(), problem = CASE WHEN last_sign_in_at IS NOT NULL THEN problem END WHERE id = $1 AND disabled_at IS NULL RETURNING name")
        .bind(staff)
        .fetch_optional(&mut *db)
        .await?;
    let (name,) = row.ok_or_else(|| Error::because(403, "refused", "Your access to Harbor was switched off. Ask an administrator."))?;
    let emergency = matches!(sign_in_rule::entry(db, staff, identity).await?, Entry::Emergency);
    let (hours,): (i32,) = sqlx::query_as(
        "INSERT INTO platform.staff_session (token_hash, staff_user_id, identity_id, device, emergency, expires_at, proved_at)
         SELECT $1, $2, $3, $4, $5, now() + make_interval(hours => CASE WHEN $5 THEN LEAST(session_hours, $6) ELSE session_hours END), CASE WHEN $7 < now() THEN $7 WHEN $7 IS NOT NULL THEN now() END
         FROM platform.sign_in_setting RETURNING (extract(epoch FROM expires_at - now()) / 3600)::int",
    )
    .bind(hash(&token))
    .bind(staff)
    .bind(identity)
    .bind(device)
    .bind(emergency)
    .bind(EMERGENCY_HOURS)
    .bind(proved)
    .fetch_one(&mut *db)
    .await?;
    let actor = json!({ "kind": "staff", "id": staff, "name": name });
    audit(db, &actor, "session.started", ("staff_user", staff), None, None, Some(json!({ "device": device }))).await?;
    if emergency {
        sign_in_rule::used(app, db, "signed_in", staff, &actor).await?;
    }
    Ok((token, i64::from(hours) * 3600))
}

#[derive(Deserialize, ToSchema)]
pub struct LinkSignIn {
    /// The code from the link.
    pub token: String,
}

/// Sign in with a link that works once.
#[utoipa::path(post, path = "/v1/session", operation_id = "signInWithLink", tag = "Session", security(()), request_body = LinkSignIn,
    responses((status = 204), (status = 401, body = Problem)))]
pub async fn sign_in(State(app): State<App>, headers: HeaderMap, Json(body): Json<LinkSignIn>) -> Result<Response> {
    // A team gives none out itself. The front door makes one for whoever made the team, and the
    // operator one when an administrator lets them in.
    if !app.sign_in.links && app.team.is_none() {
        return Err(Error::because(404, "way_off", "Links are not used here."));
    }
    // Another site must not be able to sign someone in as somebody else.
    auth::same_site(&Method::POST, &headers)?;
    let mut tx = app.pool.begin().await?;
    let staff: Option<(Uuid,)> = sqlx::query_as(
        "UPDATE platform.sign_in_link SET used_at = now()
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() RETURNING staff_user_id",
    )
    .bind(hash(&body.token))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((staff,)) = staff else {
        return Err(Error::because(401, "link_used", "This link was already used or has expired. Ask for a new one."));
    };
    if let Some(old) = Cookie::Session.read(&app, &headers) {
        sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE token_hash = $1 AND ended_at IS NULL").bind(hash(&old)).execute(&mut *tx).await?;
    }
    let (token, seconds) = start(&app, &mut tx, staff, None, Some(Utc::now()), &device(&headers)).await?;
    tx.commit().await?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, Cookie::Session.set(&app, &token, seconds)?)]).into_response())
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    staff_user_id: Uuid,
    identity_id: Option<Uuid>,
    provider_id: Option<Uuid>,
    name: String,
    email: String,
    proved_at: Option<DateTime<Utc>>,
    last_seen_at: DateTime<Utc>,
    locked_at: Option<DateTime<Utc>>,
    idle_minutes: i32,
    checked_at: Option<DateTime<Utc>>,
    asked: Option<Uuid>,
    groups_claim: Option<String>,
    emergency: bool,
}

impl Row {
    fn came(&self) -> Came {
        match (self.emergency, self.provider_id) {
            (true, _) => Came::Emergency,
            (false, Some(_)) => Came::Directory,
            (false, None) => Came::Otherwise,
        }
    }
}

/// Reads the session behind a token. Whoever needs the directory and came in another way has none, whenever that rule began.
async fn row(db: &mut PgConnection, token: &str) -> Result<Row> {
    sqlx::query_as(
        "SELECT s.id, s.staff_user_id, s.identity_id, i.provider_id, u.name, u.email, s.proved_at, s.last_seen_at, s.locked_at, c.idle_minutes,
           i.checked_at, i.asked, p.groups_claim, s.emergency
         FROM platform.staff_session s JOIN platform.staff_user u ON u.id = s.staff_user_id CROSS JOIN platform.sign_in_setting c
         LEFT JOIN platform.staff_identity i ON i.id = s.identity_id LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id
         WHERE s.token_hash = $1 AND s.ended_at IS NULL AND s.expires_at > now() AND u.disabled_at IS NULL AND (p.id IS NULL OR p.on_at IS NOT NULL)
           AND CASE WHEN s.emergency THEN c.emergency_id = u.id AND EXISTS (SELECT 1 FROM platform.administrator WHERE id = u.id)
             ELSE NOT c.directory_only OR u.support OR p.id IS NOT NULL END",
    )
    .bind(hash(token))
    .fetch_optional(db)
    .await?
    .ok_or_else(Error::signed_out)
}

struct Here {
    id: Uuid,
    staff: Uuid,
    identity: Option<Uuid>,
    name: String,
    email: String,
    came: Came,
    /// The way they came in, unless it was a link.
    way: Option<String>,
}

/// The session of this browser, locked or not. Good only for proving who you are again.
async fn here(db: &mut PgConnection, app: &App, headers: &HeaderMap) -> Result<Here> {
    let r = row(db, &Cookie::Session.read(app, headers).ok_or_else(Error::signed_out)?).await?;
    let way = r.identity_id.map(|_| r.provider_id.map_or(PASSWORD.into(), |p| p.to_string()));
    Ok(Here { id: r.id, staff: r.staff_user_id, identity: r.identity_id, came: r.came(), name: r.name, email: r.email, way })
}

pub struct Live {
    pub id: Uuid,
    pub staff: Uuid,
    pub identity: Option<Uuid>,
    pub name: String,
    pub email: String,
    pub proved_at: Option<DateTime<Utc>>,
    pub came: Came,
}

fn locked() -> Error {
    Error::because(401, "locked", "Harbor is locked. Show that it is you to carry on.")
}

/// The open session behind a token. Asks the directory again when its last answer is getting old.
pub async fn live(app: &App, token: &str) -> Result<Live> {
    let mut r = row(&mut *app.pool.acquire().await.map_err(Error::no_connection)?, token).await?;
    let lock = async || {
        sqlx::query("UPDATE platform.staff_session SET locked_at = COALESCE(locked_at, now()) WHERE id = $1")
            .bind(r.id)
            .execute(&app.pool)
            .await
            .map(|_| locked())
    };
    if r.locked_at.is_some() {
        return Err(locked());
    }
    if r.last_seen_at < Utc::now() - Duration::minutes(r.idle_minutes.into()) {
        return Err(lock().await?);
    }
    if let (Some(identity), Some(checked_at)) = (r.identity_id, r.checked_at)
        && checked_at < Utc::now() - ASK_AFTER
    {
        let old = checked_at < Utc::now() - ANSWER_LASTS;
        let asked = match ask_again(app, identity, r.provider_id, r.groups_claim.clone()).await? {
            Some(asked) => Some(asked),
            None => r.asked,
        };
        match asked {
            Some(asked) => {
                // An answer that still counts leaves time. One that does not has to be waited for.
                let answer = if old { wait(app, asked).await? } else { directory::answer_to(&app.files, asked).await? };
                if let Some(answer) = answer {
                    heard(app, r.provider_id, &answer).await?;
                    settle(app, identity, asked, answer).await?;
                }
            }
            // The provider gives no pass to ask with, so the person shows it themselves.
            None if old => return Err(lock().await?),
            None => {}
        }
        r = row(&mut *app.pool.acquire().await?, token).await?;
        if r.checked_at.is_some_and(|c| c < Utc::now() - ANSWER_LASTS) {
            return Err(Error::because(401, "checking", "Harbor is checking with your directory. This takes a moment."));
        }
    }
    Ok(Live { id: r.id, staff: r.staff_user_id, identity: r.identity_id, came: r.came(), name: r.name, email: r.email, proved_at: r.proved_at })
}

/// Asks whether the directory still knows this person. Nothing when it was asked just now, or cannot be asked.
async fn ask_again(app: &App, identity: Uuid, provider: Option<Uuid>, groups_claim: Option<String>) -> Result<Option<Uuid>> {
    let id = Uuid::now_v7();
    let sealed: Option<(String,)> = sqlx::query_as(
        "UPDATE platform.staff_identity SET asked = $2, asked_at = now()
         WHERE id = $1 AND sealed IS NOT NULL AND checked_at < now() - $3::interval AND (asked_at IS NULL OR asked_at < now() - interval '1 minute' OR
           (asked IS NULL AND asked_at < now() - interval '15 seconds')) RETURNING sealed",
    )
    .bind(identity)
    .bind(id)
    .bind(ASK_AFTER)
    .fetch_optional(&app.pool)
    .await?;
    let Some((sealed,)) = sealed else { return Ok(None) };
    let way = provider.map_or(PASSWORD.into(), |p| p.to_string());
    app.ask(id, Question::Still { way, sealed, groups_claim }).await?;
    Ok(Some(id))
}

async fn settle(app: &App, identity: Uuid, asked: Uuid, answer: Answer) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let gone = answer.trouble.as_ref().is_some_and(|t| matches!(t.kind, TroubleKind::Gone));
    let good = answer.trouble.is_none();
    let refused = answer.trouble.as_ref().is_some_and(|t| t.kind == TroubleKind::Refused);
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE platform.staff_identity i SET asked = NULL, checked_at = CASE WHEN $3 THEN now() ELSE checked_at END,
           sealed = CASE WHEN $6 THEN NULL ELSE COALESCE($4, sealed) END, groups = COALESCE($5, groups)
         FROM platform.staff_user u WHERE i.id = $1 AND i.asked = $2 AND u.id = i.staff_user_id RETURNING u.id, u.name",
    )
    .bind(identity)
    .bind(asked)
    .bind(good)
    .bind(answer.sealed)
    .bind(answer.who.map(|w| w.groups))
    // A pass that no longer works is thrown away, and the person signs in again.
    .bind(gone || refused)
    .fetch_optional(&mut *tx)
    .await?;
    if let (Some((staff, name)), true) = (&row, gone) {
        let ended = sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE identity_id = $1 AND ended_at IS NULL")
            .bind(identity)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let actor = json!({ "kind": "harbor", "name": "Harbor" });
        let after = json!({ "name": name, "why": answer.trouble.map(|t| t.text), "sessions": ended });
        audit(&mut tx, &actor, "session.ended_by_directory", ("staff_user", *staff), None, None, Some(after)).await?;
    }
    tx.commit().await?;
    if row.is_some() {
        directory::forget_answer(&app.files, asked).await?;
    }
    Ok(())
}

#[derive(Serialize, ToSchema)]
pub struct Session {
    pub id: Uuid,
    pub name: String,
    pub email: String,
    /// `staff` or `key`.
    pub kind: String,
    /// Each permission held, with the clubs it is held at. Null is every club.
    pub permissions: BTreeMap<String, Option<Vec<Uuid>>>,
    /// Minutes without use before the screen locks. Null for a key.
    pub idle_minutes: Option<i32>,
    /// Until when the most serious actions need no new sign in.
    pub proved_until: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    /// How they can show who they are once more: `sign_in`, `passkey`, both or neither.
    pub proves_by: Vec<String>,
    /// When a passkey of theirs that waits begins to count.
    pub passkey_from: Option<DateTime<Utc>>,
    /// Passkeys that do not count yet, your own first: only yours, or everybody's for whoever looks after all staff. At most 25.
    pub passkeys_waiting: Vec<PasskeyNotice>,
    /// How many of them there are.
    pub passkeys_waiting_count: i64,
    /// How this person signed in. Null for a one time link.
    pub way: Option<Way>,
    /// Whether this is the emergency administrator, who can only repair how staff sign in.
    pub emergency: bool,
    /// Roles this person holds that count only after a sign in with the company directory.
    pub waiting_roles: Vec<String>,
    /// What happened with the emergency account since this administrator last read it.
    pub notices: Vec<EmergencyNotice>,
    /// The name of the team, on a server that holds many.
    pub team: Option<String>,
    /// How far this Harbor is set up, only for somebody who may do it. Null also until it is known.
    pub setup: Option<setup::SetupLeft>,
    /// Whether this person teaches, so that they have a day of their own.
    pub coach: bool,
    /// What this server can do that an older one cannot: `bulk` for work on many rows of a list, `views` for saved views. `members` where members have pages.
    pub has: Vec<String>,
    /// The lists a view can be saved of, and that can be written to a file, among those this person sees.
    pub lists: Vec<String>,
}

/// Who is signed in, and what they may do.
#[utoipa::path(get, path = "/v1/session", operation_id = "readSession", tag = "Session", responses((status = 200, body = Session), (status = 401, body = Problem)))]
pub async fn current(State(app): State<App>, Someone(caller): Someone) -> Result<Json<Session>> {
    let permissions = caller.access().list();
    let waiting_roles = caller.access().waiting();
    let emergency = caller.in_an_emergency();
    let notices = match &caller {
        Caller::Staff { id, .. } if caller.is_administrator() && !emergency => sign_in_rule::unread(&mut *app.pool.acquire().await?, *id).await?,
        _ => vec![],
    };
    let team = app.team.as_ref().map(|t| t.name.clone());
    let mut has = ["bulk", "views"].map(String::from).to_vec();
    if open::to_members(&app) {
        has.push("members".into());
    }
    let kept = KINDS.iter().filter(|k| caller.person().is_ok() && k.mine(&caller).is_ok());
    let lists = kept.map(|k| (k.list)().name.to_string()).collect();
    match caller {
        Caller::Key { id, name, .. } => Ok(Json(Session {
            id,
            name,
            email: String::new(),
            kind: "key".into(),
            permissions,
            idle_minutes: None,
            proved_until: None,
            proves_by: vec![],
            passkey_from: None,
            passkeys_waiting: vec![],
            passkeys_waiting_count: 0,
            expires_at: None,
            way: None,
            emergency,
            waiting_roles,
            notices,
            team,
            setup: None,
            coach: false,
            has,
            lists,
        })),
        Caller::Staff { id, name, email, session, proved_at, .. } => {
            type More = (i32, DateTime<Utc>, bool, Option<Uuid>, Option<String>, Option<String>, bool);
            let (idle, expires_at, by_link, way, way_name, kind, coach): More = sqlx::query_as(
                "SELECT c.idle_minutes, s.expires_at, s.identity_id IS NULL, p.id, p.name, p.kind, EXISTS (SELECT 1 FROM bookings.instructor WHERE staff_user_id = s.staff_user_id AND state = 'active')
                 FROM platform.staff_session s CROSS JOIN platform.sign_in_setting c
                 LEFT JOIN platform.staff_identity i ON i.id = s.identity_id LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE s.id = $1",
            )
            .bind(session)
            .fetch_one(&app.pool)
            .await?;
            let way = match (way, way_name, kind) {
                (Some(id), Some(name), Some(kind)) => Some(Way { id: id.to_string(), name, kind }),
                _ if by_link => None,
                _ => Some(password_way()),
            };
            // The emergency administrator comes in with a password, and only repairs how staff sign in.
            let (proofs, (passkeys_waiting, passkeys_waiting_count)) = if emergency {
                (staff_passkeys::Proofs { sign_in: true, ..Default::default() }, (vec![], 0))
            } else {
                let mut db = app.pool.acquire().await?;
                let all = permissions.get("staff.manage") == Some(&None);
                (staff_passkeys::proofs(&mut db, session).await?, staff_passkeys::waiting(&mut db, id, all, staff_passkeys::TOLD).await?)
            };
            let setup = match permissions.get("settings.manage") {
                // The emergency administrator only repairs how staff sign in.
                Some(None) if !emergency => setup::left(&mut *app.pool.acquire().await?).await?,
                _ => None,
            };
            Ok(Json(Session {
                id,
                name,
                email,
                kind: "staff".into(),
                permissions,
                idle_minutes: Some(idle),
                proved_until: proved_at.map(|at| at + PROOF_LASTS),
                proves_by: [("sign_in", proofs.sign_in), ("passkey", proofs.passkey)].into_iter().filter(|(_, can)| *can).map(|(how, _)| how.into()).collect(),
                passkey_from: proofs.passkey_from,
                passkeys_waiting,
                passkeys_waiting_count,
                expires_at: Some(expires_at),
                way,
                emergency,
                waiting_roles,
                notices,
                team,
                setup,
                coach,
                has,
                lists,
            }))
        }
    }
}

/// Counts a request as use, at most once a minute.
pub async fn seen(app: &App, session: Uuid, headers: &HeaderMap) -> Result<()> {
    if !headers.contains_key(QUIET_HEADER) {
        sqlx::query("UPDATE platform.staff_session SET last_seen_at = now() WHERE id = $1 AND last_seen_at < now() - interval '1 minute'")
            .bind(session)
            .execute(&app.pool)
            .await?;
    }
    Ok(())
}

#[derive(Serialize, ToSchema)]
pub struct SignedOut {
    /// Where to send the browser so that the sign-in page forgets it too.
    pub go_to: Option<String>,
}

#[utoipa::path(delete, path = "/v1/session", operation_id = "signOut", tag = "Session", security(()), responses((status = 200, body = SignedOut)))]
pub async fn sign_out(State(app): State<App>, method: Method, headers: HeaderMap) -> Result<Response> {
    auth::same_site(&method, &headers)?;
    // A locked session can be signed out of as well.
    let mut tx = app.pool.begin().await?;
    let found = here(&mut tx, &app, &headers).await.ok();
    let mut go_to = None;
    if let Some(s) = found {
        sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE id = $1").bind(s.id).execute(&mut *tx).await?;
        audit(&mut tx, &json!({ "kind": "staff", "id": s.staff, "name": s.name }), "session.ended", ("staff_user", s.staff), None, None, None).await?;
        if s.way.as_deref() == Some(PASSWORD) {
            go_to = app.sign_in.password.as_ref().map(|p| p.sign_out_url.clone());
        }
    }
    tx.commit().await?;
    Ok(([(header::SET_COOKIE, Cookie::Session.set(&app, "", 0)?)], Json(SignedOut { go_to })).into_response())
}

/// Lock this screen. Opening it again takes a new sign in.
#[utoipa::path(post, path = "/v1/session/lock", operation_id = "lockSession", tag = "Session", responses((status = 204), (status = 409, body = Problem)))]
pub async fn lock(State(app): State<App>, Someone(caller): Someone) -> Result<StatusCode> {
    caller.person()?;
    if let Caller::Staff { session, .. } = caller {
        sqlx::query("UPDATE platform.staff_session SET locked_at = now() WHERE id = $1 AND ended_at IS NULL").bind(session).execute(&app.pool).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OpenSession {
    pub id: Uuid,
    /// The browser and the kind of machine.
    pub device: String,
    pub started_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub locked: bool,
    /// Whether it is the one asking.
    pub here: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OwnWay {
    /// Null for the password account.
    pub provider_id: Option<Uuid>,
    pub name: String,
    pub email: String,
    pub last_sign_in_at: DateTime<Utc>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OwnRole {
    pub name: String,
    pub about: String,
    /// Null is every club.
    pub clubs: Option<Vec<Uuid>>,
    /// The region it is over, which these clubs are in.
    pub region: Option<String>,
    /// The directory group it came from.
    pub group: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct StaffProfile {
    pub name: String,
    pub email: String,
    pub roles: Vec<OwnRole>,
    pub ways: Vec<OwnWay>,
    /// Where to add a passkey to a password account, for someone who has one.
    pub add_passkey_url: Option<String>,
    /// Passkeys of Harbor's own, which show that it is still you.
    pub passkeys: Vec<StaffPasskey>,
    pub sessions: Vec<OpenSession>,
}

/// Your own account: what you may do, how you sign in, and where you are signed in.
#[utoipa::path(get, path = "/v1/session/profile", operation_id = "readProfile", tag = "Session", responses((status = 200, body = StaffProfile)))]
pub async fn profile(State(app): State<App>, Someone(caller): Someone) -> Result<Json<StaffProfile>> {
    let staff = caller.person()?;
    let Caller::Staff { session, name, email, .. } = caller else { return Err(Error::signed_out()) };
    let roles = sqlx::query_as(
        "SELECT r.name, r.about, h.clubs, g.name AS region, h.by_group AS \"group\" FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id
         LEFT JOIN platform.region g ON g.id = h.region_id WHERE h.staff_user_id = $1
           AND (h.identity_id IS NULL OR h.identity_id = (SELECT identity_id FROM platform.staff_session WHERE id = $2)) ORDER BY 1, 4 NULLS FIRST, 5 NULLS FIRST",
    )
    .bind(staff)
    .bind(session)
    .fetch_all(&app.pool)
    .await?;
    let ways: Vec<OwnWay> = sqlx::query_as(
        "SELECT i.provider_id, COALESCE(p.name, 'Email and password') AS name, i.email, i.last_sign_in_at FROM platform.staff_identity i
         LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE i.staff_user_id = $1 AND p.removed_at IS NULL ORDER BY i.created_at",
    )
    .bind(staff)
    .fetch_all(&app.pool)
    .await?;
    let sessions = sqlx::query_as(
        "SELECT id, device, created_at AS started_at, last_seen_at, expires_at, locked_at IS NOT NULL AS locked, id = $2 AS here FROM platform.staff_session
         WHERE staff_user_id = $1 AND ended_at IS NULL AND expires_at > now() ORDER BY id = $2 DESC, last_seen_at DESC",
    )
    .bind(staff)
    .bind(session)
    .fetch_all(&app.pool)
    .await?;
    let add_passkey_url = app.sign_in.password.as_ref().filter(|_| ways.iter().any(|w| w.provider_id.is_none())).map(|p| p.add_passkey_url.clone());
    let passkeys = staff_passkeys::of(&mut *app.pool.acquire().await?, staff).await?;
    Ok(Json(StaffProfile { name, email, roles, ways, add_passkey_url, passkeys, sessions }))
}

/// Sign out somewhere else.
#[utoipa::path(delete, path = "/v1/session/open/{id}", operation_id = "endSession", tag = "Session", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn end(State(app): State<App>, Someone(caller): Someone, Path(id): Path<Uuid>) -> Result<StatusCode> {
    let staff = caller.person()?;
    let mut tx = app.pool.begin().await?;
    let ended = sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE id = $1 AND staff_user_id = $2 AND ended_at IS NULL")
        .bind(id)
        .bind(staff)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if ended == 0 {
        return Err(Error::not_found("open session"));
    }
    audit(&mut tx, &caller.actor(), "session.ended", ("staff_user", staff), None, None, None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ends every session of someone. Says how many there were.
pub async fn end_all(db: &mut PgConnection, staff: Uuid) -> Result<u64> {
    let ended = sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE staff_user_id = $1 AND ended_at IS NULL").bind(staff).execute(db).await?;
    Ok(ended.rows_affected())
}

// ------------------------------------------------------------------ settings

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SignInSettings {
    /// Minutes without use before a screen locks, from 5 to 240.
    pub idle_minutes: i32,
    /// Hours before everyone signs in again, 12 at most.
    pub session_hours: i32,
}

#[utoipa::path(get, path = "/v1/sign-in/settings", operation_id = "readSignInSettings", tag = "Administration", responses((status = 200, body = SignInSettings)))]
pub async fn settings(State(app): State<App>, caller: Caller) -> Result<Response> {
    caller.need("settings.manage")?;
    let (idle_minutes, session_hours, version): (i32, i32, i32) =
        sqlx::query_as("SELECT idle_minutes, session_hours, version FROM platform.sign_in_setting").fetch_one(&app.pool).await?;
    Ok(([(header::ETAG, crate::change::etag(version)?)], Json(SignInSettings { idle_minutes, session_hours })).into_response())
}

#[utoipa::path(put, path = "/v1/sign-in/settings", operation_id = "saveSignInSettings", tag = "Administration", request_body = SignInSettings,
    params(("If-Match" = String, Header)), responses((status = 200, body = SignInSettings), (status = 412, body = Problem)))]
pub async fn save_settings(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SignInSettings>) -> Result<crate::change::Answer> {
    use crate::change::{self, Begin};
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    if !(5..=240).contains(&body.idle_minutes) {
        return Err(Error::invalid("idle_minutes", "Choose from 5 to 240 minutes."));
    }
    if !(1..=12).contains(&body.session_hours) {
        return Err(Error::invalid("session_hours", "Choose from 1 to 12 hours."));
    }
    let expected = change::expected_version(&headers)?;
    let mut c = match change::begin(&app, &caller, &headers, &(&body, expected), "saveSignInSettings").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let (idle, hours, version): (i32, i32, i32) =
        sqlx::query_as("SELECT idle_minutes, session_hours, version FROM platform.sign_in_setting FOR UPDATE").fetch_one(&mut *c.tx).await?;
    if version != expected {
        return Err(Error::stale());
    }
    sqlx::query("UPDATE platform.sign_in_setting SET idle_minutes = $1, session_hours = $2, version = version + 1")
        .bind(body.idle_minutes)
        .bind(body.session_hours)
        .execute(&mut *c.tx)
        .await?;
    let before = json!({ "idle_minutes": idle, "session_hours": hours });
    let after = serde_json::to_value(&body)?;
    audit(&mut c.tx, &caller.actor(), "sign_in.settings_changed", ("sign_in_setting", Uuid::nil()), None, Some(before), Some(after)).await?;
    change::event(&mut c.tx, &caller.actor(), "sign_in.settings_changed", ("sign_in_setting", Uuid::nil()), version + 1, Value::Null).await?;
    let answer = change::Answer::new(StatusCode::OK, version + 1, &body)?;
    c.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_only_come_back_to_plain_addresses() {
        assert_eq!(origin("https://harbor.example.com/").unwrap(), "https://harbor.example.com");
        assert_eq!(origin("http://127.0.0.1:4611").unwrap(), "http://127.0.0.1:4611");
        for bad in [
            "http://harbor.example.com",
            "https://a.example.com/x",
            "https://a.example.com?x=1",
            "https://u@a.example.com",
            "javascript:alert(1)",
            "//a.example.com",
            "",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_provider_has_to_say_enough() {
        let p = |kind: &str, proof: Option<&str>, values: &[&str]| Provider {
            id: Uuid::nil(),
            kind: kind.into(),
            client_id: String::new(),
            address: String::new(),
            domains: vec!["tidewater.example.com".into()],
            groups_claim: None,
            proof_claim: proof.map(Into::into),
            proof_values: values.iter().map(|v| v.to_string()).collect(),
            authorize_url: None,
            scopes: String::new(),
            checked: true,
            is_on: true,
        };
        let who = Who { email: "grace@tidewater.example.com".into(), email_verified: true, amr: vec!["pwd".into()], ..Who::default() };
        assert!(admit(&p("okta", None, &[]), &who).is_ok());
        assert!(admit(&p("okta", None, &[]), &Who { email_verified: false, ..who.clone() }).is_err());
        assert!(admit(&p("okta", None, &[]), &Who { email: "grace@tidewater.example.com.evil.example".into(), ..who.clone() }).is_err());
        assert!(admit(&p("okta", None, &[]), &Who { email: String::new(), ..who.clone() }).is_err());
        assert!(admit(&p("google", None, &[]), &who).is_err());
        assert!(admit(&p("google", None, &[]), &Who { hosted_domain: Some("tidewater.example.com".into()), ..who.clone() }).is_ok());
        assert!(admit(&p("okta", Some("amr"), &["mfa"]), &who).is_err());
        assert!(admit(&p("okta", Some("amr"), &["mfa"]), &Who { amr: vec!["pwd".into(), "mfa".into()], ..who.clone() }).is_ok());
        assert!(admit(&p("openid", Some("acr"), &["strong"]), &who).is_err());
        assert!(admit(&p("openid", Some("acr"), &["strong"]), &Who { acr: "strong".into(), ..who }).is_ok());
    }
}
