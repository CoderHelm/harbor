//! Passkeys of staff. They let nobody in: they show, in a session that is open, that it is still the same person. That is
//! for people whose directory does not say when it last asked who they are.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;
use webauthn_rs::prelude::{Passkey, PublicKeyCredential, RegisterPublicKeyCredential};

use crate::app::App;
use crate::auth::{Caller, Cookie, Someone};
use crate::change::{self, Answer, Begin, audit};
use crate::developer::limits;
use crate::error::{Error, Problem, Result, Sent};
use crate::{passkeys, signin, staff};

/// How long a passkey waits that was added without showing who it is. Until then the person and the administrators read about it.
const WAITS: Duration = Duration::days(1);
/// More than anybody has devices.
const MOST: usize = 20;
/// How many of those that wait stand in a session: all of your own, and some of the others.
pub const TOLD: i64 = 25;

#[derive(Clone, Copy, PartialEq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PasskeyFor {
    /// To add a new one.
    Add,
    /// To show who you are with one you have.
    Prove,
}

#[derive(Deserialize, ToSchema)]
pub struct AskPasskey {
    pub purpose: PasskeyFor,
    /// The address Harbor is open at.
    pub address: String,
}

#[derive(Serialize, ToSchema)]
pub struct PasskeyQuestion {
    /// What to hand to the browser, as `publicKey`. Its bytes are written in base64url.
    pub options: Value,
}

#[derive(Deserialize, ToSchema)]
pub struct NewPasskey {
    /// What the browser gave back for the new passkey, with its bytes in base64url.
    #[schema(value_type = std::collections::HashMap<String, Value>)]
    pub answer: RegisterPublicKeyCredential,
    /// The address Harbor is open at.
    pub address: String,
}

#[derive(Deserialize, ToSchema)]
pub struct UsedPasskey {
    /// What the browser gave back when the passkey was used, with its bytes in base64url.
    #[schema(value_type = std::collections::HashMap<String, Value>)]
    pub answer: PublicKeyCredential,
    /// The address Harbor is open at.
    pub address: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct StaffPasskey {
    pub id: Uuid,
    /// The browser and the kind of machine it was added on.
    pub device: String,
    pub added_at: DateTime<Utc>,
    /// When it begins to count.
    pub counts_from: DateTime<Utc>,
    /// Whether it counts now.
    pub counts: bool,
    /// The administrator who let it count sooner.
    pub allowed_by: Option<String>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// A passkey that does not count yet, for whoever can do something about it.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PasskeyNotice {
    pub id: Uuid,
    pub staff_id: Uuid,
    pub name: String,
    pub device: String,
    pub added_at: DateTime<Utc>,
    pub counts_from: DateTime<Utc>,
    /// Whether it is your own.
    pub own: bool,
}

/// How the person in a session can show who they are once more.
#[derive(Default)]
pub struct Proofs {
    pub sign_in: bool,
    pub passkey: bool,
    /// When the first of those that wait begins to count.
    pub passkey_from: Option<DateTime<Utc>>,
}

pub async fn proofs(db: &mut PgConnection, session: Uuid) -> Result<Proofs> {
    let (sign_in, passkey, passkey_from) = sqlx::query_as(
        "SELECT s.identity_id IS NOT NULL AND COALESCE(i.says_when, true),
           EXISTS (SELECT 1 FROM platform.staff_passkey k WHERE k.staff_user_id = s.staff_user_id AND k.counts_from <= now()),
           (SELECT min(k.counts_from) FROM platform.staff_passkey k WHERE k.staff_user_id = s.staff_user_id AND k.counts_from > now())
         FROM platform.staff_session s LEFT JOIN platform.staff_identity i ON i.id = s.identity_id WHERE s.id = $1",
    )
    .bind(session)
    .fetch_one(db)
    .await?;
    Ok(Proofs { sign_in, passkey, passkey_from })
}

/// The passkeys that wait, your own first and then the newest: only yours, or everybody's for whoever looks after all staff.
/// With how many there are.
pub async fn waiting(db: &mut PgConnection, reader: Uuid, all: bool, most: i64) -> Result<(Vec<PasskeyNotice>, i64)> {
    const WHICH: &str = "FROM platform.staff_passkey k JOIN platform.staff_user u ON u.id = k.staff_user_id
         WHERE k.counts_from > now() AND u.disabled_at IS NULL AND NOT u.support AND ($2 OR u.id = $1)";
    let rows: Vec<PasskeyNotice> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT k.id, u.id AS staff_id, u.name, k.device, k.created_at AS added_at, k.counts_from, u.id = $1 AS own {WHICH} ORDER BY own DESC, k.created_at DESC, k.id LIMIT $3"
    )))
    .bind(reader)
    .bind(all)
    .bind(most)
    .fetch_all(&mut *db)
    .await?;
    if (rows.len() as i64) < most {
        let n = rows.len() as i64;
        return Ok((rows, n));
    }
    let n = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) {WHICH}"))).bind(reader).bind(all).fetch_one(db).await?;
    Ok((rows, n))
}

/// The passkeys of staff that do not count yet, your own first and then the newest. At most 200.
#[utoipa::path(get, path = "/v1/staff-passkeys", operation_id = "listWaitingPasskeys", tag = "Administration", responses((status = 200, body = [PasskeyNotice])))]
pub async fn list_waiting(State(app): State<App>, caller: Caller) -> Result<Json<Vec<PasskeyNotice>>> {
    caller.need("staff.manage")?;
    let mut db = app.pool.acquire().await?;
    Ok(Json(waiting(&mut db, caller.id(), true, 200).await?.0))
}

pub async fn of(db: &mut PgConnection, staff: Uuid) -> Result<Vec<StaffPasskey>> {
    Ok(sqlx::query_as(
        "SELECT id, device, created_at AS added_at, counts_from, counts_from <= now() AS counts, allowed_by->>'name' AS allowed_by, last_used_at
         FROM platform.staff_passkey WHERE staff_user_id = $1 ORDER BY created_at, id",
    )
    .bind(staff)
    .fetch_all(db)
    .await?)
}

/// Whether one added now counts at once. Refused where a sign in would show who it is and there was none just now.
async fn counts_at_once(db: &mut PgConnection, caller: &Caller, session: Uuid) -> Result<bool> {
    let proved = caller.just_proved();
    if proved.is_ok() {
        return Ok(true);
    }
    let by_link: bool = sqlx::query_scalar("SELECT identity_id IS NULL FROM platform.staff_session WHERE id = $1").bind(session).fetch_one(&mut *db).await?;
    if by_link || proofs(db, session).await?.sign_in {
        proved?;
    }
    Ok(false)
}

/// Takes the question out, so that it is answered once whatever the answer is.
async fn taken(app: &App, session: Uuid) -> Result<Value> {
    let kept: Option<Option<Value>> = sqlx::query_scalar(
        "WITH was AS (SELECT id, passkey_question FROM platform.staff_session WHERE id = $1 FOR UPDATE)
         UPDATE platform.staff_session s SET passkey_question = NULL FROM was WHERE s.id = was.id RETURNING was.passkey_question",
    )
    .bind(session)
    .fetch_optional(&app.pool)
    .await?;
    Ok(kept.flatten().unwrap_or_default())
}

fn did_not_work() -> Error {
    Error::because(403, "refused", "That passkey didn't work. Try again.")
}

/// What was sent. One that can't be read is a wrong answer like any other, so its question is used up too.
async fn readable<T>(app: &App, session: Uuid, sent: Sent<T>) -> Result<T> {
    let Ok(Json(body)) = sent else {
        taken(app, session).await?;
        return Err(did_not_work());
    };
    Ok(body)
}

/// Ask the browser for a passkey: to add one, or to show who you are.
#[utoipa::path(post, path = "/v1/session/passkeys/ask", operation_id = "askForPasskey", tag = "Session", request_body = AskPasskey,
    responses((status = 200, body = PasskeyQuestion), (status = 404, body = Problem), (status = 409, body = Problem), (status = 429, body = Problem)))]
pub async fn ask(State(app): State<App>, Someone(caller): Someone, Json(body): Json<AskPasskey>) -> Result<Response> {
    caller.person()?;
    let Caller::Staff { id, name, email, session, .. } = &caller else { return Err(Error::signed_out()) };
    let address = signin::own_origin(&app, &body.address)?;
    let mut db = app.pool.acquire().await?;
    if let Some(seconds) = limits::full(&mut db, &limits::STAFF_AGAIN, &session.to_string()).await? {
        return Ok(signin::wait_first(signin::TOO_OFTEN, seconds));
    }
    let kept: Vec<(Value, String, bool)> =
        sqlx::query_as("SELECT passkey, address, counts_from <= now() FROM platform.staff_passkey WHERE staff_user_id = $1 ORDER BY id")
            .bind(id)
            .fetch_all(&mut *db)
            .await?;
    let all = kept.len();
    let here = kept.into_iter().filter(|(_, at, counts)| *at == address && (*counts || body.purpose == PasskeyFor::Add));
    let these = here.map(|(k, ..)| Ok(serde_json::from_value(k)?)).collect::<Result<Vec<Passkey>>>()?;
    let (options, question) = match body.purpose {
        PasskeyFor::Add => {
            counts_at_once(&mut db, &caller, *session).await?;
            if all >= MOST {
                return Err(Error::conflict("Remove a passkey you do not use first."));
            }
            passkeys::ask_for_new(&address, *id, email, name, &these)?
        }
        PasskeyFor::Prove if these.is_empty() => return Err(Error::conflict("You don't have a passkey you can use at this address yet.")),
        PasskeyFor::Prove => passkeys::ask_for_one_of(&address, &these)?,
    };
    sqlx::query("UPDATE platform.staff_session SET passkey_question = $2 WHERE id = $1").bind(session).bind(question).execute(&mut *db).await?;
    Ok(Json(PasskeyQuestion { options }).into_response())
}

/// Add a passkey. It counts at once after a real sign in from the last ten minutes, and otherwise a day later.
#[utoipa::path(post, path = "/v1/session/passkeys", operation_id = "addPasskey", tag = "Session", request_body = NewPasskey,
    responses((status = 201, body = StaffPasskey), (status = 409, body = Problem)))]
pub async fn add(State(app): State<App>, Someone(caller): Someone, headers: HeaderMap, body: Sent<NewPasskey>) -> Result<Response> {
    let staff = caller.person()?;
    let Caller::Staff { session, .. } = &caller else { return Err(Error::signed_out()) };
    let body = readable(&app, *session, body).await?;
    let address = signin::own_origin(&app, &body.address)?;
    let made = passkeys::read_new(&address, taken(&app, *session).await?, &body.answer)?.ok_or_else(did_not_work)?;
    let mut tx = app.pool.begin().await?;
    let wait = if counts_at_once(&mut tx, &caller, *session).await? { Duration::zero() } else { WAITS };
    let device = signin::device(&headers);
    let id = Uuid::now_v7();
    let kept = sqlx::query(
        "INSERT INTO platform.staff_passkey (id, staff_user_id, credential_id, passkey, address, device, counts_from)
         VALUES ($1, $2, $3, $4, $5, $6, now() + make_interval(secs => $7)) ON CONFLICT (credential_id) DO NOTHING",
    )
    .bind(id)
    .bind(staff)
    .bind(BASE64_URL_SAFE_NO_PAD.encode(made.cred_id()))
    .bind(serde_json::to_value(&made)?)
    .bind(&address)
    .bind(&device)
    .bind(wait.num_seconds() as f64)
    .execute(&mut *tx)
    .await?;
    if kept.rows_affected() == 0 {
        return Err(Error::conflict("This passkey has already been added."));
    }
    let after = json!({ "device": device, "waits": !wait.is_zero() });
    audit(&mut tx, &caller.actor(), "staff.passkey_added", ("staff_user", staff), None, None, Some(after)).await?;
    let one = of(&mut tx, staff).await?.into_iter().find(|k| k.id == id).ok_or_else(did_not_work)?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(one)).into_response())
}

/// Show who you are with a passkey. The most serious actions are open for ten minutes after it.
#[utoipa::path(post, path = "/v1/session/passkeys/prove", operation_id = "proveWithPasskey", tag = "Session", request_body = UsedPasskey,
    responses((status = 204), (status = 403, body = Problem)))]
pub async fn prove(State(app): State<App>, Someone(caller): Someone, body: Sent<UsedPasskey>) -> Result<Response> {
    let staff = caller.person()?;
    let Caller::Staff { session, .. } = &caller else { return Err(Error::signed_out()) };
    let body = readable(&app, *session, body).await?;
    let address = signin::own_origin(&app, &body.address)?;
    let used = passkeys::read_use(&address, taken(&app, *session).await?, &body.answer)?.ok_or_else(did_not_work)?;
    let mut tx = app.pool.begin().await?;
    // Read again: it may have been removed since the question.
    let (id, kept): (Uuid, Value) = sqlx::query_as(
        "SELECT id, passkey FROM platform.staff_passkey WHERE staff_user_id = $1 AND credential_id = $2 AND address = $3 AND counts_from <= now() FOR UPDATE",
    )
    .bind(staff)
    .bind(BASE64_URL_SAFE_NO_PAD.encode(used.cred_id()))
    .bind(&address)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(did_not_work)?;
    let mut passkey: Passkey = serde_json::from_value(kept)?;
    passkey.update_credential(&used);
    sqlx::query("UPDATE platform.staff_passkey SET passkey = $2, last_used_at = now() WHERE id = $1")
        .bind(id)
        .bind(serde_json::to_value(&passkey)?)
        .execute(&mut *tx)
        .await?;
    let (token, left) = signin::proved(&mut tx, *session, true).await?;
    audit(&mut tx, &caller.actor(), "session.proved_again", ("staff_user", staff), None, None, Some(json!({ "with": "passkey" }))).await?;
    tx.commit().await?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, Cookie::Session.set(&app, &token, left)?)]).into_response())
}

/// Remove one of your passkeys.
#[utoipa::path(delete, path = "/v1/session/passkeys/{id}", operation_id = "removeOwnPasskey", tag = "Session", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn remove_own(State(app): State<App>, Someone(caller): Someone, Path(id): Path<Uuid>) -> Result<StatusCode> {
    let staff = caller.person()?;
    let mut tx = app.pool.begin().await?;
    let gone = removed(&mut tx, staff, id).await?;
    if gone.counts {
        caller.just_proved()?;
    }
    audit(&mut tx, &caller.actor(), "staff.passkey_removed", ("staff_user", staff), None, None, Some(json!({ "device": gone.device }))).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn removed(db: &mut PgConnection, staff: Uuid, id: Uuid) -> Result<StaffPasskey> {
    sqlx::query_as(
        "DELETE FROM platform.staff_passkey WHERE id = $1 AND staff_user_id = $2
         RETURNING id, device, created_at AS added_at, counts_from, counts_from <= now() AS counts, allowed_by->>'name' AS allowed_by, last_used_at",
    )
    .bind(id)
    .bind(staff)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::not_found("passkey"))
}

/// The passkeys of a member of staff.
#[utoipa::path(get, path = "/v1/staff/{id}/passkeys", operation_id = "listStaffPasskeys", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200, body = [StaffPasskey]), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<StaffPasskey>>> {
    let mut db = app.pool.acquire().await?;
    staff::looked_after(&mut db, &caller, id, false).await?;
    Ok(Json(of(&mut db, id).await?))
}

/// Let a passkey that waits count at once, after making sure whose it is.
#[utoipa::path(post, path = "/v1/staff/{id}/passkeys/{passkey}/allow", operation_id = "allowStaffPasskey", tag = "Administration",
    params(("id" = Uuid, Path), ("passkey" = Uuid, Path)), responses((status = 200, body = [StaffPasskey]), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn allow(State(app): State<App>, caller: Caller, Path((id, passkey)): Path<(Uuid, Uuid)>, headers: HeaderMap) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    let me = caller.person()?;
    caller.just_proved()?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, passkey), "allowStaffPasskey").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    staff::looked_after(&mut c.tx, &caller, id, true).await?;
    if id == me {
        return Err(Error::conflict("You can't allow your own passkey. Ask another administrator."));
    }
    let device: Option<String> = sqlx::query_scalar(
        "UPDATE platform.staff_passkey SET counts_from = LEAST(counts_from, now()), allowed_by = COALESCE(allowed_by, $3) WHERE id = $1 AND staff_user_id = $2 RETURNING device",
    )
    .bind(passkey)
    .bind(id)
    .bind(caller.actor())
    .fetch_optional(&mut *c.tx)
    .await?;
    let device = device.ok_or_else(|| Error::not_found("passkey"))?;
    audit(&mut c.tx, &caller.actor(), "staff.passkey_allowed", ("staff_user", id), None, None, Some(json!({ "device": device }))).await?;
    let now = of(&mut c.tx, id).await?;
    let answer = Answer::unversioned(StatusCode::OK, &now)?;
    c.finish(&app, answer).await
}

/// Remove a passkey of a member of staff.
#[utoipa::path(delete, path = "/v1/staff/{id}/passkeys/{passkey}", operation_id = "removeStaffPasskey", tag = "Administration",
    params(("id" = Uuid, Path), ("passkey" = Uuid, Path)), responses((status = 200, body = [StaffPasskey]), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path((id, passkey)): Path<(Uuid, Uuid)>, headers: HeaderMap) -> Result<Answer> {
    caller.clubs("staff.manage")?;
    caller.person()?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, passkey), "removeStaffPasskey").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    staff::looked_after(&mut c.tx, &caller, id, true).await?;
    let gone = removed(&mut c.tx, id, passkey).await?;
    // One that waits may be somebody else's, so taking it away asks for nothing more.
    if gone.counts {
        caller.just_proved()?;
    }
    audit(&mut c.tx, &caller.actor(), "staff.passkey_removed", ("staff_user", id), None, None, Some(json!({ "device": gone.device }))).await?;
    let now = of(&mut c.tx, id).await?;
    let answer = Answer::unversioned(StatusCode::OK, &now)?;
    c.finish(&app, answer).await
}
