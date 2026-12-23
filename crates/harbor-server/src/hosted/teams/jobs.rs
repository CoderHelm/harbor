//! Longer work, a few jobs at a time for each team. The file of a job says whose it is by its
//! place, and the main database says how many that team has running.

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use tracing::Instrument;
use uuid::Uuid;

use super::{Teams, allowance};
use crate::app::App;
use crate::db;
use crate::error::Result;

/// Longer than any job may run. One still marked as running after this was cut off.
const CUT_OFF: Duration = Duration::from_secs(1200);

/// Where a new job of a team is left.
pub(crate) fn place(team: Uuid) -> String {
    format!("jobs/{team}/{}.json", Uuid::now_v7())
}

#[derive(PartialEq, Eq)]
enum Turn {
    Now,
    Later,
    /// This is a second notice of a job that is running.
    Running,
}

impl Teams {
    /// Does the job this file asks for, when it is its turn.
    pub async fn work(self: &Arc<Self>, key: &str, time: Option<Duration>) -> Result<()> {
        let files = &self.parts.main.files;
        // No file means the job was already done.
        let Some(job) = files.get(key).await? else { return forget(self.main(), key).await };
        let team = match self.of_job(key).await? {
            None => self.answer_while_closed(key, &job).await?,
            open => open,
        };
        let Some(team) = team else {
            let id = key.split('/').nth(1).and_then(|p| Uuid::parse_str(p).ok());
            let state: Option<(String,)> = sqlx::query_as("SELECT state FROM platform.team WHERE id = $1").bind(id).fetch_optional(self.main()).await?;
            if let (Some(id), Some("open")) = (id, state.as_ref().map(|s| s.0.as_str())) {
                // Its database is being updated. The job waits for that.
                sqlx::query("INSERT INTO platform.team_job (key, team_id, state) VALUES ($1, $2, 'waiting') ON CONFLICT (key) DO NOTHING")
                    .bind(key)
                    .bind(id)
                    .execute(self.main())
                    .await?;
            } else {
                files.remove(key).await?;
                forget(self.main(), key).await?;
            }
            return Ok(());
        };
        if self.turn(key, team.id, allowance::of(&team).jobs).await? != Turn::Now {
            return Ok(());
        }
        let span = tracing::info_span!("job", team = %team.address);
        let id = team.id;
        let done = async { self.app(team).await?.run(serde_json::from_slice(&job)?, time).await }.instrument(span).await;
        if done.is_ok() {
            files.remove(key).await?;
        }
        // One that failed is tried again by whoever brought it, and has to ask for its turn again.
        forget(self.main(), key).await?;
        wake_one(&self.parts.main, id, allowance::at_first().jobs).await?;
        done
    }

    async fn turn(&self, key: &str, team: Uuid, most: i64) -> Result<Turn> {
        let mut tx = self.main().begin().await?;
        // One at a time, so that many at once cannot all see room for one more.
        sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(db::lock_key(&format!("jobs of team {team}"))).execute(&mut *tx).await?;
        let (others, same): (i64, i64) = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE key <> $2), count(*) FILTER (WHERE key = $2) FROM platform.team_job WHERE team_id = $1 AND state = 'running' AND until > now()",
        )
        .bind(team)
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        let turn = match () {
            () if same > 0 => Turn::Running,
            () if others < most => Turn::Now,
            () => Turn::Later,
        };
        if turn != Turn::Running {
            let until = (turn == Turn::Now).then_some(CUT_OFF.as_secs_f64());
            sqlx::query(
                "INSERT INTO platform.team_job (key, team_id, state, until) VALUES ($1, $2, CASE WHEN $3::float8 IS NULL THEN 'waiting' ELSE 'running' END, now() + make_interval(secs => $3))
                 ON CONFLICT (key) DO UPDATE SET state = excluded.state, until = excluded.until",
            )
            .bind(key)
            .bind(team)
            .bind(until)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(turn)
    }
}

async fn forget(main: &PgPool, key: &str) -> Result<()> {
    sqlx::query("DELETE FROM platform.team_job WHERE key = $1").bind(key).execute(main).await?;
    Ok(())
}

/// Brings the next job of a team that waits, if it has room, by writing its file once more.
async fn wake_one(main: &App, team: Uuid, most: i64) -> Result<()> {
    let next: Option<(String,)> = sqlx::query_as(
        "SELECT key FROM platform.team_job j WHERE team_id = $1 AND (state = 'waiting' OR until <= now())
           AND (SELECT count(*) FROM platform.team_job WHERE team_id = $1 AND state = 'running' AND until > now()) < $2 ORDER BY created_at LIMIT 1",
    )
    .bind(team)
    .bind(most)
    .fetch_optional(&main.pool)
    .await?;
    let Some((key,)) = next else { return Ok(()) };
    match main.files.get(&key).await? {
        Some(job) => Ok(main.files.put(&key, job).await?),
        None => forget(&main.pool, &key).await,
    }
}

/// The same for every team, in case a notice was lost or a job was cut off.
pub(crate) async fn wake(main: &App) -> Result<()> {
    let teams: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT team_id FROM platform.team_job WHERE state = 'waiting' OR until <= now()").fetch_all(&main.pool).await?;
    for team in teams {
        wake_one(main, team, allowance::at_first().jobs).await?;
    }
    Ok(())
}
