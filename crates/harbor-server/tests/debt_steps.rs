//! What was done about a debt is never done again because a club changed its steps.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, dispute, send, world};
use chrono::Days;
use common::{Client, app, with_key};
use harbor::billing::debts;
use harbor::db::MIGRATIONS;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn retry(day: i32) -> Value {
    json!({ "after_days": day, "action": "retry" })
}

fn message(day: i32, name: &str) -> Value {
    json!({ "after_days": day, "action": "message", "message": name })
}

fn other(day: i32, action: &str) -> Value {
    json!({ "after_days": day, "action": action })
}

/// The steps a club starts with, with some of them changed.
fn usual(change: impl Fn(&mut Vec<Value>)) -> Vec<Value> {
    let mut steps = vec![message(0, "payment_failed"), retry(3), retry(7), message(8, "still_owed"), other(14, "block"), other(21, "person")];
    change(&mut steps);
    steps
}

async fn save(w: &World, steps: Vec<Value>) {
    w.set(json!({ "steps": steps })).await;
}

/// The daily work, twice, since what follows a try waits for its answer.
async fn night(w: &World) {
    for _ in 0..2 {
        debts::daily(&w.app, w.club).await.unwrap();
    }
}

/// Everything that was written down becomes this many days older.
async fn wait(w: &World, days: i32) {
    for sql in [
        "UPDATE billing.debt_case SET opened_on = opened_on - $1, created_at = created_at - $1 * interval '1 day', promised_on = promised_on - $1",
        "UPDATE billing.debt_step SET set_at = set_at - $1 * interval '1 day'",
        "UPDATE billing.debt_step_done SET done_on = done_on - $1",
        "UPDATE billing.payment SET tried_on = tried_on - $1",
    ] {
        sqlx::query(sql).bind(days).execute(&w.pool).await.unwrap();
    }
}

/// Each day up to this one, with its work.
async fn live(w: &World, days: i32) {
    for _ in 0..days {
        wait(w, 1).await;
        night(w).await;
    }
}

/// What the member and the staff noticed: the messages in order, and how often the card was tried by a step.
async fn noticed(w: &World) -> (Vec<String>, i64) {
    let told = w
        .text(
            "SELECT CASE e.type WHEN 'debt.message_due' THEN e.data ->> 'message' WHEN 'account.blocked' THEN 'block' ELSE 'person' END FROM platform.outbox_event e
             JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND e.type IN ('debt.message_due', 'account.blocked', 'debt.needs_a_person') ORDER BY e.occurred_at, e.id",
        )
        .await;
    (told, w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND cause = 'retry'").await)
}

fn told(names: &[&str], tries: i64) -> (Vec<String>, i64) {
    (names.iter().map(|n| n.to_string()).collect(), tries)
}

/// The list as a club sees it: the day and what happens.
async fn list(w: &World) -> Vec<String> {
    let all = w.get(&format!("/v1/clubs/{}/billing", w.club)).await;
    all["steps"].as_array().unwrap().iter().map(|s| format!("{} {}", s["after_days"], s["message"].as_str().or(s["action"].as_str()).unwrap())).collect()
}

/// Somebody whose card has no money, on the eighth day of their debt. Four steps were taken.
async fn eight_days(pool: PgPool) -> World {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    night(&w).await;
    live(&w, 8).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 2));
    w
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn saving_the_same_steps_does_nothing(pool: PgPool) {
    let w = eight_days(pool).await;
    for _ in 0..3 {
        save(&w, usual(|_| {})).await;
        night(&w).await;
        live(&w, 1).await;
    }
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 2));
    // What was still to come is, once.
    live(&w, 12).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed", "block", "person"], 2));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_step_that_was_taken_can_be_moved(pool: PgPool) {
    let w = eight_days(pool).await;
    save(&w, usual(|s| s[2] = retry(9))).await;
    night(&w).await;
    save(&w, usual(|s| (s[2], s[3]) = (retry(10), message(11, "still_owed")))).await;
    live(&w, 5).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 2));
    // One that was not taken yet comes on its new day. One that is moved to a day gone by does not come late.
    save(&w, usual(|s| (s[4], s[5]) = (other(15, "block"), other(12, "person")))).await;
    live(&w, 1).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 2));
    live(&w, 10).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed", "block"], 2));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_step_counts_for_who_reaches_its_day_later(pool: PgPool) {
    let w = eight_days(pool).await;
    // The fifth day has passed and the eighth is today.
    save(&w, usual(|s| s.extend([message(5, "reminder"), retry(6), message(8, "today"), message(10, "last_call"), retry(12)]))).await;
    night(&w).await;
    live(&w, 1).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 2));
    live(&w, 4).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed", "last_call"], 3));

    // A debt that begins after the change gets all of it, also what is for its first day.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" })).await;
    sqlx::query("DELETE FROM platform.outbox_event").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_declined'").execute(&w.pool).await.unwrap();
    save(&w, vec![message(0, "hello"), message(2, "reminder")]).await;
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 500 }] })).await;
    w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 500, "how": "stored" })).await;
    night(&w).await;
    assert_eq!(noticed(&w).await.0, ["hello"]);
    live(&w, 3).await;
    assert_eq!(noticed(&w).await.0, ["hello", "reminder"]);
    w.sound().await;
}

/// The bank took the money back, so nothing is charged until somebody has looked. Meanwhile the steps change.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn steps_that_change_while_somebody_has_to_look_charge_once_after_they_did(pool: PgPool) {
    let app = app(pool);
    let changes: [(&str, Vec<Value>); 4] = [
        ("same", usual(|_| {})),
        ("moved", usual(|s| s[1] = retry(4))),
        ("more", usual(|s| s.extend([message(2, "reminder"), retry(5)]))),
        ("none", vec![message(0, "payment_failed")]),
    ];
    for (name, steps) in changes {
        let w = club(app.clone(), name, &["good"]).await;
        w.billed().await;
        let payment = w.last(0).await.0;
        for state in ["open", "back", "lost"] {
            w.notice(dispute(payment, PRICE, state), &Uuid::now_v7().to_string()).await;
        }
        night(&w).await;
        live(&w, 6).await;
        let before = noticed(&w).await;
        assert_eq!((before.1, w.owes(0).await), (0, PRICE), "{name}");
        save(&w, steps).await;
        night(&w).await;
        assert_eq!(noticed(&w).await, before, "{name}: nothing happens because of the change");
        assert_eq!(w.get(&format!("/v1/billing/debts?filter=person&club_id={}", w.club)).await["count"], 1, "{name}");

        w.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": "allow", "reason": "They called, it was a mistake" })).await;
        night(&w).await;
        live(&w, 9).await;
        assert_eq!(noticed(&w).await, (before.0, 1), "{name}: one try, and nothing said twice");
        assert_eq!(w.owes(0).await, 0, "{name}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_step_can_be_taken_out_and_put_back(pool: PgPool) {
    let w = eight_days(pool).await;
    save(&w, usual(|s| drop(s.drain(2..4)))).await;
    night(&w).await;
    live(&w, 1).await;
    // Back on their own day, and then on one that is still to come.
    save(&w, usual(|_| {})).await;
    night(&w).await;
    save(&w, vec![]).await;
    night(&w).await;
    assert!(list(&w).await.is_empty());
    save(&w, usual(|s| (s[2], s[3]) = (retry(10), message(11, "still_owed")))).await;
    live(&w, 4).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 2));
    live(&w, 1).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed", "block"], 2));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_step_held_back_by_a_promise_still_comes(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    night(&w).await;
    let debt = w.get("/v1/billing/debts").await["debts"][0]["id"].as_str().unwrap().to_string();
    let until = harbor::billing::settings::today("America/New_York") + Days::new(9);
    w.done("POST", &format!("/v1/billing/debts/{debt}/promise"), json!({ "on": until })).await;
    live(&w, 9).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed"], 0));
    save(&w, usual(|s| s.push(message(30, "last_call")))).await;
    live(&w, 1).await;
    assert_eq!(noticed(&w).await, told(&["payment_failed", "still_owed"], 1));
    w.sound().await;
}

/// Whether each message that was due says that Harbor tries again, in order.
async fn announced(w: &World) -> Vec<bool> {
    let sql = "SELECT (e.data ->> 'will_try_again')::bool FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id
        WHERE a.club_id = $1 AND e.type = 'debt.message_due' ORDER BY e.occurred_at, e.id";
    sqlx::query_scalar(sql).bind(w.club).fetch_all(&w.pool).await.unwrap()
}

/// Whether the page tells staff to announce another try.
async fn page_says(w: &World) -> bool {
    let found = w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await;
    found["debts"][0]["to_say"].as_str().unwrap().contains("We will try")
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_try_is_announced_only_when_one_comes(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    night(&w).await;
    assert_eq!((announced(&w).await, page_says(&w).await), (vec![true], true), "two tries are left");
    live(&w, 3).await;
    assert_eq!((noticed(&w).await.1, page_says(&w).await), (1, true), "one is left");
    live(&w, 5).await;
    assert_eq!((noticed(&w).await.1, announced(&w).await, page_says(&w).await), (2, vec![true, false], false), "none is left");
    live(&w, 5).await;
    assert_eq!(noticed(&w).await.1, 2, "and none came");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_try_is_announced_while_a_person_has_to_look(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    for state in ["open", "back", "lost"] {
        w.notice(dispute(payment, PRICE, state), &Uuid::now_v7().to_string()).await;
    }
    night(&w).await;
    assert_eq!((announced(&w).await, page_says(&w).await), (vec![false], false));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_can_save_at_once_and_while_the_daily_work_runs(pool: PgPool) {
    let w = world(app(pool), &["declined"; 4]).await;
    w.billed().await;
    night(&w).await;
    let (one, two) = (usual(|s| s[2] = retry(9)), usual(|s| s[3] = message(10, "still_owed")));
    for day in 1..=13 {
        wait(&w, 1).await;
        let (a, b) = if day % 2 == 0 { (&one, &two) } else { (&two, &one) };
        tokio::join!(night(&w), save(&w, a.clone()), save(&w, b.clone()), night(&w));
        let now = list(&w).await;
        assert!(
            now == ["0 payment_failed", "3 retry", "8 still_owed", "9 retry", "14 block", "21 person"]
                || now == ["0 payment_failed", "3 retry", "7 retry", "10 still_owed", "14 block", "21 person"],
            "{now:?}"
        );
    }
    let most = "SELECT coalesce(max(n), 0) FROM (SELECT count(*) AS n FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id
        WHERE a.club_id = $1 AND e.type = 'debt.message_due' GROUP BY e.subject_id, e.data ->> 'message') x";
    assert_eq!(w.number(most).await, 1, "nobody hears the same twice");
    let most = "SELECT coalesce(max(n), 0) FROM (SELECT count(*) AS n FROM billing.payment WHERE club_id = $1 AND cause = 'retry' GROUP BY account_id) x";
    assert!(w.number(most).await <= 2, "nobody is tried more often than the list says");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn steps_of_one_day_keep_their_order(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    save(&w, vec![message(3, "second"), message(3, "first"), retry(3)]).await;
    assert_eq!(list(&w).await, ["3 second", "3 first", "3 retry"]);
    save(&w, vec![retry(3), message(3, "first"), message(3, "second")]).await;
    assert_eq!(list(&w).await, ["3 retry", "3 first", "3 second"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_somebody_who_just_signed_in_changes_the_steps(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    let path = format!("/v1/clubs/{}/billing", w.club);
    let before = list(&w).await;
    let key: Client = with_key(&w.app, &["billing.read", "settings.manage"]).await;
    let r = send(&key, "POST", &path, json!({ "steps": [] }), None).await;
    assert_eq!((r.status.as_u16(), r.body["type"] == "prove_again"), (403, false), "{}", r.body);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&w.pool).await.unwrap();
    let r = w.ask("POST", &path, json!({ "steps": [] })).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")), "{}", r.body);
    assert_eq!(list(&w).await, before);
}

/// Saves the steps as Harbor did before a step kept its id.
async fn save_as_before(w: &World, steps: &[(i32, &str, Option<&str>)]) {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("UPDATE billing.debt_step SET ended_at = now() WHERE club_id = $1 AND ended_at IS NULL").bind(w.club).execute(&mut *tx).await.unwrap();
    for (day, action, message) in steps {
        sqlx::query("INSERT INTO billing.debt_step (id, club_id, after_days, action, message) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(w.club)
            .bind(day)
            .bind(action)
            .bind(message)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

async fn done_as_before(w: &World, account: usize, day: i32, action: &str) {
    sqlx::query(
        "INSERT INTO billing.debt_step_done (case_id, step_id, done_on) SELECT d.id, s.id, current_date FROM billing.debt_case d, billing.debt_step s
         WHERE d.account_id = $1 AND s.club_id = d.club_id AND s.ended_at IS NULL AND s.after_days = $2 AND s.action = $3",
    )
    .bind(w.accounts[account])
    .bind(day)
    .bind(action)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// The tables as they were before the change that is tried here.
const BEFORE: &str = "DROP FUNCTION billing.set_steps, billing.same_steps, billing.steps_left, billing.say_what_was_done CASCADE;
    ALTER TABLE billing.debt_step DROP COLUMN set_at, DROP COLUMN place, DROP COLUMN became;
    ALTER TABLE billing.debt_step_done DROP COLUMN action, DROP COLUMN message, DROP COLUMN after_days;
    DELETE FROM _sqlx_migrations WHERE version = 30";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_repeats_nothing_on_its_first_day(pool: PgPool) {
    let w = world(app(pool), &["declined", "declined"]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 8, created_at = created_at - interval '8 days'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 8").execute(&w.pool).await.unwrap();
    sqlx::raw_sql(BEFORE).execute(&w.pool).await.unwrap();
    let first = [(0, "message", Some("payment_failed")), (3, "retry", None), (7, "retry", None), (8, "message", Some("still_owed")), (14, "block", None)];
    save_as_before(&w, &first).await;
    for (day, action) in [(0, "message"), (3, "retry"), (7, "retry"), (8, "message")] {
        done_as_before(&w, 0, day, action).await;
    }
    // The other one has the message for today still before them.
    for (day, action) in [(0, "message"), (3, "retry"), (7, "retry")] {
        done_as_before(&w, 1, day, action).await;
    }
    // Saved as it was, then with one moved and one added for a day gone by, then with one taken out.
    save_as_before(&w, &first).await;
    let second = [
        (0, "message", Some("payment_failed")),
        (3, "retry", None),
        (5, "message", Some("reminder")),
        (8, "message", Some("still_owed")),
        (10, "retry", None),
        (14, "block", None),
    ];
    save_as_before(&w, &second).await;
    save_as_before(&w, &second[1..]).await;

    MIGRATIONS.run(&w.pool).await.unwrap();
    sqlx::query("DELETE FROM platform.outbox_event").execute(&w.pool).await.unwrap();
    night(&w).await;
    assert_eq!(noticed(&w).await, told(&["still_owed"], 0), "only what was not done yet");
    live(&w, 3).await;
    assert_eq!(noticed(&w).await, told(&["still_owed"], 0), "the second try was moved, not added");
    // Put back now, the first message is still one that both of them had.
    save(&w, usual(|s| (s[2], s[0]) = (retry(10), message(12, "payment_failed")))).await;
    live(&w, 3).await;
    assert_eq!(noticed(&w).await, told(&["still_owed", "block", "block"], 0));
    w.sound().await;
}
