use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use super::attendance::key;
use super::numbers::ATTENDANCE;
use super::{NUMBERS, Number};
use crate::app::App;
use crate::error::Result;

/// The ways to split classes that are kept for all clubs together. There are few of each, however many clubs there are.
pub(super) const SPLIT: [&str; 2] = ["class", "hour"];

/// How far back sums are kept, in days. Older ones are counted when somebody asks.
const KEPT: i64 = 760;

/// After this many days a day is over at every club.
const OVER: i64 = 3;

/// Counts the days that are over at every club and have no sum yet or changed since, a month at a time, and one older day once more.
/// Answers how many sums that one had wrong, which should never be any.
pub async fn keep(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let today = now.date_naive();
    let again = once_more(now);
    let mut tx = app.pool.begin().await?;
    for sql in [
        "DELETE FROM platform.report_day WHERE on_date < $1",
        "DELETE FROM platform.report_day_split WHERE on_date < $1",
        "DELETE FROM platform.report_day_changed WHERE on_date < $1",
    ] {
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
        .bind(today - Duration::days(OVER))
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

/// The older day to count once more in this hour. Every day that is kept has its turn, and no other.
pub fn once_more(now: DateTime<Utc>) -> NaiveDate {
    now.date_naive() - Duration::days(OVER + now.timestamp() / 3600 % (KEPT - OVER + 1))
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
    // A sum is only wrong when nobody said that its day has changed.
    let changed: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.report_day_changed WHERE number = $1 AND on_date = ANY($2))")
        .bind(number.code)
        .bind(days)
        .fetch_one(&mut *tx)
        .await?;
    let sql = format!(
        "WITH counted AS ({}),
           now AS (SELECT d.day, c.id, coalesce(n.value, 0) AS value, coalesce(n.things, 0) AS things, coalesce(n.parts, '{{}}') AS parts
             FROM unnest($2::date[]) d (day) CROSS JOIN unnest($1::uuid[]) c (id) LEFT JOIN counted n ON n.day = d.day AND n.club_id = c.id),
           settled AS (DELETE FROM platform.report_day_changed WHERE number = $3 AND on_date = ANY($2)),
           put AS (INSERT INTO platform.report_day AS r (number, on_date, club_id, value, things, parts) SELECT $3, day, id, value, things, parts FROM now
             ON CONFLICT (number, on_date, club_id) DO UPDATE SET value = excluded.value, things = excluded.things, parts = excluded.parts
             WHERE (r.value, r.things, r.parts) <> (excluded.value, excluded.things, excluded.parts) RETURNING 1)
         SELECT count(*) FROM put",
        number.summed()
    );
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club").fetch_all(&mut *tx).await?;
    let mut other: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&clubs).bind(days).bind(number.code).fetch_one(&mut *tx).await?;
    if number.code == ATTENDANCE {
        for by in SPLIT {
            other += split(&mut tx, number, &clubs, days, by).await?;
        }
    }
    tx.commit().await?;
    Ok(if changed { 0 } else { other as usize })
}

/// The classes of all clubs together, for each class or hour of a day. Answers how many rows are other than before.
async fn split(tx: &mut PgConnection, number: &Number, clubs: &[Uuid], days: &[NaiveDate], by: &str) -> Result<i64> {
    let sql = format!(
        "WITH counted AS (SELECT x.day, {} AS key, sum(x.value)::bigint AS value, {} AS parts FROM ({}) x
             JOIN bookings.session s ON s.id = x.about JOIN platform.club c ON c.id = s.club_id GROUP BY 1, 2),
           gone AS (DELETE FROM platform.report_day_split r WHERE r.split = $3 AND r.on_date = ANY($2)
             AND NOT EXISTS (SELECT 1 FROM counted n WHERE n.day = r.on_date AND n.key = r.key) RETURNING 1),
           put AS (INSERT INTO platform.report_day_split AS r (split, on_date, key, value, parts) SELECT $3, day, key, value, parts FROM counted
             ON CONFLICT (split, on_date, key) DO UPDATE SET value = excluded.value, parts = excluded.parts
             WHERE (r.value, r.parts) <> (excluded.value, excluded.parts) RETURNING 1)
         SELECT (SELECT count(*) FROM gone) + (SELECT count(*) FROM put)",
        key(by).unwrap_or_default(),
        number.parts(),
        number.counted
    );
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(clubs).bind(days).bind(by).fetch_one(tx).await?)
}

/// Which of these days have a sum at each of these clubs that nothing has changed since. The others are counted from their source.
pub(super) async fn ready(db: &mut PgConnection, number: &Number, clubs: &[Uuid], days: &[NaiveDate]) -> Result<Vec<NaiveDate>> {
    Ok(sqlx::query_scalar(
        "SELECT on_date FROM platform.report_day WHERE number = $1 AND on_date = ANY($2) AND club_id = ANY($3)
           AND on_date NOT IN (SELECT on_date FROM platform.report_day_changed WHERE number = $1 AND on_date = ANY($2) AND (club_id IS NULL OR club_id = ANY($3)))
         GROUP BY on_date HAVING count(*) = cardinality($3)",
    )
    .bind(number.code)
    .bind(days)
    .bind(clubs)
    .fetch_all(db)
    .await?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn only_days_that_are_kept_are_counted_once_more() {
        let first = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let days: BTreeSet<i64> = (0..KEPT)
            .map(|hour| {
                let now = first + Duration::hours(hour);
                (now.date_naive() - once_more(now)).num_days()
            })
            .collect();
        assert_eq!(days, (OVER..=KEPT).collect());
    }
}
