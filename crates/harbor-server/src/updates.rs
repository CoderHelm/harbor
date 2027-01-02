//! What release this is and whether there is a newer one. The updater function writes
//! the status and applies updates. This program can only ask it to.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Work};
use crate::auth::Caller;
use crate::change::audit;
use crate::error::{Error, Problem, Result, Sent};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Release {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    /// How long the database answers nothing while this release goes in. Missing when it does not restart.
    #[serde(default)]
    pub restart_seconds: Option<i32>,
    /// The day this release was signed, such as `2030-01-31`.
    #[serde(default)]
    pub signed: Option<String>,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
pub struct Updates {
    /// The release running now.
    #[serde(default)]
    pub running: String,
    /// Whether Harbor can update itself here. Only an install on AWS can.
    #[serde(default)]
    pub can_update: bool,
    /// `current`, `available`, `updating`, `taken_back`, `needs_rights`, `stuck`, `busy` or `problem`.
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub latest: Option<Release>,
    /// The last look for a new release went wrong, and `detail` says why.
    #[serde(default)]
    pub look_failed: bool,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub checked_at: Option<String>,
    /// The rules of the time zones Harbor goes by.
    #[serde(default)]
    pub time_zones: TimeZones,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
pub struct TimeZones {
    /// The release of IANA they are from, such as `2026f`.
    pub release: String,
    /// Clubs whose clock is not certain. Nothing is billed there until it is.
    pub unsure: Vec<String>,
}

pub(crate) fn staff_only(caller: &Caller) -> Result<()> {
    match caller {
        Caller::Staff { .. } => caller.need("settings.manage"),
        Caller::Key { .. } => Err(Error::forbidden("Updates are for staff, and a key cannot see or start them.")),
    }
}

async fn status(app: &App) -> Result<Updates> {
    let unsure = crate::zones::unsure(&mut *app.pool.acquire().await?).await?;
    let time_zones = TimeZones { release: harbor_core::zone::rules().release().into(), unsure };
    if app.place.is_some() {
        return Ok(Updates { running: crate::version(), time_zones, ..Updates::default() });
    }
    let mut status: Updates = match app.files.get("updates/status.json").await? {
        Some(bytes) => serde_json::from_slice(&bytes)?,
        None => Updates::default(),
    };
    status.running = crate::version();
    status.can_update = app.work == Work::Queue;
    status.time_zones = time_zones;
    Ok(status)
}

/// The release running and the newest one.
#[utoipa::path(get, path = "/v1/updates", operation_id = "readUpdates", tag = "Updates", responses((status = 200, body = Updates)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<Updates>> {
    staff_only(&caller)?;
    Ok(Json(status(&app).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct UpdateTo {
    /// The release you looked at. Refused when a newer one has come out since.
    pub version: String,
}

/// Update this install.
#[utoipa::path(post, path = "/v1/updates", operation_id = "startUpdate", tag = "Updates", request_body = UpdateTo, responses((status = 202, body = Updates), (status = 409, body = Problem)))]
pub async fn start(State(app): State<App>, caller: Caller, body: Sent<UpdateTo>) -> Result<(StatusCode, Json<Updates>)> {
    staff_only(&caller)?;
    let Json(body) = body?;
    let now = status(&app).await?;
    if !now.can_update {
        return Err(Error::conflict("This copy of Harbor is not installed on AWS, so it cannot update itself."));
    }
    if now.state.as_deref() == Some("updating") {
        return Err(Error::conflict("An update is already running."));
    }
    if now.latest.as_ref().map(|l| &l.version) != Some(&body.version) {
        return Err(Error::conflict("That is not the newest release. Load the page again."));
    }
    let actor = caller.actor();
    let id = Uuid::now_v7();
    let mut tx = app.pool.begin().await?;
    audit(&mut tx, &actor, "update.asked", ("update", id), None, None, Some(json!({ "version": body.version }))).await?;
    let ask = json!({ "version": body.version, "by": actor["name"] });
    app.files.put(&format!("updates/requests/{id}.json"), serde_json::to_vec(&ask)?).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(now)))
}
