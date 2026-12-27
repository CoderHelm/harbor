//! Members signing in with another company, such as the one that has their mail. A member is known by the
//! provider and its id for them, and never by an email it sends. The first time, they prove the email the
//! club has for them as well.

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use url::Url;
use utoipa::ToSchema;
use uuid::Uuid;

use super::limits::{self, count};
use super::oauth::{self, attempt};
use super::page;
use super::proof::Own;
use crate::address::Address;
use crate::app::App;
use crate::auth::{Caller, hash, secret};
use crate::change::{self, Answer, Begin, audit};
use crate::directory::{self, Question};
use crate::error::{Error, Problem, Result, Sent};
use crate::{providers, signin};

const BACK: &str = "/v1/oauth/back";

// ------------------------------------------------------------------- the trip

#[derive(Deserialize)]
pub struct Go {
    attempt: Uuid,
    provider: Uuid,
}

/// Sends the browser to a provider's own page.
pub async fn go(State(app): State<App>, from: Address, headers: HeaderMap, q: Result<Query<Go>, QueryRejection>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Ok(Query(q)) = q else { return Ok(oauth::over()) };
    let Some((a, _)) = attempt(&app, &headers, q.attempt).await?.filter(|(a, _)| !a.answered) else { return Ok(oauth::over()) };
    let own = Own::read(&app.pool).await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT client_id, authorize_url FROM members.provider WHERE id = $1 AND removed_at IS NULL AND problem IS NULL AND authorize_url IS NOT NULL",
    )
    .bind(q.provider)
    .fetch_optional(&app.pool)
    .await?;
    let (Some((client_id, authorize_url)), Some(address)) = (row, own.address) else { return Ok(oauth::over()) };
    let (state, nonce, verifier, back) = (secret(), secret(), secret(), format!("{address}{BACK}"));
    let mut url = Url::parse(&authorize_url).map_err(|e| Error::Broken(e.into()))?;
    // Only who it is: no email and no name, since nothing here is decided by them.
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &client_id)
        .append_pair("redirect_uri", &back)
        .append_pair("scope", "openid")
        .append_pair("state", &state)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())))
        .append_pair("code_challenge_method", "S256");
    // The provider, the nonce and the address are fixed here, so an answer for one can never be used for another.
    sqlx::query(
        "INSERT INTO members.trip (id, attempt_id, provider_id, state_hash, browser_hash, nonce, verifier, back_to, expires_at)
         SELECT $1, id, $3, $4, browser_hash, $5, $6, $7, now() + interval '10 minutes' FROM members.attempt WHERE id = $2",
    )
    .bind(Uuid::now_v7())
    .bind(a.id)
    .bind(q.provider)
    .bind(hash(&state))
    .bind(&nonce)
    .bind(&verifier)
    .bind(&back)
    .execute(&app.pool)
    .await?;
    let to = HeaderValue::from_str(url.as_str()).map_err(|e| Error::Broken(e.into()))?;
    Ok((StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response())
}

#[derive(Deserialize)]
pub struct Arrival {
    #[serde(default)]
    state: String,
    code: Option<String>,
    /// Which provider says it answers, when it says so (RFC 9207).
    iss: Option<String>,
}

#[derive(FromRow)]
struct Trip {
    id: Uuid,
    attempt_id: Uuid,
    provider_id: Uuid,
    name: String,
    issuer: String,
    nonce: String,
    verifier: String,
    back_to: String,
    returned: bool,
}

/// Back from the provider. The page asks again by itself while the answer about the code is not there.
pub async fn back(State(app): State<App>, from: Address, headers: HeaderMap, q: Result<Query<Arrival>, QueryRejection>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Ok(Query(q)) = q else { return Ok(oauth::over()) };
    let trip: Option<Trip> = sqlx::query_as(
        "SELECT t.id, t.attempt_id, t.provider_id, p.name, p.issuer, t.nonce, t.verifier, t.back_to, t.returned_at IS NOT NULL AS returned
         FROM members.trip t JOIN members.provider p ON p.id = t.provider_id
         WHERE t.state_hash = $1 AND t.finished_at IS NULL AND t.expires_at > now() AND p.removed_at IS NULL",
    )
    .bind(hash(&q.state))
    .fetch_optional(&app.pool)
    .await?;
    let Some(trip) = trip else { return Ok(oauth::over()) };
    // Only the browser that left may come back.
    let Some((a, site)) = attempt(&app, &headers, trip.attempt_id).await?.filter(|(a, _)| !a.answered) else { return Ok(oauth::over()) };
    let shown = a.shown(site.as_ref());
    let again = async |why: &str| -> Result<Response> {
        sqlx::query("UPDATE members.trip SET finished_at = now() WHERE id = $1 AND finished_at IS NULL").bind(trip.id).execute(&app.pool).await?;
        let ways = oauth::Ways::offered(&app, &mut *app.pool.acquire().await?).await?;
        Ok(page::email(&shown, &ways, Some(why), ""))
    };
    if q.iss.as_ref().is_some_and(|i| *i != trip.issuer) {
        return again("That answer came from somewhere else. Start again.").await;
    }
    if !trip.returned {
        let Some(code) = q.code.filter(|c| c.len() <= 4000) else {
            return again(&format!("{} did not sign you in. Try again, or sign in another way.", trip.name)).await;
        };
        let first = sqlx::query("UPDATE members.trip SET returned_at = now() WHERE id = $1 AND returned_at IS NULL").bind(trip.id).execute(&app.pool).await?;
        // Only the first to come back asks, so a code is never sent twice.
        if first.rows_affected() == 1 {
            let question = Question::Exchange {
                way: trip.provider_id.to_string(),
                code,
                verifier: trip.verifier.clone(),
                back_to: trip.back_to.clone(),
                nonce: trip.nonce.clone(),
                groups_claim: None,
            };
            app.ask(trip.id, question).await?;
        }
    }
    let Some(answer) = signin::wait(&app, trip.id).await? else { return Ok(page::wait()) };
    let mut tx = app.pool.begin().await?;
    let mine = sqlx::query("UPDATE members.trip SET finished_at = now() WHERE id = $1 AND finished_at IS NULL").bind(trip.id).execute(&mut *tx).await?;
    if mine.rows_affected() == 0 {
        return Ok(oauth::over());
    }
    directory::forget_answer(&app.files, trip.id).await?;
    let who = match (answer.trouble, answer.who) {
        (None, Some(who)) if who.issuer == trip.issuer && !who.subject.is_empty() => who,
        (trouble, _) => {
            tx.commit().await?;
            tracing::warn!(why = trouble.map(|t| t.text), "a member's sign-in with a provider failed");
            return again(&format!("{} did not sign you in. Try again, or sign in another way.", trip.name)).await;
        }
    };
    let known: Option<(Uuid, String)> = sqlx::query_as("SELECT person_id, email FROM members.identity WHERE provider_id = $1 AND issuer = $2 AND subject = $3")
        .bind(trip.provider_id)
        .bind(&who.issuer)
        .bind(&who.subject)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((person, email)) = known else {
        let found = json!({ "provider": trip.provider_id, "issuer": who.issuer, "subject": who.subject });
        sqlx::query("UPDATE members.attempt SET found = $2 WHERE id = $1 AND proven_at IS NULL").bind(a.id).bind(found).execute(&mut *tx).await?;
        tx.commit().await?;
        if !super::mail::can_send(&app) {
            return again("No member here uses that account. Sign in another way, or ask the club.").await;
        }
        return Ok(page::link(&shown, &trip.name));
    };
    if !oauth::prove(&mut tx, a.id, person, &email, "provider").await? {
        return Ok(oauth::over());
    }
    let response = oauth::go_on(&app, &mut tx, &headers, a.id).await?;
    tx.commit().await?;
    Ok(response)
}

// ------------------------------------------------------------------ for staff

/// Another company that members may sign in with.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberProvider {
    pub id: Uuid,
    /// What stands on the button.
    #[schema(example = "Example Mail")]
    pub name: String,
    #[schema(example = "https://accounts.example.com")]
    pub issuer: String,
    pub client_id: String,
    /// `checking`, `problem` or `on`.
    #[schema(example = "on")]
    pub state: String,
    pub problem: Option<String>,
    /// The address to give the provider, exactly.
    #[schema(example = "https://harbor.example.com/v1/oauth/back")]
    pub return_address: Option<String>,
    /// Members linked to an account there.
    pub people: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewMemberProvider {
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    /// Kept encrypted where only the sign-in function can read it, and never shown again.
    #[serde(serialize_with = "hidden")]
    #[schema(write_only)]
    pub client_secret: String,
}

/// What is sent is written down to compare a repeat with it, and a secret has no place there.
fn hidden<S: serde::Serializer>(_: &str, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.serialize_str("")
}

const ROW: &str = "SELECT p.id, p.name, p.issuer, p.client_id, CASE WHEN p.asked IS NOT NULL THEN 'checking' WHEN p.problem IS NOT NULL OR p.authorize_url IS NULL THEN 'problem' ELSE 'on' END AS state,
    p.problem, (SELECT s.address || '/v1/oauth/back' FROM members.setting s) AS return_address, (SELECT count(*) FROM members.identity i WHERE i.provider_id = p.id) AS people
  FROM members.provider p WHERE p.removed_at IS NULL";

/// Reads the answers that have come in since.
async fn settle(app: &App) -> Result<()> {
    let waiting: Vec<(Uuid, Uuid, bool)> =
        sqlx::query_as("SELECT id, asked, created_at < now() - interval '2 minutes' FROM members.provider WHERE asked IS NOT NULL AND removed_at IS NULL")
            .fetch_all(&app.pool)
            .await?;
    for (id, asked, late) in waiting {
        let (problem, url) = match directory::answer_to(&app.files, asked).await? {
            Some(answer) => (answer.trouble.map(|t| t.text), answer.authorize_url),
            None if late => (Some("The check did not finish. Remove it and add it again.".into()), None),
            None => continue,
        };
        sqlx::query("UPDATE members.provider SET asked = NULL, problem = $3, authorize_url = $4 WHERE id = $1 AND asked = $2")
            .bind(id)
            .bind(asked)
            .bind(problem)
            .bind(url)
            .execute(&app.pool)
            .await?;
        directory::forget_answer(&app.files, asked).await?;
    }
    Ok(())
}

/// The other companies that members may sign in with.
#[utoipa::path(get, path = "/v1/member-sign-in/providers", operation_id = "listMemberProviders", tag = "Developers", responses((status = 200, body = [MemberProvider])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<MemberProvider>>> {
    caller.need("settings.manage")?;
    settle(&app).await?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY p.created_at, p.id"))).fetch_all(&app.pool).await?))
}

/// Let members sign in with another company that speaks OpenID Connect. Harbor asks it only who somebody is, and never for a name or an email.
#[utoipa::path(post, path = "/v1/member-sign-in/providers", operation_id = "addMemberProvider", tag = "Developers", request_body = NewMemberProvider,
    responses((status = 201, body = MemberProvider), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewMemberProvider>) -> Result<Answer> {
    admin(&caller)?;
    let Json(body) = body?;
    let short = |field: &'static str, text: &str, most: usize| {
        let text = text.trim().to_string();
        if text.is_empty() || text.chars().count() > most || text.chars().any(char::is_control) {
            Err(Error::invalid(field, format!("Write 1 to {most} characters.")))
        } else {
            Ok(text)
        }
    };
    let (name, issuer, client_id) = (short("name", &body.name, 50)?, short("issuer", &body.issuer, 500)?, short("client_id", &body.client_id, 500)?);
    if Own::read(&app.pool).await?.address.is_none() {
        return Err(Error::conflict("Save Harbor's own address first, since the provider sends people back to it."));
    }
    let (id, asked) = (Uuid::now_v7(), Uuid::now_v7());
    let sealed = providers::seal(&app, id, &body.client_secret).await?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "addMemberProvider").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    sqlx::query("INSERT INTO members.provider (id, name, issuer, client_id, asked) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(&name)
        .bind(&issuer)
        .bind(&client_id)
        .bind(asked)
        .execute(&mut **tx)
        .await?;
    let after = json!({ "name": name, "issuer": issuer, "client_id": client_id });
    audit(tx, &caller.actor(), "member_provider.added", ("member_provider", id), None, None, Some(after)).await?;
    let made: MemberProvider = sqlx::query_as(crate::db::fixed(format!("{ROW} AND p.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await?;
    app.ask(asked, Question::Check { provider: id, kind: "openid".into(), issuer, client_id, secret: Some(sealed) }).await?;
    Ok(answer)
}

/// Stop letting members sign in with a company. Their links to it are removed, and they sign in another way.
#[utoipa::path(delete, path = "/v1/member-sign-in/providers/{id}", operation_id = "removeMemberProvider", tag = "Developers", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    admin(&caller)?;
    let mut change = match change::begin(&app, &caller, &headers, &id, "removeMemberProvider").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let gone =
        sqlx::query("UPDATE members.provider SET removed_at = now(), asked = NULL WHERE id = $1 AND removed_at IS NULL").bind(id).execute(&mut **tx).await?;
    if gone.rows_affected() == 0 {
        return Err(Error::not_found("provider"));
    }
    sqlx::query("DELETE FROM members.identity WHERE provider_id = $1").bind(id).execute(&mut **tx).await?;
    audit(tx, &caller.actor(), "member_provider.removed", ("member_provider", id), None, None, None).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &())?).await?;
    app.ask(Uuid::now_v7(), Question::Forget { provider: id }).await?;
    Ok(answer)
}

fn admin(caller: &Caller) -> Result<()> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()
}
