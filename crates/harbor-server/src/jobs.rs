//! Price increases and exports come to their end even when the program that was at one stopped. Whoever is at one holds
//! its lock on a connection of its own, so the lock ends with its worker. No clock says that a job is dead.

use std::time::{Duration, Instant};

use serde_json::json;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;

use crate::app::{App, Job, Work};
use crate::change::audit;
use crate::db::{let_go, lock_key};
use crate::error::Result;
use crate::export;
use crate::memberships::increases;

const TRIES: i16 = 3;
/// How long nobody has to be at a job before the regular work begins it again.
const STILL: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(5);
/// How many of them one program does at once. Each holds a connection more than its work needs.
const AT_ONCE: usize = 4;
static ROOM: Semaphore = Semaphore::const_new(AT_ONCE);

pub(crate) const INCREASE_LOST: &str = "Harbor began this three times and never came to the end. Whoever is planned already stays planned. Press Go on. If it stops again, ask whoever runs Harbor to look in its log.";
pub(crate) const EXPORT_LOST: &str =
    "Harbor began this copy three times and never came to the end. Ask for it again. If it stops once more, ask whoever runs Harbor to look in its log.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Increase,
    Export,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Increase => "price_increase",
            Kind::Export => "export",
        }
    }

    fn job(self, id: Uuid) -> Job {
        match self {
            Kind::Increase => Job::PriceIncrease(id),
            Kind::Export => Job::Export(id),
        }
    }

    fn key(self, id: Uuid) -> i64 {
        lock_key(&format!("{} {id}", self.name()))
    }
}

/// The lock of one job.
pub(crate) struct Held {
    by: Mutex<Option<PgConnection>>,
    key: i64,
}

impl Held {
    async fn take(pool: &PgPool, key: i64) -> Result<Option<Self>> {
        Ok(hold(pool, key).await?.map(|by| Self { by: Mutex::new(Some(by)), key }))
    }

    /// Whether the connection lives, and the lock with it. Once it is lost it stays lost.
    pub(crate) async fn still(&self) -> bool {
        let mut by = self.by.lock().await;
        // Taken out while it is asked, so a question that was cut off counts as no answer.
        let Some(mut asked) = by.take() else { return false };
        if !matches!(tokio::time::timeout(Duration::from_secs(10), asked.ping()).await, Ok(Ok(()))) {
            return false;
        }
        *by = Some(asked);
        true
    }

    async fn lost(&self) {
        loop {
            tokio::time::sleep(EVERY).await;
            if !self.still().await {
                return;
            }
        }
    }

    async fn let_go(self) {
        if let Some(by) = self.by.into_inner()
            && let Err(e) = let_go(by, self.key).await
        {
            tracing::warn!(error = %e, "the connection that held a job was lost at its end");
        }
    }
}

/// Holds a lock on a connection of its own, or says that somebody else does. A stop frees it. A server that lost its
/// power says no goodbye, so the database has to find out by itself.
pub(crate) async fn hold(pool: &PgPool, key: i64) -> Result<Option<PgConnection>> {
    let mut by = pool.acquire().await?.detach();
    sqlx::raw_sql("SET idle_session_timeout = '2h'; SET tcp_keepalives_idle = 30; SET tcp_keepalives_interval = 10; SET tcp_keepalives_count = 3")
        .execute(&mut by)
        .await?;
    if sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut by).await? {
        return Ok(Some(by));
    }
    by.close().await?;
    Ok(None)
}

pub(crate) async fn increase(app: &App, id: Uuid, deadline: Option<Instant>) -> Result<bool> {
    run(app, Kind::Increase, id, deadline).await
}

pub(crate) async fn export(app: &App, id: Uuid) -> Result<bool> {
    run(app, Kind::Export, id, None).await
}

/// Does the job, unless somebody is at it. Returns false when time ran out and there is more to do.
async fn run(app: &App, kind: Kind, id: Uuid, deadline: Option<Instant>) -> Result<bool> {
    let _room = ROOM.acquire().await;
    let Some(held) = Held::take(&app.pool, kind.key(id)).await? else { return Ok(true) };
    let done = match begin(app, kind, id).await {
        Ok(Some(tries)) => at_it(app, kind, id, deadline, &held, tries).await,
        Ok(None) => Ok(true),
        Err(e) => Err(e),
    };
    held.let_go().await;
    done
}

/// Counts the try before it is begun, so one that takes the program down with it counts as well.
async fn begin(app: &App, kind: Kind, id: Uuid) -> Result<Option<i16>> {
    Ok(sqlx::query_scalar(
        "INSERT INTO platform.job_try AS t (kind, job_id, tries) VALUES ($1, $2, 1)
         ON CONFLICT (kind, job_id) DO UPDATE SET tries = t.tries + 1, last_at = now() WHERE t.given_up_at IS NULL AND t.tries < $3 RETURNING tries",
    )
    .bind(kind.name())
    .bind(id)
    .bind(TRIES)
    .fetch_optional(&app.pool)
    .await?)
}

async fn at_it(app: &App, kind: Kind, id: Uuid, deadline: Option<Instant>, held: &Held, tries: i16) -> Result<bool> {
    let work = async {
        match kind {
            Kind::Increase => increases::carry(app, id, deadline, Some(held)).await,
            Kind::Export => export::run(app, id).await.map(|()| true),
        }
    };
    let done = tokio::select! {
        done = work => done,
        () = held.lost() => Err(anyhow::anyhow!("the connection that held it was lost").into()),
    };
    match done {
        Ok(done) => {
            sqlx::query("DELETE FROM platform.job_try WHERE kind = $1 AND job_id = $2").bind(kind.name()).bind(id).execute(&app.pool).await?;
            Ok(done)
        }
        Err(e) => {
            tracing::error!(error = ?e, job = kind.name(), %id, tries, "a job did not come to its end");
            // Nobody looks after a copy of the demo later. Without the lock somebody else may be at it by now.
            if (tries >= TRIES || app.place.is_some()) && held.still().await {
                give_up(app, kind, id).await?;
            }
            Ok(true)
        }
    }
}

/// Another piece of it is done, so the tries before count no more.
pub(crate) async fn went_on(db: &mut PgConnection, increase: Uuid) -> Result<()> {
    sqlx::query("UPDATE platform.job_try SET tries = 1 WHERE kind = 'price_increase' AND job_id = $1 AND tries > 1").bind(increase).execute(db).await?;
    Ok(())
}

/// From here on it waits for a person.
async fn give_up(app: &App, kind: Kind, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let reason = if kind == Kind::Increase { INCREASE_LOST } else { EXPORT_LOST };
    let given_up = sqlx::query("UPDATE platform.job_try SET given_up_at = now(), reason = $3 WHERE kind = $1 AND job_id = $2 AND given_up_at IS NULL")
        .bind(kind.name())
        .bind(id)
        .bind(reason)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if given_up == 0 {
        return Ok(());
    }
    let of = match kind {
        Kind::Increase => sqlx::query_as("SELECT made_by ->> 'name', club_id FROM memberships.price_increase WHERE id = $1 AND state = 'scheduling'"),
        Kind::Export => sqlx::query_as(
            "UPDATE platform.export SET state = 'failed', finished_at = now() WHERE id = $1 AND state = 'writing' RETURNING started_by ->> 'name', NULL::uuid",
        ),
    };
    let of: Option<(Option<String>, Option<Uuid>)> = of.bind(id).fetch_optional(&mut *tx).await?;
    let Some((started_by, club)) = of else { return Ok(()) };
    let after = json!({ "started_by": started_by, "club_id": club, "reason": reason });
    audit(&mut tx, &json!({ "kind": "system", "name": "Harbor" }), &format!("{}.stands_still", kind.name()), (kind.name(), id), None, None, Some(after))
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Begins again what nobody is at any more, also what a queue has put aside. `all` is for the start of a program.
pub async fn take_up(app: &App, all: bool) -> Result<()> {
    if app.place.is_some() {
        return Ok(());
    }
    let still = if all { 0.0 } else { STILL.as_secs_f64() };
    let left: Vec<(String, Uuid, i16)> = sqlx::query_as(
        "SELECT o.kind, o.id, coalesce(t.tries, 0::smallint) FROM (
           SELECT 'price_increase' AS kind, id, committed_at AS since FROM memberships.price_increase WHERE state = 'scheduling'
           UNION ALL SELECT 'export', id, created_at FROM platform.export WHERE state = 'writing') o
         LEFT JOIN platform.job_try t ON t.kind = o.kind AND t.job_id = o.id
         WHERE t.given_up_at IS NULL AND coalesce(t.last_at, o.since, '-infinity') <= now() - make_interval(secs => $1) ORDER BY o.since",
    )
    .bind(still)
    .fetch_all(&app.pool)
    .await?;
    for (kind, id, tries) in left {
        let kind = if kind == Kind::Increase.name() { Kind::Increase } else { Kind::Export };
        // What finds no room here now is looked at again in a minute.
        if app.work == Work::Here && ROOM.available_permits() == 0 {
            return Ok(());
        }
        if let Err(e) = take_up_one(app, kind, id, tries, still).await {
            tracing::error!(error = ?e, job = kind.name(), %id, "a job that stood still could not be begun again");
        }
    }
    Ok(())
}

async fn take_up_one(app: &App, kind: Kind, id: Uuid, tries: i16, still: f64) -> Result<()> {
    if held_by_somebody(&app.pool, kind.key(id)).await? {
        return Ok(());
    }
    if tries >= TRIES {
        return give_up(app, kind, id).await;
    }
    // Two programs may look at the same moment. Only one gets the row.
    let mine = sqlx::query(
        "INSERT INTO platform.job_try AS t (kind, job_id) VALUES ($1, $2)
         ON CONFLICT (kind, job_id) DO UPDATE SET last_at = now() WHERE t.given_up_at IS NULL AND t.last_at <= now() - make_interval(secs => $3)",
    )
    .bind(kind.name())
    .bind(id)
    .bind(still)
    .execute(&app.pool)
    .await?;
    if mine.rows_affected() == 0 {
        return Ok(());
    }
    tracing::warn!(job = kind.name(), %id, tries, "a job stood still and is begun again");
    app.start(kind.job(id)).await
}

async fn held_by_somebody(pool: &PgPool, key: i64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND granted AND objsubid = 1 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
           AND classid::bigint = $1 AND objid::bigint = $2)",
    )
    .bind(((key as u64) >> 32) as i64)
    .bind((key as u64 & 0xffff_ffff) as i64)
    .fetch_one(pool)
    .await?)
}

/// Whoever goes on with it begins the count again. Returns whether it stood still.
pub(crate) async fn anew(db: &mut PgConnection, increase: Uuid) -> Result<bool> {
    let row = sqlx::query("DELETE FROM platform.job_try WHERE kind = 'price_increase' AND job_id = $1 AND given_up_at IS NOT NULL")
        .bind(increase)
        .execute(db)
        .await?;
    Ok(row.rows_affected() > 0)
}
