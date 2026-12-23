//! What a team can do about itself, at its own address: look around with invented people, and
//! close. These are answered in front of the team's Harbor, because they are about the team and
//! not about what is in it.

use std::sync::Arc;

use axum::Json;
use axum::extract::{FromRequestParts, Request};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::ending::has_begun;
use super::{Team, Teams};
use crate::app::App;
use crate::auth::Caller;
use crate::change::audit;
use crate::error::{Error, Result};

#[derive(Deserialize)]
struct Close {
    /// The name of the team, typed by whoever closes it.
    name: String,
}

#[derive(sqlx::FromRow)]
struct Standing {
    invented: bool,
    doing: Option<String>,
    failed: bool,
    opened_at: Option<DateTime<Utc>>,
}

pub(super) async fn answer(teams: &Arc<Teams>, team: Arc<Team>, request: Request) -> Result<Response> {
    let (mut parts, body) = request.into_parts();
    let app = teams.app(team.clone()).await?;
    let caller = Caller::from_request_parts(&mut parts, &app).await?;
    let path = parts.uri.path().trim_end_matches('/').to_string();
    if parts.method == Method::GET && path == "/v1/team" {
        // Anybody on the staff sees that the people here are invented.
        let now: Standing = sqlx::query_as(
            "SELECT t.invented, t.opened_at,
               (SELECT source FROM platform.team_restore WHERE team_id = t.id AND NOT practice AND state IN ('asked', 'loading') LIMIT 1) AS doing,
               COALESCE((SELECT state = 'failed' AND source IN ('invented', 'empty') AND ended_at > now() - interval '1 hour' FROM platform.team_restore WHERE team_id = t.id AND NOT practice ORDER BY asked_at DESC LIMIT 1), false) AS failed
             FROM platform.team t WHERE t.id = $1",
        )
        .bind(team.id)
        .fetch_one(teams.main())
        .await?;
        // What a restore comes from is for whoever runs the server.
        let doing = now.doing.map(|d| if ["invented", "empty"].contains(&d.as_str()) { d } else { "restore".into() });
        let standing =
            json!({ "name": team.name, "address": team.origin, "invented": now.invented, "doing": doing, "failed": now.failed, "opened_at": now.opened_at });
        return Ok(Json(standing).into_response());
    }
    caller.need("settings.manage")?;
    let staff = caller.person()?;
    let (email, name): (String, String) =
        sqlx::query_as("SELECT u.email, u.name FROM platform.staff_user u JOIN platform.administrator a ON a.id = u.id WHERE u.id = $1")
            .bind(staff)
            .fetch_optional(&app.pool)
            .await?
            .ok_or_else(|| Error::forbidden("Only an administrator of the whole organization can do this."))?;
    match (parts.method.as_str(), path.as_str()) {
        ("POST", "/v1/team/invented") => {
            if has_begun(&app.pool).await? {
                return Err(Error::conflict(
                    "Invented people are only for an organization that has nothing yet. Yours has a club, people, plans, pages or images of its own.",
                ));
            }
            let line = note(&app, &caller, team.id, "team.invented").await?;
            teams.ask_for_invented(team.id, &name, true, line).await?;
            Ok(StatusCode::ACCEPTED.into_response())
        }
        ("DELETE", "/v1/team/invented") => {
            let line = note(&app, &caller, team.id, "team.emptied").await?;
            teams.ask_for_invented(team.id, &name, false, line).await?;
            Ok(StatusCode::ACCEPTED.into_response())
        }
        ("POST", "/v1/team/close") => {
            caller.just_proved()?;
            let bytes = axum::body::to_bytes(body, 10_000).await.map_err(|_| Error::invalid("name", "Type the name of the organization."))?;
            let close: Close = serde_json::from_slice(&bytes).map_err(|_| Error::invalid("name", "Type the name of the organization."))?;
            if close.name.trim() != team.name {
                return Err(Error::invalid("name", "That is not the name of the organization."));
            }
            let line = note(&app, &caller, team.id, "team.closed").await?;
            let ends_at = teams.close_down(team.id, &name, &email, line).await?;
            Ok(Json(json!({ "ends_at": ends_at })).into_response())
        }
        _ => Err(Error::not_found("page")),
    }
}

/// The line in the activity of the team. The change itself stands in another database, so the line is
/// written first and saved right after the change is, and a change without one cannot begin.
async fn note(app: &App, caller: &Caller, team: Uuid, action: &str) -> Result<Transaction<'static, Postgres>> {
    let mut tx = app.pool.begin().await?;
    audit(&mut tx, &caller.actor(), action, ("team", team), None, None, None).await?;
    Ok(tx)
}
