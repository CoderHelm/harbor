//! The rules of the time zones, the same in this program and in its database. The program brings its own when they are newer.
//! When the database has newer ones, as after an update was taken back, the program goes by those.

use std::time::{Duration, Instant};

use anyhow::Context;
use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use harbor_core::zone::{self, Zone};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::db::{fixed, lock_key, one_moment};
use crate::error::{Error, Result};

/// The kind of the answer where a clock is not certain, and the name of the alarm about it.
pub const UNSURE: &str = "zone_rules";

/// So many are moved in one transaction at most, and so often in a row it may get nowhere.
const AT_ONCE: i32 = 200;
const TURNS: i32 = 40;
/// It begins with a few and takes twice as many while that is quick, because whoever books one of them waits as long as it takes.
const FIRST: i32 = 20;
const QUICK: Duration = Duration::from_millis(250);
/// After this it is taken back whole and tried with fewer.
const AT_MOST: &str = "SET LOCAL statement_timeout = '2s'";

#[derive(FromRow)]
struct Row {
    name: String,
    moments: Vec<i64>,
    offsets: Vec<i32>,
}

/// Brings the rules together. A club whose zone has other rules now gets them, and what is counted from its days is counted
/// again. What is planned ahead is then moved to the hour it was planned for, and what is not done in `time` is done by the regular work.
pub(crate) async fn settle(pool: &PgPool, time: Duration) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    // Another program may be doing the same, and an older database has no such tables yet.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key("time zones")).execute(&mut *tx).await?;
    if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('platform.zone_known') IS NOT NULL").fetch_one(&mut *tx).await? {
        return Ok(());
    }
    newer(&mut tx).await?;
    let rules = zone::rules();
    let row = |release: &str, name: &str, moments: &[i64], offsets: &[i32]| json!({ "release": release, "name": name, "moments": moments, "offsets": offsets });
    let all: Vec<_> = rules
        .zones()
        .flat_map(|z| {
            let (moments, offsets) = z.before();
            [row(rules.release(), z.name(), z.moments(), z.offsets()), row("", z.name(), &moments, &offsets)]
        })
        .collect();
    sqlx::query(
        "INSERT INTO platform.zone_known AS k (name, release, moments, offsets)
         SELECT r.name, r.release, ARRAY(SELECT to_timestamp(m::text::bigint) FROM jsonb_array_elements(r.moments) WITH ORDINALITY x(m, n) ORDER BY n),
           ARRAY(SELECT o::text::int FROM jsonb_array_elements(r.offsets) WITH ORDINALITY x(o, n) ORDER BY n)
         FROM jsonb_to_recordset($1) r(release text, name text, moments jsonb, offsets jsonb) ON CONFLICT (name, release) DO NOTHING",
    )
    .bind(json!(all))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO platform.zone AS z (name, moments, offsets, release) SELECT name, moments, offsets, release FROM platform.zone_known WHERE release = $1
         ON CONFLICT (name) DO UPDATE SET moments = excluded.moments, offsets = excluded.offsets, release = excluded.release
           WHERE (z.moments, z.offsets, z.release) IS DISTINCT FROM (excluded.moments, excluded.offsets, excluded.release)",
    )
    .bind(rules.release())
    .execute(&mut *tx)
    .await?;
    let behind: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM platform.club c JOIN platform.zone z ON z.name = c.time_zone
         WHERE (c.zone_moments, c.zone_offsets) IS DISTINCT FROM (z.moments, z.offsets) ORDER BY c.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for club in behind {
        let mut tx = pool.begin().await?;
        sqlx::query(
            "UPDATE platform.club c SET zone_moments = z.moments, zone_offsets = z.offsets FROM platform.zone z WHERE c.id = $1 AND z.name = c.time_zone",
        )
        .bind(club)
        .execute(&mut *tx)
        .await?;
        // The day a payment was taken here may be another one now.
        sqlx::query("SELECT billing.mend_banked($1)").bind(club).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    put_right(pool, Some(Instant::now() + time)).await?;
    Ok(())
}

/// Moves what was planned by other rules than those of today to the hour it was planned for, a few at a time, so that nobody at
/// the desk waits for it. What an older program plans after an update was taken back is found here as well. False when time ran short.
pub(crate) async fn put_right(pool: &PgPool, deadline: Option<Instant>) -> anyhow::Result<bool> {
    let listed: i64 = sqlx::query_scalar("SELECT platform.list_clocks((SELECT max(release) FROM platform.zone_known))").fetch_one(pool).await?;
    let (mut idle, mut portion) = (0, FIRST);
    if listed > 0 {
        tracing::info!(listed, "planned by other rules of a time zone, and moved to their hour now");
    }
    let mut more = listed > 0;
    while more {
        if deadline.is_some_and(|d| Instant::now() > d) {
            return Ok(false);
        }
        let began = Instant::now();
        let mut tx = pool.begin().await?;
        sqlx::query(AT_MOST).execute(&mut *tx).await?;
        let (picked, done): (i32, i32) = match sqlx::query_as("SELECT picked, done FROM platform.mend_clocks($1)").bind(portion).fetch_one(&mut *tx).await {
            Ok(both) => {
                tx.commit().await?;
                both
            }
            Err(e) if e.as_database_error().is_some_and(|d| d.code().as_deref() == Some("57014")) => {
                tx.rollback().await?;
                (portion, 0)
            }
            Err(e) => return Err(e.into()),
        };
        portion = if began.elapsed() < QUICK { (portion * 2).min(AT_ONCE) } else { (portion / 4).max(1) };
        idle = if done == 0 { idle + 1 } else { 0 };
        // Somebody holds what is left. The regular work comes back to it.
        more = picked > 0 && idle < TURNS;
    }
    // One line for each club, when nothing of it is left.
    sqlx::query(
        "WITH its AS (
           UPDATE platform.clock_mended m SET told = true WHERE NOT told AND NOT EXISTS (SELECT 1 FROM platform.clock_mended d WHERE d.club_id = m.club_id AND d.state = 'due')
           RETURNING club_id, release, state, copied)
         INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, after)
         SELECT gen_random_uuid(), '{\"kind\": \"system\", \"name\": \"Harbor\"}', 'clock.put_right', 'club', club_id,
           jsonb_build_object('release', max(release), 'moved', count(*) FILTER (WHERE state = 'moved'), 'stay', count(*) FILTER (WHERE state = 'stays'))
         FROM its WHERE NOT copied AND state IN ('moved', 'stays') GROUP BY club_id",
    )
    .execute(pool)
    .await?;
    Ok(true)
}

/// Whether a class of another system moved only because the rules of its time zone changed.
pub async fn only_the_clock(db: &mut PgConnection, session: Uuid, was: DateTime<Utc>, now: DateTime<Utc>) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.clock_mended WHERE copied AND kind = 'session' AND record_id = $1 AND state <> 'gone' AND was_at = $2 AND now_at = $3)",
    )
    .bind(session)
    .bind(was)
    .bind(now)
    .fetch_one(db)
    .await?)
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
    /// The coach who came off it.
    pub coach: Option<String>,
    /// What the coach teaches then, or what is in its place.
    #[schema(value_type = Option<StandsThere>)]
    pub other: Option<sqlx::types::Json<StandsThere>>,
    pub made_at: DateTime<Utc>,
}

/// What stands at the hour of a class or a closure. Only its club is named when that is one you do not look after.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct StandsThere {
    pub id: Option<Uuid>,
    pub name: Option<String>,
    pub club: String,
    /// When it begins, on the clock of its club.
    pub starts_local: String,
}

/// What the row `m` of `platform.clock_mended` met, as somebody of the clubs in `$1` may know it.
pub const STANDS_THERE: &str = "(SELECT jsonb_build_object('id', CASE WHEN k.seen THEN o.id END, 'name', CASE WHEN k.seen THEN o.name END, 'club', c.name,
      'starts_local', to_char(platform.local(o.at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI'))
    FROM (SELECT s.id, s.club_id, coalesce(s.title, a.name) AS name, s.starts_at AS at FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id WHERE s.id = m.other_id
      UNION ALL SELECT h.id, p.club_id, h.title, h.starts_at FROM bookings.space_hold h JOIN bookings.space p ON p.id = h.space_id WHERE h.id = m.other_id) o
    JOIN platform.club c ON c.id = o.club_id CROSS JOIN LATERAL (SELECT $1::uuid[] IS NULL OR o.club_id = ANY($1) AS seen) k)";

/// A club where some of what is planned still shows another hour than it was planned for.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ClockWaits {
    pub club_id: Uuid,
    pub club: String,
    /// How many are still to be moved. Harbor goes on with them by itself, the nearest days first.
    pub left: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ClocksMended {
    /// The clubs that are still being put right.
    pub waiting: Vec<ClockWaits>,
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
          coalesce((SELECT i.name FROM bookings.instructor_away w JOIN bookings.instructor i ON i.id = w.instructor_id WHERE m.kind = 'away' AND w.id = m.record_id), m.name) AS name,
          to_char(m.at_local, 'YYYY-MM-DD\"T\"HH24:MI') AS at_local, to_char(platform.local(m.was_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS without_local,
          m.state = 'stays' AS stays, m.made_at, m.was_at, m.coach_id, m.other_id,
          m.coach_id IS NOT NULL AND EXISTS (SELECT 1 FROM bookings.session s WHERE s.id = m.record_id AND s.starts_at > now() AND s.state <> 'cancelled')
            AND NOT EXISTS (SELECT 1 FROM bookings.session_staff st WHERE st.session_id = m.record_id AND st.removed_at IS NULL AND st.role <> 'assistant') AS needs_coach
        FROM platform.clock_mended m JOIN platform.club c ON c.id = m.club_id
        WHERE m.state IN ('moved', 'stays') AND NOT m.copied AND m.made_at > now() - interval '90 days' AND ($1::uuid[] IS NULL OR m.club_id = ANY($1))
          AND (m.state = 'moved' OR (m.was_at > now() AND CASE m.kind
            WHEN 'session' THEN EXISTS (SELECT 1 FROM bookings.session s WHERE s.id = m.record_id AND s.starts_at = m.was_at AND s.state <> 'cancelled')
            WHEN 'hold' THEN EXISTS (SELECT 1 FROM bookings.space_hold h WHERE h.id = m.record_id AND h.starts_at = m.was_at AND h.removed_at IS NULL)
            ELSE true END)))";
    let mut tx = one_moment(&app.pool).await?;
    let (moved, stay) = sqlx::query_as(fixed(format!("{rows} SELECT count(*) FILTER (WHERE NOT stays), count(*) FILTER (WHERE stays) FROM r")))
        .bind(&clubs)
        .fetch_one(&mut *tx)
        .await?;
    let items = sqlx::query_as(fixed(format!(
        "{rows} SELECT m.*, (SELECT name FROM bookings.instructor WHERE id = m.coach_id) AS coach, {STANDS_THERE} AS other
         FROM (SELECT * FROM r ORDER BY stays DESC, needs_coach DESC, made_at DESC, was_at, id LIMIT 200) m ORDER BY stays DESC, needs_coach DESC, made_at DESC, was_at, id"
    )))
        .bind(&clubs)
        .fetch_all(&mut *tx)
        .await?;
    let waiting = sqlx::query_as(
        "SELECT c.id AS club_id, c.name AS club, count(*) AS left FROM platform.clock_mended m JOIN platform.club c ON c.id = m.club_id
         WHERE m.state = 'due' AND NOT m.copied AND ($1::uuid[] IS NULL OR m.club_id = ANY($1)) GROUP BY c.id, c.name ORDER BY c.name, c.id",
    )
    .bind(&clubs)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Json(ClocksMended { waiting, items, moved, stay }))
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
    // The others still say that they go by the rules from before.
    crate::db::only_new_ones();
    tracing::info!(release, "the database has newer time zones than this program, and they are used");
    Ok(())
}

/// The same for a new connection, which is made in any case. A database without the table is not Harbor's yet.
pub(crate) async fn take_newer(db: &mut PgConnection) -> sqlx::Result<()> {
    if let Err(e) = newer(db).await {
        let none = e.downcast_ref::<sqlx::Error>().and_then(|e| e.as_database_error()).and_then(|e| e.code()).is_some_and(|c| c == "42P01" || c == "3F000");
        if !none {
            tracing::error!(error = %e, "the time zones of the database could not be read");
        }
    }
    say(db).await
}

/// Tells the database by which rules this connection works out what it saves. It writes that beside every planned hour.
async fn say(db: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('harbor.clock', $1, false)").bind(zone::rules().release()).execute(db).await.map(drop)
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
