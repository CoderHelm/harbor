//! What staff decide about members signing in: Harbor's own address, how each app proves itself,
//! and emails that were changed and somebody objected to.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use url::Url;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{self, Answer, Begin, Secret, audit, event, expected_version};
use crate::emails;
use crate::error::{Error, Problem, Result, Sent};

/// How members sign in here.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberSignInSettings {
    /// Whether members can sign in at all. While it is off, `/v1/me` and `/v1/oauth` answer `404` like an address Harbor does not have.
    pub on: bool,
    /// Harbor's own address. Members cannot use a passkey, and apps cannot tie tokens to a key, until it is saved.
    #[schema(example = "https://harbor.example.com")]
    pub address: Option<String>,
    /// Whether members may sign in with a passkey.
    pub passkeys: bool,
    /// `off`, `alone` when a password is enough by itself, or `with_code` when a code by email follows it.
    #[schema(example = "off")]
    pub password: String,
    /// Whether a member may show the password of the system the club comes from, once.
    pub old_password: bool,
    /// Whether Harbor can send a code by email here. Where it cannot, no page offers one.
    pub sends_codes: bool,
    pub version: i32,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MemberSignInFields {
    /// Whether members can sign in at all. Left as it is when this is left out.
    pub on: Option<bool>,
    /// Scheme and host, with nothing after them.
    #[schema(example = "https://harbor.example.com")]
    pub address: String,
    /// Left as it is when this is left out.
    pub passkeys: Option<bool>,
    /// `off`, `alone` or `with_code`. Left as it is when this is left out.
    pub password: Option<String>,
    /// Left as it is when this is left out.
    pub old_password: Option<bool>,
}

async fn setting(app: &App, db: &mut PgConnection) -> Result<MemberSignInSettings> {
    let sql = "SELECT open AS \"on\", address, passkeys, password, old_password, $1::boolean AS sends_codes, version FROM members.setting FOR UPDATE";
    Ok(sqlx::query_as(sql).bind(super::mail::can_send(app)).fetch_one(db).await?)
}

/// How members sign in here.
#[utoipa::path(get, path = "/v1/member-sign-in", operation_id = "readMemberSignIn", tag = "Developers", responses((status = 200, body = MemberSignInSettings)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<MemberSignInSettings>> {
    caller.need("settings.manage")?;
    Ok(Json(setting(&app, &mut *app.pool.acquire().await?).await?))
}

/// Save whether members can sign in, Harbor's own address, and the ways members may sign in. From a browser it has to be the address the browser is on. Passkeys work only at the host they were made for, so another host ends them.
#[utoipa::path(put, path = "/v1/member-sign-in", operation_id = "changeMemberSignIn", tag = "Developers", params(("If-Match" = String, Header)), request_body = MemberSignInFields,
    responses((status = 200, body = MemberSignInSettings), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<MemberSignInFields>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let bad = |why: &str| Error::invalid("address", why.to_string());
    let url = Url::parse(body.address.trim()).map_err(|_| bad("Write it like https://harbor.example.com."))?;
    let here = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !(url.scheme() == "http" && here) {
        return Err(bad("It has to start with https."));
    }
    let address = url.origin().ascii_serialization();
    if body.address.trim().trim_end_matches('/') != address {
        return Err(bad("Leave out everything after the host."));
    }
    // A wrong address would shut members out, so a browser may only save the one it is on.
    if headers.get(header::ORIGIN).is_some_and(|o| o.as_bytes() != address.as_bytes()) {
        return Err(bad("This is not the address Harbor is open at in your browser."));
    }
    if body.password.as_deref().is_some_and(|p| !["off", "alone", "with_code"].contains(&p)) {
        return Err(Error::invalid("password", "Choose off, alone or with_code."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/member-sign-in {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let before = setting(&app, tx).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    if body.password.as_deref() == Some("with_code") && before.password != "with_code" && !before.sends_codes {
        return Err(Error::invalid("password", "Harbor cannot send email here, so no code could follow the password."));
    }
    sqlx::query(
        "UPDATE members.setting SET open = coalesce($5, open), address = $1, passkeys = coalesce($2, passkeys), password = coalesce($3, password), old_password = coalesce($4, old_password), version = version + 1, updated_at = now()",
    )
    .bind(&address)
    .bind(body.passkeys)
    .bind(&body.password)
    .bind(body.old_password)
    .bind(body.on)
    .execute(&mut **tx)
    .await?;
    let host = |a: &str| Url::parse(a).ok().and_then(|u| u.host_str().map(String::from));
    if before.address.as_deref().and_then(host) != host(&address) {
        sqlx::query("DELETE FROM members.passkey").execute(&mut **tx).await?;
    }
    let after = setting(&app, tx).await?;
    let subject = ("member_sign_in", Uuid::nil());
    audit(tx, &caller.actor(), "member_sign_in.changed", subject, None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&after)?)).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// How an app proves itself.
#[derive(Serialize, FromRow, ToSchema)]
pub struct AppProof {
    /// The company that runs the app, when it is not the club. Members see it.
    #[schema(example = "Example Fitness Ltd")]
    pub run_by: Option<String>,
    /// Whether every token has to be tied to a key (RFC 9449).
    pub needs_key: bool,
    /// Whether it has a secret, which only a server can keep.
    pub has_secret: bool,
    /// The secret before the newest one works until then.
    pub old_secret_until: Option<DateTime<Utc>>,
    /// The version of the app.
    pub version: i32,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AppProofFields {
    /// Leave out when the club runs it.
    pub run_by: Option<String>,
    pub needs_key: bool,
}

/// An app's secret. Harbor keeps only its hash, so this is the one time it can be read.
#[derive(Serialize, ToSchema)]
pub struct AppSecret {
    #[schema(example = "hbc_...")]
    pub secret: Option<Secret>,
    /// The one before works until then. Null when there was none.
    pub old_secret_until: Option<DateTime<Utc>>,
}

async fn proof(db: &mut PgConnection, id: Uuid) -> Result<AppProof> {
    let row = sqlx::query_as(
        "SELECT run_by, needs_key, secret_hash IS NOT NULL AS has_secret, CASE WHEN old_secret_until > now() THEN old_secret_until END AS old_secret_until, version
         FROM members.app WHERE id = $1 AND ended_at IS NULL FOR UPDATE",
    );
    row.bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("app"))
}

/// How an app proves itself.
#[utoipa::path(get, path = "/v1/apps/{id}/proof", operation_id = "readAppProof", tag = "Developers", params(("id" = Uuid, Path)),
    responses((status = 200, body = AppProof), (status = 404, body = Problem)))]
pub async fn app_proof(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<AppProof>> {
    caller.need("settings.manage")?;
    Ok(Json(proof(&mut *app.pool.acquire().await?, id).await?))
}

/// Say who runs an app and whether its tokens have to be tied to a key. Asking for a key signs out everybody whose tokens have none, and another company signs out everybody.
#[utoipa::path(put, path = "/v1/apps/{id}/proof", operation_id = "changeAppProof", tag = "Developers", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AppProofFields,
    responses((status = 200, body = AppProof), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_app_proof(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AppProofFields>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let run_by = body.run_by.as_deref().map(str::trim).filter(|r| !r.is_empty());
    if run_by.is_some_and(|r| r.chars().count() > 100) {
        return Err(Error::invalid("run_by", "Use up to 100 characters."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/apps/{id}/proof {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let before = proof(tx, id).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    if body.needs_key && setting(&app, tx).await?.address.is_none() {
        return Err(Error::invalid("needs_key", "Save Harbor's own address first."));
    }
    if before.needs_key && !body.needs_key && !before.has_secret {
        let detail =
            "Without a secret this is all that keeps a copied sign-in from working elsewhere. Make a secret first, if the app has a server that can keep one.";
        return Err(Error::invalid("needs_key", detail));
    }
    sqlx::query("UPDATE members.app SET run_by = $2, needs_key = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(run_by)
        .bind(body.needs_key)
        .execute(&mut **tx)
        .await?;
    if before.run_by.as_deref() != run_by {
        // Members agreed to somebody else having it, and linked their accounts to somebody else's sign-in.
        for sql in [
            "DELETE FROM members.consent WHERE app_id = $1",
            "DELETE FROM members.identity WHERE app_id = $1",
            "DELETE FROM members.own_sign_in WHERE app_id = $1",
        ] {
            sqlx::query(sql).bind(id).execute(&mut **tx).await?;
        }
        sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'by_staff' WHERE app_id = $1 AND ended_at IS NULL")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    if body.needs_key {
        sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'by_staff' WHERE app_id = $1 AND key_point IS NULL AND ended_at IS NULL")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    let (after, actor) = (proof(tx, id).await?, caller.actor());
    audit(tx, &actor, "app.changed", ("app", id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&after)?)).await?;
    event(tx, &actor, "app.changed", ("app", id), after.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// Make a secret for an app that has a server. It is shown once. The one before works for another day, unless `stop_old` is true.
#[utoipa::path(post, path = "/v1/apps/{id}/secret", operation_id = "makeAppSecret", tag = "Developers", params(("id" = Uuid, Path)), request_body = SecretAsk,
    responses((status = 201, body = AppSecret), (status = 404, body = Problem)))]
pub async fn make_secret(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SecretAsk>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    // Made twice, the second would end the one that is in use.
    let Json(body) = body?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body), "makeAppSecret").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    proof(&mut c.tx, id).await?;
    let secret = format!("hbc_{}", auth::secret());
    let old: Option<DateTime<Utc>> = sqlx::query_scalar(
        "UPDATE members.app SET old_secret_hash = CASE WHEN $3 THEN NULL ELSE secret_hash END,
           old_secret_until = CASE WHEN $3 OR secret_hash IS NULL THEN NULL ELSE now() + interval '1 day' END,
           secret_hash = $2, version = version + 1, updated_at = now() WHERE id = $1 RETURNING old_secret_until",
    )
    .bind(id)
    .bind(auth::hash(&secret))
    .bind(body.stop_old)
    .fetch_one(&mut *c.tx)
    .await?;
    audit(&mut c.tx, &caller.actor(), "app.secret_made", ("app", id), None, None, Some(json!({ "old_secret_until": old }))).await?;
    let answer = Answer::unversioned(StatusCode::CREATED, &AppSecret { secret: Some(Secret(secret)), old_secret_until: old })?;
    c.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SecretAsk {
    /// True when somebody else may have the secret in use now.
    #[serde(default)]
    pub stop_old: bool,
}

// --------------------------------------------------------- emails that changed

/// Somebody got another email, and it needs a look.
#[derive(Serialize, FromRow, ToSchema)]
pub struct EmailChange {
    pub id: Uuid,
    pub person_id: Uuid,
    pub name: String,
    pub email: String,
    /// The emails that were told.
    pub before: Vec<String>,
    pub made_at: DateTime<Utc>,
    /// Null when the message has not gone out.
    pub told_at: Option<DateTime<Utc>>,
    /// The message could not be sent for hours, or Harbor cannot send any here. Call the member instead.
    pub not_sent: bool,
    /// When somebody first signed in with the new email.
    pub proved_at: Option<DateTime<Utc>>,
    /// When somebody with the old email said they did not ask for it. Nobody can sign in as this person until it is settled.
    pub objected_at: Option<DateTime<Utc>>,
    /// They still have the new email. After an objection, put the right one in its place before you settle it.
    pub still_there: bool,
    /// How many times it changed in the last seven days.
    pub changes: i64,
}

const CHANGES: &str =
    "SELECT * FROM (SELECT c.id, c.person_id, p.first_name || ' ' || p.last_name AS name, c.email, c.before, c.made_at, c.told_at, c.told_at IS NULL AND (c.tries >= 8 OR NOT $1) AS not_sent, c.proved_at, c.objected_at,
    EXISTS (SELECT 1 FROM people.person_contact k WHERE k.person_id = c.person_id AND k.kind = 'email' AND k.ended_at IS NULL AND lower(k.value) = c.email) AS still_there,
    (SELECT count(*) FROM members.email_change o WHERE o.person_id = c.person_id AND o.made_at > now() - interval '7 days') AS changes
  FROM members.email_change c JOIN people.person p ON p.id = c.person_id WHERE c.settled_at IS NULL) x";

/// Changed emails that need a look: somebody objected, the email before could not be told, or it changed twice within seven days.
#[utoipa::path(get, path = "/v1/email-changes", operation_id = "listEmailChanges", tag = "People", responses((status = 200, body = [EmailChange])))]
pub async fn email_changes(State(app): State<App>, caller: Caller) -> Result<Json<Vec<EmailChange>>> {
    caller.need("audit.read")?;
    caller.need("people.write")?;
    let sql = format!(
        "{CHANGES} WHERE objected_at IS NOT NULL OR not_sent OR (changes > 1 AND made_at > now() - interval '7 days') ORDER BY objected_at IS NULL, made_at DESC, id LIMIT 200"
    );
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(super::mail::can_send(&app)).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmailSettled {
    /// How you know which email is right.
    #[schema(example = "Came to the desk with a passport")]
    pub how: String,
    /// The new email is theirs, although somebody with the old one said it was not them.
    #[serde(default)]
    pub theirs: bool,
}

/// Say that the emails on record now are right. It settles every change of this member that is still open, and if they were
/// kept out, they can sign in again. After an objection it is refused as long as they still have the email it was about:
/// put the right one in first, or say with `theirs` that it is right.
#[utoipa::path(post, path = "/v1/email-changes/{id}/settle", operation_id = "settleEmailChange", tag = "People", params(("id" = Uuid, Path)), request_body = EmailSettled,
    responses((status = 204), (status = 404, body = Problem), (status = 409, description = "They still have the email somebody objected to", body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<EmailSettled>) -> Result<Answer> {
    caller.need("audit.read")?;
    caller.need("people.write")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let how = body.how.trim();
    if how.is_empty() || how.chars().count() > 200 {
        return Err(Error::invalid("how", "Say how you know, in up to 200 characters."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/email-changes/{id}/settle")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let actor = caller.actor();
    let about: Option<(Uuid, String)> =
        sqlx::query_as("SELECT person_id, email FROM members.email_change WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    let (person, email) = about.ok_or_else(|| Error::not_found("changed email"))?;
    // Their record first, so that an objection that arrives now is seen below or waits until this is over.
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut **tx).await?;
    let open: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.email_change WHERE id = $1 AND settled_at IS NULL)").bind(id).fetch_one(&mut **tx).await?;
    if !open {
        return Err(Error::not_found("changed email"));
    }
    if !body.theirs {
        let still: Option<String> = sqlx::query_scalar(crate::db::fixed(format!(
            "SELECT email FROM ({CHANGES}) o WHERE person_id = $2 AND objected_at IS NOT NULL AND still_there ORDER BY made_at DESC LIMIT 1"
        )))
        .bind(true)
        .bind(person)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(email) = still {
            let detail = format!("They still have {email}, and whoever has the old email said it is not theirs. Put the right one in first.");
            return Err(Error::because(409, "still_there", detail));
        }
    }
    sqlx::query("UPDATE members.email_change SET settled_at = now(), settled_by = $2, object_token = NULL WHERE person_id = $1 AND settled_at IS NULL")
        .bind(person)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    // Only the email they were asked about. Another one that nobody decided about stays that.
    let theirs: Vec<String> = emails::undecided(tx, person).await?.into_iter().filter(|e| *e == email).collect();
    emails::keep(tx, person, &theirs, &actor).await?;
    let after = json!({ "reason": how, "with_id": id, "email": email, "theirs": body.theirs });
    audit(tx, &actor, "person.email_settled", ("person", person), Some(person), None, Some(after)).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &())?).await
}
