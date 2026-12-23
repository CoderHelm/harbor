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
    // An update that is taken back puts the program before it over a database that has already gone on.
    // Changes always work with the release before, so what that program does not know is left alone.
    let mut known = Migrator::with_migrations(MIGRATIONS.iter().cloned().collect());
    known.set_ignore_missing(true);
    known.run(pool).await.context("the database changes could not be applied")
}

/// Lets the program's own user work in this database. On a developer's machine there is no such user.
pub async fn grant(pool: &PgPool) -> anyhow::Result<()> {
    let known: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM pg_roles WHERE rolname = 'harbor_app'").fetch_optional(pool).await?;
    if known.is_some() {
        sqlx::raw_sql(include_str!("grants.sql")).execute(pool).await.context("the program's user could not be let in")?;
    }
    Ok(())
}

/// From here on this transaction waits at most ten seconds for what somebody else holds, and then
/// refuses. A request on AWS ends after half a minute, so without this nobody would hear why.
pub(crate) async fn not_long(tx: &mut sqlx::PgConnection) -> sqlx::Result<()> {
    sqlx::query("SET LOCAL lock_timeout = '10s'").execute(tx).await.map(drop)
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
