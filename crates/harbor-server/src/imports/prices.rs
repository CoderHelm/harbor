//! A price from a file holds from the first day that Harbor has not billed. The days before keep the price they were billed
//! at, also when something else about them is worked out again later.

use std::collections::HashMap;

use chrono::NaiveDate;
use harbor_core::membership::KEPT;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

/// The last day that Harbor billed of each of these memberships and may still correct.
pub(super) async fn billed_to(db: &mut PgConnection, memberships: &[Uuid]) -> Result<HashMap<Uuid, NaiveDate>, sqlx::Error> {
    let all: Vec<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT membership_id, max(last_day) FROM billing.days_to_settle WHERE membership_id = ANY($1) GROUP BY membership_id")
            .bind(memberships)
            .fetch_all(db)
            .await?;
    Ok(all.into_iter().collect())
}

/// Comes before the rows of a file are written.
pub(super) async fn before(db: &mut PgConnection, file: &str, rows: &Value) -> Result<(), sqlx::Error> {
    match file {
        "memberships" => {
            let other: Vec<Uuid> = sqlx::query_scalar(
                "SELECT l.membership_id FROM jsonb_to_recordset($1) r(id uuid, amount bigint) JOIN memberships.membership_price_line l ON l.membership_id = r.id
                 WHERE l.reason = 'imported' AND l.amount_minor IS DISTINCT FROM r.amount",
            )
            .bind(rows)
            .fetch_all(&mut *db)
            .await?;
            keep(db, &other).await
        }
        "price_changes" => {
            let all: Vec<(Uuid, Uuid)> = sqlx::query_as(
                "SELECT id, membership_id FROM jsonb_to_recordset($1) r(id uuid, membership_id uuid)
                 UNION SELECT b.id, b.membership_id FROM jsonb_to_recordset($1) r(id uuid) JOIN memberships.brought_price b ON b.id = r.id",
            )
            .bind(rows)
            .fetch_all(&mut *db)
            .await?;
            let (ids, memberships): (Vec<Uuid>, Vec<Uuid>) = all.into_iter().unzip();
            give_way(db, &ids, &memberships).await
        }
        _ => Ok(()),
    }
}

/// These prices for a time are about to be written anew or taken away. Their billed days stay.
pub(crate) async fn give_way(db: &mut PgConnection, prices: &[Uuid], memberships: &[Uuid]) -> Result<(), sqlx::Error> {
    keep(db, memberships).await?;
    sqlx::query(
        "WITH gone AS (
           DELETE FROM memberships.brought_price p
           USING (SELECT b.id, (SELECT max(d.last_day) FROM billing.days_to_settle d WHERE d.membership_id = b.membership_id) AS last FROM memberships.brought_price b WHERE b.id = ANY($1)) x
           WHERE p.id = x.id AND p.ends_on IS NOT NULL AND p.starts_on <= x.last
           RETURNING p.membership_id, p.starts_on, least(p.ends_on, x.last) AS ends_on, p.amount_minor, p.reason)
         INSERT INTO memberships.brought_price (id, membership_id, starts_on, ends_on, amount_minor, reason)
         SELECT gen_random_uuid(), membership_id, starts_on, ends_on, amount_minor, reason FROM gone",
    )
    .bind(prices)
    .execute(db)
    .await?;
    Ok(())
}

/// Writes down the usual price of every day up to the last one that Harbor billed, where no price for a time says it already.
async fn keep(db: &mut PgConnection, memberships: &[Uuid]) -> Result<(), sqlx::Error> {
    if memberships.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "WITH billed AS (
           SELECT m.id, m.starts_on AS first, max(d.last_day) AS last FROM memberships.membership m JOIN billing.days_to_settle d ON d.membership_id = m.id
           WHERE m.id = ANY($1) GROUP BY m.id),
         usual AS (
           SELECT x.id, x.amount_minor, daterange(x.day, lead(x.day) OVER (PARTITION BY x.id ORDER BY x.day, x.dated, x.starts_on)) AS days
           FROM (SELECT b.id, l.amount_minor, false AS dated, l.starts_on, b.first AS day FROM billed b JOIN memberships.membership_price_line l ON l.membership_id = b.id AND l.reason = 'imported'
             UNION ALL SELECT b.id, p.amount_minor, true, p.starts_on, greatest(p.starts_on, b.first) FROM billed b JOIN memberships.brought_price p ON p.membership_id = b.id AND p.ends_on IS NULL) x)
         INSERT INTO memberships.brought_price (id, membership_id, starts_on, ends_on, amount_minor, reason)
         SELECT gen_random_uuid(), b.id, lower(r), upper(r) - 1, u.amount_minor, $2 FROM billed b JOIN usual u ON u.id = b.id
         CROSS JOIN LATERAL unnest(datemultirange(u.days * daterange(b.first, b.last, '[]'))
           - coalesce((SELECT range_agg(daterange(p.starts_on, p.ends_on, '[]')) FROM memberships.brought_price p WHERE p.membership_id = b.id AND p.ends_on IS NOT NULL), '{}')) r",
    )
    .bind(memberships)
    .bind(KEPT)
    .execute(db)
    .await?;
    Ok(())
}
