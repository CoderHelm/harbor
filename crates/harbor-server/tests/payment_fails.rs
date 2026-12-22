//! What follows a payment that did not work or came back: docs/payments/when-a-payment-fails.md
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, dispute, paid, world};
use common::app;
use harbor::billing::debts;
use harbor::billing::provider::{About, Outcome, RefundOutcome};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn no(payment: Uuid, code: &str) -> About {
    let provider_ref = format!("demo_{}", payment.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: code.into(), text: "Words that decide nothing.".into() };
    About::Charge { reference: Some(payment), provider_ref, outcome }
}

fn returned(payment: Uuid, code: &str) -> About {
    let About::Dispute { payment_ref, provider_ref, amount_minor, reason, .. } = dispute(payment, PRICE, "lost") else { unreachable!() };
    About::Dispute { payment_ref, provider_ref, amount_minor, state: "lost".into(), reason, code: Some(code.into()) }
}

/// Lets days go by for every open debt, and does the daily work twice.
async fn pass(w: &World, days: i32) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    for _ in 0..2 {
        debts::daily(&w.app, w.club).await.unwrap();
    }
}

async fn tries(w: &World, n: usize) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM billing.payment WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

/// Members whose payment waits for a notice, billed for the month.
async fn waiting(pool: PgPool, many: usize, kind: &'static str) -> World {
    let w = world(app(pool), &vec!["pending"; many]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = $1").bind(kind).execute(&w.pool).await.unwrap();
    w.billed().await;
    w
}

async fn staff_charge(w: &World, n: usize) -> StatusCode {
    w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": PRICE, "how": "stored", "more_than_owed": true })).await.status
}

/// Every code, what follows by itself after the third day, and whether staff may still charge it.
async fn table(w: &World, codes: &[(&str, bool, bool)], back: bool) {
    for (n, (code, ..)) in codes.iter().enumerate() {
        let (payment, state, _) = w.last(n).await;
        assert_eq!(state, "pending");
        let about = if back {
            w.notice(paid(payment, PRICE), &format!("paid {code}")).await;
            returned(payment, code)
        } else {
            no(payment, code)
        };
        assert_eq!(w.notice(about, &format!("no {code}")).await, StatusCode::OK);
        assert_eq!(w.owes(n).await, PRICE, "{code}: it is owed");
    }
    pass(w, 3).await;
    for (n, (code, again, by_hand)) in codes.iter().enumerate() {
        assert_eq!(tries(w, n).await, 1 + i64::from(*again), "{code}: tried again by itself");
        if !again {
            let done = staff_charge(w, n).await;
            assert_eq!(done == StatusCode::CREATED, *by_hand, "{code}: staff may charge it: {done}");
        }
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_debit_that_came_back_is_only_sent_again_when_its_code_allows_it(pool: PgPool) {
    let codes = [
        ("R01", true, true),
        ("R09", true, true),
        ("R02", false, false),
        ("R03", false, false),
        ("R04", false, false),
        ("R12", false, false),
        ("R13", false, false),
        ("R14", false, false),
        ("R15", false, false),
        ("R16", false, false),
        ("R20", false, false),
        ("R34", false, false),
        ("R05", false, false),
        ("R07", false, false),
        ("R08", false, false),
        ("R10", false, false),
        ("R11", false, false),
        ("R29", false, false),
        ("R51", false, false),
        ("R06", false, true),
        ("R17", false, true),
        ("R31", false, true),
        ("R99", false, true),
    ];
    table(&waiting(pool, codes.len(), "bank").await, &codes, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_is_only_charged_again_when_its_code_allows_it(pool: PgPool) {
    let codes = [
        ("12 raw:51", true, true),
        ("2 raw:05", true, true),
        ("9 raw:91", true, true),
        ("4", true, true),
        ("5 raw:41", false, false),
        ("5 raw:43", false, false),
        ("5 raw:04", false, false),
        ("2 raw:46", false, false),
        ("8 raw:14", false, false),
        ("23 raw:57", false, false),
        ("26 raw:R0", false, false),
        ("26 raw:R1", false, false),
        ("26 raw:R3", false, false),
        ("2 advice:03", false, false),
        ("2 advice:21", false, false),
        ("6", false, false),
        ("46", false, false),
        ("38", false, true),
        ("31", false, true),
        ("77", false, true),
        ("refused", false, true),
    ];
    table(&waiting(pool, codes.len(), "card").await, &codes, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_returned_debit_is_sent_again_twice_and_no_more(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let comes_back = async |name: &str| {
        let payment = w.last(0).await.0;
        w.notice(paid(payment, PRICE), &format!("paid {name}")).await;
        // The debt was settled for a while, and is the same debt when the money goes back.
        assert_eq!(w.owes(0).await, 0);
        assert_eq!(w.notice(returned(payment, "R01"), &format!("back {name}")).await, StatusCode::OK);
        assert_eq!(w.owes(0).await, PRICE);
    };
    comes_back("first").await;
    pass(&w, 3).await;
    assert_eq!(tries(&w, 0).await, 2);
    comes_back("second").await;
    pass(&w, 7).await;
    assert_eq!(tries(&w, 0).await, 3);
    comes_back("third").await;
    pass(&w, 7).await;
    pass(&w, 14).await;
    assert_eq!((tries(&w, 0).await, staff_charge(&w, 0).await), (3, StatusCode::CONFLICT));
    let first = w.number("SELECT count(*) FROM billing.payment p WHERE club_id = $1 AND retry_of = (SELECT id FROM billing.payment WHERE account_id = p.account_id ORDER BY id LIMIT 1)").await;
    assert_eq!(first, 2, "both are counted for the first debit");
    // The database says no as well, whoever asks.
    let forced = sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, method_id, how, amount_minor, currency, state, cause, provider, actor)
         SELECT gen_random_uuid(), club_id, account_id, method_id, how, amount_minor, currency, 'sent', 'staff', provider, actor FROM billing.payment LIMIT 1",
    )
    .execute(&w.pool)
    .await;
    assert!(forced.unwrap_err().to_string().contains("bank_limit"));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debit_is_not_sent_again_after_thirty_days(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let payment = w.last(0).await.0;
    w.notice(paid(payment, PRICE), "1").await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '31 days'").execute(&w.pool).await.unwrap();
    w.notice(returned(payment, "R01"), "2").await;
    pass(&w, 3).await;
    assert_eq!((tries(&w, 0).await, w.owes(0).await), (1, PRICE));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_rests_after_six_refusals_whoever_asked(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    for _ in 0..5 {
        assert_eq!(staff_charge(&w, 0).await, StatusCode::CREATED);
    }
    assert_eq!((tries(&w, 0).await, staff_charge(&w, 0).await), (6, StatusCode::CONFLICT));
    pass(&w, 3).await;
    assert_eq!(tries(&w, 0).await, 6);
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '31 days'").execute(&w.pool).await.unwrap();
    assert_eq!(staff_charge(&w, 0).await, StatusCode::CREATED);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_charged_by_itself_from_the_moment_a_payment_is_questioned(pool: PgPool) {
    for state in ["warned", "open", "back", "lost", "won"] {
        let w = billing_help::club(app(pool.clone()), state, &["good"]).await;
        w.billed().await;
        let payment = w.last(0).await.0;
        let warned = About::Warned { payment_ref: format!("demo_{}", payment.simple()), kind: "inquiry".into(), code: Some("28".into()), answer_by: None };
        assert_eq!(w.notice(warned, "asked").await, StatusCode::OK);
        let steps: Vec<&str> = match state {
            "warned" => vec![],
            "open" => vec!["open"],
            other => vec!["open", other],
        };
        for step in steps {
            assert_eq!(w.notice(dispute(payment, PRICE, step), step).await, StatusCode::OK);
        }
        let failures = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
        assert_eq!(failures.as_array().unwrap().len(), usize::from(state != "won"), "{state}");
        // Something else is owed that the steps would charge for.
        w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 500 }] })).await;
        sqlx::query("UPDATE billing.invoice SET due_on = due_on - 30 WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
        pass(&w, 0).await;
        pass(&w, 3).await;
        assert_eq!(tries(&w, 0).await, if state == "won" { 2 } else { 1 }, "{state}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_is_lost_after_the_money_had_come_back(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    for state in ["open", "back", "lost", "lost"] {
        w.notice(dispute(payment, PRICE, state), &Uuid::now_v7().to_string()).await;
    }
    assert_eq!(w.owes(0).await, PRICE, "it left once more, and once only");
    pass(&w, 3).await;
    assert_eq!(tries(&w, 0).await, 1);
    // A person looked, and the payer wants to pay with it after all.
    let path = format!("/v1/billing/failures/{payment}");
    w.done("POST", &path, json!({ "action": "allow", "reason": "They called, it was a mistake" })).await;
    assert_eq!(w.ask("POST", &path, json!({ "action": "allow", "reason": "Again" })).await.status, StatusCode::CONFLICT);
    pass(&w, 4).await;
    assert_eq!(tries(&w, 0).await, 2);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_account_that_is_finished_is_finished_for_everybody_who_pays_with_it(pool: PgPool) {
    let w = waiting(pool, 3, "bank").await;
    let payments = [w.last(0).await.0, w.last(1).await.0, w.last(2).await.0];
    for (n, payment) in payments.iter().enumerate() {
        w.notice(paid(*payment, PRICE), &format!("paid {n}")).await;
    }
    sqlx::query("UPDATE billing.payment_method SET same_account = 'one' WHERE account_id = ANY($1)").bind(&w.accounts[..2]).execute(&w.pool).await.unwrap();
    w.notice(returned(payments[0], "R10"), "back").await;
    assert_eq!((staff_charge(&w, 1).await, staff_charge(&w, 2).await), (StatusCode::CONFLICT, StatusCode::CREATED));
    // Agreeing again counts for the one who did.
    w.done("POST", &format!("/v1/billing/failures/{}", payments[0]), json!({ "action": "allow", "reason": "Signed a new form at the desk" })).await;
    assert_eq!((staff_charge(&w, 0).await, staff_charge(&w, 1).await), (StatusCode::CREATED, StatusCode::CONFLICT));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_and_a_return_that_cross_are_never_both_hidden(pool: PgPool) {
    // The refund waits at the provider, and the return comes first.
    let w = waiting(pool, 2, "bank").await;
    for n in 0..2 {
        let payment = w.last(n).await.0;
        w.notice(paid(payment, PRICE), &format!("paid {n}")).await;
        let refund = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor)
             VALUES ($1, $2, $4, $3, 'USD', 'Moved away', false, 'sent', '{}')",
        )
        .bind(refund)
        .bind(payment)
        .bind(PRICE)
        .bind(w.accounts[n])
        .execute(&w.pool)
        .await
        .unwrap();
        w.notice(returned(payment, "R01"), &format!("back {n}")).await;
        let state = async || sqlx::query_scalar::<_, String>("SELECT state FROM billing.refund WHERE id = $1").bind(refund).fetch_one(&w.pool).await.unwrap();
        assert_eq!((state().await.as_str(), w.owes(n).await), ("failed", PRICE));
        if n == 1 {
            // It had gone out after all: the payer has the money twice, and somebody has to see that.
            let out = About::Refund {
                reference: Some(refund),
                provider_ref: format!("re_{refund}"),
                outcome: RefundOutcome::Done { provider_ref: format!("re_{refund}") },
            };
            w.notice(out, "out").await;
            assert_eq!((state().await.as_str(), w.owes(n).await), ("done", PRICE * 2));
            let look = w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap().to_string();
            assert!(look.contains("twice"), "{look}");
        }
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_answer_and_the_notice_together_say_what_one_alone_does_not(pool: PgPool) {
    for order in [["refused", "5 raw:43"], ["5 raw:43", "refused"], ["2", "2 raw:43"]] {
        let w = billing_help::club(app(pool.clone()), &order.join("").replace([' ', ':'], ""), &["pending"]).await;
        w.billed().await;
        let payment = w.last(0).await.0;
        for code in order {
            w.notice(no(payment, code), code).await;
        }
        assert_eq!(
            w.text("SELECT f.cause FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1").await,
            ["closed"]
        );
        assert_eq!(staff_charge(&w, 0).await, StatusCode::CONFLICT);
    }
}
