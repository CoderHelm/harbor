//! The rules of the time zones, the same in this program and in its database. The program brings its own when they are newer.
//! When the database has newer ones, as after an update was taken back, the program goes by those.

use anyhow::Context;
use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use harbor_core::zone::{self, Zone};
use serde::Serialize;
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::audit;
use crate::db::{fixed, lock_key, one_moment};
use crate::error::{Error, Result};
use crate::schedule::lock_schedule;

/// The kind of the answer where a clock is not certain, and the name of the alarm about it.
pub const UNSURE: &str = "zone_rules";

#[derive(FromRow)]
struct Row {
    name: String,
    moments: Vec<i64>,
    offsets: Vec<i32>,
}

/// Brings the rules together. A club whose zone has other rules now gets them, what it saved for later is moved to the time
/// it was meant for, and what is counted from its days is counted again.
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
    let behind: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM platform.club c JOIN platform.zone z ON z.name = c.time_zone
         WHERE (c.zone_moments, c.zone_offsets, c.clock_release) IS DISTINCT FROM (z.moments, z.offsets, z.release) ORDER BY c.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    // One after the other, so that a club with many classes keeps no other one waiting. What is cut off here goes on the next time.
    for club in behind {
        set_clock(pool, club).await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct Behind {
    name: String,
    /// Empty while its saved times are from before Harbor had rules of its own.
    clock_release: Option<String>,
    release: String,
    moments: Vec<i64>,
    offsets: Vec<i32>,
    differs: bool,
}

/// Gives a club the rules its zone has now, with all it saved for later.
async fn set_clock(pool: &PgPool, club: Uuid) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    lock_schedule(&mut tx, club).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let b: Option<Behind> = sqlx::query_as(
        "SELECT c.time_zone AS name, c.clock_release, z.release, ARRAY(SELECT extract(epoch FROM m)::bigint FROM unnest(c.zone_moments) WITH ORDINALITY x(m, n) ORDER BY n) AS moments,
           c.zone_offsets AS offsets, (c.zone_moments, c.zone_offsets) IS DISTINCT FROM (z.moments, z.offsets) AS differs
         FROM platform.club c JOIN platform.zone z ON z.name = c.time_zone
         WHERE c.id = $1 AND (c.zone_moments, c.zone_offsets, c.clock_release) IS DISTINCT FROM (z.moments, z.offsets, z.release) FOR UPDATE OF c",
    )
    .bind(club)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(b) = b else { return Ok(()) };
    // Until Harbor had rules of its own, what the database knew was not what the program saved a class by.
    let (moments, offsets) = match &b.clock_release {
        Some(_) => (b.moments, b.offsets),
        None => Zone::of_club(&b.name).before(),
    };
    let (moved, stay): (i32, i32) = sqlx::query_as(
        "SELECT x.moved, x.stay FROM platform.club c JOIN platform.zone z ON z.name = c.time_zone
           CROSS JOIN LATERAL platform.mend_clock(c.id, ARRAY(SELECT to_timestamp(m) FROM unnest($2::bigint[]) WITH ORDINALITY x(m, n) ORDER BY n), $3, z.moments, z.offsets, z.release) x WHERE c.id = $1",
    )
    .bind(club)
    .bind(moments)
    .bind(offsets)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE platform.club c SET zone_moments = z.moments, zone_offsets = z.offsets, clock_release = z.release FROM platform.zone z WHERE c.id = $1 AND z.name = c.time_zone")
        .bind(club)
        .execute(&mut *tx)
        .await?;
    if b.differs {
        // The day a payment was taken here may be another one now.
        sqlx::query("SELECT billing.mend_banked($1)").bind(club).execute(&mut *tx).await?;
    }
    if moved + stay > 0 {
        let after = json!({ "release": b.release, "moved": moved, "stay": stay });
        audit(&mut tx, &json!({ "kind": "system", "name": "Harbor" }), "clock.put_right", ("club", club), None, None, Some(after))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    tx.commit().await?;
    Ok(())
}

/// A time that was saved for later when the rules of the club's time zone changed.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ClockMended {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    /// `session`, `hold`, `rental`, `away` or `sign_up`.
    pub kind: String,
    /// The id of that class, hold, request, absence or season.
    pub record_id: Uuid,
    /// Of the class, the closure, the room, the coach or the season.
    pub name: String,
    /// What it was planned for, on the club's own clock.
    pub at_local: String,
    /// What the clock would have shown if it had not been moved. While `stays` is true it shows this.
    pub without_local: String,
    /// It could not be moved, because something else is in its place. Move it by hand.
    pub stays: bool,
    /// It was moved, and its coach teaches somewhere else at that time. It needs another one.
    pub needs_coach: bool,
    pub made_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct ClocksMended {
    /// The newest 200. Those that somebody has to look at come first.
    pub items: Vec<ClockMended>,
    pub moved: i64,
    pub stay: i64,
}

/// What was put right when the rules of a time zone changed, in the last 90 days, and what still has to be moved by hand.
#[utoipa::path(get, path = "/v1/updates/clocks", operation_id = "listClocksMended", tag = "Updates", responses((status = 200, body = ClocksMended)))]
pub async fn mended(State(app): State<App>, caller: Caller) -> Result<Json<ClocksMended>> {
    crate::updates::staff_only(&caller)?;
    let clubs = caller.clubs("settings.manage")?;
    // One that somebody moved, called off or let begin since is no longer in the way.
    let rows = "WITH r AS (SELECT m.id, m.club_id, c.name AS club, m.kind, m.record_id,
          coalesce((SELECT i.name FROM bookings.instructor_away w JOIN bookings.instructor i ON i.id = w.instructor_id WHERE m.kind = 'away' AND w.id = m.record_id), m.name) AS name, to_char(m.at_local, 'YYYY-MM-DD\"T\"HH24:MI') AS at_local,
          to_char(platform.local(m.was_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS without_local, m.stays, m.made_at, m.was_at,
          m.no_coach AND EXISTS (SELECT 1 FROM bookings.session s WHERE s.id = m.record_id AND s.starts_at > now() AND s.state <> 'cancelled')
            AND NOT EXISTS (SELECT 1 FROM bookings.session_staff st WHERE st.session_id = m.record_id AND st.removed_at IS NULL AND st.role <> 'assistant') AS needs_coach
        FROM platform.clock_mended m JOIN platform.club c ON c.id = m.club_id
        WHERE m.made_at > now() - interval '90 days' AND ($1::uuid[] IS NULL OR m.club_id = ANY($1)) AND (NOT m.stays OR (m.was_at > now() AND CASE m.kind
            WHEN 'session' THEN EXISTS (SELECT 1 FROM bookings.session s WHERE s.id = m.record_id AND s.starts_at = m.was_at AND s.state <> 'cancelled')
            WHEN 'hold' THEN EXISTS (SELECT 1 FROM bookings.space_hold h WHERE h.id = m.record_id AND h.starts_at = m.was_at AND h.removed_at IS NULL)
            ELSE true END)))";
    let mut tx = one_moment(&app.pool).await?;
    let (moved, stay) = sqlx::query_as(fixed(format!("{rows} SELECT count(*) FILTER (WHERE NOT stays), count(*) FILTER (WHERE stays) FROM r")))
        .bind(&clubs)
        .fetch_one(&mut *tx)
        .await?;
    let items = sqlx::query_as(fixed(format!("{rows} SELECT * FROM r ORDER BY stays DESC, needs_coach DESC, made_at DESC, was_at, id LIMIT 200")))
        .bind(&clubs)
        .fetch_all(&mut *tx)
        .await?;
    Ok(Json(ClocksMended { items, moved, stay }))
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
