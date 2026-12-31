//! How long changes of many memberships take, step by step, with the statements that took longest.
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

async fn all(w: &World, ids: &[Uuid], change: Wanted) {
    let ask = NewChange { on: None, reason: "They asked for it".into(), reason_id: None, waive: true, change };
    for id in ids {
        let mut tx = w.pool.begin().await.unwrap();
        make_at(&mut tx, &actor(), *id, &ask, Utc::now()).await.unwrap();
        tx.commit().await.unwrap();
    }
}

async fn start(pool: &PgPool) -> Instant {
    sqlx::raw_sql("CHECKPOINT").execute(pool).await.unwrap();
    sqlx::raw_sql("SELECT pg_stat_statements_reset()").execute(pool).await.unwrap();
    Instant::now()
}

async fn stop(pool: &PgPool, step: &str, began: Instant) {
    let took = began.elapsed().as_secs_f64();
    let which = std::env::var("WHICH").unwrap();
    println!("STEP {which} {step} {took:.1}");
    let top: Vec<(i64, f64, String)> = sqlx::query_as(
        "SELECT calls, total_exec_time, left(regexp_replace(query, '\\s+', ' ', 'g'), 170) FROM pg_stat_statements
         WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) ORDER BY total_exec_time DESC LIMIT 14",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    for (calls, ms, query) in top {
        println!("TOP {which} {step} {:.1} s {calls} calls: {query}", ms / 1000.0);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_at_once(pool: PgPool) {
    sqlx::raw_sql("CREATE EXTENSION IF NOT EXISTS pg_stat_statements").execute(&pool).await.unwrap();
    let many: usize = std::env::var("MANY").unwrap().parse().unwrap();
    let began = start(&pool).await;
    let w = world(app(pool.clone()), &vec!["good"; many]).await;
    stop(&pool, &format!("import-{many}"), began).await;
    if std::env::var("ONLY_IMPORT").is_ok() {
        return;
    }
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
    let began = start(&pool).await;
    assert!(harbor::memberships::increases::run(&program(&w.app).await, increase, None).await.unwrap());
    stop(&pool, "increase", began).await;
    let today = harbor::billing::settings::today("America/New_York");
    let leave = || Wanted::Cancel { last_day: Some(today + Days::new(3)) };
    let began = start(&pool).await;
    all(&w, &ids, leave()).await;
    stop(&pool, "leaving", began).await;
    let began = start(&pool).await;
    all(&w, &ids, Wanted::Extend { ends_on: None }).await;
    stop(&pool, "staying", began).await;
    through(first - Days::new(1)).await;
    let began = start(&pool).await;
    all(&w, &ids, leave()).await;
    stop(&pool, "leaving-with-open-days", began).await;
}
