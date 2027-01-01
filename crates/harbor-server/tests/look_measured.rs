//! How long the look at every day takes at a large club.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Instant;

use billing_help::{World, ago, month, world};
use common::{app, program};
use harbor::billing::missed::look_at_every_day;
use sqlx::PgPool;

const MANY: usize = 16_000;

async fn look(w: &World) -> (u64, f64) {
    let app = program(&w.app).await;
    let began = Instant::now();
    let found = look_at_every_day(&app, w.club).await.unwrap();
    (found, began.elapsed().as_secs_f64())
}

async fn page(w: &World) -> (usize, usize, f64) {
    let began = Instant::now();
    let page = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    (page["count"].as_u64().unwrap() as usize, page["not_known"].as_array().unwrap().len(), began.elapsed().as_secs_f64())
}

/// The list of clubs, which counts what is open at each.
async fn clubs(w: &World) -> (i64, f64) {
    let began = Instant::now();
    let page = w.get("/v1/billing/clubs/page").await;
    (page["rows"][0]["no_last_day"].as_i64().unwrap(), began.elapsed().as_secs_f64())
}

/// As the owner and past the locks, since this only makes up a large club.
async fn fill(w: &World, sql: &str) {
    let sql = format!("SET LOCAL session_replication_role = replica; {}", sql.replace("CLUB", &w.club.to_string()));
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    sqlx::raw_sql("ANALYZE").execute(&w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn sixteen_thousand_members(pool: PgPool) {
    let w = world(app(pool), &vec!["good"; MANY]).await;
    let (first, last) = month();
    let begin = ago(23);
    fill(&w, &format!(
        "UPDATE memberships.membership SET billed_through = '{last}', starts_on = least(starts_on, '{begin}'::date);
         UPDATE memberships.membership_price_line SET starts_on = least(starts_on, '{begin}'::date);
         UPDATE memberships.membership_person SET starts_on = least(starts_on, '{begin}'::date);
         INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of, there_until)
           SELECT gen_random_uuid(), m.id, g::date, (g + interval '1 month')::date - 1, 'harbor', 12900, m.club_id, '{{}}', true, '[]', CASE WHEN g = '{begin}'::timestamp THEN '{begin}'::date - 1 END FROM memberships.membership m, generate_series('{begin}'::timestamp, '{first}'::timestamp, '1 month') g;
         INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at)
           SELECT gen_random_uuid(), 'CLUB', g::date, (g + interval '1 month')::date - 1, 'done', '{{}}', g, g, g FROM generate_series('{begin}'::timestamp, '{first}'::timestamp, '1 month') g"
    )).await;
    let (clean, empty) = (look(&w).await, (page(&w).await, clubs(&w).await));
    let hole = ago(3);
    fill(
        &w,
        &format!(
            "DELETE FROM billing.billed_days WHERE first_day = '{hole}' AND membership_id IN (SELECT id FROM memberships.membership ORDER BY id LIMIT 160)"
        ),
    )
    .await;
    let (few, again) = (look(&w).await, look(&w).await);
    fill(&w, &format!("DELETE FROM billing.billed_days WHERE first_day = '{hole}'")).await;
    let (all, listed) = (look(&w).await, (page(&w).await, clubs(&w).await));
    // The first run comes months after the last day that another system billed, and its list is lost.
    let there = ago(5) - chrono::Days::new(1);
    fill(
        &w,
        &format!(
        "TRUNCATE billing.missed_days; DELETE FROM billing.billed_days WHERE first_day <> '{first}'; UPDATE billing.billed_days SET there_until = '{there}';
         DELETE FROM billing.run WHERE period_start <> '{first}'"
    ),
    )
    .await;
    let late = (look(&w).await, page(&w).await, clubs(&w).await, look(&w).await);
    fill(&w, "TRUNCATE billing.missed_days; DELETE FROM billing.billed_days; UPDATE memberships.membership SET billed_through = NULL").await;
    let unknown = (look(&w).await, page(&w).await, clubs(&w).await);
    // GitHub shows what a test says only when it fails.
    panic!(
        "MEASURED {MANY} members, 24 months (rows, seconds): nothing open {clean:?}, page {empty:?}; 160 holes {few:?}, again {again:?}; a hole for each {all:?}, page (count, not known, seconds) and list of clubs (not known, seconds) {listed:?}; five months never billed for each, the night, page, clubs and next night {late:?}; last billed day of nobody known {unknown:?}"
    );
}
