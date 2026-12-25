//! Where a story stands when it takes too long: what was asked of Harbor and not answered, what the database waits for,
//! and what was last cut off.

use std::collections::BTreeMap;
use std::io::Write;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::world::{World, setting};

/// What was asked and has no answer yet. Only one world is open at a time, so all of it is of the story that runs.
static OPEN: Mutex<BTreeMap<u64, (String, Instant)>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

fn open() -> MutexGuard<'static, BTreeMap<u64, (String, Instant)>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A request that is open for as long as this is held.
pub(crate) struct Asked(u64);

impl Asked {
    pub(crate) fn new(what: String) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        open().insert(n, (what, Instant::now()));
        Self(n)
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        open().remove(&self.0);
    }
}

impl World {
    /// Does this within the time, or fails and says where it stands. It is looked at while it still waits.
    pub async fn within<T>(mut self, time: Duration, does: impl AsyncFnOnce(&mut Self) -> Result<T>) -> Result<(Self, T)> {
        let (relay, database) = (self.relay.clone(), self.database.clone());
        let done = {
            let mut does = pin!(does(&mut self));
            tokio::select! {
                done = &mut does => done?,
                () = tokio::time::sleep(time) => {
                    let asked: Vec<String> = open().values().map(|(what, since)| format!("{what}, for {:.0?}", since.elapsed())).collect();
                    let waits = tokio::time::timeout(Duration::from_secs(20), waits(&database)).await;
                    let waits = waits.map_or_else(|_| "the database does not answer".into(), |w| w.unwrap_or_else(|why| format!("the database cannot be asked: {why:#}")));
                    bail!("STANDS STILL for {time:?}.\nCut off: {}\nAsked of Harbor without an answer: {asked:#?}\n{waits}", relay.stands());
                }
            }
        };
        Ok((self, done))
    }
}

/// Every connection to the database that does something or holds something, whom it waits for, and what is open at the provider.
async fn waits(database: &str) -> Result<String> {
    let pool = sqlx::PgPool::connect(database).await?;
    let (busy,): (Value,) = sqlx::query_as(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('pid', pid, 'state', state, 'waits_for', wait_event_type || ' ' || wait_event, 'held_up_by', pg_blocking_pids(pid),
           'begun', xact_start, 'now', clock_timestamp(), 'statement', left(query, 400)) ORDER BY xact_start), '[]')
         FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND (state <> 'idle' OR xact_start IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await?;
    let (payments,): (Value,) = sqlx::query_as(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id', id, 'state', state, 'cause', cause, 'asked', created_at) ORDER BY created_at), '[]') FROM billing.payment",
    )
    .fetch_one(&pool)
    .await?;
    let (questions,): (Value,) = sqlx::query_as(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('what', what, 'about', subject_id, 'asked', created_at, 'answered', answered_at) ORDER BY created_at), '[]') FROM billing.provider_ask",
    )
    .fetch_one(&pool)
    .await?;
    Ok(format!("In the database: {busy:#}\nPayments: {payments:#}\nQuestions to the provider: {questions:#}"))
}

/// Says something in the log of a story that passes as well.
pub fn notes(what: &str) -> Result<()> {
    setting("PROOF_DATABASE")?;
    writeln!(std::io::stderr(), "NOTE {what}").context("writing to the log")
}
