//! The monthly run that starts by itself. The promises are in docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, change, club, membership, month, send, world};
use chrono::{Duration, Months, NaiveDate, Utc};
use common::{app, program, with_key};
use harbor::app::Job;
use harbor::billing::{by_itself, runs, stops};
use harbor_core::membership::What;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn path(w: &World) -> String {
    format!("/v1/clubs/{}/billing/by-itself", w.club)
}

async fn about(w: &World) -> Value {
    w.get(&path(w)).await
}

/// A person says that Harbor bills this club by itself.
async fn on(w: &World) {
    let r = send(&w.desk, "PUT", &path(w), json!({ "bills": true }), Some(0)).await;
    assert_eq!((r.status, &r.body["bills"], &r.body["day"], &r.body["hour"]), (StatusCode::OK, &json!(true), &json!(1), &json!(6)), "{}", r.body);
}

/// This month is billed at this moment.
async fn due(w: &World, ago: Duration) {
    due_for(w, month().0, ago).await;
}

async fn due_for(w: &World, month: NaiveDate, ago: Duration) {
    sqlx::query("UPDATE billing.by_itself SET month = $2, once_at = $3 WHERE club_id = $1")
        .bind(w.club)
        .bind(month)
        .bind(Utc::now() - ago)
        .execute(&w.pool)
        .await
        .unwrap();
}

async fn on_and_due(w: &World) {
    on(w).await;
    due(w, Duration::minutes(1)).await;
}

/// The regular work, and every job it starts, until nothing is left to do.
async fn work(w: &World) {
    let app = program(&w.app).await;
    for _ in 0..12 {
        by_itself::look(&app).await.unwrap();
        let sql = "SELECT id, state FROM billing.run WHERE club_id = $1 AND state IN ('previewing', 'running')";
        let open: Vec<(Uuid, String)> = sqlx::query_as(sql).bind(w.club).fetch_all(&w.pool).await.unwrap();
        if open.is_empty() {
            return;
        }
        for (id, state) in open {
            app.run(if state == "running" { Job::Bill(id) } else { Job::Preview(id) }, None).await.unwrap();
        }
    }
    panic!("it never came to an end: {:?}", all(w).await);
}

/// Every run of the club, the first one first.
async fn all(w: &World) -> Vec<Value> {
    let mut all: Vec<Value> = w.get(&format!("/v1/billing/runs?club_id={}", w.club)).await.as_array().unwrap().clone();
    all.reverse();
    all
}

async fn events(w: &World, kind: &'static str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM platform.outbox_event e WHERE e.type = $1 AND e.subject_id IN (SELECT id FROM billing.run WHERE club_id = $2)")
        .bind(kind)
        .bind(w.club)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// Everybody was billed and charged for this month once, by one run.
async fn all_once(w: &World) {
    let n = w.accounts.len() as i64;
    assert_eq!(w.provider_took().await, PRICE * n);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, n);
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND started_at IS NOT NULL").await, 1);
    assert_eq!(w.text("SELECT state FROM billing.run WHERE club_id = $1 AND started_at IS NOT NULL").await, ["done"]);
    w.sound().await;
}

async fn nobody_billed(w: &World) {
    assert_eq!((w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, w.provider_took().await), (0, 0));
}

/// The next day, for the look at whoever was set aside.
async fn a_day_later(w: &World) {
    sqlx::query("UPDATE billing.run SET finished_at = finished_at - interval '1 day' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.by_itself SET hour = 0, looked_at = now() - interval '1 day' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
}

async fn price(w: &World, n: usize, minor: i64) {
    sqlx::query("UPDATE memberships.membership_price_line SET amount_minor = $2 WHERE membership_id = $1")
        .bind(membership(w, n).await)
        .bind(minor)
        .execute(&w.pool)
        .await
        .unwrap();
}

async fn sql(w: &World, text: &'static str) {
    sqlx::raw_sql(text).execute(&w.pool).await.unwrap();
}

/// The first member pays another price from this month on.
async fn new_price(w: &World, amount_minor: i64) {
    let plan_id = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(w, 0).await).fetch_one(&w.pool).await.unwrap();
    let what = What::Price { plan_id, amount_minor, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(w, 0, month().0, what).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_month_is_billed_without_anybody(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    assert_eq!((&about(&w).await["bills"], about(&w).await["version"].as_i64()), (&Value::Null, Some(0)), "nobody has decided");
    work(&w).await;
    assert_eq!(all(&w).await.len(), 0, "without a decision nothing starts");
    on(&w).await;
    work(&w).await;
    due(&w, Duration::minutes(1)).await;
    work(&w).await;
    all_once(&w).await;

    let run = &all(&w).await[0];
    assert_eq!((run["by_itself"].as_bool(), run["started_by"].as_str()), (Some(true), Some("Harbor")), "{run}");
    let decided = about(&w).await["decided_by"].clone();
    assert!(decided.is_string() && run["decided_by"] == decided, "{run}");
    assert_eq!(about(&w).await["month"], json!(month().0 + Months::new(1)));
    let said = w.text("SELECT action FROM platform.audit_log WHERE subject_id = $1 AND action LIKE 'billing_by_itself%'").await;
    assert_eq!(said, ["billing_by_itself.on"]);
    assert_eq!((events(&w, "billing_run.stopped").await, events(&w, "billing_run.far_below").await, events(&w, "billing_run.waits").await), (0, 0, 0));
    assert_eq!(harbor::watch::overdue(&program(&w.app).await).await.unwrap(), []);
    // An event names nobody.
    assert_eq!(
        w.number("SELECT count(*) FROM platform.outbox_event e WHERE to_jsonb(e)::text LIKE '%decided_by%' AND e.subject_id IN (SELECT id FROM billing.run WHERE club_id = $1)")
            .await,
        0
    );
    work(&w).await;
    all_once(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_can_be_looked_at_before_and_is_worked_out_again_at_its_hour(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    due(&w, -Duration::days(5)).await;
    work(&w).await;
    assert_eq!(all(&w).await.len(), 0, "it is too early");
    due(&w, -Duration::days(2)).await;
    work(&w).await;
    work(&w).await;
    let early = all(&w).await;
    assert_eq!((early.len(), early[0]["state"].as_str(), early[0]["total_minor"].as_i64()), (1, Some("ready"), Some(PRICE * 2)));
    nobody_billed(&w).await;

    price(&w, 0, PRICE + 100).await;
    due(&w, Duration::zero()).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 2 + 100, "what changed since is in it");
    assert_eq!(w.text("SELECT state FROM billing.run WHERE club_id = $1 ORDER BY created_at, id").await, ["dropped", "done"]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_jobs_in_the_same_second_make_one_run(pool: PgPool) {
    let app = app(pool);
    for name in ["a", "b", "c", "d"] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        on_and_due(&w).await;
        let p = program(&app).await;
        let (one, two) = tokio::join!(by_itself::look(&p), by_itself::look(&p));
        one.unwrap();
        two.unwrap();
        let run: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.run WHERE club_id = $1").bind(w.club).fetch_all(&w.pool).await.unwrap();
        assert_eq!(run.len(), 1);
        let (one, two) = tokio::join!(p.run(Job::Preview(run[0]), None), p.run(Job::Preview(run[0]), None));
        one.unwrap();
        two.unwrap();
        let (one, two) = tokio::join!(work(&w), work(&w));
        assert_eq!((one, two), ((), ()));
        all_once(&w).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_refuses_a_second_start_for_a_month(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    on_and_due(&w).await;
    work(&w).await;
    let again = sqlx::query(
        "INSERT INTO billing.run (id, club_id, kind, period_start, period_end, state, created_by, by_itself, started_at, started_by) SELECT gen_random_uuid(), club_id, kind, period_start, period_end, 'running', created_by, true, now(), created_by FROM billing.run WHERE club_id = $1 AND state = 'done'",
    )
    .bind(w.club)
    .execute(&w.pool)
    .await
    .unwrap_err();
    assert_eq!(again.as_database_error().and_then(|e| e.constraint()), Some("run_by_itself"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_harbor_was_down_over_the_hour_it_catches_up(pool: PgPool) {
    let app = app(pool);
    let w = club(app.clone(), "a", &["good", "good"]).await;
    on(&w).await;
    due(&w, Duration::hours(9)).await;
    work(&w).await;
    all_once(&w).await;

    // Down for more than a month. The run of this month bills it, and there is no second one beside it.
    let w = club(app, "b", &["good", "good"]).await;
    on(&w).await;
    due_for(&w, month().0 - Months::new(2), Duration::days(60)).await;
    work(&w).await;
    let now = about(&w).await;
    assert!(now["month"].as_str().unwrap().parse::<NaiveDate>().unwrap() >= month().0, "{now}");
    if now["month"] == json!(month().0 + Months::new(1)) {
        all_once(&w).await;
    } else {
        // It is early on the first of the month.
        nobody_billed(&w).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn while_the_clock_of_a_club_is_not_certain_it_waits_and_then_bills(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    harbor::db::migrate(&w.pool).await.unwrap();
    on_and_due(&w).await;
    sql(&w, "UPDATE platform.zone SET offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n)").await;
    work(&w).await;
    assert_eq!(all(&w).await.len(), 0);
    nobody_billed(&w).await;
    let told = harbor::watch::overdue(&program(&w.app).await).await.unwrap();
    assert!(told.iter().any(|(what, _)| *what == harbor::zones::UNSURE), "{told:?}");

    harbor::db::migrate(&w.pool).await.unwrap();
    work(&w).await;
    all_once(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn killed_at_any_step_it_bills_everybody_once(pool: PgPool) {
    // It ends after about thirty rounds. Should it ever go on, it fails here and does not hold up every other test.
    tokio::time::timeout(std::time::Duration::from_secs(600), killed_at_any_step(app(pool))).await.expect("it goes on without an end");
}

async fn killed_at_any_step(app: harbor::app::App) {
    let mut steps = 0;
    for n in 1.. {
        let w = club(app.clone(), &format!("k{n}x"), &["good", "good"]).await;
        on_and_due(&w).await;
        let ended = stops::run(n, work(&w)).await.is_some();
        work(&w).await;
        all_once(&w).await;
        if ended {
            break;
        }
        steps += 1;
        // Each look goes through every club, so a finished one would add places to stop at.
        sqlx::query("DELETE FROM billing.by_itself WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    }
    assert!(steps > 15, "it was killed at only {steps} places");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_who_starts_it_at_the_same_second_does_not_bill_twice(pool: PgPool) {
    let app = app(pool);
    for name in ["a", "b", "c", "d"] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        on(&w).await;
        due(&w, -Duration::days(1)).await;
        work(&w).await;
        let run = all(&w).await[0].clone();
        due(&w, Duration::zero()).await;
        let start = format!("/v1/billing/runs/{}", run["id"].as_str().unwrap());
        let (said, _) = tokio::join!(send(&w.desk, "POST", &start, json!({ "action": "start" }), run["version"].as_i64()), work(&w));
        assert!([StatusCode::OK, StatusCode::CONFLICT, StatusCode::PRECONDITION_FAILED].contains(&said.status), "{}", said.body);
        work(&w).await;
        all_once(&w).await;
        // Early, by a person, is the run of that month as well.
        assert_eq!(about(&w).await["month"], json!(month().0 + Months::new(1)));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_person_billed_already_is_not_billed_again(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    due(&w, -Duration::days(9)).await;
    w.billed().await;
    due(&w, Duration::minutes(1)).await;
    work(&w).await;
    all_once(&w).await;
    assert_eq!(all(&w).await.len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_pause_holds_until_a_person_lets_it_go_on(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on_and_due(&w).await;
    let key = with_key(&w.app, EVERYTHING).await;
    // A key pauses, and never switches on or lets go on.
    let off = send(&key, "PUT", &path(&w), json!({ "limit_percent": 1000 }), Some(1)).await;
    assert_eq!(off.status, StatusCode::FORBIDDEN, "{}", off.body);
    let r = send(&key, "POST", &path(&w), json!({ "action": "pause" }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    assert_eq!(all(&w).await.len(), 0);
    assert_eq!(send(&key, "POST", &path(&w), json!({ "action": "go_on" }), None).await.status, StatusCode::FORBIDDEN);
    work(&w).await;
    nobody_billed(&w).await;

    let r = w.done("POST", &path(&w), json!({ "action": "go_on" })).await;
    assert_eq!(r["paused_at"], Value::Null);
    let app = program(&w.app).await;
    by_itself::look(&app).await.unwrap();
    let run: Uuid = sqlx::query_scalar("SELECT id FROM billing.run WHERE club_id = $1").bind(w.club).fetch_one(&w.pool).await.unwrap();
    app.run(Job::Preview(run), None).await.unwrap();
    // It has started, and somebody pauses the run.
    let at = format!("/v1/billing/runs/{run}");
    let r = send(&key, "POST", &at, json!({ "action": "pause" }), w.get(&at).await["version"].as_i64()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    work(&w).await;
    assert_eq!(w.get(&at).await["state"], "paused", "Harbor never lets a paused run go on");
    nobody_billed(&w).await;
    let r = send(&w.desk, "POST", &at, json!({ "action": "resume" }), w.get(&at).await["version"].as_i64()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    all_once(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_who_just_signed_in_switches_it_on(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = with_key(&w.app, EVERYTHING).await;
    assert_eq!(send(&key, "PUT", &path(&w), json!({ "bills": true }), Some(0)).await.status, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&w.pool).await.unwrap();
    let r = send(&w.desk, "PUT", &path(&w), json!({ "bills": true }), Some(0)).await;
    assert_eq!((r.status, r.body["type"].as_str()), (StatusCode::FORBIDDEN, Some("prove_again")), "{}", r.body);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&w.pool).await.unwrap();
    for (body, field) in
        [(json!({ "bills": true, "day": 29 }), "day"), (json!({ "bills": true, "hour": 24 }), "hour"), (json!({ "limit_percent": 0 }), "limit_percent")]
    {
        let r = send(&w.desk, "PUT", &path(&w), body, Some(0)).await;
        assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some(field)), "{}", r.body);
    }
    assert_eq!(w.number("SELECT count(*) FROM billing.by_itself WHERE club_id = $1").await, 0);
    // The database does not take a key's word either.
    let by_key = sqlx::query("INSERT INTO billing.by_itself (club_id, bills, decided_by, month) VALUES ($1, true, '{\"kind\": \"key\"}', '2030-01-01')")
        .bind(w.club)
        .execute(&w.pool)
        .await;
    assert!(by_key.is_err());
    let missing = w.get("/v1/billing/clubs").await[0]["missing"].clone();
    assert!(missing.as_array().unwrap().contains(&json!("by_itself")), "{missing}");
    on(&w).await;
    let now = about(&w).await;
    assert!(now["next_at"].as_str().unwrap().parse::<chrono::DateTime<Utc>>().unwrap() > Utc::now(), "switching it on bills nobody at once: {now}");
    assert!(!w.get("/v1/billing/clubs").await[0]["missing"].as_array().unwrap().contains(&json!("by_itself")));
    // Another day that has passed this month does not bill at once either.
    due(&w, -Duration::days(1)).await;
    let r = send(&w.desk, "PUT", &path(&w), json!({ "day": 1, "hour": 0 }), about(&w).await["version"].as_i64()).await;
    assert!(r.body["next_at"].as_str().unwrap().parse::<chrono::DateTime<Utc>>().unwrap() > Utc::now(), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_follows_another_system_is_never_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on_and_due(&w).await;
    sqlx::query("INSERT INTO platform.move (id, name, club_id, size, switch_on, billing_day) VALUES (gen_random_uuid(), 'Tidewater', $1, 'small', current_date + 30, 1)")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    work(&w).await;
    assert_eq!((all(&w).await.len(), about(&w).await["not_yet"].as_str()), (0, Some("other_system")));
    let r = send(&w.desk, "PUT", &path(&w), json!({ "bills": true }), about(&w).await["version"].as_i64()).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    // Harbor has taken over, and nobody said that the other system stopped.
    sqlx::query("UPDATE platform.run_by SET runner = 'here' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    work(&w).await;
    let runs = all(&w).await;
    assert_eq!((runs.len(), runs[0]["state"].as_str()), (1, Some("ready")));
    assert!(runs[0]["stopped"].as_str().unwrap().contains("Nobody has confirmed"), "{}", runs[0]);
    assert_eq!(events(&w, "billing_run.stopped").await, 1, "it is said once");
    nobody_billed(&w).await;

    // The first run after a move stays with a person.
    sqlx::query("UPDATE platform.run_by SET charge_from = now() - interval '1 minute' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    assert_eq!(about(&w).await["not_yet"].as_str(), Some("first_run"));
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND state <> 'dropped'").await, 0);
    nobody_billed(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_difference_without_a_reason_stops_the_whole_run(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    on_and_due(&w).await;
    let app = program(&w.app).await;
    by_itself::look(&app).await.unwrap();
    let run: Uuid = sqlx::query_scalar("SELECT id FROM billing.run WHERE club_id = $1").bind(w.club).fetch_one(&w.pool).await.unwrap();
    runs::preview(&app, run).await.unwrap();
    sqlx::query("UPDATE billing.run_item SET previous_minor = previous_minor - 700 WHERE run_id = $1 AND account_id = $2")
        .bind(run)
        .bind(w.accounts[1])
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(harbor::watch::overdue(&app).await.unwrap(), []);
    for _ in 0..3 {
        work(&w).await;
    }
    let r = w.get(&format!("/v1/billing/runs/{run}")).await;
    assert_eq!(r["state"], "ready");
    assert_eq!(r["stopped"], "For 1 payer no reason explains the difference to last month.");
    assert_eq!(events(&w, "billing_run.stopped").await, 1, "it is said once");
    assert_eq!(harbor::watch::overdue(&app).await.unwrap(), [("billing_stopped", 1)]);
    assert_eq!(w.get(&format!("/v1/billing?club_id={}", w.club)).await["stopped"], 1);
    nobody_billed(&w).await;
    w.clubs_are_told_right().await;
    // A person who has looked can still start it.
    let r = send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": "start" }), r["version"].as_i64()).await;
    assert_eq!((r.status, &r.body["stopped"]), (StatusCode::OK, &Value::Null), "{}", r.body);
    work(&w).await;
    assert_eq!((w.provider_took().await, harbor::watch::overdue(&app).await.unwrap()), (PRICE * 3, vec![]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn far_above_last_month_it_waits_and_within_the_limit_it_goes(pool: PgPool) {
    let app = app(pool);
    let w = club(app.clone(), "a", &["good", "good", "good"]).await;
    on_and_due(&w).await;
    // Three zeros too many, from this month on.
    new_price(&w, PRICE * 1000).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!(run["state"], "ready", "{run}");
    let why = run["stopped"].as_str().unwrap();
    assert!(why.starts_with("It comes to 128871.00 USD more than last month, 33300 percent") && why.ends_with("The limit is 25 percent."), "{why}");
    nobody_billed(&w).await;

    let w = club(app, "b", &["good", "good", "good"]).await;
    on_and_due(&w).await;
    new_price(&w, PRICE + 1_000).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 3 + 1_000), "{run}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn far_below_last_month_it_bills_and_says_so_once(pool: PgPool) {
    let tokens = ["good"; 14];
    let w = world(app(pool), &tokens).await;
    on_and_due(&w).await;
    for account in &w.accounts[..12] {
        sqlx::query("UPDATE memberships.membership SET ends_on = $2::date - 1, state = 'ended' WHERE account_id = $1")
            .bind(account)
            .bind(month().0)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    work(&w).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), &run["stopped"]), (Some("done"), &Value::Null), "{run}");
    let below = run["far_below"].as_str().unwrap();
    assert!(below.starts_with("It came to 1548.00 USD less than last month, 85 percent") && below.contains("Memberships that ended: 1548.00 USD."), "{below}");
    assert_eq!((w.provider_took().await, events(&w, "billing_run.far_below").await), (PRICE * 2, 1));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_a_working_account_nobody_is_billed_until_there_is_one(pool: PgPool) {
    let w = world(app(pool), &["good", ""]).await;
    on_and_due(&w).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    assert!(all(&w).await[0]["stopped"].as_str().unwrap().starts_with("1 payer pay"), "{:?}", all(&w).await);
    nobody_billed(&w).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'on' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    assert_eq!((w.provider_took().await, w.owes(1).await), (PRICE, PRICE));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_wants_a_second_person_waits_and_is_reminded_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sqlx::query("UPDATE billing.club_settings SET approve_runs = true WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    on_and_due(&w).await;
    for _ in 0..3 {
        work(&w).await;
    }
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), run["needs_approval"].as_bool(), &run["stopped"]), (Some("ready"), Some(true), &Value::Null), "{run}");
    assert_eq!(events(&w, "billing_run.waits").await, 1);
    nobody_billed(&w).await;
    let r = send(&w.desk, "POST", &format!("/v1/billing/runs/{}", run["id"].as_str().unwrap()), json!({ "action": "approve" }), run["version"].as_i64()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    all_once(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn trouble_with_one_payer_sets_only_that_one_aside_and_they_are_billed_later(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    on_and_due(&w).await;
    let sql = format!(
        "CREATE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.account_id = '{}' THEN RAISE EXCEPTION 'broken'; END IF; RETURN NEW; END $$;
         CREATE TRIGGER breaks BEFORE INSERT ON billing.invoice FOR EACH ROW EXECUTE FUNCTION public.breaks();",
        w.accounts[2]
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.pool).await.unwrap();
    work(&w).await;
    let first = all(&w).await[0].clone();
    assert_eq!((first["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 3), "{first}");
    let billing = format!("/v1/billing?club_id={}", w.club);
    let now = w.get(&billing).await;
    assert_eq!(now["left_out"][0]["payers"], 1, "{now}");
    sqlx::query("UPDATE billing.by_itself SET hour = 0 WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    assert_eq!(all(&w).await.len(), 1, "they are not tried again on the same day");

    // Each day Harbor tries once more, and after three times for the same reason only when something has changed.
    due_for(&w, month().0 + Months::new(1), -Duration::days(9)).await;
    for days in 1..=5 {
        a_day_later(&w).await;
        work(&w).await;
        let runs = all(&w).await;
        assert_eq!(runs.len(), 1 + days.min(3), "on day {days}: {runs:#?}");
    }
    assert_eq!(w.get(&billing).await["left_out"][0]["payers"], 1, "they stay in the list");
    let payer = format!("/v1/billing/accounts/{}", w.accounts[2]);
    let r = send(&w.desk, "PATCH", &payer, json!({ "collect": "invoice", "terms_days": 14 }), Some(1)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(all(&w).await.len(), 5, "something about them has changed");
    let r = send(&w.desk, "PATCH", &payer, json!({ "collect": "charge" }), Some(2)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // The trouble is over, and Harbor bills exactly that payer.
    sqlx::raw_sql("DROP TRIGGER breaks ON billing.invoice").execute(&w.pool).await.unwrap();
    a_day_later(&w).await;
    work(&w).await;
    let runs = all(&w).await;
    let rest = runs.last().unwrap();
    assert_eq!((rest["rest_of"].as_str(), rest["payers"].as_i64(), rest["state"].as_str()), (first["id"].as_str(), Some(1), Some("done")), "{rest}");
    assert_eq!(w.provider_took().await, PRICE * 4);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 4);
    let now = w.get(&billing).await;
    assert_eq!(now["left_out"], json!([]));
    assert_eq!(w.get("/v1/billing/clubs/page").await["rows"][0]["waits"], 0);
    let n = runs.len();
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(all(&w).await.len(), n, "nobody is left, so there is no run");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_the_database_was_put_back_nothing_starts_until_a_person_says_so(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    on_and_due(&w).await;
    // Harbor started a run that this database has never heard of.
    let mark = format!("moves/by-itself/{}.json", w.club);
    w.app.files.put(&mark, serde_json::to_vec(&Uuid::now_v7()).unwrap()).await.unwrap();
    work(&w).await;
    work(&w).await;
    let now = about(&w).await;
    assert_eq!(now["paused_by"], "Harbor", "{now}");
    assert!(now["paused_why"].as_str().unwrap().starts_with("The database was put back"), "{now}");
    nobody_billed(&w).await;
    w.done("POST", &path(&w), json!({ "action": "go_on" })).await;
    work(&w).await;
    all_once(&w).await;
}
