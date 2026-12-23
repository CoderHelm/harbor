use anyhow::Context;
use chrono::NaiveDate;
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

pub static MIGRATIONS: Migrator = sqlx::migrate!();

pub fn options(connections: u32) -> PgPoolOptions {
    // Long enough for a database that was asleep to wake.
    PgPoolOptions::new().max_connections(connections).acquire_timeout(std::time::Duration::from_secs(25))
}

pub async fn connect(options: PgConnectOptions, connections: u32) -> anyhow::Result<PgPool> {
    self::options(connections).connect_with(options.application_name("harbor")).await.context("could not connect to the database")
}

pub async fn migrate(pool: &PgPool) -> anyhow::Result<()> {
    apply(&MIGRATIONS, pool).await
}

/// Each change is applied whole or not at all. One that is there and not known here was made by a
/// newer program that has been taken back, and works with this one.
pub(crate) async fn apply(changes: &Migrator, pool: &PgPool) -> anyhow::Result<()> {
    let mut changes = Migrator::with_migrations(changes.iter().cloned().collect());
    changes.set_ignore_missing(true).run(pool).await.context("the database changes could not be applied")?;
    // The database charges none of them until they are read, and the daily work reads them as well.
    if let Err(e) = crate::billing::failures::read_earlier(pool).await {
        tracing::error!(error = %e, "the earlier payments that failed could not be read");
    }
    Ok(())
}

/// Lets the program's own user work in this database. On a developer's machine there is no such user.
pub async fn grant(pool: &PgPool) -> anyhow::Result<()> {
    let known: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM pg_roles WHERE rolname = 'harbor_app'").fetch_optional(pool).await?;
    if known.is_some() {
        grant_to(pool, "harbor_app").await?;
    }
    Ok(())
}

/// From here on this transaction waits at most ten seconds for what somebody else holds, and then
/// refuses. A request on AWS ends after half a minute, so without this nobody would hear why.
pub(crate) async fn not_long(tx: &mut sqlx::PgConnection) -> sqlx::Result<()> {
    sqlx::query("SET LOCAL lock_timeout = '10s'").execute(tx).await.map(drop)
}

/// The same for another user, such as the one that belongs to one team. The name comes from this program.
pub(crate) async fn grant_to(pool: &PgPool, user: &str) -> anyhow::Result<()> {
    sqlx::raw_sql(fixed(include_str!("grants.sql").replace("harbor_app", user))).execute(pool).await.context("the program's user could not be let in")?;
    Ok(())
}

/// The day it is at a club, by its own clock. Without one it is the earliest day at any club.
pub async fn today(db: &mut PgConnection, club: Option<Uuid>) -> sqlx::Result<NaiveDate> {
    sqlx::query_scalar("SELECT platform.today($1)").bind(club).fetch_one(db).await
}

/// The advisory lock that keeps two loads from one source apart.
pub fn lock_key(name: &str) -> i64 {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(name.as_bytes());
    i64::from_be_bytes([hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7]])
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
    fn no_change_can_stop_halfway() {
        for change in MIGRATIONS.iter() {
            assert!(!change.no_tx, "{} would run outside a transaction", change.description);
        }
    }
}
