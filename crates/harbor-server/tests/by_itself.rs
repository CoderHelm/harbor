//! The monthly run that starts by itself. The promises are in docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, change, club, membership, missed, month, send, world};
use chrono::{Duration, Months, NaiveDate, Utc};
use common::club::Club;
use common::{Client, app, program, with_key, with_person};
use harbor::app::{App, Job};
use harbor::billing::{by_itself, runs, said_paid, stops};
use harbor_core::membership::{Cadence, What};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, PgConnection, PgPool};
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn path(w: &World) -> String {
    format!("/v1/clubs/{}/billing/by-itself", w.club)
}

async fn about(w: &World) -> Value {
    w.get(&path(w)).await
}

/// A person says that Harbor bills this club by itself. The month after this one is due on its 28th, so on any day of any month
/// that is weeks away, and Harbor doesn't begin to work it out in the middle of a test.
async fn on(w: &World) {
    let r = send(&w.desk, "PUT", &path(w), json!({ "bills": true }), Some(0)).await;
    assert_eq!((r.status, &r.body["bills"], &r.body["day"], &r.body["hour"]), (StatusCode::OK, &json!(true), &json!(1), &json!(6)), "{}", r.body);
    sqlx::query("UPDATE billing.by_itself SET day = 28 WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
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
        // The time of the next try has come.
        sqlx::query("UPDATE billing.run_work SET next_at = now() WHERE next_at > now()").execute(&w.pool).await.unwrap();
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
    new_price_of(w, 0, amount_minor).await;
}

async fn new_price_of(w: &World, n: usize, amount_minor: i64) {
    let plan_id = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(w, n).await).fetch_one(&w.pool).await.unwrap();
    let what = What::Price { plan_id, amount_minor, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(w, n, month().0, what).await;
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

async fn killed_at_any_step(app: App) {
    let mut steps = 0;
    for n in 1.. {
        let w = club(app.clone(), &format!("k{n}x"), &["good", "good"]).await;
        on_and_due(&w).await;
        let ended = stops::run(n, work(&w)).await.is_some();
        w.nobody_at_a_run().await;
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

/// The club has come over from another system, which stopped charging. That one billed everybody for this month.
async fn came_over(w: &World) {
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1").bind(w.club).bind(month().1).execute(&w.pool).await.unwrap();
    for text in [
        "INSERT INTO platform.move (id, name, club_id, size, switch_on, billing_day) VALUES (gen_random_uuid(), 'Tidewater', $1, 'small', current_date + 30, 1)",
        "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES (gen_random_uuid(), $1, 'payments', 'here', now() - interval '1 minute')",
    ] {
        sqlx::query(text).bind(w.club).execute(&w.pool).await.unwrap();
    }
}

/// Harbor has asked nobody for anything and rung no alarm.
async fn quiet(w: &World) {
    let now = about(w).await;
    assert_eq!((&now["late"], &now["paused_at"]), (&json!([]), &Value::Null), "{now}");
    for kind in ["billing_run.waits", "billing_run.stopped", "billing_run.far_below"] {
        assert_eq!(events(w, kind).await, 0, "{kind}");
    }
    assert_eq!(w.number("SELECT count(*) FROM billing.by_itself WHERE club_id = $1 AND (said_month IS NOT NULL OR said_late IS NOT NULL)").await, 0);
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND told_at IS NOT NULL").await, 0);
    nobody_billed(w).await;
}

/// The run of a month in which nobody had anything to pay.
fn ended_with_nothing(run: &Value) {
    assert_eq!((run["state"].as_str(), run["total_minor"].as_i64(), run["payers"].as_i64()), (Some("done"), Some(0), Some(0)), "{run}");
    assert_eq!(
        (&run["needs_approval"], &run["stopped"], &run["far_below"], &run["failure"]),
        (&json!(false), &Value::Null, &Value::Null, &Value::Null),
        "{run}"
    );
}

/// The first run after a move waits for a person, who bills a small group first and then the others. Says what it came to.
async fn a_person_makes_the_first_run(w: &World, month: NaiveDate) -> i64 {
    for _ in 0..3 {
        work(w).await;
    }
    nobody_billed(w).await;
    assert_eq!(about(w).await["not_yet"].as_str(), Some("first_run"));
    assert_eq!(w.number("SELECT count(*) FROM billing.by_itself WHERE club_id = $1 AND said_month = month").await, 1, "it is said that a person has to begin");
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND state NOT IN ('done', 'dropped')").await, 0);

    let why = "SELECT stopped FROM billing.run WHERE club_id = $1 AND state = 'dropped' ORDER BY created_at DESC LIMIT 1";
    assert_eq!(w.text(why).await, ["Harbor looked by itself whether anybody has to pay this month. A person makes the first run of this club."]);

    let run = w.looked_at(month, false).await;
    let path = format!("/v1/billing/runs/{run}");
    let all = w.get(&path).await["total_minor"].as_i64().unwrap();
    let ask = async |by: &Client, body: Value| send(by, "POST", &path, body, w.get(&path).await["version"].as_i64()).await.status;
    assert_eq!(ask(&w.desk, json!({ "action": "start", "first": 1 })).await, StatusCode::CONFLICT, "somebody else has to approve it");
    let boss = with_person(&w.app, EVERYTHING).await;
    assert_eq!(ask(&boss, json!({ "action": "approve" })).await, StatusCode::OK);
    work(w).await;
    nobody_billed(w).await;
    assert_eq!(ask(&w.desk, json!({ "action": "start" })).await, StatusCode::UNPROCESSABLE_ENTITY, "a small group first");
    assert_eq!(ask(&w.desk, json!({ "action": "start", "first": 1 })).await, StatusCode::OK);
    work(w).await;
    // Exactly one payer was charged, although nobody else may have anything to pay.
    let payers =
        w.number("SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.first AND i.total_minor > 0").await;
    let sum =
        w.number("SELECT sum(i.total_minor)::bigint FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.first").await;
    assert_eq!((payers, w.provider_took().await), (1, sum));
    if w.get(&path).await["state"] == "paused" {
        assert_eq!(ask(&w.desk, json!({ "action": "resume" })).await, StatusCode::OK);
        work(w).await;
    }
    assert_eq!((w.provider_took().await, &about(w).await["not_yet"]), (all, &Value::Null));
    w.sound().await;
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_the_system_before_has_billed_ends_by_itself_and_the_next_run_is_still_the_first(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on_and_due(&w).await;
    came_over(&w).await;
    for _ in 0..3 {
        work(&w).await;
    }
    let runs = all(&w).await;
    assert_eq!(runs.len(), 1);
    ended_with_nothing(&runs[0]);
    quiet(&w).await;
    assert_eq!(about(&w).await["not_yet"].as_str(), Some("first_run"), "Harbor has charged nobody yet");

    let next = month().0 + Months::new(1);
    due_for(&w, next, Duration::minutes(1)).await;
    assert_eq!(a_person_makes_the_first_run(&w, next).await, PRICE * 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_amount_that_comes_up_before_the_hour_of_the_first_run_leaves_it_to_a_person(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    came_over(&w).await;
    due(&w, -Duration::days(2)).await;
    work(&w).await;
    quiet(&w).await;
    extra(&w, 0, month().0, "Locker", PRICE / 2).await;
    due(&w, Duration::minutes(1)).await;
    // Harbor bills it from the day on which the club came over.
    let all = a_person_makes_the_first_run(&w, month().0).await;
    assert!(all > 0 && all <= PRICE / 2, "{all}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_worked_out_before_harbor_could_charge_does_not_end_the_month(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on_and_due(&w).await;
    came_over(&w).await;
    sqlx::query("UPDATE platform.run_by SET charge_from = NULL WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    let runs = all(&w).await;
    assert_eq!((runs.len(), runs[0]["state"].as_str(), runs[0]["total_minor"].as_i64()), (1, Some("ready"), Some(0)));
    assert!(runs[0]["stopped"].as_str().unwrap().contains("Nobody has confirmed"), "{}", runs[0]);

    // Something to pay comes up, and then somebody lets Harbor charge.
    extra(&w, 0, month().0, "Locker", PRICE / 2).await;
    sqlx::query("UPDATE platform.run_by SET charge_from = now() WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    let all = a_person_makes_the_first_run(&w, month().0).await;
    assert!(all > 0 && all <= PRICE / 2, "{all}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whose_credit_did_not_come_in_is_left_out_until_somebody_has_decided(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let waits = "INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
         SELECT gen_random_uuid(), 'old', 'b1', id, 'b1', 'people', 'Pa0', 'Ca', 'USD', '-5.00', -500, 'balances', 2, 'as_of', 'as_of is not a date.'
         FROM platform.import_batch WHERE source = 'old'";
    assert_eq!(sqlx::query(waits).execute(&w.pool).await.unwrap().rows_affected(), 1);
    on_and_due(&w).await;
    work(&w).await;
    let billed = async || w.text("SELECT account_id::text FROM billing.invoice WHERE club_id = $1 ORDER BY created_at, id").await;
    assert_eq!((w.provider_took().await, billed().await), (PRICE, vec![w.accounts[1].to_string()]));
    due_for(&w, month().0 + Months::new(1), -Duration::days(9)).await;
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE, "nobody has decided yet");

    sqlx::query("UPDATE platform.balance_out SET gone_at = now()").execute(&w.pool).await.unwrap();
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!((w.provider_took().await, billed().await), (PRICE * 2, vec![w.accounts[1].to_string(), w.accounts[0].to_string()]));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn while_an_import_is_not_finished_nobody_is_billed_and_then_everybody_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    due(&w, -Duration::days(2)).await;
    work(&w).await;
    assert_eq!(all(&w).await[0]["state"], "ready", "worked out before its hour");
    // The hour comes with the run worked out and an import half way.
    sqlx::query("UPDATE platform.import_batch SET half_written = true").execute(&w.pool).await.unwrap();
    due(&w, Duration::minutes(1)).await;
    sqlx::query("UPDATE billing.run SET previewed_at = now() WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    work(&w).await;
    nobody_billed(&w).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND started_at IS NOT NULL").await, 0);

    sqlx::query("UPDATE platform.import_batch SET half_written = false").execute(&w.pool).await.unwrap();
    work(&w).await;
    all_once(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_with_nothing_but_free_memberships_ends_its_month_by_itself(pool: PgPool) {
    let app = app(pool);
    for (name, approve) in [("a", false), ("b", true)] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        price(&w, 0, 0).await;
        price(&w, 1, 0).await;
        sqlx::query("UPDATE billing.club_settings SET approve_runs = $2 WHERE club_id = $1").bind(w.club).bind(approve).execute(&w.pool).await.unwrap();
        on_and_due(&w).await;
        for _ in 0..3 {
            work(&w).await;
        }
        let runs = all(&w).await;
        assert_eq!(runs.len(), 1);
        ended_with_nothing(&runs[0]);
        quiet(&w).await;
    }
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

/// A run the release before worked out, with a line for which it wrote no reason.
async fn from_before(w: &World, run: Uuid) {
    let sql = "UPDATE billing.run_item SET previous_minor = CASE WHEN account_id = $2 THEN 700 ELSE previous_minor END, changes = '[]' WHERE run_id = $1";
    assert_eq!(sqlx::query(sql).bind(run).bind(w.accounts[1]).execute(&w.pool).await.unwrap().rows_affected(), 2);
}

/// Its lines are put in order, so that the books can be looked at as a whole.
async fn in_order(w: &World, run: Uuid) {
    sqlx::query("UPDATE billing.run_item SET previous_minor = net_minor WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_from_before_the_update_whose_lines_have_no_reasons_stops_nobody(pool: PgPool) {
    let app = app(pool);
    // It was worked out and nobody started it. At its hour Harbor works the month out anew.
    let w = club(app.clone(), "a", &["good", "good"]).await;
    let run = w.looked(false).await;
    from_before(&w, run).await;
    on_and_due(&w).await;
    sqlx::query("UPDATE billing.run SET created_at = created_at - interval '2 days' WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    work(&w).await;
    in_order(&w, run).await;
    all_once(&w).await;
    assert_ne!(all(&w).await.iter().find(|r| r["state"] == "done").unwrap()["id"], json!(run));

    // A person had started it, and the update came before anybody was billed. It goes on.
    let w = club(app, "b", &["good", "good"]).await;
    let run = w.looked(false).await;
    does(&w, run, "start").await;
    from_before(&w, run).await;
    on_and_due(&w).await;
    work(&w).await;
    in_order(&w, run).await;
    all_once(&w).await;
    assert_eq!(all(&w).await.iter().find(|r| r["state"] == "done").unwrap()["id"], json!(run));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn far_above_last_month_it_waits_and_within_the_limit_it_goes(pool: PgPool) {
    let app = app(pool);
    let w = club(app.clone(), "a", &["good", "good", "good"]).await;
    on_and_due(&w).await;
    // The plan costs five times as much from this month on.
    for n in 0..3 {
        new_price_of(&w, n, PRICE * 5).await;
    }
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!(run["state"], "ready", "{run}");
    let why = run["stopped"].as_str().unwrap();
    assert!(why.starts_with("It comes to 1548.00 USD more than last month, 400 percent") && why.ends_with("The limit is 25 percent."), "{why}");
    nobody_billed(&w).await;

    let w = club(app, "b", &["good", "good", "good"]).await;
    on_and_due(&w).await;
    new_price(&w, PRICE + 1_000).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 3 + 1_000), "{run}");
    w.sound().await;
}

/// Says whether the price of the plan a payer has is right.
async fn says(by: &common::Client, run: &Value, price: i64, is_right: bool) -> common::Reply {
    let path = format!("/v1/billing/runs/{}/prices", run["id"].as_str().unwrap());
    let asked = by.get(&format!("/v1/billing/runs/{}", run["id"].as_str().unwrap())).await.body;
    let plan = asked["prices"][0]["about_id"].clone();
    let plan = if plan.is_null() { json!(Uuid::nil()) } else { plan };
    send(by, "POST", &path, json!({ "about_id": plan, "price_minor": price, "is_right": is_right }), None).await
}

async fn run_of(w: &World) -> Value {
    let id = all(w).await[0]["id"].as_str().unwrap().to_owned();
    w.get(&format!("/v1/billing/runs/{id}")).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_yes_settles_the_new_price_of_a_plan_for_everybody_who_pays_it(pool: PgPool) {
    let w = world(app(pool), &["good"; 40]).await;
    on_and_due(&w).await;
    for n in 0..38 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 2), "{run}");
    let asked = &run["prices"];
    assert_eq!(asked.as_array().unwrap().len(), 1, "{asked}");
    let asked = &asked[0];
    assert_eq!((asked["members"].as_i64(), asked["was_minor"].as_i64(), asked["price_minor"].as_i64()), (Some(38), Some(PRICE), Some(PRICE * 10)), "{asked}");
    assert_eq!(
        (asked["first_day"].as_str(), asked["changed_by"].is_string(), &asked["wrong_by"]),
        (Some(month().0.to_string().as_str()), true, &Value::Null),
        "{asked}"
    );

    let key = with_key(&w.app, EVERYTHING).await;
    assert_eq!(says(&key, &run, PRICE * 10, true).await.status, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&w.pool).await.unwrap();
    assert_eq!(says(&w.desk, &run, PRICE * 10, true).await.status, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&w.pool).await.unwrap();
    assert_eq!(says(&w.desk, &run, PRICE * 9, true).await.status, StatusCode::CONFLICT, "only the price that was asked about");
    let r = says(&w.desk, &run, PRICE * 10, true).await;
    assert_eq!((r.status, &r.body["prices"]), (StatusCode::OK, &json!([])), "{}", r.body);
    work(&w).await;
    let after = run_of(&w).await;
    assert_eq!((all(&w).await.len(), &after["id"], after["state"].as_str()), (1, &run["id"], Some("done")), "the same run goes on");
    assert_eq!(w.provider_took().await, PRICE * 2 + PRICE * 380);
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'billing_price.confirmed' AND $1::uuid IS NOT NULL").await, 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_no_nobody_is_billed_until_the_price_is_corrected(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    on_and_due(&w).await;
    for n in 0..2 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 4, "{run}");
    let r = says(&w.desk, &run, PRICE * 10, false).await;
    assert_eq!((r.status, r.body["prices"][0]["wrong_by"].is_string()), (StatusCode::OK, true), "{}", r.body);
    // The question leads to the list of its members, and what to do stands there.
    let about = r.body["prices"][0]["about_id"].as_str().unwrap();
    let list = w.get(&format!("/v1/billing/runs/{}/items?about={about}", run["id"].as_str().unwrap())).await;
    assert!(list["count"] == 2 && list["items"][1]["note"].as_str().unwrap().contains("Undo it on the page of the member"), "{list}");
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!((w.provider_took().await, all(&w).await.len()), (PRICE * 4, 1));
    let held = w.get(&format!("/v1/billing/runs/{}/items?state=held", run["id"].as_str().unwrap())).await;
    assert!(held["count"] == 2 && held["items"][0]["note"].as_str().unwrap().starts_with("A person said that this price is wrong"), "{held}");

    // Both are taken back on the page of the member, after their first day.
    typed_long_ago(&w).await;
    for n in 0..2 {
        let r = undo(&w, n).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 6);
    w.sound().await;

    // Once it is on a bill it stays, and a new price is a change of its own.
    let next = month().0 + Months::new(1);
    let plan_id =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 3).await).fetch_one(&w.pool).await.unwrap();
    change(&w, 3, month().0, What::Price { plan_id, amount_minor: PRICE + 100, reason: "list_price".into(), note: None, approved_by: None, until: None }).await;
    typed_long_ago(&w).await;
    let billed: Option<NaiveDate> =
        sqlx::query_scalar("SELECT billed_through FROM memberships.membership WHERE id = $1").bind(membership(&w, 3).await).fetch_one(&w.pool).await.unwrap();
    assert_eq!(billed, next.pred_opt());
    assert_eq!(undo(&w, 3).await.status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_that_is_answered_before_the_hour_holds_nobody_up(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    on(&w).await;
    for n in 0..6 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    due(&w, -Duration::days(2)).await;
    work(&w).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), run["prices"][0]["members"].as_i64()), (Some("ready"), Some(6)), "{run}");
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND asked_at IS NOT NULL").await, 1);
    let r = says(&w.desk, &run, PRICE * 10, true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    nobody_billed(&w).await;
    // A yes to the price is no yes to the sum of the month.
    due(&w, Duration::zero()).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert!(run["state"] == "ready" && run["prices"] == json!([]) && run["stopped"].as_str().unwrap().contains("900 percent"), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_at_a_wrong_price_are_asked_about_also_when_it_was_corrected_after_them(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    on_and_due(&w).await;
    new_price(&w, PRICE * 10).await;
    let plan_id =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    let what = What::Price { plan_id, amount_minor: PRICE, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(&w, 0, month().0 + Duration::days(9), what).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 5);
    let item = aside(&w, &run_of(&w).await).await;
    let price = &item["raised"][0];
    assert_eq!((price["price_minor"].as_i64(), price["from"].as_str()), (Some(PRICE * 10), Some(month().0.to_string().as_str())), "{item}");
}

/// Puts some payers on a plan of their own, at a price they were billed at before.
async fn gold(w: &World, who: std::ops::Range<usize>, minor: i64) {
    let plan = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, 'plan')").bind(plan).execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO catalog.plan SELECT (jsonb_populate_record(NULL::catalog.plan, to_jsonb(p) || jsonb_build_object('id', $1, 'name', 'Gold'))).* FROM catalog.plan p WHERE id = (SELECT plan_id FROM memberships.membership WHERE id = $2)")
        .bind(plan)
        .bind(membership(w, 0).await)
        .execute(&w.pool)
        .await
        .unwrap();
    for n in who {
        sqlx::query("UPDATE memberships.membership SET plan_id = $2 WHERE id = $1").bind(membership(w, n).await).bind(plan).execute(&w.pool).await.unwrap();
        price(w, n, minor).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_small_plan_in_a_large_club_is_asked_about_though_the_sum_is_within_the_limit(pool: PgPool) {
    let w = world(app(pool), &["good"; 30]).await;
    gold(&w, 0..2, PRICE / 10).await;
    price(&w, 1, PRICE / 8).await;
    on_and_due(&w).await;
    for n in 0..2 {
        new_price_of(&w, n, PRICE).await;
    }
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 28), "{run}");
    let asked = &run["prices"][0];
    assert_eq!((asked["name"].as_str(), asked["members"].as_i64()), (Some("Gold"), Some(2)), "{asked}");
    // They paid two prices before, and the question names both.
    let was = (asked["was_minor"].as_i64(), asked["was_most_minor"].as_i64(), asked["was_prices"].as_i64());
    assert_eq!(was, (Some(PRICE / 10), Some(PRICE / 8), Some(2)), "{asked}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_typed_ahead_of_its_month_is_held_against_the_last_bill(pool: PgPool) {
    let w = world(app(pool), &["good"; 4]).await;
    on_and_due(&w).await;
    let next = month().0 + Months::new(1);
    let plan_id =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    let what = What::Price { plan_id, amount_minor: PRICE * 10, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(&w, 0, next, what).await;
    // This month is billed after it was typed, at the old price.
    work(&w).await;
    all_once(&w).await;
    let run = w.looked_at(next, false).await;
    let items = w.get(&format!("/v1/billing/runs/{run}/items?odd=raised")).await;
    assert_eq!((items["count"].as_i64(), items["items"][0]["raised"][0]["was_minor"].as_i64()), (Some(1), Some(PRICE)), "{items}");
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
    assert!(all(&w).await[0]["stopped"].as_str().unwrap().starts_with("This club has no payment provider that is switched on."), "{:?}", all(&w).await);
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
async fn whoever_harbor_set_aside_is_among_the_months_not_billed_until_a_person_decides(pool: PgPool) {
    let app = app(pool);
    let next = month().0 + Months::new(1);
    for how in ["nobody", "bill", "let-go"] {
        let w = club(app.clone(), how, &["good"; 5]).await;
        on_and_due(&w).await;
        new_price_of(&w, 0, PRICE * 10).await;
        work(&w).await;
        let run = run_of(&w).await;
        assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 4), "{run}");
        // The same payer waits for an answer in the run and stands in the list of the months not billed.
        let asked = async || w.get(&format!("/v1/billing/runs/{}/items?odd=raised", run["id"].as_str().unwrap())).await["items"][0].clone();
        assert_eq!(asked().await["state"], "held");
        let list = async || w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
        let open = list().await;
        let one = &open["months"][0];
        assert_eq!(
            (&open["count"], &one["run_id"], &one["amount_minor"], &one["account_id"]),
            (&json!(1), &run["id"], &json!(PRICE * 10), &json!(w.accounts[0]))
        );
        let billing = format!("/v1/billing?club_id={}", w.club);
        assert_eq!(w.get(&billing).await["left_out"], json!([{ "run_id": run["id"], "month": month().0, "payers": 1 }]));

        if how != "nobody" {
            let path = format!("/v1/billing/unbilled/{}/{}/{how}", one["membership_id"].as_str().unwrap(), month().0);
            let body = if how == "bill" {
                json!({ "amount_minor": PRICE * 10 })
            } else {
                json!({ "amount_minor": PRICE * 10, "reason": "The price was typed wrong" })
            };
            let key = with_key(&w.app, EVERYTHING).await;
            assert_eq!(send(&key, "POST", &path, body.clone(), None).await.status, StatusCode::FORBIDDEN, "only a person decides");
            w.done("POST", &path, body).await;
            assert_eq!((&list().await["count"], &w.get(&billing).await["left_out"]), (&json!(0), &json!([])));
            assert_eq!(asked().await["state"], "gone", "nobody is asked about it any more");
        }
        // Harbor looks every day, and bills nobody for it by itself.
        let runs = all(&w).await.len();
        for _ in 0..2 {
            a_day_later(&w).await;
            work(&w).await;
        }
        let billed = if how == "bill" { 5 } else { 4 };
        assert_eq!((all(&w).await.len(), w.provider_took().await), (runs, PRICE * 4), "{how}");
        assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, billed, "{how}");
        // The next month takes the open one in and says so. Last month counts the same, whoever billed it.
        let id = w.looked_at(next, false).await;
        let all = w.get(&format!("/v1/billing/runs/{id}/items?limit=200")).await;
        let theirs = all["items"].as_array().unwrap().iter().find(|i| i["account_id"] == json!(w.accounts[0])).unwrap();
        let caught_up = theirs["changes"].as_array().unwrap().iter().any(|c| c["kind"] == "caught_up");
        let months = if how == "nobody" { 2 } else { 1 };
        assert_eq!(
            (theirs["previous_minor"].as_i64(), theirs["net_minor"].as_i64(), caught_up),
            (Some(PRICE * 10), Some(PRICE * 10 * months), how == "nobody"),
            "{how}: {theirs}"
        );
        let asks = w.get(&format!("/v1/billing/runs/{id}/items?odd=raised")).await["items"].clone();
        assert_eq!((asks.as_array().unwrap().len(), &asks[0]["account_id"]), (1, &json!(w.accounts[0])), "{how}: the price is asked about again");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn billing_one_month_by_hand_says_which_price_waits_and_answers_for_nobody_else(pool: PgPool) {
    let w = club(app(pool), "a", &["good"; 7]).await;
    on_and_due(&w).await;
    for n in 0..3 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 4), "{run}");
    let list = async || w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let open = list().await;
    assert_eq!(open["count"], 3, "{open}");
    for one in open["months"].as_array().unwrap() {
        let price = &one["raised"][0];
        assert_eq!(
            (&price["name"], &price["was_minor"], &price["price_minor"], &price["membership_id"]),
            (&one["plan"], &json!(PRICE), &json!(PRICE * 10), &one["membership_id"]),
            "{one}"
        );
        assert_eq!(one["raised"].as_array().unwrap().len(), 1);
    }

    let one = open["months"][0].clone();
    let path = format!("/v1/billing/unbilled/{}/{}/bill", one["membership_id"].as_str().unwrap(), month().0);
    w.done("POST", &path, json!({ "amount_minor": PRICE * 10 })).await;
    a_day_later(&w).await;
    work(&w).await;
    let open = list().await;
    assert_eq!((&open["count"], w.provider_took().await), (&json!(2), PRICE * 4), "the others still wait: {open}");
    assert!(open["months"].as_array().unwrap().iter().all(|m| m["raised"][0]["price_minor"] == PRICE * 10), "{open}");
    assert_eq!(run_of(&w).await["prices"][0]["members"], 2, "the question stays, for two");
    assert_eq!(w.number("SELECT count(*) FROM billing.confirmed WHERE club_id = $1").await, 0);

    assert!(says(&w.desk, &run, PRICE * 10, true).await.status.is_success());
    work(&w).await;
    assert_eq!((&list().await["count"], w.provider_took().await), (&json!(0), PRICE * 24), "the two are charged after the yes, the first one is not again");
    w.sound().await;
}

/// What the provider took in all, by its own books, whatever the database knows.
async fn taken(w: &World) -> i64 {
    let mut sum = 0;
    for file in w.app.files.list("payments/demo/charges").await.unwrap() {
        let kept: Value = serde_json::from_slice(&w.app.files.get(&file).await.unwrap().unwrap()).unwrap();
        sum += if kept["state"] == "paid" { kept["amount_minor"].as_i64().unwrap() } else { 0 };
    }
    sum
}

/// What stands outside the database about the runs of the club.
async fn on_record(w: &World) -> Value {
    serde_json::from_slice(&w.app.files.get(&format!("moves/by-itself/{}.json", w.club)).await.unwrap().unwrap()).unwrap()
}

/// The same club in another database, with the same files.
async fn world_in(w: &World, pool: PgPool) -> World {
    let app = App { pool: pool.clone(), ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    World { app, pool, desk, club: w.club, accounts: w.accounts.clone() }
}

/// A backup as the database is at this moment. Both can be worked in afterwards.
async fn backup(w: &mut World) -> World {
    let options = (*w.pool.connect_options()).clone();
    let name = options.get_database().unwrap().to_owned();
    // A name of its own, since a longer one would be cut off.
    let copy = format!("by_copy_{}", Uuid::now_v7().simple());
    program(&w.app).await.pool.close().await;
    w.pool.close().await;
    // Nothing runs any more, and a connection of the test itself may still be there.
    let mut other: PgConnection = options.clone().database("postgres").connect().await.unwrap();
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1").bind(&name).execute(&mut other).await.unwrap();
    other.close().await.unwrap();
    let mut server: PgConnection = options.clone().database("postgres").connect().await.unwrap();
    let mut done = Err(sqlx::Error::PoolClosed);
    for _ in 0..50 {
        done = sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE \"{copy}\" TEMPLATE \"{name}\""))).execute(&mut server).await;
        if done.is_ok() {
            break;
        }
        // A connection that was closed takes a moment to be gone.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    done.unwrap();
    server.close().await.unwrap();
    let open = async |name: &str| PgPoolOptions::new().max_connections(5).connect_with(options.clone().database(name)).await.unwrap();
    *w = world_in(w, open(&name).await).await;
    world_in(w, open(&copy).await).await
}

async fn gone(copy: World) {
    let options = (*copy.pool.connect_options()).clone();
    let name = options.get_database().unwrap().to_owned();
    program(&copy.app).await.pool.close().await;
    copy.pool.close().await;
    let mut server: PgConnection = options.database("postgres").connect().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("DROP DATABASE \"{name}\" WITH (FORCE)"))).execute(&mut server).await.unwrap();
}

/// Nothing goes on by itself in the copy, and it says why.
async fn stands_still(copy: &World, took: i64) {
    work(copy).await;
    work(copy).await;
    let now = about(copy).await;
    assert_eq!(now["paused_by"], "Harbor", "{now}");
    assert!(now["paused_why"].as_str().unwrap().starts_with("The database was put back"), "{now}");
    assert_eq!(taken(copy).await, took, "nobody is charged a second time");
}

async fn does(w: &World, run: Uuid, action: &str) {
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": action }), version).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_before_a_person_started_the_run_does_not_bill_the_month_again(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    let run = w.looked(false).await;
    let copy = backup(&mut w).await;
    does(&w, run, "start").await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    all_once(&w).await;

    // Whoever worked it out is not looking at it any more.
    sqlx::query("UPDATE billing.run SET created_at = created_at - interval '2 days'").execute(&copy.pool).await.unwrap();
    // Harbor was to bill this month by itself.
    sqlx::query("UPDATE billing.by_itself_time SET from_month = $1").bind(month().0).execute(&copy.pool).await.unwrap();
    due(&copy, Duration::minutes(1)).await;
    stands_still(&copy, PRICE * 2).await;
    nobody_billed(&copy).await;
    // The restore is said. That the month passed meanwhile is said a day later, when nobody has let it go on.
    let said = "SELECT count(*) FROM billing.by_itself WHERE club_id = $1 AND said_late IS NOT NULL";
    assert_eq!(copy.number(said).await, 0);
    sql(&copy, "UPDATE billing.by_itself SET paused_at = now() - interval '23 hours'").await;
    work(&copy).await;
    assert_eq!(copy.number(said).await, 0);
    sql(&copy, "UPDATE billing.by_itself SET paused_at = now() - interval '25 hours'").await;
    work(&copy).await;
    assert_eq!(copy.number(said).await, 1);
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_between_working_out_and_starting_does_not_bill_the_month_again(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    due(&w, -Duration::days(2)).await;
    work(&w).await;
    assert_eq!(all(&w).await[0]["state"], "ready");
    let copy = backup(&mut w).await;
    due(&w, Duration::zero()).await;
    work(&w).await;
    assert_eq!(taken(&w).await, PRICE * 2);
    // Both payments stand in the record, and the copy knows neither.
    assert_eq!(on_record(&w).await["asked"].as_array().unwrap().len(), 2);

    due(&copy, Duration::zero()).await;
    stands_still(&copy, PRICE * 2).await;
    nobody_billed(&copy).await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_began_and_was_cut_off_before_the_first_charge_waits_in_a_copy_from_before_its_start(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    // At its hour Harbor works a month out anew. The run a person starts is the one that is in the copy already.
    let run = w.looked(false).await;
    let copy = backup(&mut w).await;
    // A person starts it. It begins, and comes to no bill and no payment any more.
    sql(
        &w,
        "CREATE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'broken'; END $$;
         CREATE TRIGGER breaks BEFORE INSERT ON billing.invoice FOR EACH ROW EXECUTE FUNCTION public.breaks();",
    )
    .await;
    does(&w, run, "start").await;
    runs::bill(&program(&w.app).await, run, None).await.unwrap();
    assert!(all(&w).await[0]["started_at"].is_string(), "{:?}", all(&w).await);
    // The start is all that stands in the record, so nothing but the start can stop the copy.
    let record = on_record(&w).await;
    assert_eq!((&record["run"], &record["asked"]), (&json!(run), &json!([])), "{record}");

    let known = &all(&copy).await[0];
    assert_eq!((&known["id"], known["state"].as_str(), &known["started_at"]), (&json!(run), Some("ready"), &Value::Null), "{known}");
    // Whoever worked it out is not looking at it any more.
    sqlx::query("UPDATE billing.run SET created_at = created_at - interval '2 days'").execute(&copy.pool).await.unwrap();
    due(&copy, Duration::minutes(1)).await;
    stands_still(&copy, 0).await;
    nobody_billed(&copy).await;
    assert_eq!(on_record(&copy).await, record, "the copy has begun nothing");
    // A person has looked and lets it go on. Everybody is billed once.
    copy.done("POST", &path(&copy), json!({ "action": "go_on" })).await;
    work(&copy).await;
    all_once(&copy).await;
    assert_eq!(taken(&copy).await, PRICE * 2);
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_the_middle_of_a_run_charges_nobody_again(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good", "good", "good"]).await;
    on(&w).await;
    let run = w.looked(false).await;
    does(&w, run, "start").await;
    // Two are charged, and the bills of the other two cannot be made yet.
    let sql = format!(
        "CREATE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.account_id IN ('{}', '{}') THEN RAISE EXCEPTION 'broken'; END IF; RETURN NEW; END $$;
         CREATE TRIGGER breaks BEFORE INSERT ON billing.invoice FOR EACH ROW EXECUTE FUNCTION public.breaks();",
        w.accounts[2], w.accounts[3]
    );
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(&w.pool).await.unwrap();
    runs::bill(&program(&w.app).await, run, None).await.unwrap();
    sqlx::raw_sql("DROP TRIGGER breaks ON billing.invoice").execute(&w.pool).await.unwrap();
    assert_eq!(taken(&w).await, PRICE * 2);
    let copy = backup(&mut w).await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    assert_eq!(taken(&w).await, PRICE * 4);

    let app = program(&copy.app).await;
    runs::carry_on(&app).await.unwrap();
    assert!(runs::bill(&app, run, None).await.unwrap());
    let now = copy.get(&format!("/v1/billing/runs/{run}")).await;
    assert!(now["state"] == "paused" && now["failure"].as_str().unwrap().starts_with("The database was put back"), "{now}");
    let let_go = sqlx::query_scalar::<_, Option<Uuid>>("SELECT let_go FROM billing.on_record").fetch_one(&copy.pool).await.unwrap();
    assert_eq!(let_go, None, "only a person lets it go on");
    stands_still(&copy, PRICE * 4).await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_was_held_back_is_not_charged_again_from_a_copy(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good"]).await;
    let sql = format!(
        "CREATE FUNCTION public.vanish() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$;
         CREATE TRIGGER vanish BEFORE INSERT ON billing.payment FOR EACH ROW WHEN (NEW.account_id = '{}') EXECUTE FUNCTION public.vanish();",
        w.accounts[0]
    );
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(&w.pool).await.unwrap();
    let run = w.looked(false).await;
    does(&w, run, "start").await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    sqlx::raw_sql("DROP TRIGGER vanish ON billing.payment").execute(&w.pool).await.unwrap();
    assert_eq!(taken(&w).await, PRICE);
    let copy = backup(&mut w).await;
    let held_back = async |w: &World| {
        let club = harbor::billing::settings::club(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap();
        runs::held_back(&program(&w.app).await, &club).await.unwrap();
    };
    held_back(&w).await;
    assert_eq!(taken(&w).await, PRICE * 2);
    for _ in 0..2 {
        held_back(&copy).await;
        assert_eq!(taken(&copy).await, PRICE * 2, "nobody is charged a second time");
    }
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_after_the_start_goes_on_when_nobody_was_charged_since(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good"]).await;
    on_and_due(&w).await;
    by_itself::look(&program(&w.app).await).await.unwrap();
    let id: Uuid = all(&w).await[0]["id"].as_str().unwrap().parse().unwrap();
    program(&w.app).await.run(Job::Preview(id), None).await.unwrap();
    assert_eq!(all(&w).await[0]["state"], "running", "{:?}", all(&w).await);
    let copy = backup(&mut w).await;
    work(&copy).await;
    all_once(&copy).await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_install_made_from_a_copy_has_no_files_and_waits_as_well(pool: PgPool) {
    let w = world(app(pool.clone()), &["good"]).await;
    on_and_due(&w).await;
    work(&w).await;
    all_once(&w).await;
    let other = App { files: app(pool.clone()).files, ..w.app.clone() };
    let copy =
        world_in(&World { app: other, pool: pool.clone(), desk: with_person(&w.app, EVERYTHING).await, club: w.club, accounts: w.accounts.clone() }, pool)
            .await;
    due_for(&copy, month().0 + Months::new(1), Duration::minutes(1)).await;
    stands_still(&copy, 0).await;
}

/// The payer of a run who was set aside, as the page shows them.
async fn aside(w: &World, run: &Value) -> Value {
    let all = w.get(&format!("/v1/billing/runs/{}/items?state=held", run["id"].as_str().unwrap())).await;
    assert_eq!(all["count"], 1, "{all}");
    all["items"][0].clone()
}

/// Everything a run says about its month comes to the same amount.
fn adds_up(run: &Value, billed: i64, payers: i64, apart: (i64, i64)) {
    let minor = |v: &Value| v.as_i64().unwrap();
    let all = |list: &str| run[list].as_array().unwrap().iter().map(|x| minor(&x["amount_minor"])).sum::<i64>();
    assert_eq!((minor(&run["total_minor"]), minor(&run["payers"])), (billed, payers), "{run}");
    assert_eq!((minor(&run["not_billed_minor"]), minor(&run["not_billed_payers"])), apart, "{run}");
    let how = |keys: &[&str]| {
        run["by_how"].as_array().unwrap().iter().filter(|x| keys.contains(&x["key"].as_str().unwrap())).map(|x| minor(&x["amount_minor"])).sum::<i64>()
    };
    assert_eq!((all("by_how"), minor(&run["charged_minor"]), minor(&run["credit_used_minor"])), (billed, how(&["card", "bank"]), how(&["credit"])), "{run}");
    assert_eq!(all("by_line") + minor(&run["tax_minor"]), billed, "{run}");
    assert_eq!(minor(&run["previous_minor"]) + all("by_change") + minor(&run["tax_minor"]), billed, "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_comes_to_what_it_billed_and_names_the_rest_apart(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    on(&w).await;
    new_price(&w, PRICE * 10).await;
    let far = PRICE * 10;
    // Worked out before its hour it says who will wait.
    due(&w, Duration::hours(-24)).await;
    work(&w).await;
    let seen = run_of(&w).await;
    assert_eq!(seen["state"], "ready", "{seen}");
    adds_up(&seen, PRICE * 3, 3, (far, 1));
    due(&w, Duration::minutes(1)).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 3), "{run}");
    adds_up(&run, PRICE * 3, 3, (far, 1));
    let of = async |by: &str| w.get(&format!("/v1/billing/runs/{}/items?{by}", run["id"].as_str().unwrap())).await["count"].as_i64();
    assert_eq!((of("how=card").await, of("odd=raised").await, of("limit=10").await), (Some(3), Some(1), Some(4)));

    // Whoever was never billed counts neither as more nor as less in the month after.
    let next = month().0 + Months::new(1);
    due_for(&w, next, Duration::minutes(1)).await;
    work(&w).await;
    let after = all(&w).await.into_iter().find(|r| r["period_start"] == json!(next)).unwrap();
    assert_eq!((after["state"].as_str(), &after["stopped"], &after["far_below"]), (Some("done"), &Value::Null, &Value::Null), "{after}");
    assert_eq!(w.provider_took().await, PRICE * 6);
    let after = w.get(&format!("/v1/billing/runs/{}", after["id"].as_str().unwrap())).await;
    adds_up(&after, PRICE * 3, 3, (after["not_billed_minor"].as_i64().unwrap(), 1));
    assert_eq!(after["previous_minor"].as_i64(), Some(PRICE * 3), "{after}");
    w.sound().await;
}

/// The first payer has a bill far above the others, and the second a price with a zero too many.
async fn large_and_raised(w: &World) {
    for name in ["Locker", "Towels", "Parking"] {
        extra(w, 0, month().0, name, PRICE * 4).await;
    }
    new_price_of(w, 1, PRICE * 10).await;
}

/// Answers yes for both of them, one after the other, and works twice as often as it takes.
async fn yes_to_both(w: &World, run: &Value) {
    let waits = w.get(&format!("/v1/billing/runs/{}/items?odd=any", run["id"].as_str().unwrap())).await;
    let waits: Vec<Value> = waits["items"].as_array().unwrap().iter().filter(|i| i["confirmed_at"].is_null()).cloned().collect();
    assert_eq!(waits.len(), 2, "{waits:?}");
    for item in waits {
        let r = confirms(&w.desk, run, &item, item["total_minor"].as_i64().unwrap()).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        work(w).await;
    }
    for _ in 0..2 {
        a_day_later(w).await;
        work(w).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_waits_for_an_answer_is_not_billed_when_a_person_starts_the_run(pool: PgPool) {
    let app = app(pool);
    for by_itself in [false, true] {
        let w = club(app.clone(), if by_itself { "itself" } else { "person" }, &["good"; 12]).await;
        large_and_raised(&w).await;
        let id = if by_itself {
            on(&w).await;
            due(&w, Duration::hours(-24)).await;
            work(&w).await;
            all(&w).await[0]["id"].as_str().unwrap().parse().unwrap()
        } else {
            w.looked(false).await
        };
        let run = async || w.get(&format!("/v1/billing/runs/{id}")).await;
        adds_up(&run().await, PRICE * 10, 10, (PRICE * 23, 2));
        does(&w, id, "start").await;
        work(&w).await;
        let done = run().await;
        assert_eq!((done["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 10), "{done}");
        adds_up(&done, PRICE * 10, 10, (PRICE * 23, 2));
        yes_to_both(&w, &done).await;
        assert_eq!(w.provider_took().await, PRICE * 33, "{:?}", all(&w).await);
        assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 12);
        adds_up(&run().await, PRICE * 33, 12, (0, 0));
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_waits_for_two_answers_is_billed_after_the_second(pool: PgPool) {
    let app = app(pool);
    for amount_first in [true, false] {
        let w = club(app.clone(), if amount_first { "amount" } else { "days" }, &["good"; 12]).await;
        large_and_raised(&w).await;
        // Files call the month of the largest bill paid, and that of somebody with a usual one.
        for n in [0, 2] {
            sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) VALUES (gen_random_uuid(), $1, 'old', $2)")
                .bind(membership(&w, n).await)
                .bind(month().1)
                .execute(&w.pool)
                .await
                .unwrap();
        }
        let id = w.looked(false).await;
        does(&w, id, "start").await;
        work(&w).await;
        let run = w.get(&format!("/v1/billing/runs/{id}")).await;
        assert_eq!((run["not_billed_payers"].as_i64(), w.provider_took().await), (Some(3), PRICE * 9), "{run}");
        let days = async || {
            let asked = w.get(&format!("/v1/billing/said-paid?club_id={}", w.club)).await;
            let ids: Vec<&Value> = asked["days"].as_array().unwrap().iter().map(|d| &d["id"]).collect();
            assert_eq!(ids.len(), 2, "{asked}");
            let yes = json!({ "ids": ids, "harbor_is_right": true, "reason": "Nobody paid it" });
            w.done("POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), yes).await;
            work(&w).await;
        };
        if amount_first {
            yes_to_both(&w, &run).await;
            assert_eq!(w.provider_took().await, PRICE * 19, "the days are still in question");
            days().await;
        } else {
            days().await;
            assert_eq!(w.provider_took().await, PRICE * 10, "the amount is still in question");
            yes_to_both(&w, &run).await;
        }
        assert_eq!(w.provider_took().await, PRICE * 33, "{:?}", all(&w).await);
        assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 12);
        w.sound().await;
    }
}

/// A file takes its question back at a club that bills by itself. Either the run that left the payer out bills them, or the run for the rest does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_not_asked_about_any_more_is_billed_by_one_run(pool: PgPool) {
    let app = app(pool);
    for first in ["same run", "run for the rest", "both at once", "dropped by a person"] {
        let w = club(app.clone(), &first.replace(' ', "-"), &["good"; 4]).await;
        on_and_due(&w).await;
        let (early, late) = (membership(&w, 2).await, membership(&w, 1).await);
        sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) SELECT gen_random_uuid(), m, 'old', $2 FROM unnest($1) m")
            .bind([early, late].as_slice())
            .bind(month().1)
            .execute(&w.pool)
            .await
            .unwrap();
        work(&w).await;
        said_paid::take_up(&w.app).await.unwrap();
        a_day_later(&w).await;
        work(&w).await;
        assert_eq!((all(&w).await.len(), w.provider_took().await), (1, PRICE * 2), "{first}: the days are in question");
        let run = all(&w).await[0]["id"].clone();
        let of = async || -> (String, i64) {
            let sql = "SELECT i.state, (SELECT count(*) FROM platform.audit_log WHERE subject_id = i.run_id AND action = 'billing_run.resumed') FROM billing.run_item i WHERE i.run_id = $1::uuid AND i.account_id = $2";
            sqlx::query_as(sql).bind(run.as_str().unwrap().parse::<Uuid>().unwrap()).bind(w.accounts[2]).fetch_one(&w.pool).await.unwrap()
        };
        let gone = async |m: Uuid| sqlx::query("UPDATE billing.said_paid SET gone_at = now() WHERE membership_id = $1").bind(m).execute(&w.pool).await.unwrap();
        gone(early).await;
        a_day_later(&w).await;
        match first {
            "same run" => said_paid::take_up(&w.app).await.unwrap(),
            "run for the rest" => {}
            "dropped by a person" => {
                let program = program(&w.app).await;
                by_itself::look(&program).await.unwrap();
                let id = all(&w).await[1]["id"].as_str().unwrap().to_owned();
                // Harbor starts it as soon as it is worked out, so a person can only be faster in between.
                let rest_id: Uuid = id.parse().unwrap();
                runs::preview(&program, rest_id).await.unwrap();
                let path = format!("/v1/billing/runs/{id}");
                let rest = w.get(&path).await;
                assert_eq!((rest["state"].as_str(), rest["payers"].as_i64()), (Some("ready"), Some(1)), "{rest}");
                let r = send(&w.desk, "POST", &path, json!({ "action": "drop" }), rest["version"].as_i64()).await;
                assert_eq!(r.status, StatusCode::OK, "{}", r.body);
                // Neither the job that goes on nor the regular work charges them after all, and they stay in the list.
                program.run(Job::Preview(rest_id), None).await.unwrap();
                said_paid::take_up(&w.app).await.unwrap();
                work(&w).await;
                assert_eq!((all(&w).await.len(), w.provider_took().await), (1, PRICE * 2), "nobody else is billed today");
                let list = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
                let theirs = list["months"].as_array().unwrap().iter().find(|m| m["account_id"] == json!(w.accounts[2])).unwrap();
                assert_eq!((&theirs["amount_minor"], &theirs["run_id"], &theirs["cannot_bill"]), (&json!(PRICE), &run, &Value::Null), "{list}");
            }
            _ => {
                // The run for the rest has begun and nobody is in it yet.
                by_itself::look(&program(&w.app).await).await.unwrap();
                assert_eq!(all(&w).await.len(), 2);
                said_paid::take_up(&w.app).await.unwrap();
            }
        }
        for _ in 0..3 {
            work(&w).await;
            said_paid::take_up(&w.app).await.unwrap();
            a_day_later(&w).await;
        }
        work(&w).await;
        let (runs, state) = if first == "same run" { (1, ("paid", 1)) } else { (2, ("held", 0)) };
        let (is, resumed) = of().await;
        assert_eq!((all(&w).await.len(), (is.as_str(), resumed)), (runs, state), "{first}");
        assert_eq!(w.provider_took().await, PRICE * 3, "{first}");

        // The first run goes on for the other payer and leaves alone whom another run has billed.
        gone(late).await;
        said_paid::take_up(&w.app).await.unwrap();
        work(&w).await;
        assert_eq!((all(&w).await.len(), of().await), (runs, (is, resumed + 1)), "{first}");
        assert_eq!(w.provider_took().await, PRICE * 4, "{first}");
        assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 4, "{first}");
        assert_eq!(w.get(&format!("/v1/billing?club_id={}", w.club)).await["left_out"], json!([]), "{first}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_yes_bills_everybody_who_shares_the_membership_in_a_run_by_a_person(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let payer: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let split = json!({ "membership_id": membership(&w, 1).await, "person_id": payer, "amount_minor": 4_300, "starts_on": "2020-01-01" });
    w.done("POST", "/v1/billing/splits", split).await;
    new_price(&w, PRICE * 10).await;
    price(&w, 4, 0).await;
    let id = w.looked(false).await;
    // Everybody in it is billed, waits, or has nothing to pay, in payers and in money.
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    adds_up(&run, PRICE * 2, 2, (PRICE * 11, 2));
    assert_eq!(run["nothing_to_pay"], 1, "{run}");
    let of = async |by: &str| w.get(&format!("/v1/billing/runs/{id}/items?{by}")).await;
    let (all, waits, rest) = (of("limit=200").await, of("waits=true").await, of("waits=false").await);
    let minor = |v: &Value| v.as_i64().unwrap();
    assert_eq!(minor(&all["count"]), minor(&run["payers"]) + minor(&run["not_billed_payers"]) + minor(&run["nothing_to_pay"]));
    assert_eq!(minor(&all["total_minor"]), minor(&run["total_minor"]) + minor(&run["not_billed_minor"]));
    assert_eq!((&waits["count"], &waits["total_minor"], minor(&rest["count"])), (&run["not_billed_payers"], &run["not_billed_minor"], 3));
    // Each says whose answer it takes, and for both of them it is the same one.
    let asked = waits["items"].as_array().unwrap().iter().find(|i| i["odd"] == json!(["raised"])).unwrap();
    for item in waits["items"].as_array().unwrap() {
        assert_eq!(item["waits_for"], json!([{ "id": asked["id"], "payer": asked["payer"] }]), "{item}");
    }
    assert!(rest["items"].as_array().unwrap().iter().all(|i| i["waits_for"] == json!([])), "{rest}");
    does(&w, id, "start").await;
    work(&w).await;
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    assert_eq!((run["state"].as_str(), run["not_billed_payers"].as_i64(), w.provider_took().await), (Some("done"), Some(2), PRICE * 2), "{run}");
    let item = w.get(&format!("/v1/billing/runs/{id}/items?odd=raised")).await["items"][0].clone();
    assert_eq!(confirms(&w.desk, &run, &item, PRICE * 10 + 4_300).await.status, StatusCode::OK);
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 13);
    adds_up(&w.get(&format!("/v1/billing/runs/{id}")).await, PRICE * 13, 4, (0, 0));
    assert_eq!(of("waits=true").await["count"], 0);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_one_answer_the_other_question_is_still_named(pool: PgPool) {
    let w = world(app(pool), &["good"; 9]).await;
    let payer: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[4]).fetch_one(&w.pool).await.unwrap();
    let split = json!({ "membership_id": membership(&w, 2).await, "person_id": payer, "amount_minor": 4_300, "starts_on": "2020-01-01" });
    w.done("POST", "/v1/billing/splits", split).await;
    for n in 2..4 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    new_price_of(&w, 0, PRICE * 12).await;
    let id = w.looked(false).await;
    let run = async || w.get(&format!("/v1/billing/runs/{id}")).await;
    let before = run().await;
    let asked = &before["prices"];
    assert_eq!((asked.as_array().unwrap().len(), asked[0]["members"].as_i64(), asked[0]["waits_with"].as_i64()), (1, Some(2), Some(1)), "{asked}");
    let alone = before["asked_one_by_one"].clone();
    assert_eq!((alone["payers"].as_i64(), alone["first"].as_array().unwrap().len()), (Some(1), 1), "{alone}");
    assert_eq!(before["not_billed_payers"], 4, "{before}");

    let r = says(&w.desk, &before, PRICE * 10, true).await;
    assert_eq!((r.status, &r.body["prices"], &r.body["asked_one_by_one"]), (StatusCode::OK, &json!([]), &alone), "{}", r.body);
    does(&w, id, "start").await;
    work(&w).await;
    let done = run().await;
    assert_eq!((done["state"].as_str(), &done["asked_one_by_one"], done["not_billed_payers"].as_i64()), (Some("done"), &alone, Some(1)), "{done}");
    assert_eq!(w.provider_took().await, PRICE * 26);
    let item = json!({ "id": alone["first"][0]["id"] });
    assert_eq!(confirms(&w.desk, &done, &item, PRICE * 12).await.status, StatusCode::OK);
    work(&w).await;
    let done = run().await;
    assert_eq!((done["asked_one_by_one"].clone(), w.provider_took().await), (json!({ "payers": 0, "first": [] }), PRICE * 38), "{done}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn last_month_counts_only_the_payers_who_are_billed(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    on_and_due(&w).await;
    work(&w).await;
    all_once(&w).await;
    let next = month().0 + Months::new(1);
    let plan_id =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    let what = What::Price { plan_id, amount_minor: PRICE * 10, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(&w, 0, next, what).await;
    let id = w.looked_at(next, false).await;
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    adds_up(&run, PRICE * 4, 4, (PRICE * 10, 1));
    assert_eq!((run["previous_minor"].as_i64(), run["net_minor"].as_i64()), (Some(PRICE * 4), Some(PRICE * 4)), "{run}");
    let item = json!({ "id": run["asked_one_by_one"]["first"][0]["id"] });
    assert_eq!(confirms(&w.desk, &run, &item, PRICE * 10).await.status, StatusCode::OK);
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    assert_eq!((run["previous_minor"].as_i64(), run["net_minor"].as_i64()), (Some(PRICE * 5), Some(PRICE * 14)), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_approval_is_no_answer_for_whoever_waits(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    sqlx::query("UPDATE billing.club_settings SET approve_runs = true WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    large_and_raised(&w).await;
    on_and_due(&w).await;
    work(&w).await;
    let id: Uuid = all(&w).await[0]["id"].as_str().unwrap().parse().unwrap();
    does(&w, id, "approve").await;
    // Whoever approved it sees who is left out, before it starts and after.
    let run = run_of(&w).await;
    assert!(run["state"] == "ready" && run["approved_by"].is_string(), "{run}");
    adds_up(&run, PRICE * 10, 10, (PRICE * 23, 2));
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 10), "{run}");
    adds_up(&run, PRICE * 10, 10, (PRICE * 23, 2));
    // The months not billed count the same payers.
    let billing = format!("/v1/billing?club_id={}", w.club);
    let line = json!([{ "run_id": run["id"], "month": month().0, "payers": run["not_billed_payers"] }]);
    assert_eq!(w.get(&billing).await["left_out"], line, "{run}");
    yes_to_both(&w, &run).await;
    assert_eq!(w.provider_took().await, PRICE * 33);
    assert_eq!(w.get(&billing).await["left_out"], json!([]));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_before_the_start_is_billed_in_the_run(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    large_and_raised(&w).await;
    let id = w.looked(false).await;
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    yes_to_both(&w, &run).await;
    nobody_billed(&w).await;
    adds_up(&w.get(&format!("/v1/billing/runs/{id}")).await, PRICE * 33, 12, (0, 0));
    does(&w, id, "start").await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 33);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_preview_does_not_bill_an_amount_nobody_was_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    let id = w.looked(false).await;
    large_and_raised(&w).await;
    does(&w, id, "start").await;
    work(&w).await;
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 10), "{run}");
    assert_eq!(run["not_billed_payers"], 2, "{run}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_in_which_everybody_waits_does_not_start_and_says_why(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    for n in 0..3 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    let id = w.looked(false).await;
    let path = format!("/v1/billing/runs/{id}");
    let now = w.get(&path).await;
    adds_up(&now, 0, 0, (PRICE * 30, 3));
    let r = send(&w.desk, "POST", &path, json!({ "action": "start" }), now["version"].as_i64()).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(r.body["detail"].as_str().unwrap().starts_with("Everybody in this run waits for an answer"), "{}", r.body);
    let after = w.get(&path).await;
    assert_eq!((&after["state"], &after["version"]), (&json!("ready"), &now["version"]));
    nobody_billed(&w).await;
}

async fn confirms(by: &common::Client, run: &Value, item: &Value, total: i64) -> common::Reply {
    let path = format!("/v1/billing/runs/{}/items/{}/confirm", run["id"].as_str().unwrap(), item["id"].as_str().unwrap());
    send(by, "POST", &path, json!({ "total_minor": total }), None).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_with_a_zero_too_many_waits_for_a_person_and_the_others_are_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    on_and_due(&w).await;
    new_price(&w, PRICE * 10).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 3), "{run}");
    let item = aside(&w, &run).await;
    let price = &item["raised"][0];
    assert_eq!(
        (item["odd"][0].as_str(), price["was_minor"].as_i64(), price["price_minor"].as_i64()),
        (Some("raised"), Some(PRICE), Some(PRICE * 10)),
        "{item}"
    );
    assert!(price["changed_by"].is_string(), "{price}");
    let billing = format!("/v1/billing?club_id={}", w.club);
    assert_eq!(w.get(&billing).await["left_out"][0]["payers"], 1);
    for _ in 0..2 {
        a_day_later(&w).await;
        work(&w).await;
    }
    assert_eq!((all(&w).await.len(), w.provider_took().await), (1, PRICE * 3), "nobody has said that it is right");

    let key = with_key(&w.app, EVERYTHING).await;
    assert_eq!(confirms(&key, &run, &item, PRICE * 10).await.status, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&w.pool).await.unwrap();
    assert_eq!(confirms(&w.desk, &run, &item, PRICE * 10).await.status, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&w.pool).await.unwrap();
    assert_eq!(confirms(&w.desk, &run, &item, PRICE).await.status, StatusCode::PRECONDITION_FAILED);
    let r = confirms(&w.desk, &run, &item, PRICE * 10).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(confirms(&w.desk, &run, &item, PRICE * 10).await.status, StatusCode::CONFLICT);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 13);
    assert_eq!(w.get(&billing).await["left_out"], json!([]));
    w.sound().await;

    // The yes holds for this price, and not for a higher one.
    let next = month().0 + Months::new(1);
    let odd = async || {
        let run = w.looked_at(next, false).await;
        w.get(&format!("/v1/billing/runs/{run}/items?odd=raised")).await["count"].as_i64()
    };
    assert_eq!(odd().await, Some(0));
    let plan_id =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    let what = What::Price { plan_id, amount_minor: PRICE * 20, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(&w, 0, next, what).await;
    assert_eq!(odd().await, Some(1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_shares_a_membership_with_somebody_set_aside_is_told_that_and_not_that_their_own_amount_is_high(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    let payer: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let split = json!({ "membership_id": membership(&w, 1).await, "person_id": payer, "amount_minor": 4_300, "starts_on": "2020-01-01" });
    w.done("POST", "/v1/billing/splits", split).await;
    on_and_due(&w).await;
    new_price(&w, PRICE * 10).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 2), "{run}");
    let held = w.get(&format!("/v1/billing/runs/{}/items?state=held", run["id"].as_str().unwrap())).await;
    let mut said: Vec<(i64, i64, bool)> = held["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let own = i["note"].as_str().unwrap().starts_with("This is far more than usual");
            (i["total_minor"].as_i64().unwrap(), i["odd"].as_array().unwrap().iter().filter(|o| *o == "raised").count() as i64, own)
        })
        .collect();
    said.sort();
    assert_eq!(said, [(PRICE - 4_300, 0, false), (PRICE * 10 + 4_300, 1, true)], "{held}");

    // One yes is for both of them, and each is billed once.
    let item = held["items"].as_array().unwrap().iter().find(|i| i["odd"].as_array().unwrap().iter().any(|o| o == "raised")).unwrap();
    assert_eq!(confirms(&w.desk, &run, item, PRICE * 10 + 4_300).await.status, StatusCode::OK);
    for _ in 0..3 {
        work(&w).await;
        a_day_later(&w).await;
    }
    assert_eq!(w.provider_took().await, PRICE * 13, "{:?}", all(&w).await);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_member_far_above_the_plan_waits_whether_they_pay_by_the_month_or_the_year(pool: PgPool) {
    let app = app(pool);
    for cadence in ["monthly", "yearly"] {
        let w = club(app.clone(), cadence, &["good", "good", "good", "good"]).await;
        sqlx::query("UPDATE catalog.plan SET billing_cadence = $1 WHERE id IN (SELECT plan_id FROM memberships.membership WHERE club_id = $2)")
            .bind(cadence)
            .bind(w.club)
            .execute(&w.pool)
            .await
            .unwrap();
        // They all joined this month, and one was typed with a zero too many.
        for n in 0..4 {
            w.made_here(membership(&w, n).await).await;
        }
        w.let_days_go_back().await;
        sqlx::query("UPDATE memberships.membership SET starts_on = $2, billed_through = NULL WHERE club_id = $1")
            .bind(w.club)
            .bind(month().0)
            .execute(&w.pool)
            .await
            .unwrap();
        for table in ["membership_price_line", "membership_person"] {
            let sql = format!("UPDATE memberships.{table} x SET starts_on = $2 FROM memberships.membership m WHERE m.id = x.membership_id AND m.club_id = $1");
            sqlx::query(AssertSqlSafe(sql)).bind(w.club).bind(month().0).execute(&w.pool).await.unwrap();
        }
        price(&w, 3, PRICE * 10).await;
        on_and_due(&w).await;
        work(&w).await;
        let run = all(&w).await[0].clone();
        assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 3), "{cadence}: {run}");
        let item = aside(&w, &run).await;
        assert_eq!((item["raised"][0]["usual_minor"].as_i64(), &item["raised"][0]["was_minor"]), (Some(PRICE), &Value::Null), "{cadence}: {item}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_comes_from_a_low_price_to_the_one_the_others_pay_is_not_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    price(&w, 0, PRICE / 10).await;
    on_and_due(&w).await;
    new_price(&w, PRICE).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), &run["prices"], w.provider_took().await), (Some("done"), &json!([]), PRICE * 6), "{run}");
}

/// Takes back what was changed at a member, on the page of the member.
/// Nothing in this month counts as typed today, when anything can be undone.
async fn typed_long_ago(w: &World) {
    let sql = "ALTER TABLE memberships.membership_change DISABLE TRIGGER USER;
        UPDATE memberships.membership_change SET made_at = made_at - interval '40 days' WHERE state <> 'undone';
        ALTER TABLE memberships.membership_change ENABLE TRIGGER USER;";
    sqlx::raw_sql(sql).execute(&w.pool).await.unwrap();
}

async fn undo(w: &World, n: usize) -> common::Reply {
    let sql = "SELECT c.id, m.version FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
               WHERE m.id = $1 AND c.kind IN ('price', 'add_addon', 'freeze', 'buy_out') AND c.state <> 'undone' ORDER BY c.number DESC LIMIT 1";
    let (id, version): (Uuid, i32) = sqlx::query_as(sql).bind(membership(w, n).await).fetch_one(&w.pool).await.unwrap();
    let desk = with_person(&w.app, harbor::auth::PERMISSIONS).await;
    send(&desk, "POST", &format!("/v1/membership-changes/{id}/undo"), json!({}), Some(version.into())).await
}

/// The payers with a high amount in the month after this one, by what is known now.
async fn asked_next(w: &World) -> Vec<Value> {
    let run = w.looked_at(month().0 + Months::new(1), false).await;
    w.get(&format!("/v1/billing/runs/{run}/items?odd=raised")).await["items"].as_array().unwrap().clone()
}

/// What Harbor has billed was billed two months ago.
async fn billed_long_ago(w: &World) {
    let sql = "ALTER TABLE billing.billed_days DISABLE TRIGGER USER;
        UPDATE billing.billed_days SET created_at = created_at - interval '60 days';
        ALTER TABLE billing.billed_days ENABLE TRIGGER USER;";
    sqlx::raw_sql(sql).execute(&w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_high_price_on_days_that_are_billed_already_is_asked_about_once(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 3);
    // Typed in the middle of the billed month. The first one is put right two weeks later.
    let plan_id =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    let to = |amount_minor| What::Price { plan_id, amount_minor, reason: "staff_override".into(), note: Some("Agreed".into()), approved_by: None, until: None };
    change(&w, 0, month().0 + Duration::days(9), to(PRICE * 10)).await;
    change(&w, 0, month().0 + Duration::days(24), to(PRICE)).await;
    change(&w, 1, month().0 + Duration::days(9), to(PRICE * 11)).await;
    let asked = asked_next(&w).await;
    let mut prices: Vec<Vec<i64>> =
        asked.iter().map(|i| i["raised"].as_array().unwrap().iter().map(|p| p["price_minor"].as_i64().unwrap()).collect()).collect();
    prices.sort();
    assert_eq!(prices, [[PRICE * 10], [PRICE * 11]], "one question for each, and none for the third: {asked:?}");
    assert!(asked.iter().all(|i| i["raised"][0]["was_minor"] == PRICE), "{asked:?}");

    // A price as it should be is corrected without a question.
    typed_long_ago(&w).await;
    billed_long_ago(&w).await;
    for (n, times) in [(0, 2), (1, 1)] {
        for _ in 0..times {
            let r = undo(&w, n).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        }
    }
    change(&w, 2, month().0 + Duration::days(9), to(PRICE * 2)).await;
    assert_eq!(asked_next(&w).await, Vec::<Value>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_added_in_a_billed_month_can_be_taken_back_until_it_is_on_a_bill(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    extra(&w, 1, month().0, "Locker", PRICE / 2).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 3 + PRICE / 2);
    typed_long_ago(&w).await;
    billed_long_ago(&w).await;
    extra(&w, 0, month().0 + Duration::days(9), "Towels", PRICE * 6).await;
    typed_long_ago(&w).await;
    assert_eq!(asked_next(&w).await.len(), 1);
    assert_eq!(undo(&w, 1).await.status, StatusCode::CONFLICT, "it is on a bill");
    let r = undo(&w, 0).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(asked_next(&w).await, Vec::<Value>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_months_that_are_billed_later_at_once_are_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"; 2]).await;
    // Harbor billed eight months in which both were frozen, and now they never were.
    w.let_days_go_back().await;
    for (n, months) in [(0, 8), (1, 3)] {
        let id = membership(&w, n).await;
        let began = month().0 - Months::new(months);
        for sql in [
            "UPDATE memberships.membership SET billed_through = NULL, starts_on = $2 WHERE id = $1",
            "UPDATE memberships.membership_price_line SET starts_on = $2 WHERE membership_id = $1",
            "UPDATE memberships.membership_person SET starts_on = $2 WHERE membership_id = $1",
            "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of)
             SELECT gen_random_uuid(), m.id, d, d + interval '1 month - 1 day', 'harbor', 0, m.club_id, '{}', false, jsonb_build_array(jsonb_build_object(
               'from', d::date, 'to', (d + interval '1 month - 1 day')::date, 'what', 'frozen', 'plan_id', m.plan_id, 'name', 'One Club', 'whole_minor', 0, 'of_days', 30))
             FROM memberships.membership m, generate_series($2::date::timestamp, date_trunc('month', now() AT TIME ZONE 'America/New_York') - interval '1 month', interval '1 month') d WHERE m.id = $1",
            "UPDATE memberships.membership SET billed_through = (SELECT max(last_day) FROM billing.billed_days WHERE membership_id = $1 AND $2::date IS NOT NULL) WHERE id = $1",
        ] {
            sqlx::query(sql).bind(id).bind(began).execute(&w.pool).await.unwrap();
        }
    }
    on_and_due(&w).await;
    let run = w.looked(false).await;
    let asked = w.get(&format!("/v1/billing/runs/{run}/items?odd=raised")).await;
    let raised = &asked["items"][0]["raised"];
    assert_eq!(
        (asked["count"].as_i64(), raised.as_array().unwrap().len(), raised[0]["kind"].as_str(), raised[0]["price_minor"].as_i64()),
        (Some(1), 1, Some("corrected"), Some(PRICE * 8)),
        "{asked}"
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_with_two_zeros_too_many_is_asked_about_once_and_can_be_let_go(pool: PgPool) {
    let w = world(app(pool), &["good"; 4]).await;
    on_and_due(&w).await;
    let day = month().0 - Duration::days(3);
    let wrong = [missed(&w, 0, day, Some(PRICE * 2)).await, missed(&w, 1, day, Some(PRICE * 2)).await];
    missed(&w, 2, day, Some(1_500)).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 2 + 1_500), "{run}");
    let asked = &run["prices"];
    assert_eq!((asked.as_array().unwrap().len(), asked[0]["kind"].as_str(), asked[0]["members"].as_i64()), (1, Some("fee"), Some(2)), "{asked}");
    let r = says(&w.desk, &run, PRICE * 2, false).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let desk = with_person(&w.app, harbor::auth::PERMISSIONS).await;
    let r = send(&desk, "POST", &format!("/v1/bookings/{}/waive-fee", wrong[0]), json!({ "reason": "The rule was wrong" }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 3 + 1_500, "the other one still waits");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn high_fees_for_a_freeze_or_for_leaving_from_before_are_one_question_each(pool: PgPool) {
    let w = world(app(pool), &["good"; 8]).await;
    on_and_due(&w).await;
    let first = month().0;
    let freeze = |fee_minor| What::Freeze { until: None, code: "medical".into(), fee_minor, once_on: None, extends: false, note: None };
    for (n, fee) in [(0, PRICE * 2), (1, PRICE * 2), (2, 1_500)] {
        change(&w, n, first, freeze(fee)).await;
    }
    // Two months of a freeze that is paid once. Two months of the price are not asked about, and three are.
    for (n, fee) in [(6, PRICE * 2), (7, PRICE * 3)] {
        let until = Some(first + Duration::days(59));
        change(&w, n, first, What::Freeze { until, code: "medical".into(), fee_minor: fee, once_on: Some(first), extends: false, note: None }).await;
    }
    // Two months are left. One pays half of them, the other one ten times that.
    for (n, fee) in [(3, PRICE), (4, PRICE * 10)] {
        let sql = "UPDATE memberships.membership SET commitment_ends_on = $2 WHERE id = $1";
        sqlx::query(sql).bind(membership(&w, n).await).bind(first + Months::new(2) - Duration::days(1)).execute(&w.pool).await.unwrap();
        change(&w, n, first, What::BuyOut { asked_on: first, fee_minor: fee }).await;
    }
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), 1_500 + PRICE * 4), "{run}");
    let mut asked: Vec<_> = run["prices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p["price_minor"].as_i64().unwrap(), p["members"].as_i64().unwrap()))
        .collect();
    asked.sort_unstable();
    assert_eq!(asked, [("A freeze", PRICE * 3, 1), ("A month of a freeze", PRICE * 2, 2), ("Leaving early", PRICE * 10, 1)], "{run}");

    // A no leads to taking it back, also after its day.
    typed_long_ago(&w).await;
    for n in [0, 4, 7] {
        let r = undo(&w, n).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    assert_eq!(undo(&w, 2).await.status, StatusCode::CONFLICT, "it is on a bill");
    assert_eq!(undo(&w, 3).await.status, StatusCode::CONFLICT, "it is on a bill");
    assert_eq!(undo(&w, 6).await.status, StatusCode::CONFLICT, "it is on a bill");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_that_a_person_enters_again_against_the_terms_is_not_asked_about_twice(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    let first = month().0;
    change(&w, 0, first, What::Freeze { until: None, code: "medical".into(), fee_minor: PRICE * 2, once_on: None, extends: false, note: None }).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["prices"][0]["price_minor"].as_i64(), w.provider_took().await), (Some(PRICE * 2), PRICE * 2), "{run}");
    let r = says(&w.desk, &run, PRICE * 2, false).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    typed_long_ago(&w).await;
    assert_eq!(undo(&w, 0).await.status, StatusCode::OK);

    let person = with_person(&w.app, harbor::auth::PERMISSIONS).await;
    let enter = async |by: &common::Client, n: usize, on: NaiveDate, reason: &str| {
        let id = membership(&w, n).await;
        let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
        let ask = json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": on, "fee_minor": PRICE * 2, "waive": true, "reason": reason });
        send(by, "POST", &format!("/v1/memberships/{id}/changes"), ask, Some(version.into())).await
    };
    let key = with_key(&w.app, harbor::auth::PERMISSIONS).await;
    assert_eq!(enter(&key, 0, first, "Agreed with them").await.status, StatusCode::FORBIDDEN, "a key never goes against the terms");
    assert_eq!(enter(&person, 0, first, "").await.status, StatusCode::UNPROCESSABLE_ENTITY, "not without a reason");
    let r = enter(&person, 0, first, "Agreed with them").await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let kept = "SELECT count(*) FROM memberships.membership_change WHERE $1::uuid IS NOT NULL AND kind = 'freeze' AND state = 'done' AND waived AND reason = 'Agreed with them' AND made_by ->> 'kind' = 'staff'";
    assert_eq!(w.number(kept).await, 1);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 4, "{:?}", all(&w).await);
    assert_eq!(all(&w).await.last().unwrap()["state"], "done");

    // The month of the others is billed, and theirs is now.
    for n in [0, 1] {
        let r = enter(&person, n, first - Duration::days(3), "Agreed with them").await;
        assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("on")), "{}", r.body);
        assert!(r.body["detail"].as_str().unwrap().starts_with("These days are on the bill of "), "{}", r.body);
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refusal_by_the_provider_and_a_restore_on_top_are_answered_each_on_its_own(pool: PgPool) {
    let mut w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    let run = w.looked(false).await;
    does(&w, run, "start").await;
    // The provider refuses the club before anybody is charged. The backup is from this moment.
    sql(&w, "UPDATE billing.run SET state = 'paused', refused = true, failure = 'Refused'").await;
    sql(&w, "INSERT INTO billing.provider_refusal (id, provider_account_id, said) SELECT gen_random_uuid(), id, 'Invalid API Key' FROM billing.provider_account WHERE state = 'on'").await;
    let (one, two) = (backup(&mut w).await, backup(&mut w).await);
    let works_again = async |w: &World| {
        let r = send(&w.desk, "POST", &format!("/v1/clubs/{}/billing/works-again", w.club), json!({ "runs": [run] }), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        work(w).await;
    };
    let failure = async |w: &World| w.get(&format!("/v1/billing/runs/{run}")).await["failure"].as_str().unwrap_or_default().to_owned();
    works_again(&w).await;
    assert_eq!(taken(&w).await, PRICE * 3);

    // First that the provider works again, then that the club goes on after the restore.
    work(&one).await;
    assert_eq!((taken(&one).await, failure(&one).await.as_str()), (PRICE * 3, "Refused"));
    works_again(&one).await;
    assert_eq!(taken(&one).await, PRICE * 3, "one answer is not enough");
    assert!(failure(&one).await.starts_with("The database was put back"), "{}", failure(&one).await);
    let let_go = "SELECT count(*) FROM billing.on_record WHERE club_id = $1 AND let_go IS NOT NULL";
    assert_eq!(one.number(let_go).await, 0);
    does(&one, run, "resume").await;
    assert_eq!(one.number(let_go).await, 1);

    // Letting the refused run go on says the same as that the provider works again, and nothing about the restore.
    let version = two.get(&format!("/v1/billing/runs/{run}")).await["version"].as_i64();
    send(&two.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": "resume" }), version).await;
    work(&two).await;
    assert_eq!((taken(&two).await, two.number(let_go).await), (PRICE * 3, 0), "{}", failure(&two).await);
    assert!(failure(&two).await.starts_with("The database was put back"), "{}", failure(&two).await);
    does(&two, run, "resume").await;
    assert_eq!(two.number(let_go).await, 1);
    gone(one).await;
    gone(two).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_whose_day_passed_without_a_run_is_named_until_one_takes_it(pool: PgPool) {
    let w = world(app(pool), &["good"; 2]).await;
    on(&w).await;
    let (this, before, long_ago) = (month().0, month().0 - Months::new(1), month().0 - Months::new(2));
    assert_eq!(about(&w).await["late"], json!([]));
    // It has been on for two months, and was paused all the time.
    sqlx::query("UPDATE billing.by_itself_time SET from_month = $2 WHERE club_id = $1").bind(w.club).bind(long_ago).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.by_itself SET month = $2, hour = 0 WHERE club_id = $1").bind(w.club).bind(long_ago).execute(&w.pool).await.unwrap();
    let one = |month: NaiveDate, too_far: bool| json!({ "month": month, "too_far": too_far });
    assert_eq!(about(&w).await["late"], json!([one(long_ago, true), one(before, false)]), "the run of this month is about to come");
    w.done("POST", &path(&w), json!({ "action": "pause" })).await;
    due(&w, Duration::hours(-1)).await;
    assert_eq!(about(&w).await["late"], json!([one(long_ago, true), one(before, false)]), "the hour of this month has not come");
    // The usual day is the first, so on any day of a month its hour has passed.
    sqlx::query("UPDATE billing.by_itself SET month = $2, once_at = NULL, day = 1 WHERE club_id = $1")
        .bind(w.club)
        .bind(long_ago)
        .execute(&w.pool)
        .await
        .unwrap();
    let all_three = json!([one(long_ago, true), one(before, false), one(this, false)]);
    assert_eq!(about(&w).await["late"], all_three);
    // Each is said once.
    for month in [long_ago, before, this, this] {
        work(&w).await;
        let said: Option<NaiveDate> =
            sqlx::query_scalar("SELECT said_late FROM billing.by_itself WHERE club_id = $1").bind(w.club).fetch_one(&w.pool).await.unwrap();
        assert_eq!(said, Some(month));
    }
    nobody_billed(&w).await;

    // The run of this month takes in the one before.
    w.done("POST", &path(&w), json!({ "action": "go_on" })).await;
    due(&w, Duration::minutes(1)).await;
    work(&w).await;
    assert_eq!(about(&w).await["late"], json!([one(long_ago, true)]));

    // Switching it off and on again hides nothing.
    let bills = async |bills: bool| {
        let version = about(&w).await["version"].as_i64();
        let r = send(&w.desk, "PUT", &path(&w), json!({ "bills": bills }), version).await;
        assert_eq!((r.status, &r.body["late"]), (StatusCode::OK, &json!([one(long_ago, true)])), "{}", r.body);
    };
    bills(false).await;
    let times = "SELECT from_month::text || ' ' || coalesce(until_month::text, 'now') FROM billing.by_itself_time WHERE club_id = $1 ORDER BY from_month";
    let next = this + Months::new(1);
    assert_eq!(w.text(times).await, [format!("{long_ago} {next}")]);
    bills(true).await;
    assert_eq!(w.text(times).await, [format!("{long_ago} {next}"), format!("{next} now")]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_are_told_the_billing_day_and_not_charged_before_it(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on(&w).await;
    new_price_of(&w, 2, PRICE * 10).await;
    due(&w, Duration::days(-2)).await;
    work(&w).await;
    sqlx::query("INSERT INTO messages.club_rule (club_id, sends_from) VALUES ($1, '2020-01-01')").bind(w.club).execute(&w.pool).await.unwrap();
    let told = async || {
        w.app.run(Job::Remind, None).await.unwrap();
        w.number("SELECT count(*) FROM messages.reminded r JOIN billing.run_item i ON i.id = r.subject_id JOIN billing.by_itself b ON b.club_id = $1 WHERE r.due = (b.once_at AT TIME ZONE 'America/New_York')::date::text").await
    };
    sql(&w, "UPDATE billing.by_itself SET paused_at = now(), paused_by = '{}'").await;
    assert_eq!(told().await, 0, "nobody is told a day on which nothing happens");
    sql(&w, "UPDATE billing.by_itself SET paused_at = NULL, paused_by = NULL").await;
    assert_eq!(told().await, 2, "whoever waits for an answer is not told an amount");
    assert_eq!(told().await, 2, "once");

    // The billing day is moved forward after that.
    due(&w, Duration::minutes(1)).await;
    work(&w).await;
    let run = all(&w).await.pop().unwrap();
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("ready"), 0), "{run}");
    assert!(run["stopped"].as_str().unwrap().starts_with("Members were told their money is taken on "), "{run}");
    sql(&w, "UPDATE messages.reminded SET due = (current_date - 1)::text").await;
    work(&w).await;
    let run = all(&w).await.pop().unwrap();
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 2), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_provider_that_refuses_the_club_stops_the_run_until_a_person_says_it_works_again(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    let refuse = "INSERT INTO billing.provider_refusal (id, provider_account_id, said) SELECT gen_random_uuid(), id, 'Invalid API Key' FROM billing.provider_account WHERE state = 'on'";
    let again = async |runs: &[&Value]| {
        let r = send(&w.desk, "POST", &format!("/v1/clubs/{}/billing/works-again", w.club), json!({ "runs": runs }), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    };
    sql(&w, refuse).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), run["cannot_charge"].is_string()), (Some("ready"), true), "{run}");
    assert_eq!(run["stopped"], run["cannot_charge"], "{run}");
    nobody_billed(&w).await;

    // It is refused again while the run is billing. Only what stopped it is said, and once.
    again(&[]).await;
    sql(&w, "UPDATE billing.run SET stopped = NULL, told_at = NULL, state = 'paused', refused = true, failure = 'Refused', started_at = now(), started_by = '{\"kind\": \"harbor\", \"name\": \"Harbor\"}'").await;
    sql(&w, refuse).await;
    work(&w).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND refused AND state = 'paused' AND told_at IS NULL").await, 1);
    assert_eq!(w.get(&format!("/v1/billing?club_id={}", w.club)).await["stopped"], json!(1));
    nobody_billed(&w).await;
    again(&[&run["id"]]).await;
    work(&w).await;
    all_once(&w).await;
    let run = run_of(&w).await;
    assert_eq!((&run["started_by"], &run["refused"]), (&json!("Harbor"), &json!(false)), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_tax_rate_with_a_digit_too_many_stops_the_run(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 887_500, "starts_on": "2020-01-01" } })).await;
    let plan = w.get(&format!("/v1/clubs/{}/billing", w.club)).await["plans"][0]["plan_id"].clone();
    w.set(json!({ "plan": { "plan_id": plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    on_and_due(&w).await;
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), run["stopped"].as_str()), (Some("ready"), Some("Tax adds 88.7 percent to the bills. Check the tax rates.")), "{run}");
    nobody_billed(&w).await;
}

async fn list_price(w: &World, plan: Uuid, minor: i64) {
    let currency: String = sqlx::query_scalar("SELECT currency::text FROM platform.club WHERE id = $1").bind(w.club).fetch_one(&w.pool).await.unwrap();
    let item = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, 'price')").bind(item).execute(&w.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by) VALUES ($1, $2, 1, 'Gold', $3, '{}', '2020-01-01', 'import', '[]', '{}')",
    )
    .bind(Uuid::now_v7())
    .bind(item)
    .bind(json!({ "product": [plan], "amount": { "amount_minor": minor, "currency": currency } }))
    .execute(&w.pool)
    .await
    .unwrap();
}

/// The member has an extra from the first of a month on.
async fn extra(w: &World, n: usize, on: NaiveDate, name: &str, amount_minor: i64) {
    let what = What::AddAddon { addon_id: Uuid::now_v7(), name: name.into(), amount_minor, cadence: Cadence::Monthly, until: None, while_frozen: true };
    change(w, n, on, what).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_with_a_zero_too_many_is_asked_about_once_in_a_small_club(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    on_and_due(&w).await;
    let (first, locker) = (month().0, PRICE / 2);
    extra(&w, 0, first, "Locker", locker).await;
    extra(&w, 1, first, "Locker", locker).await;
    // Two who have it anew, written a little differently.
    extra(&w, 2, first, "Locker", locker * 10).await;
    extra(&w, 3, first, "locker ", locker * 10).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), &run["stopped"], w.provider_took().await), (Some("done"), &Value::Null, PRICE * 3 + locker * 2), "{run}");
    let asked = &run["prices"];
    assert_eq!((asked.as_array().unwrap().len(), asked[0]["members"].as_i64(), asked[0]["was_minor"].as_i64()), (1, Some(2), Some(locker)), "{asked}");
    assert!(asked[0]["name"].as_str().unwrap().eq_ignore_ascii_case("locker") && asked[0]["changed_by"].is_string(), "{asked}");
    let r = says(&w.desk, &run, locker * 10, true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    assert_eq!((w.provider_took().await, all(&w).await.len()), (PRICE * 5 + locker * 22, 1));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_extra_of_its_name_is_held_against_the_plan_and_can_be_taken_back(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    extra(&w, 0, month().0, "Towels", PRICE * 6).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!(
        (w.provider_took().await, run["prices"][0]["name"].as_str(), &run["prices"][0]["was_minor"]),
        (PRICE * 2, Some("Towels"), &Value::Null),
        "{run}"
    );
    let r = says(&w.desk, &run, PRICE * 6, false).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    typed_long_ago(&w).await;
    let r = undo(&w, 0).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 3);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_first_extra_paid_once_or_yearly_or_beside_a_free_plan_is_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"; 7]).await;
    on_and_due(&w).await;
    let add = async |n: usize, name: &str, amount_minor: i64, cadence: Cadence| {
        let what = What::AddAddon { addon_id: Uuid::now_v7(), name: name.into(), amount_minor, cadence, until: None, while_frozen: true };
        change(&w, n, month().0, what).await;
    };
    add(0, "Course", PRICE * 5 + 1, Cadence::Once).await;
    add(1, "Lesson", PRICE * 5, Cadence::Once).await;
    add(2, "Court", PRICE * 12 + 1, Cadence::Yearly).await;
    add(3, "Cabin", PRICE * 12, Cadence::Yearly).await;
    price(&w, 4, 0).await;
    add(4, "Towels", PRICE / 10, Cadence::Monthly).await;
    // Two with the same mistake do not make it the usual price.
    add(5, "Sauna", PRICE * 6, Cadence::Monthly).await;
    add(6, "Sauna", PRICE * 6, Cadence::Monthly).await;
    let run = w.looked(false).await;
    let run = w.get(&format!("/v1/billing/runs/{run}")).await;
    let mut asked: Vec<&str> = run["prices"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    asked.sort_unstable();
    assert_eq!(asked, ["Course", "Court", "Sauna", "Towels"], "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_that_costs_far_more_than_it_was_billed_at_is_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    on_and_due(&w).await;
    extra(&w, 0, month().0, "Locker", PRICE / 10).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 3 + PRICE / 10);
    let next = month().0 + Months::new(1);
    let old: Uuid =
        sqlx::query_scalar("SELECT (details ->> 'addon_id')::uuid FROM memberships.membership_change WHERE membership_id = $1 AND kind = 'add_addon'")
            .bind(membership(&w, 0).await)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    change(&w, 0, next, What::EndAddon { addon_id: old }).await;
    // Below the price of the plan, so only what was paid for it says that it is a slip.
    extra(&w, 0, next, "Locker", PRICE).await;
    let run = w.looked_at(next, false).await;
    let run = w.get(&format!("/v1/billing/runs/{run}")).await;
    let asked = &run["prices"];
    assert_eq!((asked[0]["price_minor"].as_i64(), asked[0]["was_minor"].as_i64(), asked[1].is_null()), (Some(PRICE), Some(PRICE / 10), true), "{asked}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn in_a_small_plan_what_the_few_paid_counts_when_the_list_is_wrong(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    let new = membership(&w, 2).await;
    let plan: Uuid = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(new).fetch_one(&w.pool).await.unwrap();
    list_price(&w, plan, PRICE * 10).await;
    w.let_days_go_back().await;
    w.made_here(new).await;
    sqlx::query("UPDATE memberships.membership SET starts_on = $2, billed_through = NULL WHERE id = $1")
        .bind(new)
        .bind(month().0)
        .execute(&w.pool)
        .await
        .unwrap();
    for table in ["membership_price_line", "membership_person"] {
        let sql = format!("UPDATE memberships.{table} SET starts_on = $2 WHERE membership_id = $1");
        sqlx::query(AssertSqlSafe(sql)).bind(new).bind(month().0).execute(&w.pool).await.unwrap();
    }
    price(&w, 2, PRICE * 10).await;
    on_and_due(&w).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!(
        (w.provider_took().await, run["prices"][0]["members"].as_i64(), run["prices"][0]["was_minor"].as_i64()),
        (PRICE * 2, Some(1), Some(PRICE)),
        "{run}"
    );
}

/// A run that is over, with two members whose new price nobody has answered for.
async fn two_wait(pool: PgPool) -> (World, Value) {
    let w = world(app(pool), &["good"; 6]).await;
    on_and_due(&w).await;
    for n in 0..2 {
        new_price_of(&w, n, PRICE * 10).await;
    }
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 4), "{run}");
    (w, run)
}

const A_MOMENT: std::time::Duration = std::time::Duration::from_millis(1500);

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_while_a_new_run_begins_waits_for_that_run(pool: PgPool) {
    let (w, run) = two_wait(pool).await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.club_settings WHERE club_id = $1 FOR UPDATE").bind(w.club).execute(&mut *tx).await.unwrap();
    let new = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by) SELECT $1, club_id, period_start, period_end, 'ready', created_by FROM billing.run WHERE club_id = $2")
        .bind(new)
        .bind(w.club)
        .execute(&mut *tx)
        .await
        .unwrap();
    let begins = async {
        tokio::time::sleep(A_MOMENT).await;
        tx.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(says(&w.desk, &run, PRICE * 10, true), begins);
    assert_eq!((r.status, r.body["state"].as_str()), (StatusCode::OK, Some("done")), "{}", r.body);
    let held = w.get(&format!("/v1/billing/runs/{}/items?state=held", run["id"].as_str().unwrap())).await;
    assert!(held["count"] == 2 && held["items"][0]["note"].as_str().unwrap().starts_with("A person confirmed the amount. Harbor bills them"), "{held}");
    sqlx::query("UPDATE billing.run SET state = 'dropped' WHERE id = $1").bind(new).execute(&w.pool).await.unwrap();
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 24);
    w.sound().await;
}

/// In the last days before the next month is billed, that month is worked out already and the daily try gives way to it. A yes bills
/// at once when nothing is worked out yet, and otherwise the next run takes both months.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_in_the_last_days_before_the_next_run_bills_each_month_once(pool: PgPool) {
    let app = app(pool);
    for (name, first) in [("a", "the next month"), ("b", "the yes"), ("c", "the daily try after a correction")] {
        let w = club(app.clone(), name, &["good"; 4]).await;
        on_and_due(&w).await;
        sqlx::query("UPDATE billing.by_itself SET limit_percent = 1000 WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
        new_price(&w, PRICE * 6).await;
        work(&w).await;
        let run = all(&w).await[0].clone();
        assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 3), "{first}: {run}");
        let item = aside(&w, &run).await;
        let next = month().0 + Months::new(1);
        let worked_out = async || {
            due_for(&w, next, -Duration::days(2)).await;
            a_day_later(&w).await;
            work(&w).await;
        };
        if first == "the next month" {
            worked_out().await;
            assert_eq!((all(&w).await.len(), w.provider_took().await), (2, PRICE * 3), "{first}");
        }
        let (by_then, a_month) = match first {
            "the next month" => (3, 9),
            "the yes" => (9, 9),
            _ => (4, 4),
        };
        if first != "the daily try after a correction" {
            let r = confirms(&w.desk, &run, &item, PRICE * 6).await;
            assert_eq!(r.status, StatusCode::OK, "{first}: {}", r.body);
        } else {
            assert_eq!(undo(&w, 0).await.status, StatusCode::OK);
            // It has only worked out who is left when the last days begin.
            a_day_later(&w).await;
            by_itself::look(&program(&w.app).await).await.unwrap();
            assert_eq!(all(&w).await.len(), 2, "{first}");
        }
        for _ in 0..3 {
            worked_out().await;
        }
        assert_eq!(w.provider_took().await, PRICE * by_then, "{first}: {:?}", all(&w).await);

        due_for(&w, next, Duration::zero()).await;
        for _ in 0..3 {
            work(&w).await;
            a_day_later(&w).await;
        }
        assert_eq!(w.provider_took().await, PRICE * a_month * 2, "{first}: {:?}", all(&w).await);
        let twice = "SELECT count(*) FROM (SELECT 1 FROM billing.billed_days WHERE club_id = $1 GROUP BY membership_id, first_day HAVING count(*) > 1) x";
        assert_eq!(w.number(twice).await, 0, "{first}");
        assert_eq!(w.number("SELECT count(*) FROM billing.billed_days WHERE club_id = $1").await, 8, "{first}: four members, two months");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_while_the_run_bills_somebody_else_waits_its_turn(pool: PgPool) {
    let (w, run) = two_wait(pool).await;
    let id: Uuid = run["id"].as_str().unwrap().parse().unwrap();
    sqlx::query("UPDATE billing.run SET state = 'running' WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
    // As when a group is billed: the run first, then its payers.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.run WHERE id = $1 FOR SHARE").bind(id).execute(&mut *tx).await.unwrap();
    let bills = async {
        tokio::time::sleep(A_MOMENT).await;
        sqlx::query("SELECT 1 FROM billing.run_item WHERE run_id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(says(&w.desk, &run, PRICE * 10, true), bills);
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 24);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_after_one_of_them_was_corrected_and_billed_bills_only_the_other(pool: PgPool) {
    let (w, run) = two_wait(pool).await;
    let r = undo(&w, 0).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!((w.provider_took().await, all(&w).await.len()), (PRICE * 5, 2));
    let r = says(&w.desk, &run, PRICE * 10, true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 15);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 6);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_wrong_price_in_the_list_is_no_measure_for_itself(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    let plan: Uuid =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    list_price(&w, plan, PRICE * 10).await;
    on_and_due(&w).await;
    new_price(&w, PRICE * 10).await;
    work(&w).await;
    let run = run_of(&w).await;
    assert_eq!(
        (w.provider_took().await, run["prices"][0]["members"].as_i64(), run["prices"][0]["was_minor"].as_i64()),
        (PRICE * 5, Some(1), Some(PRICE)),
        "{run}"
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_that_came_with_the_files_is_looked_at_as_well(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    on_and_due(&w).await;
    sqlx::query("INSERT INTO memberships.brought_price (id, membership_id, starts_on, amount_minor) VALUES ($1, $2, $3, $4)")
        .bind(Uuid::now_v7())
        .bind(membership(&w, 0).await)
        .bind(month().0)
        .bind(PRICE * 10)
        .execute(&w.pool)
        .await
        .unwrap();
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert_eq!((run["state"].as_str(), w.provider_took().await), (Some("done"), PRICE * 3), "{run}");
    let item = aside(&w, &run).await;
    assert_eq!((item["raised"][0]["was_minor"].as_i64(), &item["raised"][0]["changed_by"]), (Some(PRICE), &Value::Null), "{item}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_far_above_the_others_waits_until_its_amount_is_confirmed(pool: PgPool) {
    let w = world(app(pool), &["good"; 11]).await;
    on_and_due(&w).await;
    // Each is within what an extra may cost, and together they are not.
    for name in ["Locker", "Towels", "Parking"] {
        extra(&w, 0, month().0, name, PRICE * 4).await;
    }
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 10);
    let run = all(&w).await[0].clone();
    let item = aside(&w, &run).await;
    assert_eq!(item["odd"], json!(["large"]), "{item}");
    let r = confirms(&w.desk, &run, &item, PRICE * 13).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!(w.provider_took().await, PRICE * 23);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_nobody_was_billed_the_run_pauses_and_leaves_no_one_out(pool: PgPool) {
    // One has no way to pay, and at the other something is broken.
    let w = world(app(pool), &["", "good"]).await;
    on_and_due(&w).await;
    let sql = format!(
        "CREATE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.account_id = '{}' THEN RAISE EXCEPTION 'broken'; END IF; RETURN NEW; END $$;
         CREATE TRIGGER breaks BEFORE INSERT ON billing.invoice FOR EACH ROW EXECUTE FUNCTION public.breaks();",
        w.accounts[1]
    );
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(&w.pool).await.unwrap();
    work(&w).await;
    let run = all(&w).await[0].clone();
    assert!(run["state"] == "paused" && run["failure"].is_string(), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paused_run_in_the_way_of_the_month_is_said_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    on(&w).await;
    let run = w.looked(false).await;
    does(&w, run, "start").await;
    does(&w, run, "pause").await;
    let next = month().0 + Months::new(1);
    due_for(&w, next, -Duration::days(1)).await;
    work(&w).await;
    let said = async || sqlx::query_scalar::<_, Option<NaiveDate>>("SELECT said_month FROM billing.by_itself").fetch_one(&w.pool).await.unwrap();
    assert_eq!(said().await, None, "its hour has not come");
    due_for(&w, next, Duration::minutes(1)).await;
    work(&w).await;
    assert_eq!(said().await, Some(next));
    assert_eq!(all(&w).await.len(), 1);
    nobody_billed(&w).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_the_database_was_put_back_nothing_starts_until_a_person_says_so(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    on_and_due(&w).await;
    // Harbor started a run that this database has never heard of.
    let mark = format!("moves/by-itself/{}.json", w.club);
    let started = json!({ "mark": Uuid::now_v7(), "club": w.club, "month": month().0, "run": Uuid::now_v7(), "written_at": Utc::now(), "asked": [] });
    w.app.files.put(&mark, serde_json::to_vec(&started).unwrap()).await.unwrap();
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_joining_fee_with_a_zero_too_many_is_asked_about_once_before_anybody_pays_it(pool: PgPool) {
    const WRONG: i64 = PRICE * 5 + 1;
    let w = world(app(pool), &["good"; 40]).await;
    on_and_due(&w).await;
    let club = Club { app: w.app.clone(), pool: w.pool.clone(), desk: with_person(&w.app, harbor::auth::PERMISSIONS).await };
    let today = harbor::billing::settings::today("America/New_York");
    let mut sold = Vec::new();
    for (n, fee) in [(0, WRONG), (1, WRONG), (2, PRICE * 5)] {
        let sql = "UPDATE catalog.plan SET joining_fee = jsonb_build_object('amount_minor', $1::bigint, 'currency', 'USD') RETURNING id";
        let plan: Uuid = sqlx::query_scalar(sql).bind(fee).fetch_one(&w.pool).await.unwrap();
        let who: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
        let ask = json!({ "plan_id": plan, "club_id": w.club, "holder_id": who, "payer_id": who, "starts_on": today, "reason": "Walked in" });
        club.price(&plan.to_string(), &[], PRICE, -1).await;
        let r = club.sell(ask).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        sold.push(r.body["id"].as_str().unwrap().to_owned());
    }
    let fees = "SELECT coalesce(sum(l.net_minor), 0)::bigint FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE i.club_id = $1 AND l.once_key LIKE 'once:%'";
    let bills = "SELECT count(*) FROM billing.invoice WHERE club_id = $1";
    work(&w).await;
    let run = run_of(&w).await;
    let asked = |run: &Value| {
        let p = &run["prices"];
        assert_eq!(p.as_array().unwrap().len(), 1, "{p}");
        (p[0]["kind"].as_str().unwrap().to_owned(), p[0]["price_minor"].as_i64().unwrap(), p[0]["members"].as_i64().unwrap())
    };
    assert_eq!(asked(&run), ("joining".into(), WRONG, 2), "five months are not asked about");
    assert_eq!((w.number(fees).await, w.number(bills).await), (PRICE * 5, 38), "{run}");

    let r = says(&w.desk, &run, WRONG, false).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let open = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    for m in open["months"].as_array().unwrap() {
        let beside: Vec<_> = m["raised"].as_array().unwrap().iter().map(|p| p["kind"].as_str().unwrap()).collect();
        let fee = m["joining_fee"].as_bool().unwrap();
        assert_eq!(beside, if fee { vec!["joining"] } else { vec![] }, "the question stands beside the fee and not beside the days: {m}");
    }

    // One is let go, and only the days are billed. The other one was right after all.
    let let_go = json!({ "amount_minor": WRONG, "joining_fee": true, "reason": "A zero too many" });
    w.done("POST", &format!("/v1/billing/unbilled/{}/{}/let-go", sold[0], month().0), let_go).await;
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!((w.number(fees).await, w.number(bills).await), (PRICE * 5, 39), "{:?}", all(&w).await);
    let run = run_of(&w).await;
    assert_eq!(asked(&run), ("joining".into(), WRONG, 1));
    let r = says(&w.desk, &run, WRONG, true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    a_day_later(&w).await;
    work(&w).await;
    assert_eq!((w.number(fees).await, w.number(bills).await), (PRICE * 5 + WRONG, 40), "{:?}", all(&w).await);
    w.sound().await;
}
