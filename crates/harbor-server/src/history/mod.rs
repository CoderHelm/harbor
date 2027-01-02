//! Who did what, to whom, when and why: every line as a sentence, found by asking.

mod apart;
pub mod ask;
pub mod reading;
pub mod refused;
pub mod words;

use anyhow::Context as _;
use sqlx::PgPool;

use crate::db::fixed;

/// What the log is searched by. Every change adds a line to it, so these are made while it goes on being written to, which
/// no step of an update can do.
const INDEXES: [(&str, &str); 5] = [
    ("audit_log_action", "(action, occurred_at DESC, id DESC)"),
    ("audit_log_actor", "(platform.as_id(actor->>'id'), occurred_at DESC, id DESC)"),
    ("audit_log_club_time", "(club_id, occurred_at DESC, id DESC) WHERE club_id IS NOT NULL"),
    ("audit_log_subject", "(subject_id, occurred_at DESC, id DESC)"),
    ("audit_log_part", "((after->>'part_of'), occurred_at DESC, id DESC) WHERE after->>'part_of' IS NOT NULL"),
];

/// Makes the indexes that are missing, and again one that was left unfinished.
pub(crate) async fn settle(pool: &PgPool) -> anyhow::Result<()> {
    // Its own connection, so that the wait ends with it.
    let mut db = pool.acquire().await?.detach();
    sqlx::query("SET lock_timeout = '1min'").execute(&mut db).await?;
    let there = "SELECT EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = to_regclass('platform.audit_log') AND attname = 'club_id')";
    if !sqlx::query_scalar::<_, bool>(there).fetch_one(&mut db).await? {
        return Ok(());
    }
    for (name, of) in INDEXES {
        let good: Option<bool> =
            sqlx::query_scalar("SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass('platform.' || $1)").bind(name).fetch_optional(&mut db).await?;
        if good == Some(true) {
            continue;
        }
        if good.is_some() {
            sqlx::raw_sql(fixed(format!("DROP INDEX CONCURRENTLY platform.{name}"))).execute(&mut db).await.with_context(|| name)?;
        }
        sqlx::raw_sql(fixed(format!("CREATE INDEX CONCURRENTLY {name} ON platform.audit_log {of}"))).execute(&mut db).await.with_context(|| name)?;
    }
    Ok(())
}
