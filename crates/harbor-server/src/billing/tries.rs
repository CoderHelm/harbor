//! Who is at a billing run, and how often it was tried. A run that did not reach its end is taken up
//! again by the regular work, and waits for a person after a few tries that came no further.

use serde_json::json;
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::harbor;
use crate::app::App;
use crate::change::event;
use crate::db::lock_key;
use crate::error::{BUSY, Error, Result};

/// So often Harbor tries by itself.
pub(super) const MOST: i32 = 5;

const STOPPED: &str = "Harbor itself stopped before the end each time.";
const CUT_OFF: &str = "The connection to the database was lost.";

/// A try that left somebody out.
#[derive(Clone, Copy)]
pub(super) struct Missed {
    pub why: &'static str,
    /// It went wrong at the same payer as often as Harbor tries by itself.
    pub often: bool,
}

/// The connection broke, or there was none to be had.
pub(super) fn is_cut_off(e: &Error) -> bool {
    let Error::Broken(e) = e else { return false };
    match e.downcast_ref::<sqlx::Error>() {
        // 08 is a broken connection, and 57P a database that is stopping or starting.
        Some(sqlx::Error::Database(e)) => e.code().is_some_and(|c| c.starts_with("08") || c.starts_with("57P")),
        Some(sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::WorkerCrashed) => true,
        _ => false,
    }
}

/// What staff are told. The rest is in the program's own log.
pub(super) fn words(e: &Error) -> &'static str {
    if is_cut_off(e) {
        return CUT_OFF;
    }
    match e {
        Error::Told(p) if p.detail == BUSY => "Somebody else was changing the same thing for too long.",
        _ => "Something went wrong in Harbor, and its log says what.",
    }
}

/// The right to work on a run. The lock belongs to this connection, so it ends with whoever holds it.
pub(super) struct Mine {
    run: Uuid,
    held_by: PgConnection,
    tries: i32,
}

fn key(run: Uuid) -> i64 {
    lock_key(&format!("billing run {run}"))
}

/// None when somebody else is at it and does not end within a few seconds.
pub(super) async fn take(app: &App, run: Uuid) -> Result<Option<Mine>> {
    let mut held_by = app.pool.acquire().await?.detach();
    // A server that lost its power says no goodbye, so the database has to find out by itself.
    sqlx::raw_sql("SET tcp_keepalives_idle = 30; SET tcp_keepalives_interval = 10; SET tcp_keepalives_count = 3; SET lock_timeout = '5s'")
        .execute(&mut held_by)
        .await?;
    match sqlx::query("SELECT pg_advisory_lock($1)").bind(key(run)).execute(&mut held_by).await {
        Ok(_) => Ok(Some(Mine { run, held_by, tries: 0 })),
        Err(e) if e.as_database_error().and_then(|e| e.code()).as_deref() == Some("55P03") => {
            held_by.close().await?;
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Whether a run is free to be taken up.
pub(super) async fn nobody_at(app: &App, run: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)").bind(key(run)).fetch_one(&app.pool).await?)
}

/// How many payers are still to be billed or charged, and how many are being charged.
async fn left(db: &mut PgConnection, run: Uuid) -> sqlx::Result<(i32, i32)> {
    sqlx::query_as("SELECT count(*) FILTER (WHERE state IN ('new', 'invoiced'))::int, count(*) FILTER (WHERE state = 'charging')::int FROM billing.run_item WHERE run_id = $1")
        .bind(run)
        .fetch_one(db)
        .await
}

impl Mine {
    /// Counts this try. False when there is nothing to do, or when it was tried too often.
    pub async fn begin(&mut self, app: &App) -> Result<bool> {
        let mut tx = app.pool.begin().await?;
        let running: Option<bool> =
            sqlx::query_scalar("SELECT true FROM billing.run WHERE id = $1 AND state = 'running'").bind(self.run).fetch_optional(&mut *tx).await?;
        if running.is_none() {
            return Ok(false);
        }
        let (waiting, charging) = left(&mut tx, self.run).await?;
        // Coming back only to ask about a payment is no new try.
        let counts = waiting > 0 || charging == 0;
        self.tries = sqlx::query_scalar(
            "INSERT INTO billing.run_work AS w (run_id, tries, waiting) VALUES ($1, 1, $2) ON CONFLICT (run_id) DO UPDATE SET waiting = excluded.waiting, updated_at = now(),
               tries = CASE WHEN NOT $3 THEN w.tries WHEN excluded.waiting < w.waiting THEN 1 ELSE w.tries + 1 END RETURNING tries",
        )
        .bind(self.run)
        .bind(waiting)
        .bind(counts)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if self.tries > MOST {
            self.not_done(app, Missed { why: STOPPED, often: true }).await?;
            return Ok(false);
        }
        Ok(true)
    }

    /// Whether the lock is still held. Without it somebody else may be at the run.
    pub async fn still(&mut self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&mut self.held_by).await?;
        Ok(())
    }

    /// Time ran out, which is no trouble.
    pub async fn late(&self, app: &App) -> Result<()> {
        sqlx::query("UPDATE billing.run_work SET tries = 0, updated_at = now() WHERE run_id = $1").bind(self.run).execute(&app.pool).await?;
        Ok(())
    }

    /// Says on the run what went wrong, and pauses it when it was tried often enough.
    pub async fn not_done(&self, app: &App, missed: Missed) -> Result<()> {
        let pause = missed.often || self.tries >= MOST;
        let mut tx = app.pool.begin().await?;
        let who = match left(&mut tx, self.run).await?.0 {
            0 => "nobody is waiting, but the run did not reach its end".to_string(),
            1 => "1 payer is not done yet".into(),
            n => format!("{n} payers are not done yet"),
        };
        let says = if pause {
            format!("Harbor tried {MOST} times, and {who}. {} See who is waiting, and then go on.", missed.why)
        } else {
            let who = who.replacen("nobody", "Nobody", 1);
            format!("{who}. {} Harbor tries again within a few minutes.", missed.why)
        };
        let version: Option<i32> = sqlx::query_scalar(
            "UPDATE billing.run SET failure = $2, state = CASE WHEN $3 THEN 'paused' ELSE state END, updated_at = CASE WHEN $3 THEN now() ELSE updated_at END, version = version + 1
             WHERE id = $1 AND state = 'running' AND ($3 OR failure IS DISTINCT FROM $2) RETURNING version",
        )
        .bind(self.run)
        .bind(says)
        .bind(pause)
        .fetch_optional(&mut *tx)
        .await?;
        if let (true, Some(version)) = (pause, version) {
            tracing::warn!(run = %self.run, "a billing run paused after several tries");
            event(&mut tx, &harbor(), "billing_run.trouble", ("billing_run", self.run), version, json!({})).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn let_go(self) {
        if let Err(e) = self.held_by.close().await {
            tracing::warn!(run = %self.run, error = %e, "the connection that held a billing run did not close");
        }
    }
}
