use std::sync::{PoisonError, RwLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use chrono::NaiveDate;
use sqlx::migrate::{Migration, Migrator};
use sqlx::pool::PoolConnectionMetadata;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, PgConnection, PgPool, SqlSafeStr};
use uuid::Uuid;

mod rights;

pub static MIGRATIONS: Migrator = sqlx::migrate!();

pub fn options(connections: u32) -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(connections)
        .acquire_timeout(patience(std::env::var("HARBOR_PATIENCE").ok().as_deref()))
        .before_acquire(|_, about| {
            let young = young_enough(&about);
            Box::pin(async move { Ok(young) })
        })
        // A database may have newer time zones than this program, after an update was taken back.
        .after_connect(|db, _| Box::pin(crate::zones::take_newer(db)))
}

/// How long to wait for a connection. The default is long enough for a database that was asleep to wake.
/// Where it never sleeps, the pages wait a few seconds and then say that Harbor is busy.
fn patience(seconds: Option<&str>) -> std::time::Duration {
    std::time::Duration::from_secs(seconds.and_then(|s| s.parse().ok()).filter(|s| (1..=25).contains(s)).unwrap_or(25))
}

/// When a connection was last found to be older than a change it does not know of: of the tables, or of the rules of the time zones.
static CHANGED: RwLock<Option<Instant>> = RwLock::new(None);

/// A connection keeps how it reads a table. After an update has changed the table, it answers with this error until it is closed.
pub(crate) fn old_plan(e: &sqlx::Error) -> bool {
    let old = e.as_database_error().is_some_and(|d| d.code().as_deref() == Some("0A000") && d.message().starts_with("cached plan"));
    if old {
        only_new_ones();
    }
    old
}

/// Every connection made until now is closed when it is next asked for.
pub(crate) fn only_new_ones() {
    *CHANGED.write().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

/// Two transactions waited for each other, and the database ended this one. Nothing of it was written.
pub(crate) fn gave_way(e: &sqlx::Error) -> bool {
    e.as_database_error().is_some_and(|d| d.code().as_deref() == Some("40P01"))
}

/// Whether a connection was made after that. One that was not is closed, and a new one takes its place.
pub(crate) fn young_enough(about: &PoolConnectionMetadata) -> bool {
    CHANGED.read().unwrap_or_else(PoisonError::into_inner).is_none_or(|at| about.age < at.elapsed())
}

/// How long one question of a function on AWS may take, by its `HARBOR_ROLE`. A request for a page ends after 29 seconds, and
/// without this the database would go on with its question long after nobody waits for the answer.
pub fn within(role: &str, options: PgConnectOptions) -> PgConnectOptions {
    let options = options.options(FOR_LISTS);
    match role {
        // Imports, exports, billing runs and the regular work, changes of the database, and what looks after copies and teams.
        "worker" | "migrate" | "keeper" | "operator" => options,
        _ => options.options([("statement_timeout", "25s")]),
    }
}

/// For questions over a great many rows. They are too short to be worth compiling, and a sort of 100,000 rows should not go to the disk.
pub const FOR_LISTS: [(&str, &str); 2] = [("jit", "off"), ("work_mem", "16MB")];

pub async fn connect(options: PgConnectOptions, connections: u32) -> anyhow::Result<PgPool> {
    self::options(connections).connect_with(options.options(FOR_LISTS).application_name("harbor")).await.context("could not connect to the database")
}

/// An update waits so long for what is planned ahead. It is many times what a club with a full calendar takes.
const SETTLES: std::time::Duration = std::time::Duration::from_secs(60);

pub async fn migrate(pool: &PgPool) -> anyhow::Result<()> {
    apply(&MIGRATIONS, pool).await
}

/// Each change is applied whole or not at all. One that is there and not known here was made by a
/// newer program that has been taken back, and works with this one.
pub(crate) async fn apply(changes: &Migrator, pool: &PgPool) -> anyhow::Result<()> {
    step_by_step(changes, pool, &[]).await
}

async fn step_by_step(changes: &Migrator, pool: &PgPool, users: &[(&str, String)]) -> anyhow::Result<()> {
    let rights = rights::so_far(users)?;
    if !users.is_empty() {
        // An update from before steps brought their rights may have ended halfway.
        sqlx::raw_sql(fixed(rights.clone())).execute(pool).await.context("the program's user could not be let in")?;
    }
    let with_rights = |change: &Migration| {
        // What was given out is known by the checksum of its file, which stays.
        let sql = fixed(format!("{}{rights}", change.sql.as_str())).into_sql_str();
        Migration { sql, ..change.clone() }
    };
    let mut changes = Migrator::with_migrations(changes.iter().map(with_rights).collect());
    let mut db = pool.acquire().await?;
    changes.set_ignore_missing(true);
    // `run` does the same, and cannot be given a connection in a future that moves between threads.
    if let Err(e) = changes.run_direct(None, &mut *db, false).await {
        // Two updates never work at once, by a lock that belongs to the connection. It goes with it, or the next would wait.
        db.close().await.ok();
        return Err(e).context("the database changes could not be applied");
    }
    drop(db);
    crate::zones::settle(pool, SETTLES).await.context("the time zones could not be brought into the database")?;
    // The database charges none of them until they are read, and the daily work reads them as well.
    if let Err(e) = crate::billing::failures::read_earlier(pool).await {
        tracing::error!(error = %e, "the earlier payments that failed could not be read");
    }
    Ok(())
}

/// Changes a database that the program goes on working in, as a user of its own. Each change brings the rights to what it
/// makes, so nothing the program does is refused in between, nor when a later change fails.
pub async fn update(changes: &Migrator, pool: &PgPool) -> anyhow::Result<()> {
    let users: Vec<_> = known(pool).await?.into_iter().map(|(user, grants)| (user, grants.to_string())).collect();
    step_by_step(changes, pool, &users).await?;
    grant(pool).await
}

/// The same for the database of one team, whose user has its name.
pub(crate) async fn update_team(changes: &Migrator, pool: &PgPool, name: &str) -> anyhow::Result<()> {
    step_by_step(changes, pool, &[(name, of_a_team(name))]).await?;
    grant_to(pool, name).await
}

/// The program's own users, and what each may do when all changes are there.
const USERS: [(&str, &str); 1] = [("harbor_app", include_str!("grants.sql"))];

/// On a developer's machine there are none.
async fn known(pool: &PgPool) -> anyhow::Result<Vec<(&'static str, &'static str)>> {
    let known: Vec<String> = sqlx::query_scalar("SELECT rolname::text FROM pg_roles").fetch_all(pool).await?;
    Ok(USERS.into_iter().filter(|(user, _)| known.iter().any(|k| k == user)).collect())
}

/// Lets the program's own users work in this database.
pub async fn grant(pool: &PgPool) -> anyhow::Result<()> {
    for (_, grants) in known(pool).await? {
        let_in(pool, grants.into()).await?;
    }
    Ok(())
}

/// The same for another user, such as the one that belongs to one team. The name comes from this program.
pub(crate) async fn grant_to(pool: &PgPool, user: &str) -> anyhow::Result<()> {
    let_in(pool, of_a_team(user)).await
}

fn of_a_team(user: &str) -> String {
    include_str!("grants.sql").replace("harbor_app", user)
}

async fn let_in(pool: &PgPool, grants: String) -> anyhow::Result<()> {
    sqlx::raw_sql(fixed(grants)).execute(pool).await.context("the program's user could not be let in")?;
    Ok(())
}

/// From here on this transaction waits at most ten seconds for what somebody else holds, and then
/// refuses. A request on AWS ends after half a minute, so without this nobody would hear why.
pub(crate) async fn not_long(tx: &mut sqlx::PgConnection) -> sqlx::Result<()> {
    at_most(tx, std::time::Duration::from_secs(10)).await
}

/// The same with another wait.
pub(crate) async fn at_most(tx: &mut sqlx::PgConnection, wait: std::time::Duration) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('lock_timeout', $1, true)").bind(format!("{}ms", wait.as_millis())).execute(tx).await.map(drop)
}

/// The day it is at a club, by its own clock. Without one it is the earliest day at any club.
pub async fn today(db: &mut PgConnection, club: Option<Uuid>) -> sqlx::Result<NaiveDate> {
    sqlx::query_scalar("SELECT platform.today($1)").bind(club).fetch_one(db).await
}

/// What is read in it is from one moment, however many reads it takes and whatever others change meanwhile.
pub async fn one_moment(pool: &PgPool) -> sqlx::Result<sqlx::PgTransaction<'static>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    Ok(tx)
}

/// The advisory lock that keeps two loads from one source apart.
pub fn lock_key(name: &str) -> i64 {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(name.as_bytes());
    i64::from_be_bytes([hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7]])
}

/// Frees a lock that belongs to a connection, and closes the connection. Closing alone frees it only a moment later,
/// and whoever tries for it in between is told that somebody is still at it. If the connection is gone, so is its lock.
pub(crate) async fn let_go(mut held_by: PgConnection, key: i64) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut held_by).await?;
    held_by.close().await
}

/// A lock that belongs to a connection of its own, for work that takes longer than one transaction.
pub(crate) struct Held {
    by: PgConnection,
    key: i64,
}

impl Held {
    /// None when somebody else still has it after `wait`. Without one it waits until it is free.
    pub async fn take(pool: &PgPool, key: i64, wait: Option<Duration>) -> sqlx::Result<Option<Self>> {
        let mut by = pool.acquire().await?.detach();
        // This connection is quiet for longer than others may be. When this program is gone without a word, the database
        // frees the lock within two minutes.
        sqlx::raw_sql("SET idle_session_timeout = '20min'; SET tcp_keepalives_idle = 60; SET tcp_keepalives_interval = 15; SET tcp_keepalives_count = 4")
            .execute(&mut by)
            .await?;
        let asked = Instant::now();
        while !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut by).await? {
            if wait.is_some_and(|w| asked.elapsed() >= w) {
                by.close().await?;
                return Ok(None);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(Some(Self { by, key }))
    }

    /// Whether it is still held. Asking also keeps the connection from being closed as a quiet one.
    pub async fn still(&mut self) -> bool {
        let asked = sqlx::query("SELECT 1").execute(&mut self.by).await;
        if let Err(e) = &asked {
            tracing::warn!(error = %e, "a connection that held a lock was lost");
        }
        asked.is_ok()
    }

    /// Frees it. The work is done and saved by then, so a connection that is gone is no failure.
    pub async fn let_go(self) {
        if let Err(e) = let_go(self.by, self.key).await {
            tracing::warn!(error = %e, "a connection that held a lock did not end well");
        }
    }
}

/// SQL put together from text written in this program, such as a table name from its own list.
/// Never pass anything that came from a person or a file: bind those as values.
pub(crate) fn fixed(sql: String) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_for_a_connection_ends_before_the_request_does() {
        for (said, seconds) in [(None, 25), (Some("4"), 4), (Some(""), 25), (Some("0"), 25), (Some("90"), 25), (Some("soon"), 25)] {
            assert_eq!(patience(said).as_secs(), seconds, "{said:?}");
        }
    }

    #[test]
    fn no_function_has_its_questions_compiled() {
        for role in ["api", "worker", "migrate", "keeper", "operator"] {
            let asked = within(role, PgConnectOptions::new().options([("idle_session_timeout", "60s")]));
            let said = asked.get_options().unwrap_or_default();
            assert!(said.contains("jit=off") && said.contains("idle_session_timeout=60s"), "{role}: {said}");
            assert_eq!(said.contains("statement_timeout=25s"), role == "api", "{role}: {said}");
        }
    }

    #[test]
    fn no_change_can_stop_halfway() {
        for change in MIGRATIONS.iter() {
            assert!(!change.no_tx, "{} would run outside a transaction", change.description);
        }
    }
}
