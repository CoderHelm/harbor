//! Members signing in: OAuth 2.1 with PKCE. The email and the code are typed on Harbor's own
//! pages, and the app gets tokens that open `/v1/me` and nothing else.

use axum::Json;
use axum::extract::rejection::FormRejection;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, PgPool};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::{Site, refuse};
use super::limits::{self, count};
use super::{mail, page};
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

fn go(address: &str) -> Result<Response> {
    let to = HeaderValue::from_str(address).map_err(|e| Error::Broken(e.into()))?;
    Ok((StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response())
}

/// The page a member signs in on. Send the browser here, do not fetch it.
#[utoipa::path(get, path = "/v1/oauth/authorize", operation_id = "authorizeMember", tag = "Member sign-in", params(Authorize),
    responses((status = 200, description = "The sign-in page"), (status = 303, description = "Back to the app, with `error` and `state`"),
      (status = 400, description = "A page that says the app or its address is not known. Nobody is sent anywhere")))]
pub async fn authorize(State(app): State<App>, from: Address, headers: HeaderMap, Query(q): Query<Authorize>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.0).await.is_err() {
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
    let back = |error: &str, why: &str| go(&way_back(&redirect, &[("error", error), ("error_description", why), ("state", &state)])?);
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
    let asked: Vec<String> = q.scope.as_deref().unwrap_or_default().split_whitespace().map(Into::into).collect();
    if asked.iter().any(|s| !site.scopes.contains(s)) {
        return back("invalid_scope", "The app may not ask for this.");
    }
    let scopes = if asked.is_empty() { site.scopes.clone() } else { site.scopes.iter().filter(|s| asked.contains(s)).cloned().collect() };
    let (id, token) = (Uuid::now_v7(), kept(&app, &headers).await?.unwrap_or_else(secret));
    sqlx::query(
        "INSERT INTO members.attempt (id, app_id, redirect, state, challenge, scopes, browser_hash, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7, now() + interval '30 minutes')",
    )
    .bind(id)
    .bind(site.id)
    .bind(&redirect)
    .bind(&state)
    .bind(&challenge)
    .bind(&scopes)
    .bind(hash(&token))
    .execute(&app.pool)
    .await?;
    let secure = if app.secure_cookie { "; Secure" } else { "" };
    // Lax, since the browser arrives here from another site and has to show the token it already has.
    // A form another site sends still comes without it.
    let cookie = format!("{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=1800{secure}", cookie_name(app.secure_cookie));
    let mut response = page::email(&Shown { id, site: &site, redirect: &redirect, scopes: &scopes }, None, "");
    response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).map_err(|e| Error::Broken(e.into()))?);
    Ok(response)
}

/// What every page of one attempt shows.
pub struct Shown<'a> {
    pub id: Uuid,
    pub site: &'a Site,
    pub redirect: &'a str,
    pub scopes: &'a [String],
}

#[derive(FromRow)]
struct Attempt {
    id: Uuid,
    app_id: Uuid,
    redirect: String,
    state: String,
    challenge: String,
    scopes: Vec<String>,
    email: Option<String>,
    proven: bool,
}

/// The attempt a form belongs to: only for the browser that began it.
async fn attempt(app: &App, headers: &HeaderMap, id: Uuid) -> Result<Option<(Attempt, Site)>> {
    let Some(token) = browser(headers, app.secure_cookie) else { return Ok(None) };
    let found: Option<Attempt> = sqlx::query_as(
        "SELECT id, app_id, redirect, state, challenge, scopes, email, coalesce(proven_at > now() - interval '10 minutes', false) AS proven
         FROM members.attempt WHERE id = $1 AND browser_hash = $2 AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(id)
    .bind(hash(&token))
    .fetch_optional(&app.pool)
    .await?;
    let Some(found) = found else { return Ok(None) };
    let site = Site::by_id(app, found.app_id).await?.filter(|s| s.redirects.contains(&found.redirect));
    Ok(site.map(|s| (found, s)))
}

fn over() -> Response {
    page::sorry(400, "This page has run out", "Go back to where you came from and sign in again.")
}

#[derive(Deserialize)]
pub struct EmailForm {
    attempt: Uuid,
    #[serde(default)]
    email: String,
}

/// Takes the email. What is said next is the same whether anybody has it or not, and it is
/// said before anything is looked up.
pub async fn email(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<EmailForm>, FormRejection>) -> Result<Response> {
    let Ok(Form(form)) = form else { return Ok(over()) };
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let shown = Shown { id: a.id, site: &site, redirect: &a.redirect, scopes: &a.scopes };
    let typed = form.email.trim();
    let Some(email) = harbor_core::check::email(typed).filter(|e| e.len() <= 254) else {
        return Ok(page::email(&shown, Some("Write your whole email address, like name@example.com."), typed));
    };
    let here = format!("{email} {}", from.0);
    for (limit, who) in [(&limits::CODES, &from.0), (&limits::CODES_HERE, &here), (&limits::CODES_EMAIL, &email)] {
        if count(&app.pool, None, limit, who).await.is_err() {
            return Ok(page::email(&shown, Some("Too many codes were asked for. Wait 15 minutes, then try again."), typed));
        }
    }
    // Another email starts from nothing, and an attempt that is proven keeps the one it has.
    let taken = sqlx::query(
        "UPDATE members.attempt SET email = $2, code_hash = NULL, code_expires_at = NULL, tries = 0 WHERE id = $1 AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(a.id)
    .bind(&email)
    .execute(&app.pool)
    .await?;
    if taken.rows_affected() == 0 {
        return Ok(over());
    }
    app.start(Job::MemberCode(a.id)).await?;
    Ok(page::code(&shown, &email, None))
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
    let row: Option<(String, Uuid)> = sqlx::query_as(
        "SELECT email, app_id FROM members.attempt WHERE id = $1 AND email IS NOT NULL AND code_hash IS NULL AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some((email, site)) = row else { return Ok(()) };
    let Some(site) = Site::by_id(app, site).await? else { return Ok(()) };
    let known = adults(&mut *app.pool.acquire().await?, &email).await?;
    if known.is_empty() && !site.may_join {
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
        mail::send_code(app, &mail::Code { attempt: id, email, person: known.first().map(|k| k.0), app: site.name, code }).await?;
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
    if count(&app.pool, None, &limits::SIGN_IN, &from.0).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Some((a, site)) = attempt(&app, &headers, form.attempt).await? else { return Ok(over()) };
    let shown = Shown { id: a.id, site: &site, redirect: &a.redirect, scopes: &a.scopes };
    let Some(email) = a.email.clone() else { return Ok(page::email(&shown, None, "")) };
    let digits: String = form.code.chars().filter(char::is_ascii_digit).collect();
    // Counting the try, comparing the code and proving the email are one statement, so nothing changes in between.
    let proven: Option<bool> = sqlx::query_scalar(
        "UPDATE members.attempt SET tries = tries + 1, proven_at = CASE WHEN code_hash = $3 THEN now() END, code_hash = nullif(code_hash, $3)
         WHERE id = $1 AND email = $2 AND code_hash IS NOT NULL AND code_expires_at > now() AND tries < 5 AND proven_at IS NULL AND ended_at IS NULL AND expires_at > now()
         RETURNING proven_at IS NOT NULL",
    )
    .bind(a.id)
    .bind(&email)
    .bind(code_hash(a.id, &email, &digits))
    .fetch_optional(&app.pool)
    .await?;
    if proven != Some(true) {
        return Ok(page::code(&shown, &email, Some("That code is not right, or it has run out. Check the newest email, or ask for another code.")));
    }
    let mut tx = app.pool.begin().await?;
    let people = adults(&mut tx, &email).await?;
    let response = match people.as_slice() {
        [] if site.may_join && !kept_out(&mut tx, &email).await? => page::newcomer(&shown, None, &NewForm::default()),
        [] => over(),
        [(one, name)] => finish(&mut tx, &a, &email, (*one, name), &headers).await?,
        several => page::choose(&shown, several),
    };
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
    let Some(email) = a.email.clone().filter(|_| a.proven) else { return Ok(over()) };
    let shown = Shown { id: a.id, site: &site, redirect: &a.redirect, scopes: &a.scopes };
    let mut tx = app.pool.begin().await?;
    // One at a time, so pressing twice does not make two people.
    let open = sqlx::query(
        "SELECT 1 FROM members.attempt WHERE id = $1 AND email = $2 AND proven_at > now() - interval '10 minutes' AND ended_at IS NULL AND expires_at > now() FOR UPDATE",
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
        let Some((id, name)) = people.iter().find(|p| Some(p.0) == form.person) else { return Ok(page::choose(&shown, &people)) };
        let response = finish(&mut tx, &a, &email, (*id, name), &headers).await?;
        tx.commit().await?;
        return Ok(response);
    }
    if !site.may_join || kept_out(&mut tx, &email).await? {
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
        Some(json!({ "first_name": first, "last_name": last, "birth_date": born, "app": site.name })),
    )
    .await?;
    event(&mut tx, &actor, "person.created", ("person", id), 1, json!({})).await?;
    let response = finish(&mut tx, &a, &email, (id, &name), &headers).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(response)
}

/// Sends the member back to the app with a code that works once.
async fn finish(tx: &mut PgConnection, a: &Attempt, email: &str, (person, name): (Uuid, &str), headers: &HeaderMap) -> Result<Response> {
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
    let stands = sqlx::query(
        "SELECT 1 FROM people.person p JOIN people.person_contact c ON c.person_id = p.id
         WHERE p.id = $1 AND p.status = 'active' AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = $2 FOR SHARE",
    )
    .bind(person)
    .bind(email)
    .fetch_optional(&mut *tx)
    .await?;
    // A statement of its own, after the lock: in the one before, the rule would still read the record as it was.
    let may: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.person p WHERE p.id = $1 AND people.may_sign_in(p))").bind(person).fetch_one(&mut *tx).await?;
    let app: Option<(String, Vec<String>)> =
        sqlx::query_as("SELECT name, scopes FROM members.app WHERE id = $1 AND ended_at IS NULL AND $2 = ANY(redirects) FOR SHARE")
            .bind(a.app_id)
            .bind(&a.redirect)
            .fetch_optional(&mut *tx)
            .await?;
    let (Some(_), true, Some((app, may_ask))) = (stands, may, app) else { return Ok(over()) };
    // What the app may ask for can have become less since the page was opened.
    let scopes: Vec<String> = a.scopes.iter().filter(|s| may_ask.contains(s)).cloned().collect();
    let (id, code) = (Uuid::now_v7(), secret());
    sqlx::query(
        "INSERT INTO members.session (id, app_id, person_id, email, scopes, device, code_hash, code_expires_at, redirect, challenge, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, now() + interval '1 minute', $8, $9, now() + interval '90 days')",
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
    .execute(&mut *tx)
    .await?;
    let actor = json!({ "kind": "member", "id": person, "name": name, "app_id": a.app_id });
    audit(tx, &actor, "member.signed_in", ("member_session", id), Some(person), None, Some(json!({ "app": app }))).await?;
    go(&way_back(&a.redirect, &[("code", &code), ("state", &a.state)])?)
}

/// The browser and the device, in words a member knows them by.
fn device(headers: &HeaderMap) -> String {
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

/// Sent as `application/x-www-form-urlencoded`, as OAuth says.
#[derive(Deserialize, ToSchema)]
pub struct TokenAsk {
    /// `authorization_code` or `refresh_token`.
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
}

#[derive(Serialize, ToSchema)]
pub struct Tokens {
    /// Send it as `Authorization: Bearer`.
    pub access_token: String,
    /// Always `Bearer`.
    #[schema(example = "Bearer")]
    pub token_type: String,
    /// Seconds.
    #[schema(example = 600)]
    pub expires_in: i64,
    /// Replaces the one you had. Using an old one again signs the member out.
    pub refresh_token: String,
    #[schema(example = "profile bookings")]
    pub scope: String,
}

/// A problem that also has the fields OAuth libraries look for.
#[derive(Serialize, ToSchema)]
pub struct TokenProblem {
    #[serde(flatten)]
    pub problem: Problem,
    /// `invalid_request`, `invalid_client`, `invalid_grant` or `unsupported_grant_type`.
    #[schema(example = "invalid_grant")]
    pub error: String,
    pub error_description: String,
}

fn no(status: u16, error: &str, why: &str) -> Response {
    let problem = Problem { kind: error.into(), status, detail: why.into(), field: None, blocked_by: None };
    let body = TokenProblem { problem, error: error.into(), error_description: why.into() };
    (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), [(header::CONTENT_TYPE, "application/problem+json")], Json(body)).into_response()
}

/// Turn a code into tokens, or a refresh token into new ones.
#[utoipa::path(post, path = "/v1/oauth/token", operation_id = "makeMemberTokens", tag = "Member sign-in",
    request_body(content = TokenAsk, content_type = "application/x-www-form-urlencoded"),
    responses((status = 200, body = Tokens), (status = 400, body = TokenProblem), (status = 401, body = TokenProblem)))]
pub async fn token(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<TokenAsk>, FormRejection>) -> Result<Response> {
    let Ok(Form(ask)) = form else { return Ok(no(400, "invalid_request", "Send the fields as application/x-www-form-urlencoded.")) };
    count(&app.pool, None, &limits::SIGN_IN, &from.0).await?;
    let site = match &ask.client_id {
        Some(key) => Site::by_key(&app, key).await?,
        None => None,
    };
    let Some(site) = site else { return Ok(no(401, "invalid_client", "This client_id is not known.")) };
    site.check_origin(&headers)?;
    let made = match ask.grant_type.as_deref() {
        Some("authorization_code") => with_code(&app.pool, &site, &ask).await?,
        Some("refresh_token") => with_refresh(&app.pool, &site, &ask).await?,
        _ => return Ok(no(400, "unsupported_grant_type", "Use authorization_code or refresh_token.")),
    };
    Ok(made.map_or_else(|| no(400, "invalid_grant", "This has run out or was used before. Sign in again."), |t| Json(t).into_response()))
}

async fn with_code(pool: &PgPool, site: &Site, ask: &TokenAsk) -> Result<Option<Tokens>> {
    let Some(code) = &ask.code else { return Ok(None) };
    let mut tx = pool.begin().await?;
    // Used up by the first try, whatever comes of it.
    let row: Option<(Uuid, String, String, Vec<String>)> = sqlx::query_as(
        "UPDATE members.session SET code_used_at = now(), last_used_at = now() WHERE code_hash = $1 AND app_id = $2 AND code_used_at IS NULL AND code_expires_at > now() AND ended_at IS NULL
         RETURNING id, redirect, challenge, scopes",
    )
    .bind(hash(code))
    .bind(site.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((session, redirect, challenge, scopes)) = row else {
        drop(tx);
        // A code used twice was seen by somebody else, so what it opened is closed.
        reused(pool, "SELECT id FROM members.session WHERE code_hash = $1 AND code_used_at IS NOT NULL", &hash(code)).await?;
        return Ok(None);
    };
    let verifier = ask.code_verifier.as_deref().unwrap_or_default();
    let fits = (43..=128).contains(&verifier.len()) && BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge;
    let made = if fits && ask.redirect_uri.as_deref() == Some(&redirect) { Some(issue(&mut tx, session, &scopes).await?) } else { None };
    tx.commit().await?;
    Ok(made)
}

async fn with_refresh(pool: &PgPool, site: &Site, ask: &TokenAsk) -> Result<Option<Tokens>> {
    let Some(token) = &ask.refresh_token else { return Ok(None) };
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, Vec<String>)> = sqlx::query_as(
        "UPDATE members.token t SET used_at = now() FROM members.session s JOIN people.person p ON p.id = s.person_id
         WHERE t.hash = $1 AND t.kind = 'refresh' AND t.used_at IS NULL AND t.expires_at > now() AND s.id = t.session_id AND s.app_id = $2 AND s.ended_at IS NULL AND s.expires_at > now()
           AND people.may_sign_in(p) RETURNING s.id, s.scopes",
    )
    .bind(hash(token))
    .bind(site.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((session, scopes)) = row else {
        drop(tx);
        reused(pool, "SELECT session_id FROM members.token WHERE hash = $1 AND kind = 'refresh' AND used_at IS NOT NULL", &hash(token)).await?;
        return Ok(None);
    };
    // The access token before this one stops too, so there is only ever one.
    sqlx::query("DELETE FROM members.token WHERE session_id = $1 AND kind = 'access'").bind(session).execute(&mut *tx).await?;
    let made = issue(&mut tx, session, &scopes).await?;
    tx.commit().await?;
    Ok(Some(made))
}

async fn issue(tx: &mut PgConnection, session: Uuid, scopes: &[String]) -> Result<Tokens> {
    let (access, refresh) = (format!("hbm_a_{}", secret()), format!("hbm_r_{}", secret()));
    sqlx::query(
        "INSERT INTO members.token (hash, session_id, kind, expires_at) SELECT $2, id, 'access', least(expires_at, now() + make_interval(secs => $4)) FROM members.session WHERE id = $1
         UNION ALL SELECT $3, id, 'refresh', least(expires_at, now() + interval '30 days') FROM members.session WHERE id = $1",
    )
    .bind(session)
    .bind(hash(&access))
    .bind(hash(&refresh))
    .bind(ACCESS_SECONDS as f64)
    .execute(tx)
    .await?;
    Ok(Tokens { access_token: access, token_type: "Bearer".into(), expires_in: ACCESS_SECONDS, refresh_token: refresh, scope: scopes.join(" ") })
}

/// Ends the sign-in that something was used from a second time.
async fn reused(pool: &PgPool, find: &'static str, hash: &str) -> Result<()> {
    let Some((session,)) = sqlx::query_as::<_, (Uuid,)>(find).bind(hash).fetch_optional(pool).await? else { return Ok(()) };
    let mut tx = pool.begin().await?;
    if let Some(person) = end(&mut tx, session, "reused").await? {
        let actor = json!({ "kind": "harbor", "name": "Harbor" });
        audit(&mut tx, &actor, "member.sign_in_reused", ("member_session", session), Some(person), None, None).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Ends a sign-in. Every token of it stops at once.
pub async fn end(tx: &mut PgConnection, session: Uuid, why: &str) -> Result<Option<Uuid>> {
    let ended: Option<(Uuid,)> =
        sqlx::query_as("UPDATE members.session SET ended_at = now(), ended_why = $2 WHERE id = $1 AND ended_at IS NULL RETURNING person_id")
            .bind(session)
            .bind(why)
            .fetch_optional(tx)
            .await?;
    Ok(ended.map(|e| e.0))
}

#[derive(Deserialize, ToSchema)]
pub struct RevokeAsk {
    /// The refresh token or the access token.
    pub token: Option<String>,
    /// The app's publishable key.
    pub client_id: Option<String>,
}

/// Sign out. The whole sign-in ends, whichever of its tokens is sent. The answer is the same for a token nobody knows.
#[utoipa::path(post, path = "/v1/oauth/revoke", operation_id = "signMemberOut", tag = "Member sign-in",
    request_body(content = RevokeAsk, content_type = "application/x-www-form-urlencoded"), responses((status = 200, description = "Signed out")))]
pub async fn revoke(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<RevokeAsk>, FormRejection>) -> Result<Response> {
    let Ok(Form(ask)) = form else { return Err(refuse(400, "invalid_request", "Send the fields as application/x-www-form-urlencoded.")) };
    count(&app.pool, None, &limits::SIGN_IN, &from.0).await?;
    let site = match &ask.client_id {
        Some(key) => Site::by_key(&app, key).await?,
        None => None,
    };
    if let (Some(site), Some(token)) = (site, ask.token) {
        site.check_origin(&headers)?;
        let session: Option<(Uuid,)> =
            sqlx::query_as("SELECT s.id FROM members.token t JOIN members.session s ON s.id = t.session_id WHERE t.hash = $1 AND s.app_id = $2")
                .bind(hash(&token))
                .bind(site.id)
                .fetch_optional(&app.pool)
                .await?;
        if let Some((session,)) = session {
            end(&mut *app.pool.acquire().await?, session, "signed_out").await?;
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
