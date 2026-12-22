//! Letting whoever runs the server in to help. An administrator of the team decides it, for some
//! hours. It is for reading only, every visit is in the team's activity, and it ends by itself.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller, hash, secret};
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};
use crate::signin;

pub(crate) const NAME: &str = "Harbor support";
/// Nobody can own this address, so no directory can ever say that somebody has it.
const EMAIL: &str = "support@harbor.invalid";
/// What a helper can read. Not what is private to a member's health, not documents, and never a whole copy.
const READS: &[&str] = &["people.read", "memberships.read", "billing.read", "schedule.read", "content.read", "audit.read"];

#[derive(Serialize, ToSchema)]
pub struct HostedHelp {
    /// Until when support is let in. Null when it is not.
    pub until: Option<DateTime<Utc>>,
    /// Who let it in.
    pub by: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct HostedHelpFor {
    /// From 1 to 72.
    pub hours: i32,
}

fn here(app: &App) -> Result<Uuid> {
    app.team_id().ok_or_else(|| Error::because(404, "way_off", "You run this Harbor yourself, so there is nobody to let in."))
}

async fn standing(db: &mut PgConnection) -> Result<HostedHelp> {
    let open: Option<(DateTime<Utc>, Value)> =
        sqlx::query_as("SELECT until, made_by FROM platform.help_grant WHERE ended_at IS NULL AND until > now()").fetch_optional(db).await?;
    Ok(match open {
        Some((until, by)) => HostedHelp { until: Some(until), by: by["name"].as_str().map(Into::into) },
        None => HostedHelp { until: None, by: None },
    })
}

/// Whether support is let in.
#[utoipa::path(get, path = "/v1/help", operation_id = "readHelp", tag = "Administration", responses((status = 200, body = HostedHelp), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<HostedHelp>> {
    caller.need("settings.manage")?;
    here(&app)?;
    Ok(Json(standing(&mut *app.pool.acquire().await?).await?))
}

/// Let support in for some hours. It can read and change nothing.
#[utoipa::path(post, path = "/v1/help", operation_id = "allowHelp", tag = "Administration", request_body = HostedHelpFor,
    responses((status = 200, body = HostedHelp), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn let_in(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<HostedHelpFor>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()?;
    let team = here(&app)?;
    if !(1..=72).contains(&body.hours) {
        return Err(Error::invalid("hours", "Choose from 1 to 72 hours."));
    }
    let mut c = match change::begin(&app, &caller, &headers, &body, "allowHelp").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    stop(&mut c.tx).await?;
    let staff = auth::ensure_staff(&mut c.tx, EMAIL, NAME).await?;
    sqlx::query("UPDATE platform.staff_user SET support = true WHERE id = $1 AND NOT support").bind(staff).execute(&mut *c.tx).await?;
    sqlx::query("INSERT INTO platform.help_grant (id, staff_user_id, permissions, made_by, until) VALUES ($1, $2, $3, $4, now() + make_interval(hours => $5))")
        .bind(Uuid::now_v7())
        .bind(staff)
        .bind(READS)
        .bind(caller.actor())
        .bind(body.hours)
        .execute(&mut *c.tx)
        .await?;
    let now = standing(&mut c.tx).await?;
    audit(&mut c.tx, &caller.actor(), "help.allowed", ("team", team), None, None, Some(json!({ "until": now.until }))).await?;
    event(&mut c.tx, &caller.actor(), "help.allowed", ("team", team), 1, json!({ "until": now.until })).await?;
    let answer = Answer { status: StatusCode::OK, version: None, body: serde_json::to_value(now)? };
    c.finish(&app, answer).await
}

/// Stop letting support in. Whoever is in is out at once.
#[utoipa::path(delete, path = "/v1/help", operation_id = "endHelp", tag = "Administration", responses((status = 200, body = HostedHelp), (status = 404, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    let team = here(&app)?;
    let mut c = match change::begin(&app, &caller, &headers, &json!({}), "endHelp").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    if stop(&mut c.tx).await? {
        audit(&mut c.tx, &caller.actor(), "help.ended", ("team", team), None, None, None).await?;
        event(&mut c.tx, &caller.actor(), "help.ended", ("team", team), 1, json!({})).await?;
    }
    let answer = Answer { status: StatusCode::OK, version: None, body: serde_json::to_value(standing(&mut c.tx).await?)? };
    c.finish(&app, answer).await
}

async fn stop(db: &mut PgConnection) -> Result<bool> {
    let ended: Option<(Uuid, bool)> =
        sqlx::query_as("UPDATE platform.help_grant SET ended_at = now() WHERE ended_at IS NULL RETURNING staff_user_id, until > now()")
            .fetch_optional(&mut *db)
            .await?;
    let Some((staff, was_open)) = ended else { return Ok(false) };
    signin::end_all(&mut *db, staff).await?;
    sqlx::query("DELETE FROM platform.sign_in_link WHERE staff_user_id = $1").bind(staff).execute(db).await?;
    Ok(was_open)
}

/// A link that works once, for as long as the team lets support in and not without.
pub(super) async fn link(db: &mut PgConnection) -> Result<(String, DateTime<Utc>)> {
    let open: Option<(Uuid, DateTime<Utc>)> =
        sqlx::query_as("SELECT staff_user_id, until FROM platform.help_grant WHERE ended_at IS NULL AND until > now() FOR UPDATE")
            .fetch_optional(&mut *db)
            .await?;
    let (staff, until) = open.ok_or_else(|| Error::forbidden("Nobody in that team lets support in now. An administrator of the team can, under Settings."))?;
    let token = secret();
    sqlx::query("INSERT INTO platform.sign_in_link (token_hash, staff_user_id, expires_at) VALUES ($1, $2, LEAST($3, now() + interval '5 minutes'))")
        .bind(hash(&token))
        .bind(staff)
        .bind(until)
        .execute(db)
        .await?;
    Ok((token, until))
}
