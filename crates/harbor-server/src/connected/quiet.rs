//! The quiet minute before a switch: new requests wait, and the ones that left get their answers.

use std::time::Duration;

use tokio::time::{Instant, sleep};
use uuid::Uuid;

use super::command;
use crate::app::App;
use crate::error::Result;

/// How long new requests wait at most. What is still held then goes on by itself, also when this program ended.
const HOLD: f64 = 60.0;
/// The switch is tried after this at the latest. The database refuses it when something is still open.
const WAIT: Duration = Duration::from_secs(45);

/// Holds what is new for a club that Harbor passes something on for, until nothing is on its way there.
/// False where nothing is passed on, so nothing was held.
pub async fn begin(app: &App, club: Uuid) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    // Whoever saves a request now is waited for, and whoever comes later sees that it has to wait.
    sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await?;
    let held = sqlx::query("UPDATE platform.connected SET holding_until = now() + make_interval(secs => $2) WHERE club_id = $1 AND areas <> '{}'")
        .bind(club)
        .bind(HOLD)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if held.rows_affected() == 0 {
        return Ok(false);
    }
    let end = Instant::now() + WAIT;
    while on_its_way(app, club).await? && Instant::now() < end {
        command::due(app).await?;
        if !on_its_way(app, club).await? {
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    Ok(true)
}

/// What was held goes on now, in the system that decides now.
pub async fn end(app: &App, club: Uuid) -> Result<()> {
    sqlx::query("UPDATE platform.connected SET holding_until = NULL WHERE club_id = $1").bind(club).execute(&app.pool).await?;
    command::due(app).await
}

async fn on_its_way(app: &App, club: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.command WHERE club_id = $1 AND state IN ('saved', 'sent', 'not_known'))")
        .bind(club)
        .fetch_one(&app.pool)
        .await?)
}
