//! Harbor's own page where members see and change how they sign in. No token of any app can do what it
//! does, so an app that was broken into cannot leave a door open for later.

use axum::Json;
use axum::extract::rejection::FormRejection;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::door::refuse;
use super::limits::{self, count};
use super::oauth::{self, Ways};
use super::passwords::{self, Mode};
use super::proof::Own;
use super::{mail, page, passkeys};
use crate::address::Address;
use crate::app::App;
use crate::auth::{hash, secret};
use crate::error::{Error, Result};

const PAGE: &str = "/v1/oauth/my-sign-in";

/// One thing on the page that can be taken away.
#[derive(FromRow)]
pub struct Entry {
    pub id: Uuid,
    pub name: String,
    pub at: DateTime<Utc>,
}

#[derive(FromRow)]
pub struct Key {
    pub id: Uuid,
    pub device: String,
    pub at: DateTime<Utc>,
}

#[derive(FromRow)]
pub struct Allowed {
    pub id: Uuid,
    pub name: String,
    pub run_by: String,
    pub at: DateTime<Utc>,
}

#[derive(FromRow)]
pub struct Place {
    pub id: Uuid,
    pub app: String,
    pub device: String,
    pub at: DateTime<Utc>,
}

/// All that the page shows.
pub struct Mine {
    pub name: String,
    pub email: String,
    pub strong: bool,
    pub can_passkey: bool,
    pub passkeys: Vec<Key>,
    pub password_mode: Mode,
    pub password: Option<DateTime<Utc>>,
    pub accounts: Vec<Entry>,
    pub apps: Vec<Allowed>,
    pub places: Vec<Place>,
}

#[derive(FromRow)]
struct Visit {
    id: Uuid,
    person_id: Uuid,
    email: String,
    name: String,
    strong: bool,
}

fn cookie_name(secure: bool) -> &'static str {
    if secure { "__Host-harbor-visit" } else { "harbor-visit" }
}

/// Lax, since somebody who signed in with a provider arrives from another site. A form another site sends
/// comes without it, and the page changes nothing when it is only opened.
fn cookie(app: &App, token: &str, seconds: i64) -> Result<HeaderValue> {
    let secure = if app.secure_cookie { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}", cookie_name(app.secure_cookie)))
        .map_err(|e| Error::Broken(e.into()))
}

/// Whether a request was made by one of Harbor's own pages. Browsers say so themselves, and a page cannot change it.
fn from_here(headers: &HeaderMap, own: &Own) -> bool {
    let site = headers.get("sec-fetch-site").map(|v| v.as_bytes());
    let origin = headers.get(header::ORIGIN).map(|v| v.as_bytes());
    let address = own.address.as_ref().map(|a| a.as_bytes());
    site.is_none_or(|s| s == b"same-origin" || s == b"none") && (origin.is_none() || address.is_none() || origin == address)
}

/// Somebody has just proven who they are, and goes on to the page for ten minutes.
pub async fn arrive(app: &App, tx: &mut PgConnection, person: Uuid, email: &str, strong: bool) -> Result<Response> {
    let token = secret();
    sqlx::query("INSERT INTO members.visit (id, token_hash, person_id, email, strong, expires_at) VALUES ($1, $2, $3, $4, $5, now() + interval '10 minutes')")
        .bind(Uuid::now_v7())
        .bind(hash(&token))
        .bind(person)
        .bind(email)
        .bind(strong)
        .execute(tx)
        .await?;
    let mut response = to_page()?;
    response.headers_mut().insert(header::SET_COOKIE, cookie(app, &token, 600)?);
    Ok(response)
}

fn to_page() -> Result<Response> {
    Ok((StatusCode::SEE_OTHER, [(header::LOCATION, PAGE)]).into_response())
}

async fn visit(db: &mut PgConnection, app: &App, headers: &HeaderMap) -> Result<Option<Visit>> {
    let all = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
    let Some(token) = all.filter_map(|c| c.trim().split_once('=')).find(|(n, _)| *n == cookie_name(app.secure_cookie)).map(|(_, v)| v) else {
        return Ok(None);
    };
    Ok(sqlx::query_as(
        "SELECT v.id, v.person_id, v.email, p.first_name || ' ' || p.last_name AS name, v.strong FROM members.visit v JOIN people.person p ON p.id = v.person_id
         WHERE v.token_hash = $1 AND v.expires_at > now() AND people.may_sign_in(p) FOR UPDATE OF v",
    )
    .bind(hash(token))
    .fetch_optional(db)
    .await?)
}

async fn mine(app: &App, db: &mut PgConnection, v: &Visit) -> Result<Mine> {
    let ways = Ways::read(app, db).await?;
    let password = sqlx::query_scalar("SELECT changed_at FROM members.password WHERE person_id = $1").bind(v.person_id).fetch_optional(&mut *db).await?;
    let passkeys = sqlx::query_as("SELECT id, device, created_at AS at FROM members.passkey WHERE person_id = $1 ORDER BY created_at, id");
    let accounts = sqlx::query_as(
        "SELECT i.id, coalesce(p.name, a.name) AS name, i.created_at AS at FROM members.identity i LEFT JOIN members.provider p ON p.id = i.provider_id LEFT JOIN members.app a ON a.id = i.app_id
         WHERE i.person_id = $1 ORDER BY i.created_at, i.id",
    );
    let apps = sqlx::query_as(
        "SELECT a.id, a.name, coalesce(a.run_by, a.name) AS run_by, c.agreed_at AS at FROM members.consent c JOIN members.app a ON a.id = c.app_id
         WHERE c.person_id = $1 AND a.ended_at IS NULL ORDER BY a.name, a.id",
    );
    let places = sqlx::query_as(
        "SELECT s.id, a.name AS app, s.device, s.created_at AS at FROM members.live_sign_in l JOIN members.session s ON s.id = l.session_id JOIN members.app a ON a.id = s.app_id
         WHERE s.person_id = $1 ORDER BY s.last_used_at DESC NULLS LAST, s.id",
    );
    Ok(Mine {
        name: v.name.clone(),
        email: v.email.clone(),
        strong: v.strong,
        can_passkey: ways.passkeys,
        passkeys: passkeys.bind(v.person_id).fetch_all(&mut *db).await?,
        password_mode: ways.password,
        password,
        accounts: accounts.bind(v.person_id).fetch_all(&mut *db).await?,
        apps: apps.bind(v.person_id).fetch_all(&mut *db).await?,
        places: places.bind(v.person_id).fetch_all(&mut *db).await?,
    })
}

/// The page, or the way to it.
pub async fn show(State(app): State<App>, from: Address, headers: HeaderMap) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let mut db = app.pool.acquire().await?;
    match visit(&mut db, &app, &headers).await? {
        Some(v) => Ok(page::mine(&mine(&app, &mut db, &v).await?, None, None)),
        None => {
            drop(db);
            oauth::begin_here(&app, &headers).await
        }
    }
}

/// What the page's script has to ask the browser for, to make a new passkey.
pub async fn ask(State(app): State<App>, from: Address, headers: HeaderMap) -> Result<Response> {
    count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await?;
    let mut tx = app.pool.begin().await?;
    let own = Own::read_with(&mut tx).await?;
    let gone = || refuse(403, "gone", "This page has run out.");
    let v = visit(&mut tx, &app, &headers).await?.filter(|v| v.strong && from_here(&headers, &own)).ok_or_else(gone)?;
    if !Ways::read(&app, &mut tx).await?.passkeys {
        return Err(passkeys::off());
    }
    let (ask, state) = passkeys::ask_for_new(&mut tx, &own, v.person_id, &v.email).await?;
    sqlx::query("UPDATE members.visit SET asked = $2 WHERE id = $1").bind(v.id).bind(state).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(ask).into_response())
}

#[derive(Deserialize)]
pub struct Act {
    #[serde(default)]
    act: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    credential: String,
}

/// What came of it: words for the page, what is written down, and what the member is told by email.
type Done = (&'static str, Option<(&'static str, Option<Value>)>, Option<&'static str>);

pub async fn act(State(app): State<App>, from: Address, headers: HeaderMap, form: Result<Form<Act>, FormRejection>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Ok(Form(form)) = form else { return Ok(oauth::over()) };
    let mut tx = app.pool.begin().await?;
    let own = Own::read_with(&mut tx).await?;
    if !from_here(&headers, &own) {
        return Ok(oauth::over());
    }
    let Some(v) = visit(&mut tx, &app, &headers).await? else { return to_page() };
    let id = form.id.parse::<Uuid>().unwrap_or_default();
    // Waits for a sign-in of this person that is being finished, so that one ends too.
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(v.person_id).execute(&mut *tx).await?;
    if form.act == "done" || form.act == "everywhere" {
        let mut response = if form.act == "done" {
            sqlx::query("DELETE FROM members.visit WHERE id = $1").bind(v.id).execute(&mut *tx).await?;
            page::sorry(200, "Done", "You can close this page.")
        } else {
            let ended: i64 = sqlx::query_scalar("SELECT members.end_sessions($1, 'by_member')").bind(v.person_id).fetch_one(&mut *tx).await?;
            oauth::note_way(&mut tx, None, v.person_id, "member.signed_out_everywhere", Some(json!({ "count": ended }))).await?;
            page::sorry(200, "You are signed out everywhere", "Every website and app asks you to sign in again. You can close this page.")
        };
        tx.commit().await?;
        response.headers_mut().insert(header::SET_COOKIE, cookie(&app, "", 0)?);
        return Ok(response);
    }
    let done = change(&app, &mut tx, &own, &v, &form, id, &headers).await?;
    let (said, why) = match &done {
        Ok((said, audit, told)) => {
            if let Some((what, after)) = audit {
                oauth::note_way(&mut tx, None, v.person_id, what, after.clone()).await?;
            }
            if let Some(told) = told {
                mail::tell_way(&app, &v.email, told).await;
            }
            (Some(*said), None)
        }
        Err(why) => (None, Some(why.as_str())),
    };
    let shown = page::mine(&mine(&app, &mut tx, &v).await?, said, why);
    tx.commit().await?;
    Ok(shown)
}

/// Whoever knew the password before may be signed in somewhere, so all that is left is the visit this is done from.
async fn end_others(tx: &mut PgConnection, v: &Visit) -> Result<()> {
    sqlx::query("SELECT members.end_others($1, 'password_changed', $2)").bind(v.person_id).bind(v.id).execute(tx).await?;
    Ok(())
}

/// One change to how this member signs in. An error is for the member to read.
async fn change(app: &App, tx: &mut PgConnection, own: &Own, v: &Visit, form: &Act, id: Uuid, headers: &HeaderMap) -> Result<Result<Done, String>> {
    let gone = || Err("That is gone already.".to_string());
    let first = match form.act.as_str() {
        "place_end" => {
            let mine: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.session WHERE id = $1 AND person_id = $2)")
                .bind(id)
                .bind(v.person_id)
                .fetch_one(&mut *tx)
                .await?;
            if !mine || !oauth::sign_out(tx, id, "by_member", None).await? {
                return Ok(gone());
            }
            Some(("Signed out there.", None, None))
        }
        "app_end" => {
            let app: Option<String> = sqlx::query_scalar(
                "DELETE FROM members.consent c USING members.app a WHERE c.person_id = $1 AND c.app_id = $2 AND a.id = c.app_id RETURNING a.name",
            )
            .bind(v.person_id)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(app) = app else { return Ok(gone()) };
            sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'by_member' WHERE person_id = $1 AND app_id = $2 AND ended_at IS NULL")
                .bind(v.person_id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            // Without this the app could come back by itself, with a token of its own sign-in.
            sqlx::query("DELETE FROM members.identity WHERE person_id = $1 AND app_id = $2").bind(v.person_id).bind(id).execute(&mut *tx).await?;
            Some(("That app can no longer see anything.", Some(("member.app_ended", Some(json!({ "app": app, "with_id": id })))), None))
        }
        _ => None,
    };
    if let Some(done) = first {
        return Ok(Ok(done));
    }
    if !v.strong {
        return Ok(Err("Come in with your passkey or password to change this.".into()));
    }
    let ways = Ways::read(app, tx).await?;
    Ok(match form.act.as_str() {
        "passkey_add" => {
            let state: Option<Value> = sqlx::query_scalar("SELECT asked FROM members.visit WHERE id = $1").bind(v.id).fetch_one(&mut *tx).await?;
            sqlx::query("UPDATE members.visit SET asked = NULL WHERE id = $1").bind(v.id).execute(&mut *tx).await?;
            let kept = match state.filter(|_| ways.passkeys) {
                Some(state) => passkeys::keep_new(tx, own, state, v.person_id, &v.email, &oauth::device(headers), &form.credential).await?,
                None => false,
            };
            if kept {
                Ok((
                    "Your passkey is added.",
                    Some(("member.passkey_added", Some(json!({ "device": oauth::device(headers) })))),
                    Some("A passkey was added to your account."),
                ))
            } else {
                Err("That did not work. Try again.".into())
            }
        }
        "passkey_remove" => {
            let device: Option<String> = sqlx::query_scalar("DELETE FROM members.passkey WHERE id = $1 AND person_id = $2 RETURNING device")
                .bind(id)
                .bind(v.person_id)
                .fetch_optional(tx)
                .await?;
            let Some(device) = device else { return Ok(gone()) };
            Ok((
                "That passkey no longer works here.",
                Some(("member.passkey_removed", Some(json!({ "device": device })))),
                Some("A passkey was removed from your account."),
            ))
        }
        "password_set" if ways.password != Mode::Off => {
            if let Some(why) = passwords::weak(&form.password, ways.password, &[&v.name, &v.email, "harbor", "password"]) {
                return Ok(Err(why));
            }
            // Two who share an email wait for each other here, so that no more than this many get in.
            sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("password {}", v.email))).execute(&mut *tx).await?;
            let others: i64 = sqlx::query_scalar("SELECT count(*) FROM members.password WHERE email = $1 AND person_id <> $2")
                .bind(&v.email)
                .bind(v.person_id)
                .fetch_one(&mut *tx)
                .await?;
            if others >= passwords::MOST as i64 {
                return Ok(Err("Too many people with this email have a password already. Sign in with a code, or use an email of your own.".into()));
            }
            let had: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.password WHERE person_id = $1)").bind(v.person_id).fetch_one(&mut *tx).await?;
            if had {
                end_others(tx, v).await?;
            }
            sqlx::query(
                "INSERT INTO members.password (person_id, email, hash) VALUES ($1, $2, $3) ON CONFLICT (person_id) DO UPDATE SET email = excluded.email, hash = excluded.hash, changed_at = now()",
            )
            .bind(v.person_id)
            .bind(&v.email)
            .bind(passwords::hash(&form.password).await?)
            .execute(tx)
            .await?;
            let said = if had { "Your password is saved. Every other sign-in has ended." } else { "Your password is saved." };
            Ok((said, Some(("member.password_set", None)), Some("The password of your account was changed.")))
        }
        "password_remove" => {
            let taken = sqlx::query("DELETE FROM members.password WHERE person_id = $1").bind(v.person_id).execute(&mut *tx).await?;
            if taken.rows_affected() == 0 {
                return Ok(gone());
            }
            end_others(tx, v).await?;
            Ok((
                "You have no password any more. Every other sign-in has ended.",
                Some(("member.password_removed", None)),
                Some("The password of your account was removed."),
            ))
        }
        "account_remove" => {
            let was: Option<(Option<Uuid>, Option<String>)> = sqlx::query_as(
                "DELETE FROM members.identity i WHERE i.id = $1 AND i.person_id = $2 RETURNING coalesce(i.provider_id, i.app_id),
                   coalesce((SELECT p.name FROM members.provider p WHERE p.id = i.provider_id), (SELECT a.name FROM members.app a WHERE a.id = i.app_id))",
            )
            .bind(id)
            .bind(v.person_id)
            .fetch_optional(tx)
            .await?;
            let Some((at, account)) = was else { return Ok(gone()) };
            Ok((
                "That account no longer signs you in here.",
                Some(("member.account_unlinked", Some(json!({ "account": account, "with_id": at })))),
                Some("A linked account was removed from your account."),
            ))
        }
        _ => Err("This page cannot do that.".into()),
    })
}
