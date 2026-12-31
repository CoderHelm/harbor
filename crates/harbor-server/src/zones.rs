//! The rules of the time zones, the same in this program and in its database. The program brings its own when they are newer.
//! When the database has newer ones, as after an update was taken back, the program goes by those.

use anyhow::Context;
use harbor_core::zone::{self, Zone};
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::db::lock_key;
use crate::error::{Error, Result};

/// The kind of the answer where a clock is not certain, and the name of the alarm about it.
pub const UNSURE: &str = "zone_rules";

#[derive(FromRow)]
struct Row {
    name: String,
    moments: Vec<i64>,
    offsets: Vec<i32>,
}

/// Brings the rules together. A club whose zone has other rules now gets them, and what is counted from its days is counted again.
pub(crate) async fn settle(pool: &PgPool) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    // Another program may be doing the same, and an older database has no such table yet.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key("time zones")).execute(&mut *tx).await?;
    if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('platform.zone') IS NOT NULL").fetch_one(&mut *tx).await? {
        return Ok(());
    }
    newer(&mut tx).await?;
    let rules = zone::rules();
    let all: Vec<_> = rules.zones().map(|z| json!({ "name": z.name(), "moments": z.moments(), "offsets": z.offsets() })).collect();
    sqlx::query(
        "INSERT INTO platform.zone AS z (name, moments, offsets, release)
         SELECT r.name, ARRAY(SELECT to_timestamp(m::text::bigint) FROM jsonb_array_elements(r.moments) WITH ORDINALITY x(m, n) ORDER BY n),
           ARRAY(SELECT o::text::int FROM jsonb_array_elements(r.offsets) WITH ORDINALITY x(o, n) ORDER BY n), $2
         FROM jsonb_to_recordset($1) r(name text, moments jsonb, offsets jsonb)
         ON CONFLICT (name) DO UPDATE SET moments = excluded.moments, offsets = excluded.offsets, release = excluded.release
           WHERE (z.moments, z.offsets, z.release) IS DISTINCT FROM (excluded.moments, excluded.offsets, excluded.release)",
    )
    .bind(json!(all))
    .bind(rules.release())
    .execute(&mut *tx)
    .await?;
    let other: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE platform.club c SET zone_moments = z.moments, zone_offsets = z.offsets FROM platform.zone z
         WHERE z.name = c.time_zone AND (c.zone_moments, c.zone_offsets) IS DISTINCT FROM (z.moments, z.offsets) RETURNING c.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    // The day a payment was taken at these clubs may be another one now.
    sqlx::query("SELECT billing.mend_banked(c) FROM unnest($1::uuid[]) c").bind(other).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Reads the rules of the database when they are newer than those of the program.
async fn newer(db: &mut PgConnection) -> anyhow::Result<()> {
    let release: Option<String> = sqlx::query_scalar("SELECT max(release) FROM platform.zone").fetch_one(&mut *db).await?;
    let Some(release) = release.filter(|r| r.as_str() > zone::rules().release()) else { return Ok(()) };
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT z.name, ARRAY(SELECT extract(epoch FROM m)::bigint FROM unnest(z.moments) WITH ORDINALITY x(m, n) ORDER BY n) AS moments, z.offsets FROM platform.zone z WHERE z.release = $1",
    )
    .bind(&release)
    .fetch_all(db)
    .await?;
    zone::bring(&release, rows.into_iter().map(|r| (r.name, r.moments, r.offsets))).context("the time zones in the database")?;
    tracing::info!(release, "the database has newer time zones than this program, and they are used");
    Ok(())
}

/// The same for a new connection, which is made in any case. A database without the table is not Harbor's yet.
pub(crate) async fn take_newer(db: &mut PgConnection) {
    if let Err(e) = newer(db).await {
        let none = e.downcast_ref::<sqlx::Error>().and_then(|e| e.as_database_error()).and_then(|e| e.code()).is_some_and(|c| c == "42P01" || c == "3F000");
        if !none {
            tracing::error!(error = %e, "the time zones of the database could not be read");
        }
    }
}

#[derive(FromRow)]
struct Clock {
    club: String,
    #[sqlx(flatten)]
    row: Row,
    /// Whether the table says what stands at the club.
    same: bool,
}

/// The names of the clubs whose clock is not certain, because the program, the table and the club do not all say the same.
pub async fn unsure(db: &mut PgConnection) -> Result<Vec<String>> {
    which(db, None).await
}

/// Refuses what goes by the clock of a club while that is not certain. A day that begins an hour too early or too late is
/// a bill for the wrong day, so nothing is billed until it is.
pub async fn certain(db: &mut PgConnection, club: Uuid) -> Result<()> {
    let Some(name) = which(db, Some(club)).await?.pop() else { return Ok(()) };
    Err(Error::because(
        409,
        UNSURE,
        format!(
            "Harbor and its database do not agree on the clock at {name}, so nothing is billed there. Install the newest update. If there is none, open an issue."
        ),
    ))
}

async fn which(db: &mut PgConnection, club: Option<Uuid>) -> Result<Vec<String>> {
    newer(db).await?;
    let clocks: Vec<Clock> = sqlx::query_as(
        "SELECT c.name AS club, c.time_zone AS name, ARRAY(SELECT extract(epoch FROM m)::bigint FROM unnest(c.zone_moments) WITH ORDINALITY x(m, n) ORDER BY n) AS moments,
           c.zone_offsets AS offsets, EXISTS (SELECT 1 FROM platform.zone z WHERE z.name = c.time_zone AND z.moments = c.zone_moments AND z.offsets = c.zone_offsets) AS same
         FROM platform.club c WHERE CASE WHEN $1::uuid IS NULL THEN c.state <> 'closed' ELSE c.id = $1 END ORDER BY c.name",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    let ours = |r: &Row| r.name.parse::<Zone>().is_ok_and(|z| z.moments() == r.moments && z.offsets() == r.offsets);
    Ok(clocks.into_iter().filter(|c| !c.same || !ours(&c.row)).map(|c| c.club).collect())
}
