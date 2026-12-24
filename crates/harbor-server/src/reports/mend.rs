use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{NUMBERS, Number};
use crate::app::App;
use crate::change::audit;
use crate::error::Result;

/// Counts who came once more for the last days and for one older day, a different one each hour. The bookings decide.
/// A count that was off is put right and stands in Activity, as it should never happen. Answers how many were off.
pub async fn mend(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let today = now.date_naive();
    let older = today - Duration::days(3 + now.timestamp() / 3600 % 400);
    // The day of a club can be the one before or after this one.
    let days: Vec<NaiveDate> = (-1..=2).map(|n| today - Duration::days(n)).chain([older]).collect();
    let off: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT s.id FROM bookings.session s LEFT JOIN LATERAL (SELECT count(*) FILTER (WHERE state = 'attended') AS came, count(*) FILTER (WHERE state = 'no_show') AS missed,
           count(*) FILTER (WHERE state = 'cancelled' AND late) AS late FROM bookings.booking WHERE session_id = s.id) b ON true
         WHERE s.club_id IN (SELECT id FROM platform.club) AND s.on_date = ANY($1) AND (s.came, s.missed, s.cancelled_late) <> (b.came, b.missed, b.late) ORDER BY s.id",
    )
    .bind(days)
    .fetch_all(&app.pool)
    .await?;
    let mut mended = 0;
    for (id,) in off {
        let mut tx = app.pool.begin().await?;
        // Whoever changes a booking changes its session too, so with the session held nobody is halfway through.
        let was: (i32, i32, i32) =
            sqlx::query_as("SELECT came, missed, cancelled_late FROM bookings.session WHERE id = $1 FOR UPDATE").bind(id).fetch_one(&mut *tx).await?;
        let is: (i32, i32, i32) = sqlx::query_as(
            "SELECT (count(*) FILTER (WHERE state = 'attended'))::int, (count(*) FILTER (WHERE state = 'no_show'))::int, (count(*) FILTER (WHERE state = 'cancelled' AND late))::int
             FROM bookings.booking WHERE session_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if was == is {
            continue;
        }
        sqlx::query("UPDATE bookings.session SET came = $2, missed = $3, cancelled_late = $4 WHERE id = $1")
            .bind(id)
            .bind(is.0)
            .bind(is.1)
            .bind(is.2)
            .execute(&mut *tx)
            .await?;
        let say = |(came, missed, late): (i32, i32, i32)| Some(json!({ "came": came, "no_shows": missed, "late_cancellations": late }));
        audit(&mut tx, &json!({ "kind": "clock", "name": "Harbor" }), "session.counted_again", ("session", id), None, say(was), say(is)).await?;
        tx.commit().await?;
        tracing::error!(session = %id, "who came was counted wrong, and is right again");
        mended += 1;
    }
    Ok(mended)
}

/// How far back sums are kept, in days. Older ones are counted when somebody asks.
const KEPT: i64 = 760;

/// Counts the days that are over at every club and have no sum yet or changed since, a month at a time, and one older day once more.
/// Answers how many sums that one had wrong, which should never be any.
pub async fn keep(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let today = now.date_naive();
    let again = today - Duration::days(3 + now.timestamp() / 3600 % KEPT);
    let mut tx = app.pool.begin().await?;
    for sql in ["DELETE FROM platform.report_day WHERE on_date < $1", "DELETE FROM platform.report_day_changed WHERE on_date < $1"] {
        sqlx::query(sql).bind(today - Duration::days(KEPT)).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    let mut wrong = 0;
    for number in &NUMBERS {
        let missing: Vec<NaiveDate> = sqlx::query_scalar(
            "SELECT d::date FROM generate_series($2::date, $3::date, interval '1 day') d
             WHERE (SELECT count(*) FROM platform.report_day WHERE number = $1 AND on_date = d::date) < (SELECT count(*) FROM platform.club)
               OR EXISTS (SELECT 1 FROM platform.report_day_changed WHERE number = $1 AND on_date = d::date) ORDER BY 1",
        )
        .bind(number.code)
        .bind(today - Duration::days(KEPT))
        .bind(today - Duration::days(3))
        .fetch_all(&app.pool)
        .await?;
        for month in missing.chunk_by(|a, b| (a.year(), a.month()) == (b.year(), b.month())) {
            write(app, number, month).await?;
        }
        if !missing.contains(&again) {
            wrong += write(app, number, &[again]).await?;
        }
    }
    if wrong > 0 {
        tracing::error!(day = %again, wrong, "sums of a report were wrong, and are right again");
    }
    Ok(wrong)
}

/// Writes the sums of some days in one month. Answers how many were there and said something else.
async fn write(app: &App, number: &Number, days: &[NaiveDate]) -> Result<usize> {
    let mut tx = app.pool.begin().await?;
    // Nobody at a desk waits long for this. What is changing just now is counted the next time.
    sqlx::query("SET LOCAL lock_timeout = '500ms'").execute(&mut *tx).await?;
    match sqlx::query("SELECT pg_advisory_xact_lock(platform.report_lock($1))").bind(days[0]).execute(&mut *tx).await {
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("55P03") => return Ok(0),
        done => done?,
    };
    let sql = format!(
        "WITH counted AS (SELECT day, club_id, sum(value)::bigint AS value, count(*) AS things FROM ({}) x GROUP BY 1, 2),
           now AS (SELECT d.day, c.id, coalesce(n.value, 0) AS value, coalesce(n.things, 0) AS things FROM unnest($2::date[]) d (day) CROSS JOIN unnest($1::uuid[]) c (id)
             LEFT JOIN counted n ON n.day = d.day AND n.club_id = c.id),
           was AS (SELECT count(*) AS wrong FROM now n JOIN platform.report_day r ON r.number = $3 AND r.on_date = n.day AND r.club_id = n.id
             WHERE (r.value, r.things) <> (n.value, n.things)
               AND NOT EXISTS (SELECT 1 FROM platform.report_day_changed c WHERE c.number = $3 AND c.on_date = n.day)),
           settled AS (DELETE FROM platform.report_day_changed WHERE number = $3 AND on_date = ANY($2)),
           put AS (INSERT INTO platform.report_day AS r (number, on_date, club_id, value, things) SELECT $3, day, id, value, things FROM now
             ON CONFLICT (number, on_date, club_id) DO UPDATE SET value = excluded.value, things = excluded.things
             WHERE (r.value, r.things) <> (excluded.value, excluded.things))
         SELECT wrong FROM was",
        number.counted
    );
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club").fetch_all(&mut *tx).await?;
    let wrong: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&clubs).bind(days).bind(number.code).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(wrong as usize)
}
