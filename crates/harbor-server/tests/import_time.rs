//! Where the time of an import of ten thousand memberships goes.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use billing_help::club;
use common::app;
use sqlx::PgPool;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_in_time(pool: PgPool) {
    sqlx::raw_sql("ALTER SYSTEM SET track_functions = 'all'").execute(&pool).await.unwrap();
    sqlx::raw_sql("SELECT pg_reload_conf()").execute(&pool).await.unwrap();
    let options = (*pool.connect_options()).clone();
    let beside = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect_with(options).await.unwrap();
    let mut out = String::new();
    for (name, many) in [("a", 2_500_usize), ("b", 5_000), ("c", 10_000)] {
        sqlx::raw_sql("SELECT pg_stat_reset()").execute(&pool).await.unwrap();
        let db = beside.clone();
        let looks = tokio::spawn(async move {
            let mut seen: HashMap<String, u32> = HashMap::new();
            loop {
                let now: Vec<String> = sqlx::query_scalar(
                    "SELECT state || ' ' || left(regexp_replace(query, '\\s+', ' ', 'g'), 150) FROM pg_stat_activity
                     WHERE datname = current_database() AND pid <> pg_backend_pid() AND state <> 'idle'",
                )
                .fetch_all(&db)
                .await
                .unwrap_or_default();
                for q in now {
                    *seen.entry(q).or_default() += 1;
                }
                if db.is_closed() {
                    return seen;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                if STOP.load(std::sync::atomic::Ordering::Relaxed) {
                    return seen;
                }
            }
        });
        let began = Instant::now();
        club(app(pool.clone()), name, &vec!["good"; many]).await;
        let took = began.elapsed().as_secs_f64();
        STOP.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut seen: Vec<_> = looks.await.unwrap().into_iter().collect();
        STOP.store(false, std::sync::atomic::Ordering::Relaxed);
        seen.sort_by_key(|s| std::cmp::Reverse(s.1));
        out += &format!("\nMEASURED {many}: {took:.1} s");
        for (q, n) in seen.iter().take(14) {
            out += &format!("\nMEASURED   {n} looks: {q}");
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let functions: Vec<(String, i64, f64)> = sqlx::query_as(
            "SELECT schemaname || '.' || funcname, calls, self_time FROM pg_stat_user_functions ORDER BY self_time DESC LIMIT 12",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        for (f, calls, ms) in functions {
            out += &format!("\nMEASURED   function {f}: {calls} calls, {ms:.0} ms");
        }
        let tables: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT schemaname || '.' || relname, coalesce(seq_scan, 0), coalesce(seq_tup_read, 0) FROM pg_stat_user_tables ORDER BY 3 DESC LIMIT 8",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        for (t, scans, rows) in tables {
            out += &format!("\nMEASURED   table {t}: read whole {scans} times, {rows} rows");
        }
    }
    panic!("{out}");
}

static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
