use chrono::{DateTime, NaiveDate, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::app::App;
use crate::change::audit;
use crate::error::Result;

/// Counts who came once more for the last days and for one older day, a different one each hour. The bookings decide.
/// A count that was off is put right and stands in Activity, as it should never happen. Answers how many were off.
pub async fn mend(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let today = now.date_naive();
    let older = today - chrono::Duration::days(3 + now.timestamp() / 3600 % 400);
    // The day of a club can be the one before or after this one.
    let days: Vec<NaiveDate> = (-1..=2).map(|n| today - chrono::Duration::days(n)).chain([older]).collect();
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
