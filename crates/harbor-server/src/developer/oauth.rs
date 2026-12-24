//! Members signing in: OAuth 2.1 with PKCE. The email and the code are typed on Harbor's own
//! pages, and the app gets tokens that open `/v1/me` and nothing else.

use axum::extract::rejection::FormRejection;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, PgPool};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::{Site, refuse};
use super::limits::{self, count};
use super::passwords::{self, Mode, Old};
use super::proof::{self, Own, Proof};
use super::{mail, my_sign_in, own_sign_in, page, passkeys};
use crate::address::Address;
use crate::app::{App, Job};
use crate::auth::{hash, secret};
use crate::change::{audit, event};
use crate::error::{Error, Problem, Result};

/// How long an access token lasts, in seconds.
const ACCESS_SECONDS: i64 = 600;

// ---------------------------------------------------------------- the pages

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Authorize {
    /// Always `code`.
    #[param(example = "code")]
    pub response_type: Option<String>,
    /// The app's publishable key.
    #[param(example = "hbp_Zk3v9Jq0cYw1")]
    pub client_id: Option<String>,
    /// One of the app's redirect addresses, letter by letter.
    #[param(example = "https://www.example.com/account")]
    pub redirect_uri: Option<String>,
    /// SHA-256 of the verifier, in base64url without padding.
    pub code_challenge: Option<String>,
    /// Always `S256`.
    #[param(example = "S256")]
    pub code_challenge_method: Option<String>,
    /// Comes back unchanged. Check that it is the one you sent.
    pub state: Option<String>,
    /// What to ask the member for, with spaces between. Leave out for everything the app may ask for.
    #[param(example = "profile bookings")]
    pub scope: Option<String>,
    /// `login` to have the member prove who they are once more.
    #[param(example = "login")]
    pub prompt: Option<String>,
    /// The thumbprint of the key the tokens will be tied to (RFC 9449). A code that is caught is then of no use with another key.
    pub dpop_jkt: Option<String>,
}

fn cookie_name(secure: bool) -> &'static str {
    if secure { "__Host-harbor-member" } else { "harbor-member" }
}

fn browser(headers: &HeaderMap, secure: bool) -> Option<String> {
    let all = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
    all.filter_map(|c| c.trim().split_once('=')).find(|(n, _)| *n == cookie_name(secure)).map(|(_, v)| v.to_string())
}

/// The token this browser already has, while an attempt made with it is open. Every tab then shares
/// one, so a second tab does not end the sign-in of the first. A value we never gave out is not kept.
async fn kept(app: &App, headers: &HeaderMap) -> Result<Option<String>> {
    let Some(token) = browser(headers, app.secure_cookie) else { return Ok(None) };
    let ours: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.attempt WHERE browser_hash = $1 AND ended_at IS NULL AND expires_at > now())")
        .bind(hash(&token))
        .fetch_one(&app.pool)
        .await?;
    Ok(ours.then_some(token))
}

/// The app's address with these added to it.
fn way_back(redirect: &str, with: &[(&str, &str)]) -> Result<String> {
    let mut url = url::Url::parse(redirect).map_err(|e| Error::Broken(e.into()))?;
    for (name, value) in with {
        url.query_pairs_mut().append_pair(name, value);
    }
    Ok(url.into())
}

/// Back to the app, saying which Harbor answers (RFC 9207), so an app that knows several cannot mix them up.
fn answer(redirect: &str, own: &Own, with: &[(&str, &str)]) -> Result<Response> {
    let mut all = with.to_vec();
    all.extend(own.address.as_deref().map(|a| ("iss", a)));
    go(&way_back(redirect, &all)?)
}

fn go(address: &str) -> Result<Response> {
    let to = HeaderValue::from_str(address).map_err(|e| Error::Broken(e.into()))?;
    Ok((StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response())
}

/// The page a member signs in on. Send the browser here, do not fetch it.
#[utoipa::path(get, path = "/v1/oauth/authorize", operation_id = "authorizeMember", tag = "Member sign-in", params(Authorize),
    responses((status = 200, description = "The sign-in page"), (status = 303, description = "Back to the app, with `error` and `state`"),
      (status = 400, description = "A page that says the app or its address is not known. Nobody is sent anywhere")))]
pub async fn authorize(State(app): State<App>, from: Address, headers: HeaderMap, Query(q): Query<Authorize>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let site = match &q.client_id {
        Some(key) => Site::by_key(&app, key).await?,
        None => None,
    };
    let Some(site) = site else {
        return Ok(page::sorry(400, "This link does not work", "The website or app that sent you here is not known to this club."));
    };
    // Compared letter by letter. When it differs nobody is sent anywhere.
    let Some(redirect) = q.redirect_uri.filter(|r| site.redirects.contains(r)) else {
        return Ok(page::sorry(400, "This link does not work", "The address to come back to is not one of this app's redirect addresses."));
    };
    let state = q.state.unwrap_or_default();
    let own = Own::read(&app.pool).await?;
    let back = |error: &str, why: &str| answer(&redirect, &own, &[("error", error), ("error_description", why), ("state", &state)]);
    if q.response_type.as_deref() != Some("code") {
        return back("unsupported_response_type", "Send response_type=code.");
    }
    if state.is_empty() || state.len() > 500 {
        return back("invalid_request", "Send a state of up to 500 characters.");
    }
    let challenge = q.code_challenge.unwrap_or_default();
    if q.code_challenge_method.as_deref() != Some("S256") || !BASE64_URL_SAFE_NO_PAD.decode(&challenge).is_ok_and(|b| b.len() == 32) {
        return back("invalid_request", "Send code_challenge with code_challenge_method=S256.");
    }
    let key_print = q.dpop_jkt.filter(|k| !k.is_empty());
    if key_print.is_some() && own.address.is_none() {
        // Said before the member types anything, because no token can be tied to the key afterwards.
        return back("address_needed", "Nobody has confirmed the address members open Harbor at yet. Somebody who looks after its settings has to.");
    }
    if key_print.as_ref().is_some_and(|k| !BASE64_URL_SAFE_NO_PAD.decode(k).is_ok_and(|b| b.len() == 32)) {
        return back("invalid_request", "dpop_jkt has to be the SHA-256 thumbprint of a key.");
    }
    let asked: Vec<String> = q.scope.as_deref().unwrap_or_default().split_whitespace().map(Into::into).collect();
    if asked.iter().any(|s| !site.scopes.contains(s)) {
        return back("invalid_scope", "The app may not ask for this.");
    }
    let scopes = if asked.is_empty() { site.scopes.clone() } else { site.scopes.iter().filter(|s| asked.contains(s)).cloned().collect() };
    let (id, token) = (Uuid::now_v7(), kept(&app, &headers).await?.unwrap_or_else(secret));
    sqlx::query(
        "INSERT INTO members.attempt (id, app_id, redirect, state, challenge, scopes, browser_hash, key_print, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + interval '30 minutes')",
    )
    .bind(id)
    .bind(site.id)
    .bind(&redirect)
    .bind(&state)
    .bind(&challenge)
    .bind(&scopes)
    .bind(hash(&token))
    .bind(&key_print)
    .execute(&app.pool)
    .await?;
    let shown = Shown { id, site: Some(&site), redirect: &redirect, scopes: &scopes };
    let mut response = page::email(&shown, &Ways::offered(&app, &mut *app.pool.acquire().await?).await?, None, "");
    response.headers_mut().insert(header::SET_COOKIE, cookie(&app, &token)?);
    Ok(response)
}

/// What every page of one attempt shows.
pub struct Shown<'a> {
    pub id: Uuid,
    /// None on the way to Harbor's own page about signing in.
    pub site: Option<&'a Site>,
    pub redirect: &'a str,
    pub scopes: &'a [String],
}

/// The ways to sign in that are on here.
pub struct Ways {
    /// Whether a code can be sent by email.
    pub code: bool,
    pub passkeys: bool,
    pub password: Mode,
    /// Whether the password of the system the club comes from is good once.
    pub old_password: bool,
    /// Companies such as a mail provider, by id and name.
    pub providers: Vec<(Uuid, String)>,
}

impl Ways {
    pub async fn read(app: &App, db: &mut PgConnection) -> Result<Ways> {
        let code = mail::can_send(app);
        let (passkeys, password, old_password): (bool, String, bool) =
            sqlx::query_as("SELECT passkeys, password, old_password FROM members.setting").fetch_one(&mut *db).await?;
        let passkeys = passkeys && passkeys::can(&Own::read_with(db).await?);
        let sql = "SELECT id, name FROM members.provider WHERE removed_at IS NULL AND authorize_url IS NOT NULL AND problem IS NULL ORDER BY created_at, id";
        let password = Some(Mode::read(&password)).filter(|m| code || *m != Mode::WithCode).unwrap_or(Mode::Off);
        Ok(Ways { code, passkeys, password, old_password, providers: sqlx::query_as(sql).fetch_all(db).await? })
    }

    /// What the page to sign in offers. Without codes nobody can prove who they are for the first time, so a way
    /// is only there when somebody has it already.
    pub async fn offered(app: &App, db: &mut PgConnection) -> Result<Ways> {
        let mut ways = Self::read(app, db).await?;
        if ways.code {
            return Ok(ways);
        }
        let (passkeys, passwords, linked): (bool, bool, Vec<Uuid>) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM members.passkey), EXISTS (SELECT 1 FROM members.password),
               ARRAY(SELECT id FROM members.provider p WHERE EXISTS (SELECT 1 FROM members.identity WHERE provider_id = p.id))",
        )
        .fetch_one(db)
        .await?;
        ways.passkeys &= passkeys;
        if !passwords {
            ways.password = Mode::Off;
        }
        ways.providers.retain(|p| linked.contains(&p.0));
        Ok(ways)
    }

    pub fn takes_passwords(&self) -> bool {
        self.password != Mode::Off || self.old_password
    }
}

#[derive(FromRow)]
pub struct Attempt {
    pub id: Uuid,
    app_id: Option<Uuid>,
    redirect: String,
    state: String,
    challenge: String,
    scopes: Vec<String>,
    pub email: Option<String>,
    /// Within the last ten minutes.
    pub proven: bool,
    /// At any time.
    pub answered: bool,
    key_print: Option<String>,
    pub person_id: Option<Uuid>,
    ways: Vec<String>,
    found: Option<Value>,
    offered: bool,
}

impl Attempt {
    pub fn shown<'a>(&'a self, site: Option<&'a Site>) -> Shown<'a> {
        Shown { id: self.id, site, redirect: &self.redirect, scopes: &self.scopes }
    }
}

/// The attempt a form belongs to: only for the browser that began it.
pub async fn attempt(app: &App, headers: &HeaderMap, id: Uuid) -> Result<Option<(Attempt, Option<Site>)>> {
    let Some(token) = browser(headers, app.secure_cookie) else { return Ok(None) };
    attempt_of(&mut *app.pool.acquire().await?, &token, id).await
}

async fn attempt_of(db: &mut PgConnection, token: &str, id: Uuid) -> Result<Option<(Attempt, Option<Site>)>> {
    let found: Option<Attempt> = sqlx::query_as(
        "SELECT id, app_id, redirect, state, challenge, scopes, email, coalesce(proven_at > now() - interval '10 minutes', false) AS proven, proven_at IS NOT NULL AS answered,
           key_print, person_id, ways, found, offered
         FROM members.attempt WHERE id = $1 AND browser_hash = $2 AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(id)
    .bind(hash(token))
    .fetch_optional(&mut *db)
    .await?;
    let Some(found) = found else { return Ok(None) };
    let Some(app) = found.app_id else { return Ok(Some((found, None))) };
    let site = Site::with(db, app).await?.filter(|s| s.redirects.contains(&found.redirect));
    Ok(site.map(|s| (found, Some(s))))
}

/// An attempt that leads to Harbor's own page about signing in, with the token its browser has to show.
pub async fn begin_here(app: &App, headers: &HeaderMap) -> Result<Response> {
    let (id, token) = (Uuid::now_v7(), kept(app, headers).await?.unwrap_or_else(secret));
    sqlx::query("INSERT INTO members.attempt (id, redirect, state, challenge, scopes, browser_hash, expires_at) VALUES ($1, '', '', '', '{}', $2, now() + interval '30 minutes')")
        .bind(id)
        .bind(hash(&token))
        .execute(&app.pool)
        .await?;
    let shown = Shown { id, site: None, redirect: "", scopes: &[] };
    let mut response = page::email(&shown, &Ways::offered(app, &mut *app.pool.acquire().await?).await?, None, "");
    response.headers_mut().insert(header::SET_COOKIE, cookie(app, &token)?);
    Ok(response)
}

/// Lax, since the browser arrives here from another site and has to show the token it already has.
/// A form another site sends still comes without it.
fn cookie(app: &App, token: &str) -> Result<HeaderValue> {
    let secure = if app.secure_cookie { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=1800{secure}", cookie_name(app.secure_cookie)))
        .map_err(|e| Error::Broken(e.into()))
}

pub fn over() -> Response {
    page::sorry(400, "This page has run out", "Go back to where you came from and sign in again.")
}

#[derive(Deserialize)]
pub struct EmailForm {
    attempt: Uuid,
    #[serde(default)]
    email: String,
    /// Whether a code was asked for, where a password could be typed too.
    #[serde(default)]
    by: String,
}

/// Takes the email. What is said next is the same whether anybody has it or not, and it is
/// said before anything is looked up.
pub async fn email(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<EmailForm>, FormRejection>) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let shown = a.shown(site.as_ref());
    let ways = Ways::offered(&app, &mut *app.pool.acquire().await?).await?;
    let typed = form.email.trim();
    if !ways.code && !ways.takes_passwords() {
        return Ok(page::email(&shown, &ways, None, ""));
    }
    let Some(email) = harbor_core::check::email(typed).filter(|e| e.len() <= 254) else {
        return Ok(page::email(&shown, &ways, Some("Write your whole email address, like name@example.com."), typed));
    };
    let by_code = ways.code && (form.by == "code" || !ways.takes_passwords() || a.found.is_some());
    let from = from.counted();
    let here = format!("{email} {from}");
    for (limit, who) in [(&limits::CODES, &from), (&limits::CODES_HERE, &here), (&limits::CODES_EMAIL, &email)] {
        if by_code && count(&app.pool, None, limit, who).await.is_err() {
            return Ok(page::email(&shown, &ways, Some("Too many codes were asked for. Wait 15 minutes, then try again."), typed));
        }
    }
    // Another email starts from nothing, and an attempt that is proven keeps the one it has.
    let taken = sqlx::query(
        "UPDATE members.attempt SET email = $2, code_hash = NULL, code_expires_at = NULL, tries = 0, password_of = NULL WHERE id = $1 AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(a.id)
    .bind(&email)
    .execute(&app.pool)
    .await?;
    if taken.rows_affected() == 0 {
        return Ok(over());
    }
    if !by_code {
        return Ok(page::password(&shown, &email, ways.code, None));
    }
    app.start(Job::MemberCode(a.id)).await?;
    Ok(page::code(&shown, &email, None))
}

#[derive(Deserialize)]
pub struct PasswordForm {
    attempt: Uuid,
    #[serde(default)]
    password: String,
}

/// How long a wrong password takes where the system the club comes from may have to be asked, whether it was or not, so
/// that the time tells nobody. That system has what is left of it.
const OLD_SYSTEM: std::time::Duration = std::time::Duration::from_secs(3);

/// Takes a password. The answer is the same whether nobody has the email, nobody has a password or it is wrong.
pub async fn password(
    State(app): State<App>,
    from: Address,
    old: Option<Extension<Old>>,
    headers: HeaderMap,
    form: Result<Form<PasswordForm>, FormRejection>,
) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let ways = Ways::offered(&app, &mut *app.pool.acquire().await?).await?;
    let Some(email) = a.email.clone().filter(|_| !a.answered && ways.takes_passwords()) else { return Ok(over()) };
    let shown = a.shown(site.as_ref());
    let from = from.counted();
    let here = format!("{email} {from}");
    for (limit, who) in [(&limits::PASSWORDS, &from), (&limits::PASSWORDS_HERE, &here), (&limits::PASSWORDS_EMAIL, &email)] {
        if count(&app.pool, None, limit, who).await.is_err() {
            let why = if ways.code { "Too many tries. Wait 15 minutes, or have a code sent to your email." } else { "Too many tries. Wait 15 minutes." };
            return Ok(page::password(&shown, &email, ways.code, Some(why)));
        }
    }
    let began = tokio::time::Instant::now();
    // Longer than any password here can be.
    let typed = if form.password.len() <= 1000 { form.password.as_str() } else { "" };
    let mut hashes: Vec<(Uuid, String)> = Vec::new();
    if ways.password != Mode::Off {
        hashes = sqlx::query_as(
            "SELECT w.person_id, w.hash FROM members.password w JOIN people.person p ON p.id = w.person_id WHERE w.email = $1 AND people.may_sign_in(p) ORDER BY w.changed_at, w.person_id LIMIT $2",
        )
        .bind(&email)
        .bind(passwords::MOST as i64)
        .fetch_all(&app.pool)
        .await?;
    }
    let (proven, way) = match passwords::fitting(typed, hashes).await?.as_slice() {
        // Two people with one email and one password cannot be told apart, so they use a code.
        [one] => (Some(*one), "password"),
        [] if ways.old_password => match old {
            Some(Extension(old)) => (old_password(&app, &old, &email, typed, began + OLD_SYSTEM).await?, "old_password"),
            None => (None, ""),
        },
        _ => (None, ""),
    };
    let Some(person) = proven else {
        app.start(Job::MemberRefused(a.id, Refused::Password)).await?;
        if ways.old_password {
            tokio::time::sleep_until(began + OLD_SYSTEM).await;
        }
        let why = if ways.code {
            "That email and password do not fit together. Try again, or have a code sent to your email."
        } else {
            "That email and password do not fit together. Try again."
        };
        return Ok(page::password(&shown, &email, ways.code, Some(why)));
    };
    if way == "password" && ways.password == Mode::WithCode {
        let asked = sqlx::query(
            "UPDATE members.attempt SET password_of = $3, code_hash = NULL, code_expires_at = NULL, tries = 0
             WHERE id = $1 AND email = $2 AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
        )
        .bind(a.id)
        .bind(&email)
        .bind(person)
        .execute(&app.pool)
        .await?;
        if asked.rows_affected() == 0 {
            return Ok(over());
        }
        app.start(Job::MemberCode(a.id)).await?;
        return Ok(page::code(&shown, &email, None));
    }
    let mut tx = app.pool.begin().await?;
    if !prove(&mut tx, a.id, person, &email, way).await? {
        return Ok(over());
    }
    let response = go_on(&app, &mut tx, &headers, a.id).await?;
    tx.commit().await?;
    Ok(response)
}

/// Shows the password to the system the club comes from: for people who have none here, five times at most, and
/// never again once it was right.
async fn old_password(app: &App, old: &Old, email: &str, password: &str, until: tokio::time::Instant) -> Result<Option<Uuid>> {
    let people: Vec<Uuid> = adults(&mut *app.pool.acquire().await?, email).await?.into_iter().map(|p| p.0).collect();
    let people: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO members.old_password AS o (person_id) SELECT unnest($1::uuid[]) EXCEPT SELECT person_id FROM members.password
         ON CONFLICT (person_id) DO UPDATE SET tries = o.tries + 1 WHERE o.worked_at IS NULL AND o.tries < 5 RETURNING person_id",
    )
    .bind(&people)
    .fetch_all(&app.pool)
    .await?;
    if people.is_empty() || password.is_empty() {
        return Ok(None);
    }
    let person = match tokio::time::timeout_at(until, old.who(email, password, &people)).await {
        Ok(Ok(person)) => person.filter(|p| people.contains(p)),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "the system the club comes from could not check a password");
            None
        }
        Err(_) => None,
    };
    let Some(person) = person else { return Ok(None) };
    let first =
        sqlx::query("UPDATE members.old_password SET worked_at = now() WHERE person_id = $1 AND worked_at IS NULL").bind(person).execute(&app.pool).await?;
    Ok((first.rows_affected() == 1).then_some(person))
}

/// Writes down who an attempt turned out to be. False when it was answered before.
pub async fn prove(tx: &mut PgConnection, id: Uuid, person: Uuid, email: &str, way: &str) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE members.attempt SET proven_at = now(), person_id = $2, email = $3, ways = ARRAY[$4], code_hash = NULL, password_of = NULL, asked = NULL
         WHERE id = $1 AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(id)
    .bind(person)
    .bind(email)
    .bind(way)
    .execute(tx)
    .await?;
    Ok(done.rows_affected() == 1)
}

// ---------------------------------------------------------------- passkeys

#[derive(Deserialize)]
pub struct PasskeyForm {
    attempt: Uuid,
    /// What the browser's passkey answered.
    #[serde(default)]
    credential: String,
}

/// What the page's script has to ask the browser for: a passkey to sign in with, or a new one once it is
/// known who this is.
pub async fn passkey_ask(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<PasskeyForm>, FormRejection>) -> Result<Response> {
    count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await?;
    let Ok(Form(form)) = form else { return Err(refuse(400, "invalid", "This page has run out.")) };
    let gone = || refuse(400, "gone", "This page has run out.");
    let (a, site) = attempt(&app, &headers, form.attempt).await?.ok_or_else(gone)?;
    let mut tx = app.pool.begin().await?;
    if !Ways::read(&app, &mut tx).await?.passkeys {
        return Err(passkeys::off());
    }
    let own = Own::read_with(&mut tx).await?;
    let (ask, state) = match (&a.email, a.person_id) {
        _ if !a.answered => passkeys::ask_for_one(&own)?,
        (Some(email), Some(person)) if a.proven && strong(&mut tx, person, email, &a.ways).await? => {
            if !still(&mut tx, a.id, person, site.as_ref()).await? {
                tx.commit().await?;
                return Err(gone());
            }
            passkeys::ask_for_new(&mut tx, &own, person, email).await?
        }
        _ => return Err(gone()),
    };
    sqlx::query("UPDATE members.attempt SET asked = $2 WHERE id = $1 AND ended_at IS NULL").bind(a.id).bind(state).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(ask).into_response())
}

/// What the browser was asked, taken so that it is answered once.
async fn asked(tx: &mut PgConnection, id: Uuid) -> Result<Option<Value>> {
    Ok(sqlx::query_scalar(
        "UPDATE members.attempt a SET asked = NULL FROM members.attempt b WHERE a.id = $1 AND b.id = a.id AND a.asked = b.asked AND a.ended_at IS NULL AND a.expires_at > now() RETURNING b.asked",
    )
    .bind(id)
    .fetch_optional(tx)
    .await?)
}

/// Signs in with a passkey, or keeps a new one for somebody who has just proven who they are.
pub async fn passkey(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<PasskeyForm>, FormRejection>) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let shown = a.shown(site.as_ref());
    let mut tx = app.pool.begin().await?;
    let on = Ways::read(&app, &mut tx).await?.passkeys;
    let state = asked(&mut tx, a.id).await?.filter(|_| on);
    let own = Own::read_with(&mut tx).await?;
    if a.answered {
        let (Some(email), Some(person), true) = (&a.email, a.person_id, a.proven) else { return Ok(over()) };
        if !still(&mut tx, a.id, person, site.as_ref()).await? {
            tx.commit().await?;
            return Ok(over());
        }
        let good = strong(&mut tx, person, email, &a.ways).await?;
        let kept = match state {
            Some(state) if good => passkeys::keep_new(&mut tx, &own, state, person, email, &device(&headers), &form.credential).await?,
            _ => false,
        };
        if !kept {
            tx.commit().await?;
            return Ok(page::offer(&shown, Some("That did not work. Try once more, or do it another time.")));
        }
        // Whoever made it has just used it.
        sqlx::query("UPDATE members.attempt SET ways = ways || '{passkey}' WHERE id = $1").bind(a.id).execute(&mut *tx).await?;
        note_way(&mut tx, a.app_id, person, "member.passkey_added", Some(json!({ "device": device(&headers) }))).await?;
        let response = go_on(&app, &mut tx, &headers, a.id).await?;
        tx.commit().await?;
        mail::tell_way(&app, email, "A passkey was added to your account.").await;
        return Ok(response);
    }
    let who = match state {
        Some(state) => passkeys::read_one(&mut tx, &own, state, &form.credential).await?,
        None => Err(None),
    };
    let (person, email) = match who {
        Ok(who) => who,
        Err(whose) => {
            if let Some(person) = whose {
                refused(&mut tx, &sign_in(), a.id, person, site.as_ref(), "the passkey was wrong").await?;
            }
            tx.commit().await?;
            let ways = Ways::offered(&app, &mut *app.pool.acquire().await?).await?;
            let why = if ways.code || ways.takes_passwords() {
                "That passkey does not work here. Sign in with your email."
            } else {
                "That passkey does not work here."
            };
            return Ok(page::email(&shown, &ways, Some(why), ""));
        }
    };
    if !prove(&mut tx, a.id, person, &email, "passkey").await? {
        return Ok(over());
    }
    let response = go_on(&app, &mut tx, &headers, a.id).await?;
    tx.commit().await?;
    Ok(response)
}

/// Whether somebody proved enough for money, and for changing how they sign in.
pub async fn strong(db: &mut PgConnection, person: Uuid, email: &str, ways: &[String]) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT members.strong($1, $2, $3)").bind(person).bind(email).bind(ways).fetch_one(db).await?)
}

pub async fn note_way(tx: &mut PgConnection, app: Option<Uuid>, person: Uuid, what: &'static str, after: Option<Value>) -> Result<()> {
    let actor = member(tx, app, person).await?;
    audit(tx, &actor, what, ("person", person), Some(person), None, after).await
}

/// A member, as the one who did something.
async fn member(tx: &mut PgConnection, app: Option<Uuid>, person: Uuid) -> Result<Value> {
    let name: String = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(tx).await?;
    Ok(json!({ "kind": "member", "id": person, "name": name, "app_id": app }))
}

/// Whoever tried to sign in is not known, so the page itself says what it refused.
fn sign_in() -> Value {
    json!({ "kind": "harbor", "name": "Sign-in" })
}

/// Writes down that somebody tried to sign in as this person and was refused.
async fn refused(tx: &mut PgConnection, actor: &Value, attempt: Uuid, person: Uuid, site: Option<&Site>, why: &str) -> Result<()> {
    let after = json!({ "app": site.map_or("Harbor", |s| &s.name), "reason": why, "with_id": site.map(|s| s.id) });
    audit(tx, actor, "member.sign_in_refused", ("member_attempt", attempt), Some(person), None, Some(after)).await
}

/// What a page refused.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Refused {
    Code,
    Password,
    KeptOut,
}

/// Writes down what a page refused, for everybody who has the email that was typed. Runs apart from the page and
/// for every email, so how long the page takes tells nobody whether anybody has it. Once for each attempt.
pub async fn note_refused(app: &App, id: Uuid, what: Refused) -> Result<()> {
    let row: Option<(String, Option<Uuid>, Option<Uuid>, i32)> =
        sqlx::query_as("SELECT email, app_id, password_of, tries::int FROM members.attempt WHERE id = $1 AND email IS NOT NULL")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    let Some((email, site, only, tries)) = row else { return Ok(()) };
    let why = match what {
        // A form sent without a code having been asked for is nobody's.
        Refused::Code if tries == 0 => return Ok(()),
        Refused::Code => "the code was wrong",
        Refused::Password => "the password was wrong",
        Refused::KeptOut => "they are kept from signing in",
    };
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT 1 FROM members.attempt WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    let site = match site {
        Some(site) => Site::with(&mut tx, site).await?,
        None => None,
    };
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM people.person p WHERE p.status = 'active' AND ($2::uuid IS NULL OR p.id = $2) AND (people.may_sign_in(p) OR people.kept_out(p.id))
           AND EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = p.id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = $1)
           AND NOT EXISTS (SELECT 1 FROM platform.audit_log l WHERE l.person_id = p.id AND l.subject_id = $3 AND l.action = 'member.sign_in_refused' AND l.after->>'reason' = $4)
         ORDER BY p.id LIMIT 8",
    )
    .bind(&email)
    .bind(only)
    .bind(id)
    .bind(why)
    .fetch_all(&mut *tx)
    .await?;
    for person in people {
        refused(&mut tx, &sign_in(), id, person, site.as_ref(), why).await?;
    }
    tx.commit().await?;
    Ok(())
}

// ----------------------------------------------------------- from proven to signed in

/// What is left to ask once somebody has proven who they are, one page at a time, and then the way back.
pub async fn go_on(app: &App, tx: &mut PgConnection, headers: &HeaderMap, id: Uuid) -> Result<Response> {
    let Some(token) = browser(headers, app.secure_cookie) else { return Ok(over()) };
    // One at a time, so pressing twice does nothing twice.
    sqlx::query("SELECT 1 FROM members.attempt WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    let Some((a, site)) = attempt_of(tx, &token, id).await? else { return Ok(over()) };
    let Some(email) = a.email.clone().filter(|_| a.proven) else { return Ok(over()) };
    let shown = a.shown(site.as_ref());
    let person = match a.person_id {
        Some(person) => person,
        None => {
            let people = adults(tx, &email).await?;
            let one = match people.as_slice() {
                [] if site.as_ref().is_some_and(|s| s.may_join) && !kept_out(tx, &email).await? => {
                    return Ok(page::newcomer(&shown, None, &NewForm::default()));
                }
                [] => return Ok(over()),
                [(one, _)] => *one,
                several => return Ok(page::choose(&shown, several)),
            };
            sqlx::query("UPDATE members.attempt SET person_id = $2 WHERE id = $1").bind(a.id).bind(one).execute(&mut *tx).await?;
            one
        }
    };
    if !still(tx, a.id, person, site.as_ref()).await? {
        return Ok(over());
    }
    let good = strong(tx, person, &email, &a.ways).await?;
    // The account at a provider that this attempt began with is theirs from now on.
    if let Some(found) = a.found.as_ref().filter(|_| good) {
        let linked = sqlx::query(
            "INSERT INTO members.identity (id, person_id, email, provider_id, issuer, subject)
             SELECT $1, $2, $3, p.id, $5, $6 FROM members.provider p WHERE p.id = $4::uuid AND p.removed_at IS NULL ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(&email)
        .bind(found["provider"].as_str())
        .bind(found["issuer"].as_str())
        .bind(found["subject"].as_str())
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE members.attempt SET found = NULL WHERE id = $1").bind(a.id).execute(&mut *tx).await?;
        if linked.rows_affected() == 1 {
            let provider: Option<String> =
                sqlx::query_scalar("SELECT name FROM members.provider WHERE id = $1::uuid").bind(found["provider"].as_str()).fetch_optional(&mut *tx).await?;
            note_way(tx, a.app_id, person, "member.account_linked", Some(json!({ "account": provider, "with_id": found["provider"] }))).await?;
            mail::tell_way(app, &email, "Another account can sign in to yours now.").await;
        }
    }
    if !a.offered && good && Ways::read(app, tx).await?.passkeys {
        // Asked once a month at most, and only of somebody who has none.
        let due = sqlx::query(
            "INSERT INTO members.handle AS h (person_id, offered_at) SELECT $1, now() WHERE NOT EXISTS (SELECT 1 FROM members.passkey WHERE person_id = $1)
             ON CONFLICT (person_id) DO UPDATE SET offered_at = now() WHERE h.offered_at IS NULL OR h.offered_at < now() - interval '30 days'",
        )
        .bind(person)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE members.attempt SET offered = true WHERE id = $1").bind(a.id).execute(&mut *tx).await?;
        if due.rows_affected() == 1 {
            return Ok(page::offer(&shown, None));
        }
    }
    if let Some(company) = site.as_ref().and_then(|s| s.run_by.as_deref()) {
        let has = agreed(tx, person, a.app_id.unwrap_or_default()).await?;
        if !has.is_some_and(|all| a.scopes.iter().all(|s| all.contains(s))) {
            return Ok(page::agree(&shown, company));
        }
    }
    finish(app, tx, &a, &email, person, headers).await
}

#[derive(Deserialize)]
pub struct GoOnForm {
    attempt: Uuid,
    /// `yes` or `no` when another company's app asked.
    #[serde(default)]
    agree: String,
}

/// Carries on after an offer that was turned down, or an answer to what an app asks for.
pub async fn carry_on(State(app): State<App>, headers: HeaderMap, form: Result<Form<GoOnForm>, FormRejection>) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let (Some(person), true) = (a.person_id, a.proven) else { return Ok(over()) };
    let mut tx = app.pool.begin().await?;
    match form.agree.as_str() {
        "no" => {
            let ended = sqlx::query("UPDATE members.attempt SET ended_at = now() WHERE id = $1 AND ended_at IS NULL").bind(a.id).execute(&mut *tx).await?;
            let own = Own::read_with(&mut tx).await?;
            let Some(site) = site.as_ref().filter(|_| ended.rows_affected() == 1) else { return Ok(over()) };
            note_way(&mut tx, a.app_id, person, "member.app_refused", Some(asked_for(site, &a.scopes))).await?;
            tx.commit().await?;
            return answer(&a.redirect, &own, &[("error", "access_denied"), ("error_description", "The member did not agree."), ("state", &a.state)]);
        }
        "yes" => {
            if !still(&mut tx, a.id, person, site.as_ref()).await? {
                tx.commit().await?;
                return Ok(over());
            }
            sqlx::query(
                "INSERT INTO members.consent AS c (person_id, app_id, scopes) SELECT $1, id, $3 FROM members.app WHERE id = $2 AND ended_at IS NULL
                 ON CONFLICT (person_id, app_id) DO UPDATE SET agreed_at = now(), scopes = ARRAY(SELECT DISTINCT unnest(c.scopes || excluded.scopes) ORDER BY 1)",
            )
            .bind(person)
            .bind(a.app_id)
            .bind(&a.scopes)
            .execute(&mut *tx)
            .await?;
            if let Some(site) = &site {
                note_way(&mut tx, a.app_id, person, "member.app_allowed", Some(asked_for(site, &a.scopes))).await?;
            }
        }
        _ => {}
    }
    let response = go_on(&app, &mut tx, &headers, a.id).await?;
    tx.commit().await?;
    Ok(response)
}

/// Which app asked for what, for the log.
fn asked_for(site: &Site, scopes: &[String]) -> Value {
    json!({ "app": site.name, "run_by": site.run_by, "scopes": scopes, "with_id": site.id })
}

/// The adults with this email. Children are acted for and do not sign in.
async fn adults(db: &mut PgConnection, email: &str) -> Result<Vec<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT p.id, p.first_name || ' ' || p.last_name FROM people.person p
         WHERE people.may_sign_in(p)
           AND EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = p.id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = $1)
         ORDER BY p.created_at, p.id",
    )
    .bind(email)
    .fetch_all(db)
    .await?)
}

/// Whether staff stopped somebody with this email from signing in. They do not come back as somebody new.
async fn kept_out(db: &mut PgConnection, email: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM people.person_contact WHERE kind = 'email' AND ended_at IS NULL AND lower(value) = $1 AND people.kept_out(person_id))",
    )
    .bind(email)
    .fetch_one(db)
    .await?)
}

/// Sends the code for an attempt, if there is a reason to. Runs apart from the page, so how
/// long it takes tells nobody anything.
pub async fn send_code(app: &App, id: Uuid) -> Result<()> {
    if !super::open::is_on(&app).await? {
        return Ok(());
    }
    let row: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT email, app_id FROM members.attempt WHERE id = $1 AND email IS NOT NULL AND code_hash IS NULL AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some((email, site)) = row else { return Ok(()) };
    // Without an app it is for Harbor's own page, where nobody new can join.
    let (name, may_join) = match site {
        None => ("your club".to_string(), false),
        Some(site) => match Site::by_id(app, site).await? {
            Some(site) => (site.name, site.may_join),
            None => return Ok(()),
        },
    };
    let known = adults(&mut *app.pool.acquire().await?, &email).await?;
    if known.is_empty() && kept_out(&mut *app.pool.acquire().await?, &email).await? {
        return note_refused(app, id, Refused::KeptOut).await;
    }
    if known.is_empty() && !may_join {
        return Ok(());
    }
    let code = format!("{:08}", rand::random_range(0..100_000_000_u32));
    let kept = sqlx::query(
        "UPDATE members.attempt SET code_hash = $2, code_expires_at = now() + interval '10 minutes', tries = 0
         WHERE id = $1 AND email = $3 AND code_hash IS NULL AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(id)
    .bind(code_hash(id, &email, &code))
    .bind(&email)
    .execute(&app.pool)
    .await?;
    if kept.rows_affected() == 1 {
        mail::send_code(app, &mail::Code { attempt: id, email, person: known.first().map(|k| k.0), app: name, code }).await?;
    }
    Ok(())
}

/// A code is good for one attempt and one email.
fn code_hash(attempt: Uuid, email: &str, code: &str) -> String {
    hash(&format!("{attempt}:{email}:{code}"))
}

#[derive(Deserialize)]
pub struct CodeForm {
    attempt: Uuid,
    #[serde(default)]
    code: String,
}

pub async fn code(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<CodeForm>, FormRejection>) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let shown = a.shown(site.as_ref());
    let Some(email) = a.email.clone() else { return Ok(over()) };
    let digits: String = form.code.chars().filter(char::is_ascii_digit).collect();
    // Counting the try, comparing the code and proving the email are one statement, so nothing changes in between.
    let proven: Option<bool> = sqlx::query_scalar(
        "UPDATE members.attempt SET tries = tries + 1, proven_at = CASE WHEN code_hash = $3 THEN now() END, code_hash = nullif(code_hash, $3),
           person_id = CASE WHEN code_hash = $3 THEN password_of END, ways = CASE WHEN password_of IS NULL THEN '{email}' ELSE '{password,email}' END::text[]
         WHERE id = $1 AND email = $2 AND code_hash IS NOT NULL AND code_expires_at > now() AND tries < 5 AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()
         RETURNING proven_at IS NOT NULL",
    )
    .bind(a.id)
    .bind(&email)
    .bind(code_hash(a.id, &email, &digits))
    .fetch_optional(&app.pool)
    .await?;
    if proven != Some(true) {
        app.start(Job::MemberRefused(a.id, Refused::Code)).await?;
        return Ok(page::code(&shown, &email, Some("That code is not right, or it has run out. Check the newest email, or ask for another code.")));
    }
    let mut tx = app.pool.begin().await?;
    let response = go_on(&app, &mut tx, &headers, a.id).await?;
    tx.commit().await?;
    Ok(response)
}

#[derive(Deserialize, Default)]
pub struct NewForm {
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub birth_date: String,
}

#[derive(Deserialize)]
pub struct PersonForm {
    attempt: Uuid,
    /// Which of the people who share the email.
    person: Option<Uuid>,
    #[serde(flatten)]
    new: NewForm,
}

/// Who it is, once the email is proven: one of those who share it, or somebody new.
pub async fn person(State(app): State<App>, headers: HeaderMap, form: Result<Form<PersonForm>, FormRejection>) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let Some(email) = a.email.clone().filter(|_| a.proven && a.person_id.is_none()) else { return Ok(over()) };
    let shown = a.shown(site.as_ref());
    let mut tx = app.pool.begin().await?;
    // One at a time, so pressing twice does not make two people.
    let open = sqlx::query(
        "SELECT 1 FROM members.attempt WHERE id = $1 AND email = $2 AND person_id IS NULL AND proven_at > now() - interval '10 minutes' AND ended_at IS NULL AND expires_at > now() FOR UPDATE",
    )
    .bind(a.id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;
    if open.is_none() {
        return Ok(over());
    }
    let people = adults(&mut tx, &email).await?;
    if !people.is_empty() {
        let Some((id, _)) = people.iter().find(|p| Some(p.0) == form.person) else { return Ok(page::choose(&shown, &people)) };
        sqlx::query("UPDATE members.attempt SET person_id = $2 WHERE id = $1").bind(a.id).bind(id).execute(&mut *tx).await?;
        let response = go_on(&app, &mut tx, &headers, a.id).await?;
        tx.commit().await?;
        return Ok(response);
    }
    let Some(site) = site.as_ref().filter(|s| s.may_join) else { return Ok(over()) };
    if kept_out(&mut tx, &email).await? {
        return Ok(over());
    }
    let (first, last) = (form.new.first_name.trim(), form.new.last_name.trim());
    let again = |why: &str| Ok(page::newcomer(&shown, Some(why), &form.new));
    if first.is_empty() || last.is_empty() || first.chars().count() > 200 || last.chars().count() > 200 {
        return again("Write your first and last name.");
    }
    let Ok(born) = form.new.birth_date.trim().parse::<NaiveDate>() else { return again("Write your birth date.") };
    let today = crate::db::today(&mut tx, None).await?;
    if born > today || today.years_since(born).is_none_or(|y| y > 120) {
        return again("Check the birth date.");
    }
    if !sqlx::query_scalar::<_, bool>("SELECT people.of_age($1)").bind(born).fetch_one(&mut *tx).await? {
        return again("You need to be 18 to join by yourself. Ask a parent or guardian to join and add you.");
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(first)
        .bind(last)
        .bind(born)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'email', $3, true)")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(&email)
        .execute(&mut *tx)
        .await?;
    let name = format!("{first} {last}");
    let actor = json!({ "kind": "member", "id": id, "name": name, "app_id": site.id });
    audit(
        &mut tx,
        &actor,
        "person.created",
        ("person", id),
        Some(id),
        None,
        Some(json!({ "first_name": first, "last_name": last, "birth_date": born, "app": site.name, "with_id": site.id })),
    )
    .await?;
    event(&mut tx, &actor, "person.created", ("person", id), 1, json!({})).await?;
    sqlx::query("UPDATE members.attempt SET person_id = $2 WHERE id = $1").bind(a.id).bind(id).execute(&mut *tx).await?;
    let response = go_on(&app, &mut tx, &headers, a.id).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(response)
}

/// Whether somebody who has proven who they are may still sign in with it, asked before anything is kept for them.
/// Holds their record, so whoever signs them out everywhere after this waits and ends what was kept. Ends the attempt if not.
async fn still(tx: &mut PgConnection, attempt: Uuid, person: Uuid, site: Option<&Site>) -> Result<bool> {
    // Always the attempt first, so that two of the same one never wait for each other.
    sqlx::query("SELECT 1 FROM members.attempt WHERE id = $1 FOR UPDATE").bind(attempt).execute(&mut *tx).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR SHARE").bind(person).execute(&mut *tx).await?;
    // A statement of its own, after the lock: in the one before, the rule would still read the record as it was.
    let (may, over_now): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM people.person p WHERE p.id = $1 AND people.may_sign_in(p)),
           EXISTS (SELECT 1 FROM members.signed_out o JOIN members.attempt a ON a.id = $2 WHERE o.person_id = $1 AND o.at >= a.proven_at)",
    )
    .bind(person)
    .bind(attempt)
    .fetch_one(&mut *tx)
    .await?;
    if may && !over_now {
        return Ok(true);
    }
    let why = if may { "they were signed out everywhere in the meantime" } else { "they are kept from signing in" };
    refused(tx, &sign_in(), attempt, person, site, why).await?;
    sqlx::query("UPDATE members.attempt SET ended_at = now() WHERE id = $1 AND ended_at IS NULL").bind(attempt).execute(tx).await?;
    Ok(false)
}

/// Sends the member back to the app with a code that works once, or on to Harbor's own page.
async fn finish(app: &App, tx: &mut PgConnection, a: &Attempt, email: &str, person: Uuid, headers: &HeaderMap) -> Result<Response> {
    let ended = sqlx::query(
        "UPDATE members.attempt SET ended_at = now() WHERE id = $1 AND email = $2 AND proven_at > now() - interval '10 minutes' AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(a.id)
    .bind(email)
    .execute(&mut *tx)
    .await?;
    if ended.rows_affected() == 0 {
        return Ok(over());
    }
    // Locked until the sign-in is saved: whoever ends the email, the person or the app after this finds the
    // sign-in and ends it, and what was ended before is seen here.
    let site = match a.app_id {
        Some(site) => Site::held(tx, site).await?,
        None => None,
    };
    let stands: Option<String> = sqlx::query_scalar(
        "SELECT p.first_name || ' ' || p.last_name FROM people.person p JOIN people.person_contact c ON c.person_id = p.id
         WHERE p.id = $1 AND p.status = 'active' AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = $2 FOR SHARE",
    )
    .bind(person)
    .bind(email)
    .fetch_optional(&mut *tx)
    .await?;
    if !still(tx, a.id, person, site.as_ref()).await? {
        return Ok(over());
    }
    let Some(name) = stands else {
        refused(tx, &sign_in(), a.id, person, site.as_ref(), "the email is not theirs any more").await?;
        return Ok(over());
    };
    let actor = json!({ "kind": "member", "id": person, "name": name, "app_id": a.app_id });
    // A password from another system says nothing about the mailbox.
    if a.ways.iter().any(|w| w != "old_password") {
        sqlx::query("UPDATE members.email_change SET proved_at = now() WHERE person_id = $1 AND email = $2 AND proved_at IS NULL")
            .bind(person)
            .bind(email)
            .execute(&mut *tx)
            .await?;
    }
    if a.app_id.is_none() {
        let strong = strong(tx, person, email, &a.ways).await?;
        let after = json!({ "app": "Harbor", "device": device(headers), "ways": a.ways });
        audit(tx, &actor, "member.signed_in", ("person", person), Some(person), None, Some(after)).await?;
        return my_sign_in::arrive(app, tx, person, email, strong).await;
    }
    let Some(site) = site.filter(|s| s.redirects.contains(&a.redirect)) else { return Ok(over()) };
    // What the app may ask for can have become less since the page was opened.
    let scopes: Vec<String> = a.scopes.iter().filter(|s| site.scopes.contains(s)).cloned().collect();
    // Looked at again now that nothing can change: they may have taken it back since they answered.
    if site.run_by.is_some() && !agreed(tx, person, site.id).await?.is_some_and(|all| scopes.iter().all(|s| all.contains(s))) {
        return Ok(over());
    }
    let (id, code) = (Uuid::now_v7(), secret());
    sqlx::query(
        "INSERT INTO members.session (id, app_id, person_id, email, scopes, device, code_hash, code_expires_at, redirect, challenge, key_print, ways, proved_at, expires_at)
         SELECT $1, $2, $3, $4, $5, $6, $7, now() + interval '1 minute', $8, $9, $10, ways, proven_at, now() + interval '90 days' FROM members.attempt WHERE id = $11",
    )
    .bind(id)
    .bind(a.app_id)
    .bind(person)
    .bind(email)
    .bind(scopes)
    .bind(device(headers))
    .bind(hash(&code))
    .bind(&a.redirect)
    .bind(&a.challenge)
    .bind(&a.key_print)
    .bind(a.id)
    .execute(&mut *tx)
    .await?;
    let after = json!({ "app": site.name, "device": device(headers), "ways": a.ways, "with_id": a.app_id });
    audit(tx, &actor, "member.signed_in", ("member_session", id), Some(person), None, Some(after)).await?;
    let own = Own::read_with(&mut *tx).await?;
    answer(&a.redirect, &own, &[("code", &code), ("state", &a.state)])
}

/// What somebody lets another company's app have. None when they never did, or took it back.
async fn agreed(db: &mut PgConnection, person: Uuid, app: Uuid) -> Result<Option<Vec<String>>> {
    Ok(sqlx::query_scalar("SELECT scopes FROM members.consent WHERE person_id = $1 AND app_id = $2").bind(person).bind(app).fetch_optional(db).await?)
}

/// The browser and the device, in words a member knows them by.
pub fn device(headers: &HeaderMap) -> String {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let first = |all: &[(&'static str, &'static str)]| all.iter().find(|(mark, _)| agent.contains(mark)).map(|(_, name)| *name);
    let what = first(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("CriOS/", "Chrome"),
        ("FxiOS/", "Firefox"),
        ("Safari/", "Safari"),
    ]);
    let on = first(&[("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("Mac OS X", "Mac"), ("Windows", "Windows"), ("Linux", "Linux")]);
    match (what, on) {
        (Some(what), Some(on)) => format!("{what} on {on}"),
        (Some(one), None) | (None, Some(one)) => one.into(),
        _ => String::new(),
    }
}

// --------------------------------------------------------------- the tokens

/// What an OAuth library asks first (RFC 8414), so nobody has to type addresses.
#[derive(Serialize, ToSchema)]
pub struct AboutSignIn {
    #[schema(example = "https://harbor.example.com")]
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub revocation_endpoint: String,
    pub response_types_supported: Vec<String>,
    pub response_modes_supported: Vec<String>,
    pub grant_types_supported: Vec<String>,
    pub code_challenge_methods_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
    pub revocation_endpoint_auth_methods_supported: Vec<String>,
    pub dpop_signing_alg_values_supported: Vec<String>,
    pub scopes_supported: Vec<String>,
    pub authorization_response_iss_parameter_supported: bool,
}

/// How members sign in here, for OAuth libraries.
#[utoipa::path(get, path = "/.well-known/oauth-authorization-server", operation_id = "aboutMemberSignIn", tag = "Member sign-in",
    responses((status = 200, body = AboutSignIn), (status = 404, body = Problem)))]
pub async fn about(State(app): State<App>) -> Result<Response> {
    let own = Own::read(&app.pool).await?;
    let issuer = own.address.ok_or_else(|| refuse(404, "address_needed", "Nobody has confirmed the address members open Harbor at yet."))?;
    let all = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let ways = all(&["none", "client_secret_basic", "client_secret_post"]);
    let body = AboutSignIn {
        authorization_endpoint: format!("{issuer}/v1/oauth/authorize"),
        token_endpoint: format!("{issuer}/v1/oauth/token"),
        revocation_endpoint: format!("{issuer}/v1/oauth/revoke"),
        issuer,
        response_types_supported: all(&["code"]),
        response_modes_supported: all(&["query"]),
        grant_types_supported: all(&["authorization_code", "refresh_token", own_sign_in::EXCHANGE]),
        code_challenge_methods_supported: all(&["S256"]),
        token_endpoint_auth_methods_supported: ways.clone(),
        revocation_endpoint_auth_methods_supported: ways,
        dpop_signing_alg_values_supported: all(&[proof::ALGORITHM]),
        scopes_supported: super::apps::SCOPES.iter().map(|s| s.0.to_string()).collect(),
        authorization_response_iss_parameter_supported: true,
    };
    // Nothing in it is private, so any site may read it.
    Ok(([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "public, max-age=300")], Json(body)).into_response())
}

/// Sent as `application/x-www-form-urlencoded`, as OAuth says.
#[derive(Deserialize, ToSchema)]
pub struct TokenAsk {
    /// `authorization_code`, `refresh_token` or `urn:ietf:params:oauth:grant-type:token-exchange`.
    #[schema(example = "authorization_code")]
    pub grant_type: Option<String>,
    /// The app's publishable key.
    pub client_id: Option<String>,
    /// For `authorization_code`: the code that came back.
    pub code: Option<String>,
    /// For `authorization_code`: the same address as before.
    pub redirect_uri: Option<String>,
    /// For `authorization_code`: what the challenge was made from.
    pub code_verifier: Option<String>,
    /// For `refresh_token`: the newest one. It works once.
    pub refresh_token: Option<String>,
    /// For token exchange: the token your own sign-in signed.
    pub subject_token: Option<String>,
    /// For token exchange: always `urn:ietf:params:oauth:token-type:jwt`.
    pub subject_token_type: Option<String>,
    /// For token exchange: what the sign-in may be used for, with spaces between. Leave out for everything the app may ask for.
    pub scope: Option<String>,
    /// For an app with a server: its secret, unless it is sent with `Authorization: Basic`.
    pub client_secret: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Tokens {
    /// Send it as `Authorization`, after the `token_type` and a space.
    pub access_token: String,
    /// `DPoP` when it is tied to a key, and `Bearer` when not.
    #[schema(example = "Bearer")]
    pub token_type: String,
    /// Seconds.
    #[schema(example = 600)]
    pub expires_in: i64,
    /// Replaces the one you had. Using an old one again signs the member out.
    pub refresh_token: String,
    #[schema(example = "profile bookings")]
    pub scope: String,
    /// Only after a token exchange.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_token_type: Option<String>,
}

/// A problem that also has the fields OAuth libraries look for.
#[derive(Serialize, ToSchema)]
pub struct TokenProblem {
    #[serde(flatten)]
    pub problem: Problem,
    /// `invalid_request`, `invalid_client`, `invalid_grant`, `unsupported_grant_type`, `invalid_dpop_proof` or `use_dpop_nonce`.
    #[schema(example = "invalid_grant")]
    pub error: String,
    pub error_description: String,
}

fn no(status: u16, error: &str, why: &str) -> Response {
    let problem = Problem { kind: error.into(), status, detail: why.into(), field: None };
    let body = TokenProblem { problem, error: error.into(), error_description: why.into() };
    (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), [(header::CONTENT_TYPE, "application/problem+json")], Json(body)).into_response()
}

/// The app that asks, once it has shown its secret if it has one.
async fn asking(app: &App, headers: &HeaderMap, id: Option<&str>, secret: Option<&str>) -> Result<Result<Site, Response>> {
    let basic = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Basic "));
    let basic = basic.and_then(|b| String::from_utf8(BASE64_STANDARD.decode(b).ok()?).ok());
    let (id, secret) = match basic.as_deref().map(|b| b.split_once(':')) {
        // One way at a time, as RFC 6749 asks.
        Some(_) if secret.is_some() => return Ok(Err(no(400, "invalid_request", "Send the secret once."))),
        Some(Some((user, secret))) if id.is_none_or(|id| id == user) => (Some(user), Some(secret)),
        Some(_) => return Ok(Err(no(401, "invalid_client", "This client_id or its secret is wrong."))),
        None => (id, secret),
    };
    let site = match id {
        Some(key) => Site::by_key(app, key).await?,
        None => None,
    };
    let Some(site) = site else { return Ok(Err(no(401, "invalid_client", "This client_id is not known."))) };
    site.check_origin(headers)?;
    let right = match (site.has_secret, secret) {
        (false, None) => true,
        (true, Some(secret)) => {
            sqlx::query_scalar("SELECT secret_hash = $2 OR coalesce(old_secret_hash = $2 AND old_secret_until > now(), false) FROM members.app WHERE id = $1")
                .bind(site.id)
                .bind(hash(secret))
                .fetch_one(&app.pool)
                .await?
        }
        _ => false,
    };
    Ok(if right { Ok(site) } else { Err(no(401, "invalid_client", "This client_id or its secret is wrong.")) })
}

/// Turn a code into tokens, or a refresh token into new ones.
#[utoipa::path(post, path = "/v1/oauth/token", operation_id = "makeMemberTokens", tag = "Member sign-in",
    params(("DPoP" = Option<String>, Header, description = "A proof made with the key the tokens are tied to (RFC 9449)")),
    request_body(content = TokenAsk, content_type = "application/x-www-form-urlencoded"),
    responses((status = 200, body = Tokens), (status = 400, body = TokenProblem), (status = 401, body = TokenProblem)))]
pub async fn token(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<TokenAsk>, FormRejection>) -> Result<Response> {
    let Ok(Form(ask)) = form else { return Ok(no(400, "invalid_request", "Send the fields as application/x-www-form-urlencoded.")) };
    count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await?;
    let site = match asking(&app, &headers, ask.client_id.as_deref(), ask.client_secret.as_deref()).await? {
        Ok(site) => site,
        Err(response) => return Ok(response),
    };
    let own = Own::read(&app.pool).await?;
    let made = match proof::check(&app.pool, &own, &headers, "POST", "/v1/oauth/token", None).await {
        Ok(proof) => match ask.grant_type.as_deref() {
            Some("authorization_code") => with_code(&app.pool, &site, &ask, proof).await,
            Some("refresh_token") => with_refresh(&app.pool, &site, &ask, proof).await,
            Some(own_sign_in::EXCHANGE) => with_own(&app, &site, &ask, proof, &headers).await,
            _ => return Ok(no(400, "unsupported_grant_type", "Use authorization_code, refresh_token or token exchange.")),
        },
        Err(e) => Err(e),
    };
    match made {
        Ok(Some(tokens)) => Ok(Json(tokens).into_response()),
        Ok(None) => Ok(no(400, "invalid_grant", "This has run out or was used before. Sign in again.")),
        Err(Error::Told(p)) if p.status < 500 => Ok(no(400, &p.kind, &p.detail)),
        Err(e) => Err(e),
    }
}

/// What a code opens: the sign-in, the address, the challenge, the scopes, and the key that was promised.
type Opened = (Uuid, String, String, Vec<String>, Option<String>);

async fn with_code(pool: &PgPool, site: &Site, ask: &TokenAsk, proof: Option<Proof>) -> Result<Option<Tokens>> {
    let Some(code) = &ask.code else { return Ok(None) };
    if site.needs_key && proof.is_none() {
        return Err(proof::bad("this app has to send one"));
    }
    let mut tx = pool.begin().await?;
    // Used up by the first try, whatever comes of it.
    let row: Option<Opened> = sqlx::query_as(
        "UPDATE members.session s SET code_used_at = now(), last_used_at = now(), key_print = $3, key_point = $4 FROM members.session b
         WHERE s.code_hash = $1 AND s.app_id = $2 AND s.code_used_at IS NULL AND s.code_expires_at > now() AND s.ended_at IS NULL AND b.id = s.id
         RETURNING s.id, s.redirect, s.challenge, s.scopes, b.key_print",
    )
    .bind(hash(code))
    .bind(site.id)
    .bind(proof.as_ref().map(|p| &p.print))
    .bind(proof.as_ref().map(|p| &p.point))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((session, redirect, challenge, scopes, promised)) = row else {
        drop(tx);
        // A code used twice was seen by somebody else, so what it opened is closed.
        reused(pool, "SELECT id FROM members.session WHERE code_hash = $1 AND code_used_at IS NOT NULL", &hash(code)).await?;
        return Ok(None);
    };
    let verifier = ask.code_verifier.as_deref().unwrap_or_default();
    let fits = (43..=128).contains(&verifier.len()) && BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge;
    let print = proof.map(|p| p.print);
    let same_key = promised.is_none() || promised == print;
    let good = fits && same_key && ask.redirect_uri.as_deref() == Some(&redirect);
    let made = if good {
        Some(issue(&mut tx, session, &scopes, print.is_some()).await?.0)
    } else {
        end(&mut tx, session, "code_failed").await?;
        None
    };
    tx.commit().await?;
    Ok(made)
}

/// A sign-in for the person a club's own sign-in says this is.
async fn with_own(app: &App, site: &Site, ask: &TokenAsk, proof: Option<Proof>, headers: &HeaderMap) -> Result<Option<Tokens>> {
    let mut tx = app.pool.begin().await?;
    // Held first, so that what the club changes about the app or its own sign-in comes before this or after it.
    let site = Site::held(&mut tx, site.id).await?.filter(|s| s.has_secret);
    let Some(site) = &site else {
        return Err(refuse(400, "unauthorized_client", "Only an app with a secret can do this, from its server."));
    };
    if site.needs_key && proof.is_none() {
        return Err(proof::bad("this app has to send one"));
    }
    if ask.subject_token_type.as_deref() != Some(own_sign_in::JWT) {
        return Err(refuse(400, "invalid_request", "Send subject_token_type=urn:ietf:params:oauth:token-type:jwt."));
    }
    let asked: Vec<&str> = ask.scope.as_deref().unwrap_or_default().split_whitespace().collect();
    if asked.iter().any(|a| !site.scopes.iter().any(|s| s == a)) {
        return Err(refuse(400, "invalid_scope", "The app may not ask for this."));
    }
    let who = own_sign_in::read(&mut tx, site, ask.subject_token.as_deref().unwrap_or_default()).await?;
    let known = own_sign_in::linked(&mut tx, site.id, &who).await?;
    let Some((person, email)) = known else {
        // Used up all the same, so the next try needs a new one.
        tx.commit().await?;
        return Err(refuse(
            400,
            "link_needed",
            "Nobody is linked to this account yet. Let the member sign in once with Harbor, then link it with POST /v1/me/identity.",
        ));
    };
    let may: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.person p WHERE p.id = $1 AND people.may_sign_in(p))").bind(person).fetch_one(&mut *tx).await?;
    // The member said nothing to Harbor here. The app says who it is.
    let actor = json!({ "kind": "app", "id": site.id, "name": site.name });
    let id = Uuid::now_v7();
    if !may {
        refused(&mut tx, &actor, id, person, Some(site), "they are kept from signing in").await?;
        tx.commit().await?;
        return Ok(None);
    }
    let wanted = |s: &str| asked.is_empty() || asked.contains(&s);
    let scopes: Vec<String> = match &site.run_by {
        None => site.scopes.iter().filter(|s| wanted(s)).cloned().collect(),
        // Another company gets what this member agreed to, however it asks.
        Some(company) => {
            let may = agreed(&mut tx, person, site.id).await?.unwrap_or_default();
            if may.is_empty() || asked.iter().any(|a| !may.iter().any(|m| m == a)) {
                tx.commit().await?;
                return Err(refuse(
                    400,
                    "consent_needed",
                    format!("This member has not agreed that {company} gets this. Send them through Harbor's sign-in once, where they are asked."),
                ));
            }
            may.into_iter().filter(|s| wanted(s) && site.scopes.contains(s)).collect()
        }
    };
    sqlx::query(
        "INSERT INTO members.session (id, app_id, person_id, email, scopes, device, code_hash, code_expires_at, code_used_at, redirect, challenge, key_print, key_point, ways, proved_at, last_used_at, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, now(), now(), '', '', $8, $9, '{own}', $10, now(), now() + interval '90 days')",
    )
    .bind(id)
    .bind(site.id)
    .bind(person)
    .bind(&email)
    .bind(&scopes)
    .bind(device(headers))
    .bind(hash(&secret()))
    .bind(proof.as_ref().map(|p| &p.print))
    .bind(proof.as_ref().map(|p| &p.point))
    .bind(who.proved_at)
    .execute(&mut *tx)
    .await?;
    let after = json!({ "app": site.name, "device": device(headers), "ways": ["own"], "with_id": site.id });
    audit(&mut tx, &actor, "member.signed_in", ("member_session", id), Some(person), None, Some(after)).await?;
    let mut made = issue(&mut tx, id, &scopes, proof.is_some()).await?.0;
    made.issued_token_type = Some("urn:ietf:params:oauth:token-type:access_token".into());
    tx.commit().await?;
    Ok(Some(made))
}

#[derive(FromRow)]
struct Refreshing {
    session: Uuid,
    scopes: Vec<String>,
    key_print: Option<String>,
    used: bool,
    /// Used less than a minute ago.
    just_now: bool,
    replaced_by: Option<String>,
}

async fn with_refresh(pool: &PgPool, site: &Site, ask: &TokenAsk, proof: Option<Proof>) -> Result<Option<Tokens>> {
    let Some(token) = &ask.refresh_token else { return Ok(None) };
    let token = hash(token);
    let mut tx = pool.begin().await?;
    // One at a time for each sign-in, so what is read below still holds when it is acted on.
    sqlx::query("SELECT 1 FROM members.session WHERE id = (SELECT session_id FROM members.token WHERE hash = $1) FOR UPDATE")
        .bind(&token)
        .execute(&mut *tx)
        .await?;
    let row: Option<Refreshing> = sqlx::query_as(
        "SELECT s.id AS session, s.scopes, s.key_print, t.used_at IS NOT NULL AS used, coalesce(t.used_at > now() - interval '1 minute', false) AS just_now, t.replaced_by
         FROM members.token t JOIN members.session s ON s.id = t.session_id JOIN people.person p ON p.id = s.person_id
         WHERE t.hash = $1 AND t.kind = 'refresh' AND t.expires_at > now() AND s.app_id = $2 AND s.ended_at IS NULL AND s.expires_at > now() AND people.may_sign_in(p)",
    )
    .bind(&token)
    .bind(site.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(it) = row else { return Ok(None) };
    // Whoever has the token but not the key changes nothing by trying.
    if let Some(print) = &it.key_print {
        match &proof {
            None => return Err(proof::bad("these tokens are tied to a key")),
            Some(p) if p.print != *print => return Err(proof::bad("it was made with another key")),
            Some(p) if !p.fresh => return Err(proof::needs_nonce()),
            Some(_) => {}
        }
    }
    if it.used {
        // The answer to the first use can have been lost on the way. That is so when nobody has used what was in it.
        let lost = match &it.replaced_by {
            Some(next) if it.key_print.is_some() || it.just_now => {
                sqlx::query("UPDATE members.token SET used_at = now() WHERE hash = $1 AND used_at IS NULL").bind(next).execute(&mut *tx).await?.rows_affected()
                    == 1
            }
            _ => false,
        };
        if !lost {
            drop(tx);
            reused(pool, "SELECT session_id FROM members.token WHERE hash = $1 AND used_at IS NOT NULL", &token).await?;
            return Ok(None);
        }
    }
    // The access token before this one stops too, so there is only ever one.
    sqlx::query("DELETE FROM members.token WHERE session_id = $1 AND kind = 'access'").bind(it.session).execute(&mut *tx).await?;
    let (made, next) = issue(&mut tx, it.session, &it.scopes, it.key_print.is_some()).await?;
    sqlx::query("UPDATE members.token SET used_at = coalesce(used_at, now()), replaced_by = $2 WHERE hash = $1")
        .bind(&token)
        .bind(next)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(made))
}

/// New tokens, and the hash of the refresh token.
async fn issue(tx: &mut PgConnection, session: Uuid, scopes: &[String], tied: bool) -> Result<(Tokens, String)> {
    let (access, refresh) = (format!("hbm_a_{}", secret()), format!("hbm_r_{}", secret()));
    let next = hash(&refresh);
    sqlx::query(
        "WITH s AS (UPDATE members.session SET idle_until = least(expires_at, now() + interval '30 days') WHERE id = $1 RETURNING id, expires_at, idle_until)
         INSERT INTO members.token (hash, session_id, kind, expires_at) SELECT $2, id, 'access', least(expires_at, now() + make_interval(secs => $4)) FROM s
         UNION ALL SELECT $3, id, 'refresh', idle_until FROM s",
    )
    .bind(session)
    .bind(hash(&access))
    .bind(&next)
    .bind(ACCESS_SECONDS as f64)
    .execute(tx)
    .await?;
    let token_type = if tied { "DPoP" } else { "Bearer" }.into();
    Ok((
        Tokens { access_token: access, token_type, expires_in: ACCESS_SECONDS, refresh_token: refresh, scope: scopes.join(" "), issued_token_type: None },
        next,
    ))
}

/// Ends the sign-in that something was used from a second time.
async fn reused(pool: &PgPool, find: &'static str, hash: &str) -> Result<()> {
    let Some((session,)) = sqlx::query_as::<_, (Uuid,)>(find).bind(hash).fetch_optional(pool).await? else { return Ok(()) };
    let mut tx = pool.begin().await?;
    if let Some(ended) = end(&mut tx, session, "reused").await? {
        let actor = json!({ "kind": "harbor", "name": "Harbor" });
        let after = json!({ "app": ended.app, "device": ended.device, "reason": "something that works once was used twice", "with_id": ended.app_id });
        audit(&mut tx, &actor, "member.sign_in_reused", ("member_session", session), Some(ended.person_id), None, Some(after)).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A sign-in that has just been ended.
#[derive(FromRow)]
struct Ended {
    person_id: Uuid,
    app_id: Uuid,
    app: String,
    device: String,
}

/// Ends a sign-in. Every token of it stops at once.
async fn end(tx: &mut PgConnection, session: Uuid, why: &str) -> Result<Option<Ended>> {
    Ok(sqlx::query_as(
        "UPDATE members.session s SET ended_at = now(), ended_why = $2 FROM members.app a WHERE s.id = $1 AND a.id = s.app_id AND s.ended_at IS NULL
         RETURNING s.person_id, s.app_id, a.name AS app, s.device",
    )
    .bind(session)
    .bind(why)
    .fetch_optional(tx)
    .await?)
}

/// A member ends one of their sign-ins, from `from` when an app asked for it. False when it was over already.
pub async fn sign_out(tx: &mut PgConnection, session: Uuid, why: &str, from: Option<Uuid>) -> Result<bool> {
    let Some(ended) = end(tx, session, why).await? else { return Ok(false) };
    let actor = member(tx, from, ended.person_id).await?;
    let after = json!({ "app": ended.app, "device": ended.device, "with_id": ended.app_id });
    audit(tx, &actor, "member.signed_out", ("member_session", session), Some(ended.person_id), None, Some(after)).await?;
    Ok(true)
}

#[derive(Deserialize, ToSchema)]
pub struct RevokeAsk {
    /// The refresh token or the access token.
    pub token: Option<String>,
    /// The app's publishable key.
    pub client_id: Option<String>,
    /// For an app with a server: its secret, unless it is sent with `Authorization: Basic`.
    pub client_secret: Option<String>,
}

/// Sign out. The whole sign-in ends, whichever of its tokens is sent. The answer is the same for a token nobody knows.
#[utoipa::path(post, path = "/v1/oauth/revoke", operation_id = "signMemberOut", tag = "Member sign-in",
    request_body(content = RevokeAsk, content_type = "application/x-www-form-urlencoded"), responses((status = 200, description = "Signed out"), (status = 401, body = TokenProblem)))]
pub async fn revoke(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<RevokeAsk>, FormRejection>) -> Result<Response> {
    let Ok(Form(ask)) = form else { return Err(refuse(400, "invalid_request", "Send the fields as application/x-www-form-urlencoded.")) };
    count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await?;
    let site = match asking(&app, &headers, ask.client_id.as_deref(), ask.client_secret.as_deref()).await? {
        Ok(site) => site,
        Err(response) => return Ok(response),
    };
    if let Some(token) = ask.token {
        let session: Option<(Uuid,)> =
            sqlx::query_as("SELECT s.id FROM members.token t JOIN members.session s ON s.id = t.session_id WHERE t.hash = $1 AND s.app_id = $2")
                .bind(hash(&token))
                .bind(site.id)
                .fetch_optional(&app.pool)
                .await?;
        if let Some((session,)) = session {
            let mut tx = app.pool.begin().await?;
            sign_out(&mut tx, session, "signed_out", Some(site.id)).await?;
            tx.commit().await?;
        }
    }
    Ok(Json(json!({})).into_response())
}

/// When a sign-in was last used and where, for the member to look at.
#[derive(Serialize, FromRow, ToSchema)]
pub struct SignedIn {
    pub id: Uuid,
    /// The website or app.
    pub app: String,
    /// Such as `Safari on iPhone`.
    pub device: String,
    pub signed_in_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// The one this request was made with.
    pub this_one: bool,
}
