//! How long ten thousand changes of memberships take.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Instant;

use billing_help::{World, month, world};
use chrono::{Days, NaiveDate, Utc};
use common::{actor, app, program};
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use sqlx::PgPool;
use uuid::Uuid;

const MANY: usize = 10_000;

async fn all(w: &World, ids: &[Uuid], change: Wanted) -> f64 {
    let ask = NewChange { on: None, reason: "They asked for it".into(), reason_id: None, waive: true, change };
    let began = Instant::now();
    for id in ids {
        let mut tx = w.pool.begin().await.unwrap();
        make_at(&mut tx, &actor(), *id, &ask, Utc::now()).await.unwrap();
        tx.commit().await.unwrap();
    }
    began.elapsed().as_secs_f64()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn ten_thousand_changes(pool: PgPool) {
    let began = Instant::now();
    let w = world(app(pool), &vec!["good"; MANY]).await;
    let import = began.elapsed().as_secs_f64();
    let (first, last) = month();
    w.let_days_go_back().await;
    let through = async |day: NaiveDate| {
        sqlx::query("UPDATE memberships.membership SET billed_through = $1").bind(day).execute(&w.pool).await.unwrap();
    };
    through(last).await;
    sqlx::query("INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at) VALUES (gen_random_uuid(), $1, $2, $3, 'done', '{}', $2, $2, $2)")
        .bind(w.club).bind(first).bind(last).execute(&w.pool).await.unwrap();
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM memberships.membership ORDER BY id").fetch_all(&w.pool).await.unwrap();
    let increase = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO memberships.price_increase (id, plan_id, club_id, effective_on, how, amount, own_prices, reason, state, made_by, committed_at)
         SELECT $1, plan_id, club_id, $2, 'by', 100, true, 'Costs', 'scheduling', '{}', now() FROM memberships.membership LIMIT 1",
    )
    .bind(increase)
    .bind(last + Days::new(60))
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO memberships.price_increase_item (increase_id, membership_id, effective_on, from_minor, to_minor, currency, state) SELECT $1, id, $2, 12900, 13000, 'USD', 'waiting' FROM memberships.membership")
        .bind(increase).bind(last + Days::new(60)).execute(&w.pool).await.unwrap();
    sqlx::raw_sql("ANALYZE").execute(&w.pool).await.unwrap();
    let began = Instant::now();
    assert!(harbor::memberships::increases::run(&program(&w.app).await, increase, None).await.unwrap());
    let raised = began.elapsed().as_secs_f64();
    let done: i64 = sqlx::query_scalar("SELECT count(*) FROM memberships.price_increase_item WHERE state = 'done'").fetch_one(&w.pool).await.unwrap();
    let today = harbor::billing::settings::today("America/New_York");
    let leave = all(&w, &ids, Wanted::Cancel { last_day: Some(today + Days::new(3)) }).await;
    let stay = all(&w, &ids, Wanted::Extend { ends_on: None }).await;
    through(first - Days::new(1)).await;
    let open = all(&w, &ids, Wanted::Cancel { last_day: Some(today + Days::new(3)) }).await;
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.missed_days").fetch_one(&w.pool).await.unwrap();
    // GitHub shows what a test says only when it fails.
    panic!(
        "MEASURED seconds for {MANY}: import {import:.1}, price increase {raised:.1} ({done} done), leaving {leave:.1}, staying {stay:.1}, leaving with open days {open:.1} ({kept} kept)"
    );
}
