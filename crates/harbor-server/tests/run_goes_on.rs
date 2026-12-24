//! What becomes of a billing run when something goes wrong in the middle of it. The promises are in
//! docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Duration;

use axum::http::StatusCode;
use billing_help::{World, club, send, world};
use chrono::{Days, Months};
use common::app;
use harbor::app::{App, Job, Work};
use harbor::billing::{runs, stops};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Waits until somebody waits for a lock of this kind.
async fn until_one_waits(w: &World, kind: &str) {
    for _ in 0..1_200 {
        let waits = "SELECT EXISTS (SELECT 1 FROM pg_locks l JOIN pg_stat_activity a USING (pid) WHERE a.datname = current_database() AND NOT l.granted AND ($1 = 'any' OR l.locktype = $1))";
        if sqlx::query_scalar(waits).bind(kind).fetch_one(&w.pool).await.unwrap() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("nobody waited");
}

/// The club goes back to its other system while the work waits for exactly that.
async fn goes_back_during<T>(w: &World, work: impl Future<Output = T>) -> T {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&mut *tx)
        .await
        .unwrap();
    let back = async {
        until_one_waits(w, "advisory").await;
        tx.commit().await.unwrap();
    };
    tokio::join!(work, back).0
}

async fn bill(w: &World, run: Uuid) {
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
}

async fn seen(w: &World, run: Uuid) -> Value {
    w.get(&format!("/v1/billing/runs/{run}")).await
}

/// The state and the note of each payer, in order.
async fn items(w: &World, run: Uuid) -> Vec<(String, Option<String>)> {
    let sql = "SELECT i.state, i.note FROM billing.run_item i JOIN unnest($2::uuid[]) WITH ORDINALITY o(id, n) ON o.id = i.account_id WHERE i.run_id = $1 ORDER BY o.n";
    sqlx::query_as(sql).bind(run).bind(&w.accounts).fetch_all(&w.pool).await.unwrap()
}

async fn states(w: &World, run: Uuid) -> Vec<String> {
    items(w, run).await.into_iter().map(|i| i.0).collect()
}

async fn troubles(w: &World, run: Uuid) -> i64 {
    let sql = "SELECT count(*) FROM platform.outbox_event WHERE type = 'billing_run.trouble' AND subject_id = $1";
    sqlx::query_scalar(sql).bind(run).fetch_one(&w.pool).await.unwrap()
}

/// Everybody was billed and charged once.
async fn all_once(w: &World, run: Uuid) {
    let n = w.accounts.len() as i64;
    let r = seen(w, run).await;
    assert_eq!((r["state"].as_str(), r["failure"].as_str()), (Some("done"), None), "{:?}", items(w, run).await);
    assert_eq!(w.provider_took().await, PRICE * n);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, n);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, n);
    w.sound().await;
}

/// Makes the database refuse, or end the connection, whenever this payer gets a row in a table.
async fn breaks(w: &World, table: &str, payer: usize, what: &str) {
    let sql = format!(
        "CREATE SEQUENCE IF NOT EXISTS public.met;
         CREATE OR REPLACE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$ BEGIN IF NEW.account_id = '{}' THEN {what} END IF; RETURN NEW; END $$;
         CREATE OR REPLACE TRIGGER breaks BEFORE INSERT ON {table} FOR EACH ROW EXECUTE FUNCTION public.breaks();",
        w.accounts[payer]
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.pool).await.unwrap();
}

async fn mended(w: &World, table: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP TRIGGER breaks ON {table}"))).execute(&w.pool).await.unwrap();
}

async fn go_on(w: &World, run: Uuid) {
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": "resume" }), version).await;
    assert_eq!((r.status, r.body["failure"].as_str()), (StatusCode::OK, None), "{}", r.body);
}

/// A run that was cut off when one payer was billed and not charged yet.
async fn billed_and_not_charged(app: &App, name: &str) -> (World, Uuid) {
    for n in 1..40 {
        let w = club(app.clone(), &format!("{name}{n}x"), &["good"]).await;
        let run = w.started().await;
        assert!(stops::run(n, runs::bill(&crate::common::program(app).await, run, None)).await.is_none(), "the run ended before anybody was only billed");
        if states(&w, run).await == ["invoiced"] {
            return (w, run);
        }
    }
    panic!("nobody was only billed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn going_back_at_the_moment_of_a_bill_or_a_charge_is_a_no_and_no_error(pool: PgPool) {
    let app = app(pool);
    let w = club(app.clone(), "b", &["good"]).await;
    let run = w.started().await;
    goes_back_during(&w, bill(&w, run)).await;
    assert_eq!(states(&w, run).await, ["held"]);
    assert_eq!(seen(&w, run).await["state"], "done");
    assert_eq!((w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, w.provider_took().await), (0, 0));

    let (w, run) = billed_and_not_charged(&app, "c").await;
    goes_back_during(&w, bill(&w, run)).await;
    let all = items(&w, run).await;
    assert_eq!(all[0].0, "declined", "{all:?}");
    assert!(all[0].1.as_ref().is_some_and(|n| !n.is_empty()));
    assert_eq!(seen(&w, run).await["state"], "done");
    assert_eq!((w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, w.provider_took().await), (0, 0));
    // The bill stays, and whoever looks at the run sees it.
    assert_eq!(w.owes(0).await, PRICE);
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(check["listed"].as_array().unwrap().len(), 1, "{check}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_somebody_else_holds_does_not_stop_the_others(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    bill(&w, run).await;
    assert_eq!(states(&w, run).await, ["new", "paid", "paid"]);
    let r = seen(&w, run).await;
    assert_eq!(r["state"], "running");
    assert!(r["failure"].as_str().unwrap().starts_with("1 payer is not done yet."), "{}", r["failure"]);
    assert!(items(&w, run).await[0].1.is_some());
    tx.rollback().await.unwrap();
    bill(&w, run).await;
    all_once(&w, run).await;
    assert_eq!(troubles(&w, run).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_connection_in_the_middle_of_a_payer_charges_nobody_twice(pool: PgPool) {
    let app = app(pool);
    let cut = "IF nextval('public.met') = 1 THEN PERFORM pg_terminate_backend(pg_backend_pid()); PERFORM pg_sleep(1); END IF;";
    for table in ["billing.invoice", "billing.payment"] {
        let w = club(app.clone(), if table.ends_with("invoice") { "i" } else { "p" }, &["good", "good", "good"]).await;
        sqlx::raw_sql("DROP SEQUENCE IF EXISTS public.met").execute(&w.pool).await.unwrap();
        breaks(&w, table, 1, cut).await;
        let run = w.started().await;
        bill(&w, run).await;
        let all = items(&w, run).await;
        assert_eq!((all[0].0.as_str(), all[2].0.as_str()), ("paid", "paid"), "{all:?}");
        assert!(["new", "invoiced"].contains(&all[1].0.as_str()) && all[1].1.as_ref().is_some_and(|n| n.contains("connection")), "{all:?}");
        assert_eq!(seen(&w, run).await["state"], "running");
        bill(&w, run).await;
        mended(&w, table).await;
        all_once(&w, run).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_few_tries_a_person_is_told_and_one_payer_does_not_hold_up_the_month(pool: PgPool) {
    let app = app(pool);
    for (table, waits, left_out) in [("billing.invoice", "new", "held"), ("billing.payment", "invoiced", "declined")] {
        let w = club(app.clone(), if waits == "new" { "i" } else { "p" }, &["good", "good"]).await;
        breaks(&w, table, 0, "RAISE EXCEPTION 'broken';").await;
        let run = w.started().await;
        for n in 1..=5 {
            assert_eq!(seen(&w, run).await["state"], "running", "before try {n}");
            bill(&w, run).await;
            assert_eq!(states(&w, run).await, [waits, "paid"], "try {n}");
        }
        let r = seen(&w, run).await;
        assert_eq!(r["state"], "paused");
        assert!(r["failure"].as_str().unwrap().contains("tried 5 times, and 1 payer is not done yet"), "{}", r["failure"]);
        assert_eq!(troubles(&w, run).await, 1);
        bill(&w, run).await;
        assert_eq!(states(&w, run).await, [waits, "paid"], "nobody is billed while it is paused");

        // Somebody looked and went on, and it is the same again.
        go_on(&w, run).await;
        bill(&w, run).await;
        assert_eq!(states(&w, run).await, [left_out, "paid"]);
        let r = seen(&w, run).await;
        assert_eq!((r["state"].as_str(), r["failure"].as_str(), r["left_over"].as_i64()), (Some("done"), None, Some(1)), "{r}");
        assert_eq!(w.provider_took().await, PRICE);
        mended(&w, table).await;
        let billing = format!("/v1/billing?club_id={}", w.club);
        if left_out == "held" {
            // Their month stands where somebody sees it, with the reason, and is billed once from there.
            let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
            assert_eq!((&check["listed"][0]["reason"], check["listed"][0]["note"].is_string()), (&json!("not_billed"), true), "{check}");
            assert_eq!(w.get(&billing).await["left_out"], json!([{ "run_id": run, "month": billing_help::month().0, "payers": 1 }]));
            let rest = w.billed().await;
            assert_eq!(states(&w, rest).await[0], "paid");
            assert_eq!(w.get(&format!("/v1/billing/runs/{run}/check")).await["listed"], json!([]));
            assert_eq!(w.get(&billing).await["left_out"], json!([]));
            all_once(&w, rest).await;
            assert_eq!(seen(&w, w.billed().await).await["total_minor"], 0, "there is nothing left for a third run");
            all_once(&w, run).await;
        } else {
            // The bill is there, and it is charged once by the regular work.
            let club = harbor::billing::settings::club(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap();
            for _ in 0..2 {
                runs::held_back(&crate::common::program(&app).await, &club).await.unwrap();
            }
            all_once(&w, run).await;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_left_out_months_ago_can_still_be_billed_for_that_month(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    breaks(&w, "billing.invoice", 0, "RAISE EXCEPTION 'broken';").await;
    let run = w.started().await;
    for _ in 1..=5 {
        bill(&w, run).await;
    }
    go_on(&w, run).await;
    bill(&w, run).await;
    assert_eq!(states(&w, run).await, ["held"]);
    mended(&w, "billing.invoice").await;
    // Two months go by in which nobody looks.
    let then = billing_help::month().0 - Months::new(2);
    sqlx::query("UPDATE billing.run SET period_start = $2, period_end = $3 WHERE id = $1")
        .bind(run)
        .bind(then)
        .bind(then + Months::new(1) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(then - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();

    let billing = format!("/v1/billing?club_id={}", w.club);
    let preview = |month| json!({ "club_id": w.club, "month": month, "compare": false });
    assert_eq!(w.get(&billing).await["left_out"], json!([{ "run_id": run, "month": then, "payers": 1 }]));
    assert_eq!(w.ask("POST", "/v1/billing/runs", preview(then - Months::new(1))).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let rest = w.looked_at(then, false).await;
    w.say_start(rest).await;
    bill(&w, rest).await;
    all_once(&w, rest).await;
    assert_eq!(w.get(&billing).await["left_out"], json!([]));
    assert_eq!(w.ask("POST", "/v1/billing/runs", preview(then)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// A server that does its own work.
fn server(app: &App) -> App {
    App { work: Work::Here, ..app.clone() }
}

async fn ends(w: &World, run: Uuid) {
    for _ in 0..1_200 {
        if seen(w, run).await["state"] != "running" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nobody went on with the run: {:?}", items(w, run).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_regular_work_goes_on_where_a_server_died(pool: PgPool) {
    let app = app(pool);
    for n in [1, 4, 6] {
        let w = club(app.clone(), &format!("d{n}x"), &["good", "good", "good"]).await;
        let run = w.started().await;
        assert!(stops::run(n, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none(), "stop {n}");
        // Two servers look at the same moment.
        let (a, b) = (server(&app), server(&app));
        let (a, b) = tokio::join!(async { crate::common::program(&a).await.run(Job::Follow, None).await }, async {
            crate::common::program(&b).await.run(Job::Follow, None).await
        });
        a.unwrap();
        b.unwrap();
        ends_or_asks(&w, run).await;
        all_once(&w, run).await;
    }
}

/// A charge that was saved and not asked for is asked about only after ten minutes.
async fn ends_or_asks(w: &World, run: Uuid) {
    tokio::time::sleep(Duration::from_secs(1)).await;
    for _ in 0..600 {
        let open = states(w, run).await;
        if !open.iter().any(|s| s == "new" || s == "invoiced") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 minutes' WHERE club_id = $1 AND state = 'sent'")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    crate::common::program(&server(&w.app)).await.run(Job::Follow, None).await.unwrap();
    ends(w, run).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_worker_is_at_a_run(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let others = async {
        until_one_waits(&w, "any").await;
        // Neither a second worker nor the regular work of another server begins a try of its own.
        bill(&w, run).await;
        runs::carry_on(&server(&w.app)).await.unwrap();
        let tries: i32 = sqlx::query_scalar("SELECT tries FROM billing.run_work WHERE run_id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
        tx.rollback().await.unwrap();
        tries
    };
    let ((), tries) = tokio::join!(bill(&w, run), others);
    assert_eq!(tries, 1);
    // The first may have given up on the payer just before they were free.
    bill(&w, run).await;
    all_once(&w, run).await;
}

/// The connections that hold the lock of a run.
async fn holders(w: &World) -> Vec<i32> {
    let sql = "SELECT a.pid FROM pg_locks l JOIN pg_stat_activity a USING (pid) WHERE a.datname = current_database() AND l.locktype = 'advisory' AND l.mode = 'ExclusiveLock' AND l.granted";
    sqlx::query_scalar(sql).fetch_all(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_is_free_as_soon_as_its_worker_is_done(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let run = w.started().await;
    let mut held = 0;
    for _ in 0..40 {
        bill(&w, run).await;
        held += holders(&w).await.len();
    }
    assert_eq!(held, 0);
    all_once(&w, run).await;
}

/// Nothing is said on the connection that holds the lock while a payer is waited for. The database closes quiet
/// connections of a team, here after a second.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_is_quiet_for_long_keeps_its_lock(pool: PgPool) {
    let quiet = pool.connect_options().as_ref().clone().options([("idle_session_timeout", "1s")]);
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(8).connect_with(quiet).await.unwrap();
    let w = world(app(pool), &["good", "good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let others = async {
        until_one_waits(&w, "any").await;
        let before = holders(&w).await;
        assert_eq!(before.len(), 1);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(holders(&w).await, before, "the lock was lost");
        assert!(seen(&w, run).await["failure"].is_null());
        tx.rollback().await.unwrap();
    };
    tokio::join!(bill(&w, run), others);
    all_once(&w, run).await;
    let tries: i32 = sqlx::query_scalar("SELECT tries FROM billing.run_work WHERE run_id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    assert_eq!((tries, troubles(&w, run).await), (1, 0));
}

/// Then two workers are at the run for a moment, and each payer is still held by one of them at a time.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_worker_takes_over_when_the_lock_is_lost_and_nobody_is_charged_twice(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let others = async {
        until_one_waits(&w, "any").await;
        let first = holders(&w).await;
        assert_eq!(first.len(), 1);
        sqlx::query("SELECT pg_terminate_backend($1)").bind(first[0]).execute(&w.pool).await.unwrap();
        let free = async {
            for _ in 0..400 {
                if holders(&w).await.iter().any(|pid| *pid != first[0]) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let second = holders(&w).await;
            assert!(second.len() == 1 && second != first, "nobody took the run over: {second:?}");
            tokio::time::sleep(Duration::from_millis(500)).await;
            tx.rollback().await.unwrap();
        };
        tokio::join!(bill(&w, run), free);
    };
    tokio::join!(bill(&w, run), others);
    bill(&w, run).await;
    all_once(&w, run).await;
    assert_eq!(troubles(&w, run).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_stops_the_server_each_time_waits_for_a_person(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let run = w.started().await;
    for _ in 0..5 {
        assert!(stops::run(1, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none());
    }
    assert_eq!(seen(&w, run).await["state"], "running");
    bill(&w, run).await;
    let r = seen(&w, run).await;
    assert_eq!(r["state"], "paused");
    assert!(r["failure"].as_str().unwrap().contains("Harbor itself stopped"), "{}", r["failure"]);
    assert_eq!((troubles(&w, run).await, w.provider_took().await), (1, 0));
    go_on(&w, run).await;
    bill(&w, run).await;
    all_once(&w, run).await;
}
