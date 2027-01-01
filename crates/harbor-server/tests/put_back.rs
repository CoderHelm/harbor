//! A database that was put back to an earlier state charges nobody by itself until a person says so. docs/backups.md promises it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use billing_help::{World, backup, goes_on, gone, paid, put_back, send, taken, world};
use common::{Client, app, program, with_key};
use harbor::app::App;
use harbor::billing::put_back::Home;
use harbor::billing::{self, debts, runs};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// The regular work of an hour.
async fn hour(w: &World) {
    billing::put_back::look(&program(&w.app).await).await.unwrap();
    debts::installments(&program(&w.app).await, w.club).await.unwrap();
    debts::daily(&program(&w.app).await, w.club).await.unwrap();
}

/// A club where everybody owes a month, with a card that works by now.
async fn owing(pool: PgPool, members: usize) -> World {
    let w = world(app(pool), &vec!["declined"; members]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    w
}

/// Three days go by, so the next try is due.
async fn three_days(w: &World) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 3").execute(&w.pool).await.unwrap();
}

async fn payments(w: &World) -> i64 {
    w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await
}

fn beside(w: &World) -> String {
    format!("moves/asked/{}.json", w.club)
}

async fn take(w: &World, more: Value) -> common::Reply {
    let method: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let mut body = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored", "method_id": method });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    send(&w.desk, "POST", "/v1/payments", body, None).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_try_that_was_paid_since_the_backup_is_not_made_again(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    three_days(&w).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    assert_eq!((taken(&w).await, w.owes(0).await), (PRICE, 0));

    for _ in 0..3 {
        hour(&copy).await;
    }
    assert_eq!((taken(&copy).await, copy.owes(0).await), (PRICE, PRICE), "nobody is charged a second time");
    let why = put_back(&copy).await;
    assert_eq!((why["why"].as_str(), why["knows_until"].is_string()), (Some("older"), true), "{why}");
    assert_eq!(copy.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'billing.put_back' AND $1 IS NOT NULL").await, 1);
    assert!(harbor::watch::overdue(&program(&copy.app).await).await.unwrap().iter().any(|(what, _)| *what == "billing_stopped"));
    assert_eq!(put_back(&w).await, Value::Null, "the install that was not restored goes on");
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_of_a_bill_that_was_paid_since_the_backup_is_not_charged_again(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice").fetch_one(&w.pool).await.unwrap();
    let today = billing::settings::today("America/New_York");
    let parts = json!({ "parts": [{ "due_on": today, "amount_minor": 4_000 }, { "due_on": today + chrono::Days::new(30), "amount_minor": PRICE - 4_000 }] });
    w.done("POST", &format!("/v1/invoices/{bill}/installments"), parts).await;
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 1").execute(&w.pool).await.unwrap();
    let copy = backup(&mut w).await;
    hour(&w).await;
    assert_eq!(taken(&w).await, 4_000);
    hour(&copy).await;
    hour(&copy).await;
    assert_eq!(taken(&copy).await, 4_000);
    assert!(put_back(&copy).await["id"].is_string());
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_before_the_first_run_knows_that_there_was_one(pool: PgPool) {
    let mut w = world(app(pool), &["good"]).await;
    let run = w.looked(false).await;
    let copy = backup(&mut w).await;
    w.say_start(run).await;
    runs::bill(&program(&w.app).await, run, None).await.unwrap();
    assert_eq!(taken(&w).await, PRICE);
    copy.say_start(run).await;
    runs::bill(&program(&copy.app).await, run, None).await.unwrap();
    assert_eq!(taken(&copy).await, PRICE, "nobody is charged a second time");
    assert_eq!(put_back(&copy).await["why"], "older");
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_restore_stops_it_again(pool: PgPool) {
    let mut w = owing(pool, 2).await;
    three_days(&w).await;
    let mut first = backup(&mut w).await;
    hour(&w).await;
    hour(&first).await;
    goes_on(&first).await;
    hour(&first).await;
    assert_eq!(put_back(&first).await, Value::Null, "what was compared stops nothing any more");

    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_declined'").execute(&first.pool).await.unwrap();
    let second = backup(&mut first).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&first.pool).await.unwrap();
    let before = taken(&first).await;
    take(&first, json!({ "more_than_owed": true, "again": true })).await;
    assert_eq!(taken(&first).await, before + PRICE);
    hour(&second).await;
    assert_eq!(put_back(&second).await["why"], "older");
    assert_eq!(second.number("SELECT count(*) FROM billing.put_back WHERE $1 IS NOT NULL").await, 2);
    gone(first).await;
    gone(second).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_the_file_nobody_is_charged(pool: PgPool) {
    let w = owing(pool, 1).await;
    // It is there but nobody can read it.
    w.app.files.put(&beside(&w), b"not what Harbor writes".to_vec()).await.unwrap();
    three_days(&w).await;
    assert!(billing::put_back::look(&program(&w.app).await).await.is_err());
    debts::daily(&program(&w.app).await, w.club).await.ok();
    assert_eq!((taken(&w).await, put_back(&w).await), (0, Value::Null), "it waits, and nothing was found yet");

    w.app.files.put(&beside(&w), b"[]".to_vec()).await.unwrap();
    hour(&w).await;
    let took = taken(&w).await;
    sqlx::query("UPDATE billing.on_record SET asked_kept = true").execute(&w.pool).await.unwrap();
    w.app.files.delete(&beside(&w)).await.unwrap();
    hour(&w).await;
    assert_eq!((taken(&w).await, put_back(&w).await["why"].as_str()), (took, Some("older")), "the file that was there is gone");
}

/// The same club on a server that says which install it is.
async fn on_install(w: &World, id: &str, from_snapshot: bool) -> World {
    let app = App { home: Arc::new(Home::new(Some(id), from_snapshot)), ..w.app.clone() };
    let desk = common::with_person(&app, billing_help::EVERYTHING).await;
    World { app, pool: w.pool.clone(), desk, club: w.club, accounts: w.accounts.clone() }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_of_an_install_that_was_never_restored_stops_nothing(pool: PgPool) {
    let w = owing(pool, 2).await;
    three_days(&w).await;
    // Everything was here before the update that brought the question.
    sqlx::query("UPDATE billing.home SET older = true, install = NULL").execute(&w.pool).await.unwrap();
    let new = on_install(&w, "tidewater", false).await;
    // A server of the release before is still there beside the new one.
    let (_, _, _) = tokio::join!(hour(&w), hour(&new), hour(&new));
    assert_eq!((taken(&w).await, put_back(&new).await), (PRICE * 2, Value::Null));
    let kept: Option<String> = sqlx::query_scalar("SELECT install FROM billing.home").fetch_one(&w.pool).await.unwrap();
    assert!(kept.is_some_and(|id| id.len() == 64 && !id.contains("tidewater")), "only a fingerprint is kept");
    // The next update, and a server that was told nothing.
    hour(&on_install(&w, "tidewater", false).await).await;
    hour(&w).await;
    assert_eq!(put_back(&new).await, Value::Null);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_database_on_another_install_waits_for_a_person(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    hour(&on_install(&w, "first", false).await).await;
    let took = taken(&w).await;
    let second = on_install(&w, "second", true).await;
    for _ in 0..2 {
        let (_, _) = tokio::join!(hour(&second), hour(&second));
    }
    let now = put_back(&second).await;
    assert_eq!((now["why"].as_str(), taken(&w).await), (Some("elsewhere"), took), "{now}");
    assert!(!now.to_string().contains("second"));
    assert_eq!(second.number("SELECT count(*) FROM billing.put_back WHERE $1 IS NOT NULL").await, 1);
    goes_on(&second).await;
    hour(&second).await;
    assert_eq!(put_back(&second).await, Value::Null);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_snapshot_from_before_the_question_waits_as_well(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    sqlx::query("UPDATE billing.home SET older = true, install = NULL").execute(&w.pool).await.unwrap();
    let new = on_install(&w, "second", true).await;
    hour(&new).await;
    assert_eq!((taken(&w).await, put_back(&new).await["why"].as_str()), (0, Some("elsewhere")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_who_just_signed_in_resumes(pool: PgPool) {
    let w = owing(pool, 1).await;
    assert!(billing::put_back::restored(&program(&w.app).await).await.unwrap());
    assert!(!billing::put_back::restored(&program(&w.app).await).await.unwrap(), "said twice, it is one");
    let now = put_back(&w).await;
    assert_eq!(now["why"], "restored");
    let path = format!("/v1/billing/put-back/{}/go-on", now["id"].as_str().unwrap());
    for rights in [&["billing.write", "settings.manage"][..], &["*"][..]] {
        assert_eq!(send(&with_key(&w.app, rights).await, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
    }
    let staff = common::with_person(&w.app, &["billing.write"]).await;
    assert_eq!(send(&staff, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
    assert!(put_back(&w).await["id"].is_string());

    // The other buttons that let something charge again lead here.
    let by_itself = format!("/v1/clubs/{}/billing/by-itself", w.club);
    w.done("PUT", &by_itself, json!({ "bills": true })).await;
    w.done("POST", &by_itself, json!({ "action": "pause", "reason": "We look at it" })).await;
    let no = w.ask("POST", &by_itself, json!({ "action": "go_on" })).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    goes_on(&w).await;
    w.done("POST", &by_itself, json!({ "action": "go_on" })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_are_warned_once_and_a_key_takes_nothing(pool: PgPool) {
    let w = owing(pool, 1).await;
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    let no = take(&w, json!({})).await;
    assert_eq!((no.status, no.body["field"].as_str(), taken(&w).await), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_restore"), 0), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("earlier"), "{}", no.body);

    let key = with_key(&w.app, &["billing.write", "billing.read"]).await;
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "despite_restore": true });
    let no = send(&key, "POST", "/v1/payments", cash, None).await;
    assert_eq!((no.status, w.owes(0).await), (StatusCode::CONFLICT, PRICE), "{}", no.body);

    let yes = take(&w, json!({ "despite_restore": true })).await;
    assert_eq!((yes.status, taken(&w).await, w.owes(0).await), (StatusCode::CREATED, PRICE, 0), "{}", yes.body);
    // Giving money back stays possible.
    let payment = yes.body["id"].as_str().unwrap();
    let back = w.ask("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "amount_minor": 100, "reason": "Asked for it" })).await;
    assert!(back.status.is_success(), "{}", back.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_reads_that_nothing_was_charged(pool: PgPool) {
    let w = owing(pool, 1).await;
    let made = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[0]), json!({ "kind": "card" })).await;
    let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    let no = Client::new(&w.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    let said = no.body["detail"].as_str().unwrap();
    assert!(said.contains("Nothing was charged") && !said.contains("database"), "{said}");
    assert_eq!((payments(&w).await, taken(&w).await), (1, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_from_before_the_restore_comes_back_with_its_notice(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    three_days(&w).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    let (payment, state, _) = w.last(0).await;
    assert_eq!((state.as_str(), payments(&copy).await), ("paid", 1));
    hour(&copy).await;
    for _ in 0..2 {
        assert!(copy.notice(paid(payment, PRICE), "n1").await.is_success());
    }
    assert_eq!((copy.last(0).await.0, copy.last(0).await.1.as_str(), copy.owes(0).await), (payment, "paid", 0));
    goes_on(&copy).await;
    hour(&copy).await;
    assert_eq!(taken(&copy).await, PRICE);
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_person_resumed_everything_goes_on_as_it_was(pool: PgPool) {
    let w = owing(pool, 1).await;
    w.done("PUT", &format!("/v1/clubs/{}/billing/by-itself", w.club), json!({ "bills": true })).await;
    three_days(&w).await;
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    hour(&w).await;
    assert_eq!((taken(&w).await, payments(&w).await), (0, 1), "no try, and none is counted");
    let about = w.get(&format!("/v1/clubs/{}/billing/by-itself", w.club)).await;
    assert_eq!((about["bills"].as_bool(), &about["paused_by"]), (Some(true), &Value::Null), "{about}");
    goes_on(&w).await;
    hour(&w).await;
    assert_eq!((taken(&w).await, w.owes(0).await), (PRICE, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_without_an_answer_ends_once_and_is_not_made_while_it_waits(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_lost'").execute(&w.pool).await.unwrap();
    hour(&w).await;
    assert_eq!((payments(&w).await, taken(&w).await), (2, 0));
    // It was saved, and never reached the provider. The card would work now.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET state = 'sent' WHERE id = $1").bind(w.last(0).await.0).execute(&w.pool).await.unwrap();
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    for _ in 0..3 {
        billing::payments::loose_ends(&program(&w.app).await, w.club, None).await.unwrap();
        hour(&w).await;
    }
    let asked = w.number("SELECT count(*) FROM billing.provider_ask WHERE $1 IS NOT NULL").await;
    assert!((taken(&w).await, payments(&w).await) == (0, 2) && asked < 12, "{asked} questions");
    assert_eq!(w.owes(0).await, PRICE);
    goes_on(&w).await;
    three_days(&w).await;
    hour(&w).await;
    billing::payments::loose_ends(&program(&w.app).await, w.club, None).await.unwrap();
    assert!(taken(&w).await <= PRICE, "once at the most");
    w.sound().await;
}
