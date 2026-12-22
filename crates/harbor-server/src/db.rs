use anyhow::Context;
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

pub static MIGRATIONS: Migrator = sqlx::migrate!();

pub fn options(connections: u32) -> PgPoolOptions {
    // Long enough for a database that was asleep to wake.
    PgPoolOptions::new().max_connections(connections).acquire_timeout(std::time::Duration::from_secs(25))
}

pub async fn connect(options: PgConnectOptions, connections: u32) -> anyhow::Result<PgPool> {
    self::options(connections).connect_with(options.application_name("harbor")).await.context("could not connect to the database")
}

pub async fn migrate(pool: &PgPool) -> anyhow::Result<()> {
    MIGRATIONS.run(pool).await.context("the database changes could not be applied")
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
