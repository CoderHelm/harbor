//! Whether Harbor can do its work right now, for a program that asks every minute. Anybody may ask, so the
//! answer is yes or no and nothing else, and the database is asked once in a few seconds however many do.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sqlx::PgPool;
use tokio::sync::Mutex;

use crate::app::App;

/// How long an answer is given again.
const KEPT: Duration = Duration::from_secs(5);
/// Longer than this is no answer. One that is only waking up says no at first.
const PATIENCE: Duration = Duration::from_secs(4);

/// The last answer, and when it was found.
#[derive(Clone, Default)]
pub struct Last(Arc<Mutex<Option<(Instant, bool)>>>);

#[derive(Serialize, utoipa::ToSchema)]
pub struct Ready {
    pub ok: bool,
}

/// Whether Harbor can read its database. The answer is up to five seconds old, and is `503` when it cannot.
#[utoipa::path(get, path = "/v1/ready", operation_id = "ready", tag = "Health", security(()), responses((status = 200, body = Ready), (status = 503, body = Ready)))]
pub async fn read(State(app): State<App>, last: Option<Extension<Last>>) -> Response {
    // A team's own Harbor has nowhere to keep it, and asks each time.
    let last = last.map(|l| l.0).unwrap_or_default();
    answer(&app.pool, &last).await
}

pub async fn answer(pool: &PgPool, last: &Last) -> Response {
    // Whoever comes while the database is being asked waits for the same answer.
    let mut last = last.0.lock().await;
    let ok = match *last {
        Some((at, ok)) if at.elapsed() < KEPT => ok,
        _ => {
            let ok = reads(pool).await;
            *last = Some((Instant::now(), ok));
            ok
        }
    };
    (if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE }, axum::Json(Ready { ok })).into_response()
}

/// Reads a table, since a database without its tables answers as well.
async fn reads(pool: &PgPool) -> bool {
    let asked = sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM platform.club)").fetch_one(pool);
    match tokio::time::timeout(PATIENCE, asked).await {
        Ok(Ok(_)) => true,
        Ok(Err(e)) => {
            tracing::error!(error = %e, "the database could not be read");
            false
        }
        Err(_) => {
            tracing::error!("the database did not answer in time");
            false
        }
    }
}
