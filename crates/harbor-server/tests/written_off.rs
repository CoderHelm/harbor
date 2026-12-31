//! What was written off was never paid, so taking it off the bill gives no credit for it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, change, club, missed, on, paid, send, world};
use common::{Browser, app, program, with_person};
use harbor::app::{App, Job};
use harbor::billing::provider::{About, Outcome, RefundOutcome};
use harbor_core::membership::What;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const PAID: i64 = 2_900;

/// A month is billed and the card is refused, so all of the bill is owed.
async fn unpaid(pool: PgPool) -> (World, Uuid) {
    let w = world(app(pool), &["stolen"]).await;
    w.billed().await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (PRICE, 0));
    let bill = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    (w, bill)
}

/// One person asks for it and another approves. Everything that is late, when no amount is given.
async fn write_off(w: &World, amount: Option<i64>) {
    let debt = w.get("/v1/billing/debts").await["debts"][0]["id"].as_str().unwrap().to_string();
    let asked = w.done("POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "amount_minor": amount, "reason": "Moved abroad" })).await;
    let other = with_person(&w.app, &["billing.read", "billing.refund"]).await;
    let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
    let r = send(&other, "POST", &path, json!({ "approve": true }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

async fn pays(w: &World, bill: Option<Uuid>, amount: i64) {
    let body = json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": "cash", "invoice_id": bill, "more_than_owed": bill.is_none() });
    w.done("POST", "/v1/payments", body).await;
}

async fn takes_off(w: &World, bill: Uuid, amount: Option<i64>) -> Value {
    w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": amount, "reason": "Billed by mistake" })).await
}

/// The books of the club, with the payer: owed, account credit, written off and income.
async fn books(w: &World) -> [i64; 4] {
    w.sound().await;
    let written_off =
        w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'write_offs'").await;
    let kept = w.number("SELECT coalesce(sum(s.amount_minor), 0)::bigint FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id WHERE i.club_id = $1 AND s.kind = 'write_off'").await;
    assert_eq!(written_off, kept, "the bills say what the books say");
    assert_eq!(kept, w.number("SELECT coalesce(sum(written_off_minor), 0)::bigint FROM billing.invoice WHERE club_id = $1").await, "and it stands on each");
    let income = w
        .number("SELECT -coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('income', 'other_income')")
        .await;
    [w.owes(0).await, w.credit(0).await, written_off, income]
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_written_off_and_then_taken_off_gives_no_credit(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, None).await;
    assert_eq!(books(&w).await, [0, 0, PRICE, PRICE]);
    let now = takes_off(&w, bill, None).await;
    assert_eq!((now["open_minor"].as_i64(), now["credited_minor"].as_i64()), (Some(0), Some(PRICE)), "{now}");
    assert_eq!(books(&w).await, [0, 0, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_what_was_paid_becomes_credit(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    pays(&w, Some(bill), PAID).await;
    write_off(&w, None).await;
    assert_eq!(books(&w).await, [0, 0, PRICE - PAID, PRICE]);
    takes_off(&w, bill, None).await;
    assert_eq!(books(&w).await, [0, PAID, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_comes_off_what_was_written_off_first(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    pays(&w, Some(bill), PAID).await;
    write_off(&w, None).await;
    takes_off(&w, bill, Some(5_000)).await;
    assert_eq!(books(&w).await, [0, 0, 5_000, PRICE - 5_000]);
    takes_off(&w, bill, Some(6_000)).await;
    assert_eq!(books(&w).await, [0, 1_000, 0, PRICE - 11_000]);
    takes_off(&w, bill, None).await;
    assert_eq!(books(&w).await, [0, PAID, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_still_open_goes_before_what_was_written_off(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, Some(4_000)).await;
    write_off(&w, Some(3_000)).await;
    assert_eq!(books(&w).await, [5_900, 0, 7_000, PRICE]);
    takes_off(&w, bill, Some(5_900)).await;
    assert_eq!(books(&w).await, [0, 0, 7_000, 7_000]);
    // The latest gets smaller first.
    takes_off(&w, bill, Some(3_500)).await;
    let left: Vec<i64> = sqlx::query_scalar(
        "SELECT (w.amount_minor + coalesce((SELECT sum(amount_minor) FROM billing.settlement WHERE source_id = w.id AND amount_minor < 0), 0))::bigint FROM billing.write_off w ORDER BY w.created_at",
    )
    .fetch_all(&w.pool)
    .await
    .unwrap();
    assert_eq!((books(&w).await, left), ([0, 0, 3_500, 3_500], vec![3_500, 0]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_comes_after_the_write_off_is_given_back_once(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, None).await;
    pays(&w, None, PRICE).await;
    let theirs = |b: [i64; 4]| b[1] - b[0];
    let before = books(&w).await;
    assert_eq!((theirs(before), before[2]), (PRICE, PRICE), "it is theirs, since nothing was owed");
    takes_off(&w, bill, None).await;
    let after = books(&w).await;
    assert_eq!((theirs(after), after[2], after[3]), (PRICE, 0, 0), "what they paid, and not a cent more");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_people_take_a_part_off_at_once(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    pays(&w, Some(bill), PAID).await;
    write_off(&w, None).await;
    let (path, body) = (format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": 8_000, "reason": "Billed by mistake" }));
    let (one, two) = tokio::join!(w.ask("POST", &path, body.clone()), w.ask("POST", &path, body.clone()));
    let mut said = [one.status, two.status];
    said.sort();
    assert_eq!(said, [StatusCode::CREATED, StatusCode::UNPROCESSABLE_ENTITY]);
    assert_eq!(books(&w).await, [0, 0, 2_000, PRICE - 8_000]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_that_was_written_off_is_let_go_without_credit(pool: PgPool) {
    let w = world(app(pool), &["stolen"]).await;
    let fee = missed(&w, 0, on(1), Some(1_500)).await;
    w.billed().await;
    write_off(&w, None).await;
    assert_eq!(books(&w).await, [0, 0, PRICE + 1_500, PRICE + 1_500]);
    let mut may = EVERYTHING.to_vec();
    may.push("bookings.write");
    let desk = with_person(&w.app, &may).await;
    let r = send(&desk, "POST", &format!("/v1/bookings/{fee}/waive-fee"), json!({ "reason": "The train was late" }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(books(&w).await, [0, 0, PRICE, PRICE]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_are_corrected_later_give_no_credit_either(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, None).await;
    takes_off(&w, bill, None).await;
    change(&w, 0, on(11), What::Freeze { until: Some(on(20)), code: "ordinary".into(), fee_minor: 0, once_on: None, extends: false, note: None }).await;
    w.billed().await;
    assert_eq!(books(&w).await, [0, 0, 0, 0]);
}

/// Paid by card, and then the bank took back most of it, which is written off.
async fn mostly_taken_back(app: App, name: &str) -> (World, Uuid, Uuid) {
    let w = club(app, name, &["good"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    taken_back(&w, payment, &format!("{name} first"), PRICE - PAID, "lost").await;
    write_off(&w, None).await;
    assert_eq!(books(&w).await, [0, 0, PRICE - PAID, PRICE]);
    let bill = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    (w, bill, payment)
}

async fn taken_back(w: &World, payment: Uuid, name: &str, amount_minor: i64, state: &str) {
    let about = About::Dispute {
        payment_ref: format!("demo_{}", payment.simple()),
        provider_ref: name.into(),
        amount_minor,
        state: state.into(),
        reason: Some("not recognized".into()),
        code: None,
        answer_by: None,
    };
    assert_eq!(w.notice(about, &Uuid::now_v7().to_string()).await, StatusCode::OK);
}

/// All of it cannot come off, and the answer says how much can.
async fn is_refused(w: &World, bill: Uuid) {
    let before = books(w).await;
    let r = w.ask("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "reason": "Billed by mistake" })).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(r.body["detail"].as_str().unwrap().starts_with("Up to 100.00 USD can come off this bill now."), "{}", r.body);
    assert_eq!(books(w).await, before, "nothing was changed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_is_disputed_is_no_credit_until_it_is_won(pool: PgPool) {
    let (w, bill, payment) = mostly_taken_back(app(pool), "a").await;
    taken_back(&w, payment, "second", PAID, "open").await;
    is_refused(&w, bill).await;
    // What was never paid can come off at any time.
    takes_off(&w, bill, Some(PRICE - PAID)).await;
    assert_eq!(books(&w).await, [0, 0, 0, PAID]);
    taken_back(&w, payment, "second", PAID, "won").await;
    takes_off(&w, bill, None).await;
    assert_eq!(books(&w).await, [0, PAID, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_is_lost_is_never_credit(pool: PgPool) {
    let (w, bill, payment) = mostly_taken_back(app(pool), "a").await;
    taken_back(&w, payment, "second", PAID, "open").await;
    is_refused(&w, bill).await;
    taken_back(&w, payment, "second", PAID, "lost").await;
    assert_eq!(books(&w).await, [PAID, 0, PRICE - PAID, PRICE]);
    takes_off(&w, bill, None).await;
    assert_eq!(books(&w).await, [0, 0, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_is_lost_after_it_became_credit_is_owed_once(pool: PgPool) {
    let (w, bill, payment) = mostly_taken_back(app(pool), "a").await;
    takes_off(&w, bill, None).await;
    assert_eq!(books(&w).await, [0, PAID, 0, 0]);
    taken_back(&w, payment, "second", PAID, "lost").await;
    let now = books(&w).await;
    assert_eq!((now[0] - now[1], now[2], now[3]), (0, 0, 0), "nothing of theirs is left, and nothing is owed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_on_its_way_back_is_no_credit(pool: PgPool) {
    let app = app(pool);
    for goes_out in [true, false] {
        let (w, bill, payment) = mostly_taken_back(app.clone(), if goes_out { "a" } else { "b" }).await;
        let refund = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor) VALUES ($1, $2, $3, $4, 'USD', 'Moved away', false, 'sent', '{}')",
        )
        .bind(refund)
        .bind(payment)
        .bind(w.accounts[0])
        .bind(PAID)
        .execute(&w.pool)
        .await
        .unwrap();
        is_refused(&w, bill).await;
        let provider_ref = format!("re_{}", refund.simple());
        let outcome = if goes_out {
            RefundOutcome::Done { provider_ref: provider_ref.clone() }
        } else {
            RefundOutcome::Failed { provider_ref: Some(provider_ref.clone()), why: "The card is closed.".into() }
        };
        assert_eq!(w.notice(About::Refund { reference: Some(refund), provider_ref, outcome }, &Uuid::now_v7().to_string()).await, StatusCode::OK);
        takes_off(&w, bill, None).await;
        assert_eq!(books(&w).await, [0, if goes_out { 0 } else { PAID }, 0, 0], "the refund went out: {goes_out}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_bill_says_how_much_can_come_off_and_why(pool: PgPool) {
    let (w, bill, payment) = mostly_taken_back(app(pool), "a").await;
    let says = async || {
        let i = w.get(&format!("/v1/invoices/{bill}")).await;
        [&i["can_come_off_minor"], &i["disputed_minor"], &i["going_back_minor"]].map(|v| v.as_i64().unwrap())
    };
    assert_eq!(says().await, [PRICE, 0, 0]);
    taken_back(&w, payment, "second", PAID, "open").await;
    assert_eq!(says().await, [PRICE - PAID, PAID, 0]);
    takes_off(&w, bill, Some(PRICE - PAID)).await;
    assert_eq!(says().await, [0, PAID, 0]);
    taken_back(&w, payment, "second", PAID, "won").await;
    assert_eq!(says().await, [PAID, 0, 0]);
    takes_off(&w, bill, None).await;
    assert_eq!(says().await, [0, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_let_go_while_its_payment_is_disputed_stays_listed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let fee = missed(&w, 0, on(1), Some(1_500)).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    taken_back(&w, payment, "first", PRICE + 1_500, "open").await;
    let mut may = EVERYTHING.to_vec();
    may.push("bookings.write");
    let desk = with_person(&w.app, &may).await;
    let waive = async || send(&desk, "POST", &format!("/v1/bookings/{fee}/waive-fee"), json!({ "reason": "The train was late" }), None).await;
    let listed = async || w.get(&format!("/v1/billing/accounts/{}", w.accounts[0])).await["booking_fees"].clone();

    let r = waive().await;
    assert_eq!((r.status, &r.body["credit_note_id"]), (StatusCode::OK, &Value::Null), "{}", r.body);
    let waits = r.body["waits"].as_str().unwrap().to_string();
    assert!(waits.starts_with("Nothing can come off this bill now. The payer disputes 144.00 USD"), "{waits}");
    assert_eq!(books(&w).await, [0, 0, 0, PRICE + 1_500], "no credit is given");
    let row = listed().await[0].clone();
    assert_eq!((row["reason"].as_str(), row["waits"].as_str()), (Some("give_back"), Some(waits.as_str())), "{row}");
    let again = waive().await;
    assert_eq!((again.status, again.body["detail"].as_str()), (StatusCode::CONFLICT, Some(waits.as_str())));

    taken_back(&w, payment, "first", PRICE + 1_500, "won").await;
    assert_eq!(listed().await[0]["waits"], Value::Null);
    let r = waive().await;
    assert!(r.status.is_success() && r.body["credit_note_id"].is_string() && r.body["waits"].is_null(), "{}", r.body);
    assert_eq!(books(&w).await, [0, 1_500, 0, PRICE]);
    assert_eq!(listed().await, json!([]));
}

/// What each list and the invoice itself say about the bill: its state and what was paid on it.
async fn stands(w: &World, bill: Uuid) -> (String, i64) {
    let (id, club) = (bill.to_string(), w.club);
    let own = w.get(&format!("/v1/invoices/{bill}")).await;
    let said = (own["state"].as_str().unwrap().to_string(), own["paid_minor"].as_i64().unwrap());
    let page = w.get(&format!("/v1/invoices/page?where=club_id:any:{club}")).await;
    let row = page["rows"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
    assert_eq!((row["status"].as_str().unwrap(), row["paid_minor"].as_i64().unwrap()), (said.0.as_str(), said.1), "{row}");
    // Each filter finds it exactly when that is what it is.
    for state in ["open", "overdue", "paid", "written_off", "credited"] {
        let some = w.get(&format!("/v1/invoices/page?where=club_id:any:{club}&where=status:any:{state}")).await;
        let there = some["rows"].as_array().unwrap().iter().any(|r| r["id"] == id);
        assert_eq!((there, &some["total"]["count"]), (said.0 == state, &json!(i64::from(there))), "{state}: {some}");
        if state == "paid" || state == "written_off" {
            let some = w.get(&format!("/v1/invoices?club_id={club}&state={state}")).await;
            assert_eq!(some["count"], json!(i64::from(there)), "{state}: {some}");
        }
    }
    said
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_other_amount_can_stand_on_a_bill_as_written_off(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, Some(4_000)).await;
    let put = async |minor: i64| sqlx::query("UPDATE billing.invoice SET written_off_minor = $2 WHERE id = $1").bind(bill).bind(minor).execute(&w.pool).await;
    assert!(put(PRICE).await.is_err());
    assert!(put(0).await.is_err());
    assert!(put(4_000).await.is_ok());
    assert!(sqlx::query("UPDATE billing.invoice SET total_minor = 1, net_minor = 1 WHERE id = $1").bind(bill).execute(&w.pool).await.is_err());
}

/// A server from before the sum stood on the bill saves a write off straight into the table.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_write_off_saved_without_the_sum_is_counted(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    let put = "INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id) VALUES (gen_random_uuid(), $1, $2, 'write_off', $1)";
    for (minor, sum) in [(4_000, 4_000), (1_500, 5_500), (-2_000, 3_500)] {
        sqlx::query(put).bind(bill).bind(minor).execute(&w.pool).await.unwrap();
        assert_eq!(w.number("SELECT written_off_minor FROM billing.invoice WHERE club_id = $1").await, sum);
        assert_eq!(kept_open(&w, bill).await, PRICE - sum);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_credit_notes_at_once_both_lower_what_was_written_off(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, None).await;
    let (path, body) = (format!("/v1/invoices/{bill}/credit"), |minor: i64| json!({ "amount_minor": minor, "reason": "Billed by mistake" }));
    let (one, two) = tokio::join!(w.ask("POST", &path, body(3_000)), w.ask("POST", &path, body(2_000)));
    assert_eq!((one.status, two.status), (StatusCode::CREATED, StatusCode::CREATED), "{} {}", one.body, two.body);
    assert_eq!(books(&w).await, [0, 0, PRICE - 5_000, PRICE - 5_000]);
    assert_eq!(kept_open(&w, bill).await, 0);
    assert_eq!(stands(&w, bill).await, ("written_off".into(), 0));
}

/// What the lists take as open on it. It has to be what the settlements leave.
async fn kept_open(w: &World, bill: Uuid) -> i64 {
    assert_eq!(w.number("SELECT count(*) FROM billing.mend_open($1)").await, 0, "nothing had to be put right");
    sqlx::query_scalar("SELECT coalesce((SELECT open_minor FROM billing.open_invoice WHERE id = $1), 0)").bind(bill).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_kept_as_open_follows_every_change_and_mends_itself(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    assert_eq!(kept_open(&w, bill).await, PRICE);
    // An update of a filled install writes the same rows.
    let step = include_str!("../migrations/0090_written_off.sql");
    let fill = &step[step.find("INSERT INTO billing.open_invoice\n").unwrap()..];
    let fill: String = fill[..fill.find(';').unwrap()].into();
    let filled = async || {
        let mut tx = w.pool.begin().await.unwrap();
        let before: Vec<String> = sqlx::query_scalar("DELETE FROM billing.open_invoice o RETURNING to_jsonb(o)::text").fetch_all(&mut *tx).await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(fill.clone())).execute(&mut *tx).await.unwrap();
        let after: Vec<String> = sqlx::query_scalar("SELECT to_jsonb(o)::text FROM billing.open_invoice o").fetch_all(&mut *tx).await.unwrap();
        assert_eq!(before, after);
    };
    filled().await;
    pays(&w, Some(bill), PAID).await;
    assert_eq!(kept_open(&w, bill).await, PRICE - PAID);
    takes_off(&w, bill, Some(1_000)).await;
    assert_eq!(kept_open(&w, bill).await, PRICE - PAID - 1_000);
    filled().await;
    for wrong in ["UPDATE billing.open_invoice SET open_minor = 1", "DELETE FROM billing.open_invoice"] {
        sqlx::query(wrong).execute(&w.pool).await.unwrap();
        assert_eq!(w.number("SELECT count(*) FROM billing.mend_open($1)").await, 1);
        assert_eq!(kept_open(&w, bill).await, PRICE - PAID - 1_000);
    }
    pays(&w, Some(bill), PRICE - PAID - 1_000).await;
    assert_eq!(kept_open(&w, bill).await, 0);
    filled().await;
}

/// What the lists filter and sort by is kept with it, and changes when the bill does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_lists_look_by_follows_every_change_and_mends_itself(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    // The day it is due, counted from the day it was, and whether nothing had to be put right for that.
    let was: chrono::NaiveDate = sqlx::query_scalar("SELECT due_on FROM billing.open_invoice WHERE id = $1").bind(bill).fetch_one(&w.pool).await.unwrap();
    let due = async || {
        assert_eq!(kept_open(&w, bill).await > 0, w.number("SELECT count(*) FROM billing.open_invoice WHERE club_id = $1").await == 1);
        sqlx::query_scalar::<_, i32>("SELECT due_on - $2 FROM billing.open_invoice WHERE id = $1").bind(bill).bind(was).fetch_optional(&w.pool).await.unwrap()
    };
    common::age_bills(&w.pool, w.club, 7).await;
    assert_eq!(due().await, Some(-7), "another day to pay it by");

    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT platform.today($1)").bind(w.club).fetch_one(&w.pool).await.unwrap();
    let day = |n: u64| today + chrono::Days::new(n);
    let parts = json!({ "parts": [{ "due_on": day(10), "amount_minor": 4_000 }, { "due_on": day(40), "amount_minor": PRICE - 4_000 }] });
    w.done("POST", &format!("/v1/invoices/{bill}/installments"), parts).await;
    let first = due().await.unwrap();
    assert_eq!(was.checked_add_signed(chrono::Duration::days(first.into())), Some(day(10)), "paid in parts, the first one counts");
    pays(&w, Some(bill), 1_000).await;
    assert_eq!(due().await, Some(first), "that part is not paid yet");
    pays(&w, Some(bill), 3_000).await;
    assert_eq!(due().await, Some(first + 30), "then the next one");

    for (column, wrong) in [
        ("due_on", "due_on = due_on + 1"),
        ("issued_on", "issued_on = issued_on - 1"),
        ("currency", "currency = 'GBP'"),
        ("open_minor", "open_minor = open_minor + 1"),
        ("account_id", "account_id = gen_random_uuid()"),
        ("club_id", "club_id = gen_random_uuid()"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE billing.open_invoice SET {wrong}"))).execute(&w.pool).await.unwrap();
        let found = "SELECT bill, differs FROM billing.mend_open($1)";
        let mended: Vec<(Uuid, Vec<String>)> = sqlx::query_as(found).bind(w.club).fetch_all(&w.pool).await.unwrap();
        assert_eq!(mended, [(bill, vec![column.to_string()])], "it says which bill and what");
        assert_eq!(due().await, Some(first + 30));
    }

    pays(&w, Some(bill), PRICE - 4_000).await;
    assert_eq!(due().await, None, "nothing is open any more");
}

/// The whole table against a fresh count, without putting anything right, and what it says of one payer.
async fn open_of(w: &World, n: usize) -> i64 {
    let differ = "SELECT count(*) FROM ((TABLE billing.to_open EXCEPT TABLE billing.open_invoice) UNION ALL (TABLE billing.open_invoice EXCEPT TABLE billing.to_open)) x";
    assert_eq!(sqlx::query_scalar::<_, i64>(differ).fetch_one(&w.pool).await.unwrap(), 0);
    let kept: i64 = sqlx::query_scalar("SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.open_invoice WHERE account_id = $1")
        .bind(w.accounts[n])
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(kept, w.owes(n).await, "payer {n}");
    kept
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_open_is_kept_through_refunds_returned_money_and_joined_people(pool: PgPool) {
    let w = world(app(pool), &["good", "pending", "good", "stolen", "stolen"]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    w.billed().await;
    assert_eq!(open_of(&w, 1).await, PRICE, "the debit is on its way");
    assert_eq!(w.notice(paid(w.last(1).await.0, PRICE), "cleared").await, StatusCode::OK);
    let mut now = Vec::new();
    for n in 0..5 {
        now.push(open_of(&w, n).await);
    }
    assert_eq!(now, [0, 0, 0, PRICE, PRICE], "paid, or billed and not paid");

    let payment_of = async |n: usize| w.last(n).await.0;
    let refund = json!({ "amount_minor": PAID, "reason": "Moved away", "owes_less": false });
    w.done("POST", &format!("/v1/payments/{}/refunds", payment_of(0).await), refund).await;
    open_of(&w, 0).await;
    let payment = payment_of(1).await;
    let returned = Outcome::Declined { provider_ref: Some(format!("demo_{}", payment.simple())), code: "R01".into(), text: "Not enough money.".into() };
    let about = About::Charge { reference: Some(payment), provider_ref: format!("demo_{}", payment.simple()), outcome: returned };
    assert_eq!(w.notice(about, "returned").await, StatusCode::OK);
    assert_eq!(open_of(&w, 1).await, PRICE, "a debit that came back");
    let payment = payment_of(2).await;
    for (state, open) in [("open", None), ("lost", Some(PRICE))] {
        taken_back(&w, payment, "dispute", PRICE, state).await;
        let is = open_of(&w, 2).await;
        assert_eq!(open.unwrap_or(is), is, "a dispute that is {state}");
    }
    for (amount, left) in [(PAID, PRICE - PAID), (PRICE - PAID, 0)] {
        let body = json!({ "account_id": w.accounts[3], "amount_minor": amount, "how": "cash" });
        w.done("POST", "/v1/payments", body).await;
        assert_eq!(open_of(&w, 3).await, left);
    }

    let people: Vec<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = ANY($1) ORDER BY array_position($1, id)")
        .bind(&w.accounts)
        .fetch_all(&w.pool)
        .await
        .unwrap();
    let editor = with_person(&w.app, &["people.read", "people.write"]).await;
    let both = editor.get(&format!("/v1/people/{}/merge/{}", people[3], people[4])).await.body;
    let body = json!({ "other_id": people[4], "other_version": both["other"]["version"], "reason": "Same birth date and address" });
    let joined = send(&editor, "POST", &format!("/v1/people/{}/merge", people[3]), body, both["keep"]["version"].as_i64()).await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    assert_eq!((open_of(&w, 3).await, open_of(&w, 4).await), (PRICE, 0), "the bill has the payer who was kept");
    w.sound().await;
}

/// Everybody waits for the invoice when they save, at the same moment, and nobody is refused for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_changes_to_one_bill_at_once_both_go_through(pool: PgPool) {
    let app = app(pool);
    for (n, other) in ["payment", "credit", "run"].iter().cycle().take(9).enumerate() {
        let w = club(app.clone(), &format!("c{n}"), &["stolen"]).await;
        w.billed().await;
        let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
        let run = if *other == "run" {
            change(&w, 0, on(11), What::Freeze { until: Some(on(20)), code: "ordinary".into(), fee_minor: 0, once_on: None, extends: false, note: None }).await;
            Some(w.started().await)
        } else {
            None
        };
        let mut held = w.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM billing.invoice WHERE id = $1 FOR UPDATE").bind(bill).execute(&mut *held).await.unwrap();
        let pay = |minor: i64| {
            let body = json!({ "account_id": w.accounts[0], "amount_minor": minor, "how": "cash", "invoice_id": bill, "again": true });
            async { w.ask("POST", "/v1/payments", body).await.status }
        };
        let second = async {
            match *other {
                "payment" => assert_eq!(pay(2_000).await, StatusCode::CREATED),
                "credit" => {
                    takes_off(&w, bill, Some(2_000)).await;
                }
                _ => assert!(harbor::billing::runs::bill(&common::program(&w.app).await, run.unwrap(), None).await.unwrap()),
            }
        };
        let (first, (), ()) = tokio::join!(pay(PAID), second, async {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            held.rollback().await.unwrap();
        });
        assert_eq!(first, StatusCode::CREATED, "{other}");
        assert!(open_of(&w, 0).await <= PRICE - PAID, "{other}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_takes_money_for_such_a_bill_reads_why_nothing_is_open(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, None).await;
    let ask = |bill: Option<Uuid>| json!({ "account_id": w.accounts[0], "amount_minor": PAID, "how": "cash", "invoice_id": bill, "more_than_owed": true });
    let no = w.ask("POST", "/v1/payments", ask(Some(bill))).await;
    assert_eq!(
        (no.status, no.body["detail"].as_str()),
        (StatusCode::CONFLICT, Some("Nothing was taken. This bill was written off, so nothing is open on it. Take the money for their account."))
    );
    w.done("POST", "/v1/payments", ask(None)).await;
    assert_eq!(w.credit(0).await, PAID, "it is there for the next bill");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_was_taken_off_is_not_called_paid_either(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    takes_off(&w, bill, None).await;
    let no = w
        .ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": PAID, "how": "cash", "invoice_id": bill, "more_than_owed": true }))
        .await;
    assert_eq!(
        (no.status, no.body["detail"].as_str()),
        (StatusCode::CONFLICT, Some("Nothing was taken. All of this bill was taken off, so nothing is open on it."))
    );
    w.sound().await;
}

/// What the check of the billing run says of the only membership in it.
async fn in_the_check(w: &World) -> String {
    let run = w.text("SELECT id::text FROM billing.run WHERE club_id = $1").await.remove(0);
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let all = check["billed"].as_array().unwrap().iter().chain(check["listed"].as_array().unwrap());
    all.map(|x| x["key"].as_str().or(x["reason"].as_str()).unwrap().to_string()).next().unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_was_written_off_is_not_called_paid(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    pays(&w, Some(bill), PAID).await;
    write_off(&w, Some(4_000)).await;
    let now = stands(&w, bill).await;
    assert!(["open", "overdue"].contains(&now.0.as_str()) && now.1 == PAID, "a part of it is still open: {now:?}");
    write_off(&w, None).await;
    assert_eq!(stands(&w, bill).await, ("written_off".into(), PAID));
    assert_eq!(in_the_check(&w).await, "written_off");
    takes_off(&w, bill, Some(1_000)).await;
    assert_eq!(stands(&w, bill).await, ("written_off".into(), PAID), "the rest is still written off");
    takes_off(&w, bill, Some(PRICE - PAID - 1_000)).await;
    assert_eq!(stands(&w, bill).await, ("paid".into(), PAID), "nothing is written off any more");
    assert_ne!(in_the_check(&w).await, "written_off");
    takes_off(&w, bill, None).await;
    assert_eq!(stands(&w, bill).await.0, "credited");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_nobody_paid_is_written_off_until_the_money_was_never_owed(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    write_off(&w, None).await;
    assert_eq!(stands(&w, bill).await, ("written_off".into(), 0));
    takes_off(&w, bill, None).await;
    assert_eq!(stands(&w, bill).await, ("credited".into(), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_of_invoices_says_what_the_list_says(pool: PgPool) {
    let (w, bill) = unpaid(pool).await;
    pays(&w, Some(bill), PAID).await;
    write_off(&w, None).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Books', ARRAY['billing.read', 'export.read'])").execute(&w.pool).await.unwrap();
    let who = Browser::staff(&w.app, "books@example.com", &[("Books", None)]).await;
    for (state, words) in [("written_off", "Written off"), ("credited", "Taken back")] {
        if state == "credited" {
            takes_off(&w, bill, None).await;
        }
        // Once with all invoices, and once through the filter.
        for filters in [json!([]), json!([format!("status:any:{state}")])] {
            let ask = json!({ "list": "invoices", "where": filters, "columns": ["name", "payer", "status", "open", "total"] });
            let asked = who.post("/v1/list-exports", ask).await;
            assert_eq!(asked.status, 202, "{}", asked.body);
            let id: Uuid = asked.body["job_id"].as_str().unwrap().parse().unwrap();
            program(&w.app).await.run(Job::Long(id), None).await.unwrap();
            let file = who.get(&format!("/v1/jobs/{id}/file")).await;
            let text = String::from_utf8(file.bytes).unwrap();
            assert!(text.contains("Number,Billed to,Status,Days late,Paid,Not paid,Total,Currency"), "{text}");
            let paid = if state == "credited" { "0.00" } else { "29.00" };
            let row = format!(",{words},0,{paid},0.00,129.00,USD");
            assert_eq!(text.lines().filter(|l| l.ends_with(&row)).count(), 1, "{state}: {text}");
            assert!(!text.contains(",Paid,0,"), "{text}");
        }
    }
    let paid = who.post("/v1/list-exports", json!({ "list": "invoices", "where": ["status:any:paid"], "dry_run": true })).await;
    assert_eq!(paid.body["rows"], json!({ "count": 0, "exact": true }));
}
