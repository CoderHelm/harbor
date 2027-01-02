//! Who has to come in with the company directory, and the one administrator who can still come in
//! without it. While that is needed, their password opens only what repairs the sign-in.

use axum::Json;
use axum::extract::{MatchedPath, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller, Came};
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};

/// How long the emergency administrator stays.
pub const EMERGENCY_HOURS: i32 = 1;
/// How many people are invited at once.
const AT_ONCE: i64 = 500;

/// All that the emergency administrator can do. What is not here is refused before its handler runs.
const EMERGENCY: &[(&str, &str)] = &[
    ("GET", "/v1/session"),
    ("GET", "/v1/session/profile"),
    ("POST", "/v1/session/lock"),
    ("DELETE", "/v1/session/open/{id}"),
    ("GET", "/v1/clubs"),
    ("GET", "/v1/clubs/clocks"),
    ("GET", "/v1/roles"),
    // Only to take the need for the directory away.
    ("PUT", "/v1/roles/{id}/directory"),
    ("GET", "/v1/staff"),
    ("GET", "/v1/staff/page"),
    ("GET", "/v1/staff/marks"),
    // Only to turn somebody off who is not an administrator.
    ("PATCH", "/v1/staff/{id}"),
    ("DELETE", "/v1/staff/{id}/sessions"),
    ("GET", "/v1/sign-in/settings"),
    ("GET", "/v1/sign-in/providers"),
    // Only to paste a new secret.
    ("PATCH", "/v1/sign-in/providers/{id}"),
    ("GET", "/v1/sign-in/rule"),
    // Only to switch it off.
    ("PUT", "/v1/sign-in/rule"),
    // Only what was done to staff and to signing in.
    ("GET", "/v1/audit-log"),
];

/// What the emergency administrator reads under Activity.
pub const EMERGENCY_SUBJECTS: &[&str] = &["staff_user", "role", "api_key", "sign_in_provider", "sign_in_setting", "sign_in_attempt"];

pub fn not_in_an_emergency() -> Error {
    Error::because(
        403,
        "emergency",
        "The emergency sign in only repairs how staff sign in. Sign in with the company directory for this, or switch the rule off and sign in again.",
    )
}

/// Refuses the emergency administrator whatever is not on the list.
pub fn within_emergency(parts: &Parts) -> Result<()> {
    let path = parts.extensions.get::<MatchedPath>().map(MatchedPath::as_str).unwrap_or_default();
    // A page asks for the head of what it may read.
    let method = if parts.method == Method::HEAD { &Method::GET } else { &parts.method };
    if EMERGENCY.contains(&(method.as_str(), path)) { Ok(()) } else { Err(not_in_an_emergency()) }
}

/// How a new session of this person is to begin.
pub enum Entry {
    Whole,
    Emergency,
}

/// Decides whether someone may come in this way. The same is asked again with each request.
pub async fn entry(db: &mut PgConnection, staff: Uuid, identity: Option<Uuid>) -> Result<Entry> {
    let (only, guarded, emergency, free): (bool, bool, bool, bool) = sqlx::query_as(
        "SELECT c.directory_only, platform.needs_emergency(), c.emergency_id IS NOT DISTINCT FROM u.id,
           u.support OR EXISTS (SELECT 1 FROM platform.staff_identity i WHERE i.id = $2 AND i.provider_id IS NOT NULL)
         FROM platform.sign_in_setting c CROSS JOIN platform.staff_user u WHERE u.id = $1",
    )
    .bind(staff)
    .bind(identity)
    .fetch_one(db)
    .await?;
    match () {
        () if free => Ok(Entry::Whole),
        () if guarded && emergency => Ok(Entry::Emergency),
        () if only => Err(Error::because(403, "refused", "Staff sign in to this Harbor with the company directory. Go back and choose it.")),
        () => Ok(Entry::Whole),
    }
}

/// Writes down that the emergency account was used, tells every administrator, and rings the alarm of the install.
pub async fn used(app: &App, db: &mut PgConnection, what: &str, account: Uuid, by: &Value) -> Result<()> {
    sqlx::query("INSERT INTO platform.emergency_use (id, what, staff_user_id, by_id, by_name) VALUES ($1, $2, $3, $4, $5)")
        .bind(Uuid::now_v7())
        .bind(what)
        .bind(account)
        .bind(by["id"].as_str().and_then(|id| id.parse::<Uuid>().ok()))
        .bind(by["name"].as_str().unwrap_or_default())
        .execute(&mut *db)
        .await?;
    audit(db, by, &format!("emergency.{what}"), ("staff_user", account), None, None, None).await?;
    // Rung before the change is saved: an alarm too many is better than one that never came.
    tracing::error!(alarm = "emergency_sign_in", what, team = ?app.team_id(), "the emergency account of the sign-in was used");
    Ok(())
}

/// Something about the emergency account that every administrator should know.
#[derive(Serialize, FromRow, ToSchema)]
pub struct EmergencyNotice {
    pub id: Uuid,
    /// `signed_in`, `second_step_reset` or `rule_off`.
    pub what: String,
    /// The emergency administrator.
    pub name: String,
    /// Who did it.
    pub by: String,
    /// Whether it was you.
    pub own: bool,
    /// How often this account signed in for an emergency before.
    pub used_before: i64,
    pub at: DateTime<Utc>,
}

/// What this administrator has not read yet, the newest first.
pub async fn unread(db: &mut PgConnection, reader: Uuid) -> Result<Vec<EmergencyNotice>> {
    Ok(sqlx::query_as(
        "SELECT e.id, e.what, u.name, e.by_name AS by, e.by_id = me.id AS own, e.at,
           (SELECT count(*) FROM platform.emergency_use b WHERE b.staff_user_id = e.staff_user_id AND b.what = 'signed_in' AND b.at < e.at) AS used_before
         FROM platform.emergency_use e JOIN platform.staff_user u ON u.id = e.staff_user_id
           JOIN platform.staff_user me ON me.id = $1
         WHERE e.at > GREATEST(COALESCE(me.emergency_read_at, me.created_at), now() - interval '90 days') ORDER BY e.at DESC, e.id DESC LIMIT 20",
    )
    .bind(reader)
    .fetch_all(db)
    .await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmergencyRead {
    /// The newest one that was on the page.
    pub id: Uuid,
}

/// Mark what happened with the emergency account as read, up to this one. Other administrators still see it. Only a person can.
#[utoipa::path(post, path = "/v1/sign-in/emergency/read", operation_id = "readEmergencyNotices", tag = "Administration", request_body = EmergencyRead,
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, body: Sent<EmergencyRead>) -> Result<StatusCode> {
    caller.need("settings.manage")?;
    caller.person()?;
    let Json(body) = body?;
    let done = sqlx::query(
        "UPDATE platform.staff_user u SET emergency_read_at = GREATEST(COALESCE(u.emergency_read_at, e.at), e.at) FROM platform.emergency_use e
         WHERE u.id = $1 AND e.id = $2",
    )
    .bind(caller.id())
    .bind(body.id)
    .execute(&app.pool)
    .await?;
    if done.rows_affected() == 0 { Err(Error::not_found("notice")) } else { Ok(StatusCode::NO_CONTENT) }
}

fn administrator(caller: &Caller) -> Result<()> {
    if caller.is_administrator() { Ok(()) } else { Err(Error::forbidden("Only an administrator can do this.")) }
}

fn come_with_the_directory() -> Error {
    Error::because(403, "directory_needed", "Sign in with the company directory to change this.")
}

// ------------------------------------------------------------------ the rule

#[derive(Serialize, FromRow, ToSchema)]
pub struct StaffName {
    pub id: Uuid,
    pub name: String,
    pub email: String,
}

#[derive(Serialize, ToSchema)]
pub struct SignInRule {
    /// Whether staff come in with the company directory only.
    pub directory_only: bool,
    /// The one administrator who can still come in with a password.
    pub emergency: Option<StaffName>,
    /// Administrators who could be that one: each has signed in with a password before.
    pub can_be_emergency: Vec<StaffName>,
    /// Whether an emergency administrator has to stay named, because of this rule or because the role that can do everything needs the directory.
    pub needs_emergency: bool,
    /// Whether a directory is on.
    pub has_directory: bool,
    /// How many people could not sign in under the rule, the emergency administrator left out. The staff list names them with
    /// `where=only_password:is:yes`.
    pub left_out: i64,
}

/// Holds for whoever has no way in with a directory that is on and was not invited to one, the emergency administrator left out.
macro_rules! left_out {
    ($who:literal) => {
        concat!(
            "NOT ",
            $who,
            ".support AND ",
            $who,
            ".disabled_at IS NULL
             AND ",
            $who,
            ".id IS DISTINCT FROM (SELECT emergency_id FROM platform.sign_in_setting)
             AND NOT EXISTS (SELECT 1 FROM platform.sign_in_provider p WHERE p.on_at IS NOT NULL
               AND (",
            $who,
            ".invited_to = p.id::text OR EXISTS (SELECT 1 FROM platform.staff_identity i WHERE i.staff_user_id = ",
            $who,
            ".id AND i.provider_id = p.id)))"
        )
    };
}
pub(crate) use left_out;

/// Administrators who have come in with a password. Where links are used, any of them can get one.
async fn candidates(app: &App, db: &mut PgConnection) -> Result<Vec<StaffName>> {
    Ok(sqlx::query_as(
        "SELECT u.id, u.name, u.email FROM platform.administrator a JOIN platform.staff_user u ON u.id = a.id
         WHERE NOT u.support AND ($1 OR ($2 AND EXISTS (SELECT 1 FROM platform.staff_identity i WHERE i.staff_user_id = u.id AND i.provider_id IS NULL)))
         ORDER BY lower(u.name), u.id",
    )
    .bind(app.sign_in.links)
    .bind(app.sign_in.password.is_some())
    .fetch_all(db)
    .await?)
}

async fn whole(app: &App, db: &mut PgConnection) -> Result<(SignInRule, i32)> {
    let (directory_only, emergency_id, needs_emergency, has_directory, version): (bool, Option<Uuid>, bool, bool, i32) = sqlx::query_as(
        "SELECT directory_only, emergency_id, platform.needs_emergency(), EXISTS (SELECT 1 FROM platform.sign_in_provider WHERE on_at IS NOT NULL), rule_version
         FROM platform.sign_in_setting",
    )
    .fetch_one(&mut *db)
    .await?;
    let emergency = sqlx::query_as("SELECT id, name, email FROM platform.staff_user WHERE id = $1").bind(emergency_id).fetch_optional(&mut *db).await?;
    let left_out: i64 = sqlx::query_scalar(concat!("SELECT count(*) FROM platform.staff_user u WHERE ", left_out!("u"))).fetch_one(&mut *db).await?;
    let can_be_emergency = candidates(app, db).await?;
    Ok((SignInRule { directory_only, emergency, can_be_emergency, needs_emergency, has_directory, left_out }, version))
}

/// Who has to sign in with the company directory, and who can still come in when it does not work. Only a person can read it.
#[utoipa::path(get, path = "/v1/sign-in/rule", operation_id = "readSignInRule", tag = "Administration", responses((status = 200, body = SignInRule), (status = 403, body = Problem)))]
pub async fn rule(State(app): State<App>, caller: Caller) -> Result<Response> {
    caller.need("settings.manage")?;
    // It names the one account that a password still opens.
    caller.person()?;
    let (rule, version) = whole(&app, &mut *app.pool.acquire().await?).await?;
    Ok(([(header::ETAG, change::etag(version)?)], Json(rule)).into_response())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SignInRuleChange {
    /// True lets staff come in with the company directory only, and signs everybody out who came in another way.
    pub directory_only: bool,
    /// The administrator who can still come in with a password.
    pub emergency_id: Option<Uuid>,
}

/// Change who has to sign in with the company directory. It takes an administrator who signed in with it a moment ago. Only a person can.
#[utoipa::path(put, path = "/v1/sign-in/rule", operation_id = "saveSignInRule", tag = "Administration", request_body = SignInRuleChange,
    params(("If-Match" = String, Header)), responses((status = 200, body = SignInRule), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn save_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SignInRuleChange>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let mut c = match change::begin(&app, &caller, &headers, &(&body, expected), "saveSignInRule").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    auth::hold_administrators(&mut c.tx).await?;
    let (was, version) = whole(&app, &mut c.tx).await?;
    if version != expected {
        return Err(Error::stale());
    }
    let named = was.emergency.as_ref().map(|e| e.id);
    if body.directory_only == was.directory_only && body.emergency_id == named {
        return c.finish(&app, Answer::new(StatusCode::OK, version, &was)?).await;
    }
    administrator(&caller)?;
    match caller.came() {
        // Whoever has only the password must not be able to hand it on.
        Some(Came::Emergency) if body.directory_only || body.emergency_id != named => return Err(not_in_an_emergency()),
        Some(Came::Emergency | Came::Directory) => {}
        _ if was.needs_emergency || body.directory_only => return Err(come_with_the_directory()),
        _ => {}
    }
    if body.directory_only && !was.has_directory {
        return Err(Error::conflict("Connect a company directory and turn it on first."));
    }
    let new = match body.emergency_id {
        None if body.directory_only || (was.needs_emergency && !was.directory_only) => {
            return Err(Error::invalid("emergency_id", "Choose who can still sign in when the directory does not work."));
        }
        None => None,
        Some(id) => match was.can_be_emergency.iter().find(|p| p.id == id) {
            Some(p) => Some(p.name.clone()),
            // Switching the rule off must work whatever became of them.
            None if !body.directory_only && Some(id) == named => was.emergency.as_ref().map(|e| e.name.clone()),
            None => return Err(Error::invalid("emergency_id", "Choose an administrator who has signed in with a password before.")),
        },
    };
    sqlx::query("UPDATE platform.sign_in_setting SET directory_only = $1, emergency_id = $2, rule_version = rule_version + 1")
        .bind(body.directory_only)
        .bind(body.emergency_id)
        .execute(&mut *c.tx)
        .await?;
    let mut ended = 0;
    if body.directory_only && !was.directory_only {
        ended = sqlx::query(
            "UPDATE platform.staff_session s SET ended_at = now() FROM platform.staff_user u WHERE u.id = s.staff_user_id AND NOT u.support AND s.ended_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM platform.staff_identity i WHERE i.id = s.identity_id AND i.provider_id IS NOT NULL)",
        )
        .execute(&mut *c.tx)
        .await?
        .rows_affected();
    }
    if body.emergency_id != named {
        sqlx::query("UPDATE platform.staff_session SET ended_at = now() WHERE emergency AND ended_at IS NULL AND staff_user_id IS DISTINCT FROM $1")
            .bind(body.emergency_id)
            .execute(&mut *c.tx)
            .await?;
    }
    let actor = caller.actor();
    let before = json!({ "directory_only": was.directory_only, "emergency": was.emergency.as_ref().map(|e| &e.name) });
    let after = json!({ "directory_only": body.directory_only, "emergency": new, "signed_out": ended });
    audit(&mut c.tx, &actor, "sign_in.rule_changed", ("sign_in_setting", Uuid::nil()), None, Some(before), Some(after)).await?;
    event(&mut c.tx, &actor, "sign_in.rule_changed", ("sign_in_setting", Uuid::nil()), version + 1, Value::Null).await?;
    if caller.came() == Some(Came::Emergency) {
        used(&app, &mut c.tx, "rule_off", caller.id(), &actor).await?;
    }
    let (now, version) = whole(&app, &mut c.tx).await?;
    c.finish(&app, Answer::new(StatusCode::OK, version, &now)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DirectoryInvitations {
    /// Left out for everyone who has no way in with a directory.
    pub staff: Option<Vec<Uuid>>,
}

#[derive(Serialize, ToSchema)]
pub struct DirectoryInvited {
    pub invited: i64,
    /// Whether there are more. Send the same again with a new key.
    pub more: bool,
}

/// Let people who already have an account come in with this directory. It finds them by the email it says is theirs, once. Only a person can.
#[utoipa::path(post, path = "/v1/sign-in/providers/{id}/invitations", operation_id = "inviteToDirectory", tag = "Administration", request_body = DirectoryInvitations,
    params(("id" = Uuid, Path)), responses((status = 200, body = DirectoryInvited), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn invite(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<DirectoryInvitations>) -> Result<Answer> {
    caller.need("staff.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let Json(body) = body?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body), "inviteToDirectory").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let on: Option<(String, Vec<String>)> = sqlx::query_as("SELECT name, domains FROM platform.sign_in_provider WHERE id = $1 AND on_at IS NOT NULL FOR SHARE")
        .bind(id)
        .fetch_optional(&mut *c.tx)
        .await?;
    let (name, domains) = on.ok_or_else(|| Error::conflict("Turn this directory on first."))?;
    // It opens accounts that may do anything, so it takes someone who may do everything.
    administrator(&caller)?;
    let sql = format!(
        "SELECT u.id FROM platform.staff_user u WHERE ($1::uuid[] IS NULL OR u.id = ANY($1)) AND split_part(lower(u.email), '@', 2) = ANY($2) AND {}
         ORDER BY lower(u.name), u.id LIMIT {} FOR UPDATE OF u",
        left_out!("u"),
        AT_ONCE + 1
    );
    let mut found: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(sql)).bind(&body.staff).bind(&domains).fetch_all(&mut *c.tx).await?;
    if found.is_empty() && body.staff.is_some() {
        return Err(Error::conflict(format!("{name} is for addresses at {}, and none of these people can be invited to it.", domains.join(", "))));
    }
    let more = found.len() as i64 > AT_ONCE;
    found.truncate(AT_ONCE as usize);
    sqlx::query("UPDATE platform.staff_user SET invited_to = $2, version = version + 1, updated_at = now() WHERE id = ANY($1)")
        .bind(&found)
        .bind(id.to_string())
        .execute(&mut *c.tx)
        .await?;
    for staff in &found {
        audit(&mut c.tx, &caller.actor(), "staff.invited_to_directory", ("staff_user", *staff), None, None, Some(json!({ "directory": name }))).await?;
    }
    let invited = found.len() as i64;
    c.finish(&app, Answer::unversioned(StatusCode::OK, &DirectoryInvited { invited, more })?).await
}
