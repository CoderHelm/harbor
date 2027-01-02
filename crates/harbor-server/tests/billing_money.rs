//! Payments, refunds, notices, credit, debts and matching: the promises in docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::HashMap;

use axum::http::StatusCode;
use billing_help::{World, dispute, month, paid, send, world};
use common::{actor, app, folder, with_key, with_person};
use harbor::billing::provider::{self, About, Outcome, Payout, PayoutLine, RefundOutcome};
use harbor::billing::{debts, matching, payments, runs, stops};
use harbor::imports::run_folder;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

async fn invoice(w: &billing_help::World, n: usize, amount: i64) -> Value {
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": amount }] })).await
}

async fn charge(w: &billing_help::World, n: usize, amount: i64) -> Value {
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": amount, "how": "stored", "more_than_owed": true })).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn refunds_racing_never_give_back_more_than_was_taken(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 0, 10_000).await;
    let payment = id(&charge(&w, 0, 10_000).await);
    let path = format!("/v1/payments/{payment}/refunds");
    let one = || w.ask("POST", &path, json!({ "amount_minor": 3_000, "reason": "Closed pool" }));
    let all = tokio::join!(one(), one(), one(), one(), one(), one());
    let all = [all.0, all.1, all.2, all.3, all.4, all.5];
    assert_eq!(all.iter().filter(|r| r.status.is_success()).count(), 3, "{:?}", all.iter().map(|r| r.body.clone()).collect::<Vec<_>>());
    assert_eq!(w.provider_took().await, 1_000);
    w.sound().await;
    let now = w.get(&format!("/v1/payments/{payment}")).await;
    assert_eq!((now["refunded_minor"].as_i64(), now["refunds"].as_array().unwrap().len()), (Some(9_000), 3));
    // They owe that much less, since the refund came with credit notes.
    assert_eq!(w.owes(0).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_killed_at_any_step_is_given_once(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    for n in 1.. {
        invoice(&w, 0, 5_000).await;
        let payment = id(&charge(&w, 0, 5_000).await);
        let before = w.provider_took().await;
        let path = format!("/v1/payments/{payment}/refunds");
        let key = Uuid::now_v7().to_string();
        let desk = common::Client { app: app.clone(), headers: w.desk.headers.clone() }.with("idempotency-key", &key);
        let body = json!({ "reason": "Moved away" });
        let first = stops::run(n, desk.send("POST", &path, Some(body.clone()))).await;
        // The browser tries again with the same key, and the nightly work asks about what is open.
        let r = desk.send("POST", &path, Some(body)).await;
        assert!(r.status.is_success(), "stop {n}: {}", r.body);
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        assert_eq!(before - w.provider_took().await, 5_000, "stop {n}");
        assert_eq!(
            w.number("SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1 AND r.state <> 'done'").await,
            0,
            "stop {n}"
        );
        w.sound().await;
        assert_eq!(w.owes(0).await, 0, "stop {n}");
        if first.is_some() {
            assert!(n > 5, "only {n} places");
            break;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_large_refund_needs_somebody_who_may(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 0, 30_000).await;
    let payment = id(&charge(&w, 0, 30_000).await);
    let path = format!("/v1/payments/{payment}/refunds");
    let desk = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let ask = |amount: i64| json!({ "amount_minor": amount, "reason": "Closed pool" });
    assert_eq!(send(&desk, "POST", &path, ask(10_001), None).await.status, StatusCode::FORBIDDEN);
    assert!(send(&desk, "POST", &path, ask(6_000), None).await.status.is_success());
    // Two small ones are as large as one.
    assert_eq!(send(&desk, "POST", &path, ask(6_000), None).await.status, StatusCode::FORBIDDEN);
    assert!(w.ask("POST", &path, ask(24_000)).await.status.is_success());
    assert_eq!(w.ask("POST", &path, ask(1)).await.status, StatusCode::CONFLICT);
    assert_eq!(w.ask("POST", &path, json!({ "amount_minor": 1, "reason": " " })).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(w.provider_took().await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_fails_leaves_the_money_where_it_was(pool: PgPool) {
    let w = world(app(pool), &["norefund"]).await;
    invoice(&w, 0, 5_000).await;
    let payment = id(&charge(&w, 0, 5_000).await);
    let r = w.ask("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Moved away" })).await;
    let now = w.get(&format!("/v1/payments/{payment}")).await;
    assert_eq!((now["refunds"][0]["state"].as_str(), now["refunded_minor"].as_i64()), (Some("failed"), Some(0)), "{}", r.body);
    assert_eq!((w.owes(0).await, w.provider_took().await), (0, 5_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn notices_in_any_order_and_any_number_come_to_the_same(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["silent"]).await;
    let mut tried = 0;
    // Every order of: paid, paid again under another name, disputed, dispute lost.
    for order in 0..24_usize {
        invoice(&w, 0, 5_000).await;
        charge(&w, 0, 5_000).await;
        let (payment, state, _) = w.last(0).await;
        assert_eq!(state, "unknown", "the provider said nothing");
        let mut notices = vec![
            (format!("a{order}"), paid(payment, 5_000)),
            (format!("b{order}"), paid(payment, 5_000)),
            (format!("c{order}"), dispute(payment, 5_000, "open")),
            (format!("d{order}"), dispute(payment, 5_000, "lost")),
        ];
        let mut n = order;
        for size in (1..=4).rev() {
            let (name, about) = notices.remove(n % size);
            n /= size;
            // Twice at once, and once more later.
            let (a, b) = tokio::join!(w.notice(about.clone(), &name), w.notice(about.clone(), &name));
            assert_eq!((a, b, w.notice(about, &name).await), (StatusCode::OK, StatusCode::OK, StatusCode::OK));
        }
        tried += 1;
        assert_eq!(w.owes(0).await - w.credit(0).await, 5_000 * tried, "order {order}: taken back, so owed again");
        assert_eq!(w.last(0).await.1, "paid");
        let states: Vec<String> = sqlx::query_scalar("SELECT state FROM billing.dispute WHERE payment_id = $1").bind(payment).fetch_all(&w.pool).await.unwrap();
        assert_eq!(states, ["lost"], "order {order}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_is_not_from_the_provider_changes_nothing(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["silent"]).await;
    invoice(&w, 0, 5_000).await;
    charge(&w, 0, 5_000).await;
    let (payment, ..) = w.last(0).await;
    let good =
        serde_json::to_vec(&harbor::billing::provider::Notice { id: "x".into(), kind: "test".into(), about: paid(payment, 5_000), seen: Default::default() })
            .unwrap();
    let signature = w.sign(&good).await;
    let mut dice = 7_u64;
    let mut roll = |n: usize| {
        dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (dice >> 33) as usize % n
    };
    for _ in 0..300 {
        // One byte changed, some cut off, or plain noise: with the signature of the real one.
        let mut body = good.clone();
        match roll(3) {
            0 => {
                let at = roll(body.len());
                body[at] ^= 1 + roll(255) as u8;
            }
            1 => body.truncate(roll(good.len())),
            _ => body = (0..roll(400)).map(|_| roll(256) as u8).collect(),
        }
        assert_eq!(w.raw_notice(body, &signature).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(w.raw_notice(good.clone(), "").await, StatusCode::BAD_REQUEST);
    // Signed, and about nothing Harbor knows or can use.
    for (n, body) in ["{}", "[]", "null", "{\"id\":5}", "{\"id\":\"y\",\"kind\":\"k\",\"about\":{\"charge\":{}}}"].iter().enumerate() {
        let status = w.raw_notice(body.as_bytes().to_vec(), &w.sign(body.as_bytes()).await).await;
        assert!(status == StatusCode::OK || status == StatusCode::BAD_REQUEST, "{n}: {status}");
    }
    assert_eq!(w.notice(paid(Uuid::now_v7(), 5_000), "stranger").await, StatusCode::OK);
    assert_eq!((w.last(0).await.1.as_str(), w.owes(0).await), ("unknown", 5_000));
    assert_eq!(w.raw_notice(good, &signature).await, StatusCode::OK);
    assert_eq!((w.last(0).await.1.as_str(), w.owes(0).await), ("paid", 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_pretend_notice_needs_the_key_of_its_own_account(pool: PgPool) {
    use harbor::billing::provider::{Notice, sign_demo_notice};
    let w = world(app(pool), &["silent"]).await;
    let settings = format!("/v1/clubs/{}/billing", w.club);
    let first = w.get(&settings).await["providers"][0]["id"].clone();
    let part = |id: Value, kind: &str| json!({ "provider": { "id": id, "provider": "demo", "name": kind, "kinds": [kind], "key_name": "", "settings": {}, "on": true } });
    w.set(part(first, "card")).await;
    w.set(part(Value::Null, "bank")).await;
    let accounts: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, pretend_key FROM billing.provider_account ORDER BY id").fetch_all(&w.pool).await.unwrap();
    let [(cards, theirs), (bank, other)] = accounts.try_into().unwrap();
    assert_ne!(theirs, other);
    let shown = w.get(&settings).await.to_string();
    assert!(!shown.contains(&theirs) && !shown.contains(&other) && !shown.contains("pretend_key"));

    invoice(&w, 0, 5_000).await;
    charge(&w, 0, 5_000).await;
    let (payment, ..) = w.last(0).await;
    let body = |id: &str| serde_json::to_vec(&Notice { id: id.into(), kind: "test".into(), about: paid(payment, 5_000), seen: Default::default() }).unwrap();
    // Keys that anybody could guess, none at all, and the one of the account next to it.
    for key in ["demo", "", other.as_str()] {
        assert_eq!(w.notice_to(cards, body("x"), &sign_demo_notice(key, &body("x"))).await, StatusCode::BAD_REQUEST);
    }
    // One that is signed as it should be, about a payment that went through the other account.
    let provider_ref = format!("demo_{}", payment.simple());
    let unnamed = About::Charge {
        reference: None,
        provider_ref: provider_ref.clone(),
        outcome: Outcome::Paid { provider_ref, amount_minor: 5_000, currency: "USD".into() },
    };
    for (id, about) in [("a", paid(payment, 5_000)), ("b", unnamed), ("c", dispute(payment, 5_000, "lost"))] {
        let body = serde_json::to_vec(&Notice { id: id.into(), kind: "test".into(), about, seen: Default::default() }).unwrap();
        assert_eq!(w.notice_to(bank, body.clone(), &sign_demo_notice(&other, &body)).await, StatusCode::OK);
        assert_eq!((w.last(0).await.1.as_str(), w.owes(0).await), ("unknown", 5_000), "{id}");
    }
    assert_eq!(w.notice_to(cards, body("x"), &sign_demo_notice(&theirs, &body("x"))).await, StatusCode::OK);
    assert_eq!((w.last(0).await.1.as_str(), w.owes(0).await), ("paid", 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_clubs_notice_cannot_speak_for_another(pool: PgPool) {
    let app = app(pool);
    let a = billing_help::club(app.clone(), "a", &["silent"]).await;
    let b = billing_help::club(app, "b", &["good"]).await;
    invoice(&a, 0, 5_000).await;
    charge(&a, 0, 5_000).await;
    let (payment, ..) = a.last(0).await;
    assert_eq!(b.notice(paid(payment, 5_000), "x").await, StatusCode::OK);
    assert_eq!(a.last(0).await.1, "unknown");
    assert_eq!(
        b.text("SELECT outcome FROM billing.provider_notice n JOIN billing.provider_account p ON p.id = n.provider_account_id WHERE p.club_id = $1").await,
        ["other_club"]
    );
}

/// The bank has the debit and nobody can stop it, so cash for the same bill needs a reason. For another bill it needs a yes.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_beside_a_bank_debit_needs_a_reason(pool: PgPool) {
    let w = world(app(pool), &["pending"]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank'").execute(&w.pool).await.unwrap();
    let bill = async |amount: i64| {
        let made = w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": amount }] })).await;
        made["id"].as_str().unwrap().to_string()
    };
    let pay = |how: &str, bill: &str, amount: i64, yes: bool, why: Value| json!({ "account_id": w.accounts[0], "invoice_id": bill, "amount_minor": amount, "how": how, "even_if_open": yes, "open_reason": why });
    let first = bill(5_000).await;
    w.done("POST", "/v1/payments", pay("stored", &first, 5_000, false, Value::Null)).await;
    let (debit, state, _) = w.last(0).await;
    assert_eq!(state, "pending");
    for yes in [false, true] {
        let no = w.ask("POST", "/v1/payments", pay("cash", &first, 5_000, yes, Value::Null)).await;
        assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("with_bank")), "yes: {yes}");
        assert!(no.body["detail"].as_str().unwrap().contains("50.00 USD"));
    }
    let second = bill(3_000).await;
    assert_eq!(w.ask("POST", "/v1/payments", pay("cash", &second, 3_000, false, Value::Null)).await.status, StatusCode::CONFLICT);
    w.done("POST", "/v1/payments", pay("cash", &second, 3_000, true, Value::Null)).await;
    assert_eq!(w.owes(0).await, 5_000);
    w.done("POST", "/v1/payments", pay("cash", &first, 5_000, true, json!("Their bank closed the account"))).await;
    assert!(w.get(&format!("/v1/payments/{debit}")).await["look"].as_str().unwrap().contains("paid twice"));
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.taken_beside' AND after ->> 'club_id' = $1::text").await, 1);
    assert_eq!(w.notice(paid(debit, 5_000), "1").await, StatusCode::OK);
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, 5_000));
    w.sound().await;
}

/// What was taken beside a payment and news about it that nobody could read are both said, whichever came first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_and_other_money_for_one_payment_are_both_said(pool: PgPool) {
    let app = app(pool);
    let a = billing_help::club(app.clone(), "a", &["pending", "pending"]).await;
    let b = billing_help::club(app.clone(), "b", &["good"]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank'").execute(&a.pool).await.unwrap();
    for news_first in [true, false] {
        let n = usize::from(news_first);
        let made = a.done("POST", "/v1/invoices", json!({ "account_id": a.accounts[n], "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
        let pay = |how: &str, why: Value| json!({ "account_id": a.accounts[n], "invoice_id": made["id"], "amount_minor": 5_000, "how": how, "even_if_open": !why.is_null(), "open_reason": why });
        a.done("POST", "/v1/payments", pay("stored", Value::Null)).await;
        let (debit, state, _) = a.last(n).await;
        assert_eq!(state, "pending");
        let news = async || assert_eq!(b.notice(dispute(debit, 5_000, "open"), &format!("news {n}")).await, StatusCode::OK);
        if news_first {
            news().await;
        }
        a.done("POST", "/v1/payments", pay("cash", json!("Their bank closed the account"))).await;
        if !news_first {
            news().await;
        }
        let look = a.get(&format!("/v1/payments/{debit}")).await["look"].as_str().unwrap().to_string();
        assert!(look.contains("paid twice") && look.contains("could not act on"), "news first: {news_first}");
        let no = a.ask("POST", &format!("/v1/payments/{debit}/looked"), json!({})).await;
        assert_eq!(no.status, StatusCode::CONFLICT, "it can still be paid, news first: {news_first}");
    }
    a.sound().await;
}

/// The keys of a club were changed, so its news arrives where nobody can act on it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_about_a_payment_is_never_left_lying_quietly(pool: PgPool) {
    use harbor::billing::payments::{left_unread, left_waiting};
    let app = app(pool);
    let a = billing_help::club(app.clone(), "a", &["good", "good"]).await;
    let b = billing_help::club(app.clone(), "b", &["good"]).await;
    let program = common::program(&app).await;
    for n in 0..2 {
        invoice(&a, n, 5_000).await;
        charge(&a, n, 5_000).await;
    }
    let (payment, ..) = a.last(0).await;
    left_unread(&program).await.unwrap();
    let held = "SELECT f.kind || ' ' || f.next || CASE WHEN f.lifted_at IS NULL THEN '' ELSE ' over' END FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1";
    let by_itself = "SELECT coalesce(billing.why_not(m.account_id, m.id, 'run'), '') FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 ORDER BY a.id = (SELECT account_id FROM billing.payment WHERE club_id = $1 ORDER BY created_at LIMIT 1) DESC";
    // What Harbor has already holds nothing up.
    assert_eq!(b.notice(paid(payment, 5_000), "known").await, StatusCode::OK);
    assert_eq!(a.text(held).await, Vec::<String>::new());
    for _ in 0..2 {
        assert_eq!(b.notice(dispute(payment, 5_000, "open"), "gone").await, StatusCode::OK);
    }
    assert_eq!((a.text(held).await, b.text(held).await), (vec!["news person".to_string()], vec![]));
    assert_eq!(a.text(by_itself).await, ["person", ""], "only the card of that payment is held");
    left_unread(&program).await.unwrap_err();
    let shown = a.get("/v1/billing/failures?held=true").await;
    assert_eq!((shown.as_array().unwrap().len(), &shown[0]["kind"], &shown[0]["to_answer"]), (1, &json!("news"), &json!(false)), "{shown}");
    assert_eq!(b.get(&format!("/v1/billing/failures?held=true&club_id={}", b.club)).await, json!([]));
    assert_eq!(a.number("SELECT count(*) FROM billing.dispute WHERE $1::uuid IS NOT NULL").await, 0, "nobody's money moved because of it");

    // Somebody has looked. The same news says nothing new, other news does.
    let allow = json!({ "action": "allow", "reason": "Looked at it at the provider" });
    a.done("POST", &format!("/v1/billing/failures/{payment}"), allow).await;
    left_unread(&program).await.unwrap();
    left_waiting(&program).await.unwrap();
    assert_eq!(a.text(held).await, ["news person over"]);
    let warned = About::Warned { payment_ref: payment.to_string(), kind: "fraud_report".into(), code: Some("fraudulent".into()), answer_by: None };
    assert_eq!(b.notice(warned, "more").await, StatusCode::OK);
    assert_eq!(a.text(held).await, ["news person"]);
    left_unread(&program).await.unwrap_err();

    // The accounts are one after all, so all of it is read and counts once.
    for one in ["UPDATE billing.provider_account SET provider = 'stripe', key_name = 'one', settings = '{}'", "UPDATE billing.payment SET provider = 'stripe'"]
    {
        sqlx::query(one).execute(&a.pool).await.unwrap();
    }
    for _ in 0..2 {
        left_waiting(&program).await.unwrap();
    }
    left_unread(&program).await.unwrap();
    assert_eq!(a.text("SELECT d.state FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, ["open"]);
    assert_eq!(a.text(held).await, ["dispute person"]);
    let look = a.text("SELECT look FROM billing.payment WHERE club_id = $1 AND look IS NOT NULL").await;
    assert_eq!(look, ["The card holder disputes this payment."], "and nothing any more of news that could not be read");
    a.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_payment_can_come_back_after_it_cleared(pool: PgPool) {
    let w = world(app(pool), &["pending"]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank'").execute(&w.pool).await.unwrap();
    invoice(&w, 0, 5_000).await;
    charge(&w, 0, 5_000).await;
    let (payment, state, _) = w.last(0).await;
    assert_eq!((state.as_str(), w.owes(0).await), ("pending", 5_000));
    // Nobody can charge it again while it is on its way.
    let r = w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored", "more_than_owed": true })).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(w.notice(paid(payment, 5_000), "1").await, StatusCode::OK);
    assert_eq!(w.owes(0).await, 0);
    let back = Outcome::Declined { provider_ref: None, code: "R01".into(), text: "There was not enough money in the account.".into() };
    let about = About::Charge { reference: Some(payment), provider_ref: format!("demo_{}", payment.simple()), outcome: back };
    assert_eq!(w.notice(about, "2").await, StatusCode::OK);
    assert_eq!(w.owes(0).await, 5_000);
    assert_eq!(w.get("/v1/billing/debts").await["count"], 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_comes_back_becomes_credit(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 0, 5_000).await;
    let payment = id(&charge(&w, 0, 5_000).await);
    w.done("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Moved away" })).await;
    let refund: Uuid = sqlx::query_scalar("SELECT id FROM billing.refund").fetch_one(&w.pool).await.unwrap();
    let failed = |n: &str| About::Refund {
        reference: Some(refund),
        provider_ref: format!("re_{n}"),
        outcome: RefundOutcome::Failed { provider_ref: None, why: "The card is closed.".into() },
    };
    assert_eq!(w.notice(failed("1"), "1").await, StatusCode::OK);
    assert_eq!(w.notice(failed("2"), "2").await, StatusCode::OK);
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 5_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_paid_ahead_is_credit_and_pays_the_next_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 2_900, "how": "check", "more_than_owed": true, "reference": "1041" }))
        .await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 2_900));
    w.billed().await;
    assert_eq!((w.owes(0).await, w.credit(0).await, w.provider_took().await), (0, 0, 10_000));
    w.sound().await;

    // Goodwill is limited like a refund, and pays what is owed first.
    invoice(&w, 0, 1_500).await;
    let desk = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let path = format!("/v1/billing/accounts/{}/credit", w.accounts[0]);
    assert_eq!(send(&desk, "POST", &path, json!({ "amount_minor": 10_001, "reason": "Sorry" }), None).await.status, StatusCode::FORBIDDEN);
    let r = send(&desk, "POST", &path, json!({ "amount_minor": 2_000, "reason": "Broken shower" }), None).await;
    assert_eq!((r.status, r.body["owes_minor"].as_i64(), r.body["credit_minor"].as_i64()), (StatusCode::OK, Some(0), Some(500)), "{}", r.body);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_credit_note_gives_the_tax_back_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
    let line = json!({ "description": "Towel", "amount_minor": 1_000, "tax_category": "sales" });
    let made = w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [line] })).await;
    assert_eq!((made["net_minor"].as_i64(), made["tax_minor"].as_i64(), made["total_minor"].as_i64()), (Some(1_000), Some(89), Some(1_089)));
    let path = format!("/v1/invoices/{}/credit", id(&made));
    w.done("POST", &path, json!({ "amount_minor": 500, "reason": "Torn" })).await;
    assert_eq!(w.owes(0).await, 589);
    w.done("POST", &path, json!({ "reason": "Returned" })).await;
    assert_eq!(w.owes(0).await, 0);
    assert_eq!(
        w.number(
            "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('tax', 'income', 'other_income')"
        )
        .await,
        0
    );
    assert_eq!(w.ask("POST", &path, json!({ "reason": "Again" })).await.status, StatusCode::CONFLICT);
    w.sound().await;
}

/// What is left on all gift cards of the club. The books agree with the cards.
async fn on_gift_cards(w: &World) -> i64 {
    let left = w.number("SELECT coalesce(sum(m.amount_minor), 0)::bigint FROM billing.gift_card_move m JOIN billing.gift_card g ON g.id = m.gift_card_id WHERE g.club_id = $1").await;
    let booked = w.number("SELECT coalesce(-sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'gift_cards'").await;
    assert_eq!(left, booked);
    left
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_gift_card_is_not_used_for_more_than_is_owed_unless_that_is_meant(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let card = w.done("POST", "/v1/billing/gift-cards", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "cash" })).await;
    let path = format!("/v1/billing/accounts/{}/gift-card", w.accounts[0]);
    let refused = async |body: Value, owes: &str| {
        let no = w.ask("POST", &path, body).await;
        let says = format!("They owe {owes} USD. Take that or less, or say that more is meant.");
        assert_eq!(
            (no.status, no.body["field"].as_str(), no.body["detail"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("amount_minor"), Some(says.as_str()))
        );
        assert_eq!((on_gift_cards(&w).await, w.credit(0).await), (5_000, 0), "nothing was used");
    };
    // The card on file pays the bill in between.
    invoice(&w, 0, 4_900).await;
    refused(json!({ "code": card["code"], "amount_minor": 5_000 }), "49.00").await;
    charge(&w, 0, 4_900).await;
    refused(json!({ "code": card["code"] }), "0.00").await;
    refused(json!({ "code": card["code"], "amount_minor": 5_000 }), "0.00").await;
    // Less is owed by now than somebody saw. Only that is used.
    invoice(&w, 0, 1_200).await;
    refused(json!({ "code": card["code"], "amount_minor": 3_000 }), "12.00").await;
    let press = || w.ask("POST", &path, json!({ "code": card["code"] }));
    let done = press().await;
    assert_eq!((done.status, &done.body["used_minor"], &done.body["left_minor"]), (StatusCode::OK, &json!(1_200), &json!(3_800)));
    assert_eq!((press().await.status, on_gift_cards(&w).await, w.owes(0).await), (StatusCode::UNPROCESSABLE_ENTITY, 3_800, 0));
    // The whole card, sent twice under one key.
    let desk = with_person(&w.app, &["billing.read", "billing.write"]).await.with("idempotency-key", &Uuid::now_v7().to_string());
    let whole = json!({ "code": card["code"], "more_than_owed": true });
    for _ in 0..2 {
        let done = desk.send("POST", &path, Some(whole.clone())).await;
        assert_eq!((done.status, &done.body["used_minor"]), (StatusCode::OK, &json!(3_800)));
    }
    assert_eq!((on_gift_cards(&w).await, w.credit(0).await), (0, 3_800));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_gift_card_works_once_it_is_paid_for_and_never_twice(pool: PgPool) {
    let w = world(app(pool), &["good", ""]).await;
    let sell = |how: &str| json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": how });
    let card = w.done("POST", "/v1/billing/gift-cards", sell("bill")).await;
    let path = format!("/v1/billing/accounts/{}/gift-card", w.accounts[1]);
    let used = json!({ "code": card["code"] });
    assert_eq!(w.ask("POST", &path, used.clone()).await.status, StatusCode::CONFLICT, "it is not paid for");
    charge(&w, 0, 5_000).await;
    invoice(&w, 1, 3_000).await;
    // It pays what is owed, and the rest stays on the card. Pressed twice, the second finds nothing owed.
    let (a, b) = tokio::join!(w.ask("POST", &path, used.clone()), w.ask("POST", &path, used.clone()));
    let mut both = [a.status, b.status];
    both.sort_unstable();
    assert_eq!(both, [StatusCode::OK, StatusCode::UNPROCESSABLE_ENTITY]);
    let done = if a.status == StatusCode::OK { a.body } else { b.body };
    assert_eq!((&done["used_minor"], &done["left_minor"], &done["owes_minor"]), (&json!(3_000), &json!(2_000), &json!(0)));
    assert_eq!((w.owes(1).await, w.credit(1).await, on_gift_cards(&w).await), (0, 0, 2_000));
    let whole = json!({ "code": card["code"], "more_than_owed": true });
    let done = w.done("POST", &path, whole.clone()).await;
    assert_eq!((&done["used_minor"], &done["left_minor"], &done["credit_minor"]), (&json!(2_000), &json!(0), &json!(2_000)));
    assert_eq!(w.ask("POST", &path, whole).await.status, StatusCode::CONFLICT, "nothing is left on it");
    assert_eq!((w.owes(1).await, w.credit(1).await), (0, 2_000));
    assert_eq!(w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'gift_cards'").await, 0);
    assert_eq!(w.ask("POST", &path, json!({ "code": "AAAA AAAA AAAA AAAA" })).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    w.done("POST", "/v1/billing/gift-cards", sell("cash")).await;
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn installments_are_charged_when_they_are_due(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    let made = invoice(&w, 0, 10_000).await;
    let today = harbor::billing::settings::today("America/New_York");
    let path = format!("/v1/invoices/{}/installments", id(&made));
    let parts = |last: i64| json!({ "parts": [{ "due_on": today, "amount_minor": 4_000 }, { "due_on": today + chrono::Days::new(30), "amount_minor": last }] });
    assert_eq!(w.ask("POST", &path, parts(5_999)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    w.done("POST", &path, parts(6_000)).await;
    for _ in 0..2 {
        debts::installments(&crate::common::program(&app).await, w.club).await.unwrap();
        debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
    }
    assert_eq!((w.owes(0).await, w.provider_took().await), (6_000, 4_000));
    let rest = w.get("/v1/billing/debts").await["debts"][0].clone();
    assert_eq!((rest["id"].is_null(), rest["waits"].as_str(), rest["due_minor"].as_i64()), (true, Some("not_due"), Some(0)), "{rest}");
    assert_eq!(rest["next_on"], json!(today + chrono::Days::new(30)));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_steps_of_a_debt_are_taken_once_each_and_end_with_the_debt(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["declined", "stolen"]).await;
    w.billed().await;
    let page = w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await;
    assert_eq!((page["count"].as_i64(), page["total"][0]["amount_minor"].as_i64()), (Some(2), Some(PRICE * 2)));
    let tries = |n: usize| {
        let (pool, account) = (w.pool.clone(), w.accounts[n]);
        async move { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.payment WHERE account_id = $1").bind(account).fetch_one(&pool).await.unwrap() }
    };
    let pass = |days: i32| {
        let (app, pool, club) = (app.clone(), w.pool.clone(), w.club);
        async move {
            sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&pool).await.unwrap();
            sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&pool).await.unwrap();
            for _ in 0..2 {
                debts::daily(&crate::common::program(&app).await, club).await.unwrap();
            }
        }
    };
    pass(0).await;
    assert_eq!((tries(0).await, tries(1).await), (1, 1));
    pass(3).await;
    // A stolen card is not tried again.
    assert_eq!((tries(0).await, tries(1).await), (2, 1));
    pass(11).await;
    assert_eq!((tries(0).await, tries(1).await), (3, 1));
    assert_eq!(w.number("SELECT count(*) FROM billing.account WHERE club_id = $1 AND blocked_since IS NOT NULL").await, 2);
    assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'account.blocked' AND $1::uuid IS NOT NULL").await, 2);

    // Paid at the desk: the debt is gone and so is the block.
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "more_than_owed": true })).await;
    let page = w.get("/v1/billing/debts").await;
    assert_eq!((page["count"].as_i64(), page["debts"][0]["needs_person"].as_bool()), (Some(1), Some(true)));
    assert!(page["debts"][0]["cannot_charge"].as_str().unwrap().starts_with("This way to pay cannot be used any more"), "{page}");
    assert_eq!(w.number("SELECT count(*) FROM billing.account WHERE club_id = $1 AND blocked_since IS NOT NULL").await, 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_step_shown_is_one_that_can_do_something(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["declined", "stolen", "declined"]).await;
    w.billed().await;
    debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
    let gone = "UPDATE billing.payment_method SET is_default = false, ended_at = now() WHERE account_id = $1";
    sqlx::query(gone).bind(w.accounts[2]).execute(&w.pool).await.unwrap();
    let next = || async {
        let page = w.get("/v1/billing/debts").await;
        [0, 1, 2].map(|n| {
            let debt = page["debts"].as_array().unwrap().iter().find(|d| d["account_id"] == json!(w.accounts[n])).unwrap();
            (debt["ask_for_card"] == true, debt["next_action"].as_str().map(String::from), debt["next_on"].as_str().map(String::from))
        })
    };
    let on = |days: u64| Some((harbor::billing::settings::today("America/New_York") + chrono::Days::new(days)).to_string());
    let (retry, message) = ((false, Some("retry".to_string()), on(3)), (true, Some("message".to_string()), on(8)));
    assert_eq!(next().await, [retry.clone(), message.clone(), message.clone()]);

    // Another card than the stolen one is worth a try.
    sqlx::query(gone).bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, is_default) VALUES (gen_random_uuid(), $1, 'demo', 'tok_other', 'card', 'Visa ending 1881', true)")
        .bind(w.accounts[1])
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(next().await, [retry.clone(), retry.clone(), message]);

    // Where only tries are left, nothing is planned.
    sqlx::query("UPDATE billing.debt_step SET ended_at = now() WHERE club_id = $1 AND action <> 'retry'").bind(w.club).execute(&w.pool).await.unwrap();
    assert_eq!(next().await, [retry.clone(), retry, (true, None, None)]);

    // A card is no use to who pays by invoice.
    sqlx::query("UPDATE billing.account SET collect = 'invoice' WHERE id = $1").bind(w.accounts[2]).execute(&w.pool).await.unwrap();
    assert!(!next().await[2].0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_promise_holds_the_steps_back_until_it_is_broken(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["declined"]).await;
    w.billed().await;
    let debt = w.get("/v1/billing/debts").await["debts"][0].clone();
    let path = format!("/v1/billing/debts/{}/promise", id(&debt));
    let today = harbor::billing::settings::today("America/New_York");
    assert_eq!(w.ask("POST", &path, json!({ "on": today - chrono::Days::new(1) })).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    w.done("POST", &path, json!({ "on": today + chrono::Days::new(5), "note": "After payday" })).await;
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 30").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 30").execute(&w.pool).await.unwrap();
    debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM billing.debt_step_done d JOIN billing.debt_case c ON c.id = d.case_id WHERE c.club_id = $1").await, 0);
    sqlx::query("UPDATE billing.debt_case SET promised_on = promised_on - 6").execute(&w.pool).await.unwrap();
    // What follows a try comes after its answer.
    for _ in 0..2 {
        debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
    }
    let debt = w.get("/v1/billing/debts?filter=person").await["debts"][0].clone();
    assert_eq!((debt["promises_broken"].as_i64(), debt["needs_person"].as_bool(), debt["promised_on"].is_null()), (Some(1), Some(true), true));
    // One charge a day is enough, however many tries were due.
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_approves_the_write_off_they_asked_for(pool: PgPool) {
    let w = world(app(pool), &["stolen"]).await;
    w.billed().await;
    let debt = w.get("/v1/billing/debts").await["debts"][0].clone();
    let asked = w.done("POST", &format!("/v1/billing/debts/{}/write-off", id(&debt)), json!({ "reason": "Moved abroad" })).await;
    let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
    assert_eq!(w.ask("POST", &path, json!({ "approve": true })).await.status, StatusCode::FORBIDDEN);
    let desk = with_person(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&desk, "POST", &path, json!({ "approve": true }), None).await.status, StatusCode::FORBIDDEN);
    let other = with_person(&w.app, &["billing.read", "billing.refund"]).await;
    let r = send(&other, "POST", &path, json!({ "approve": true }), None).await;
    assert_eq!((r.status, r.body["debt"].is_null()), (StatusCode::OK, true), "{}", r.body);
    assert_eq!(w.owes(0).await, 0);
    assert_eq!(w.number("SELECT sum(amount_minor)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'write_offs'").await, PRICE);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payouts_are_matched_and_what_does_not_match_is_listed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.billed().await;
    let (a, b) = (w.last(0).await, w.last(1).await);
    let line = |n: &str, provider_ref: Option<String>, gross_minor: i64| PayoutLine {
        what: None,
        line_ref: n.into(),
        kind: "payment".into(),
        provider_ref,
        payment_ref: None,
        gross_minor,
        fee_minor: 345,
    };
    let lines = vec![line("1", a.2, PRICE), line("2", b.2, PRICE - 200), line("3", Some("demo_nobody".into()), 700)];
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum::<i64>() + 50;
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor, currency: "USD".into(), lines };
    // Heard of twice, under two names.
    for n in ["1", "2"] {
        assert_eq!(w.notice(About::Payouts(vec![payout.clone()]), n).await, StatusCode::OK);
    }
    w.sound().await;
    let sum = |code: &'static str| {
        let (pool, club) = (w.pool.clone(), w.club);
        async move {
            sqlx::query_scalar::<_, i64>("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = $2")
                .bind(club)
                .bind(code)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!((sum("bank").await, sum("clearing").await, sum("fees").await, sum("unmatched").await), (net_minor, 0, 1_035, -550));
    let matching = w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await;
    let mut problems: Vec<&str> = matching["problems"].as_array().unwrap().iter().map(|p| p["problem"].as_str().unwrap()).collect();
    problems.sort_unstable();
    assert_eq!(problems, ["amount", "sum", "unknown"]);
    for p in matching["problems"].as_array().unwrap() {
        let path = format!("/v1/billing/payout-lines/{}/settle", id(p));
        w.done("POST", &path, json!({ "to": "differences", "note": "Asked the provider" })).await;
        assert_eq!(w.ask("POST", &path, json!({ "to": "differences", "note": "Again" })).await.status, StatusCode::CONFLICT);
    }
    assert_eq!((sum("unmatched").await, sum("differences").await), (0, -550));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_deposit_is_made_of_payments_or_waits_for_an_owner(pool: PgPool) {
    let w = world(app(pool), &["", ""]).await;
    invoice(&w, 0, 5_000).await;
    invoice(&w, 1, 7_000).await;
    let cash = id(&w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "cash", "more_than_owed": true })).await);
    let today = harbor::billing::settings::today("America/New_York");
    let deposit = |amount: i64, payments: Value, why: Option<&str>| json!({ "club_id": w.club, "kind": "cash", "amount_minor": amount, "received_on": today, "payment_ids": payments, "difference_reason": why });
    assert_eq!(w.ask("POST", "/v1/billing/deposits", deposit(4_900, json!([cash]), None)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let (a, b) = tokio::join!(
        w.ask("POST", "/v1/billing/deposits", deposit(4_900, json!([cash]), Some("Short"))),
        w.ask("POST", "/v1/billing/deposits", deposit(4_900, json!([cash]), Some("Short")))
    );
    let mut both = [a.status, b.status];
    both.sort_unstable();
    assert_eq!(both, [StatusCode::CREATED, StatusCode::CONFLICT]);
    let waiting = id(&w.done("POST", "/v1/billing/deposits", deposit(7_000, json!([]), None)).await);
    assert_eq!(w.owes(1).await, 7_000);
    w.done("POST", &format!("/v1/billing/deposits/{waiting}/match"), json!({ "account_id": w.accounts[1] })).await;
    assert_eq!(w.owes(1).await, 0);
    assert_eq!(
        w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('unmatched', 'undeposited')")
            .await,
        0
    );
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_is_stored_on_the_providers_page(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    let setup = w.done("POST", &format!("/v1/billing/accounts/{}/methods", w.accounts[0]), json!({ "kind": "card" })).await;
    assert_eq!((setup["state"].as_str(), setup["url"].as_str()), (Some("ready"), Some(format!("/billing/pretend/{}", id(&setup)).as_str())), "{setup}");
    let done = w.done("POST", &format!("/v1/billing/setups/{}/pretend", id(&setup)), json!({ "behaves": "good" })).await;
    assert_eq!(done["state"], "done");
    let account = w.get(&format!("/v1/billing/accounts/{}", w.accounts[0])).await;
    assert_eq!((account["methods"].as_array().unwrap().len(), account["methods"][0]["is_default"].as_bool()), (2, Some(true)));
    w.billed().await;
    assert_eq!(w.owes(0).await, 0);
    let method = id(&account["methods"][0]);
    let left = w.done("POST", &format!("/v1/billing/methods/{method}"), json!({ "action": "remove" })).await;
    assert_eq!(left["methods"].as_array().unwrap().len(), 1);
}

/// The cards of the one member here, as a file from the old system has them.
fn cards(rows: &[&str]) -> harbor_core::check::Folder {
    let mut file = String::from("id,payer_person_id,club_id,provider,token_ref,kind,label,is_default\n");
    for row in rows {
        file += &format!("{row}\n");
    }
    folder(&[("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n"), ("payment_methods", &file)])
}

/// Loads files that another system sends while it charges the club.
async fn sent(w: &billing_help::World, files: &harbor_core::check::Folder, overwrite: bool) -> harbor::imports::Import {
    common::charged_elsewhere(&w.pool, true).await;
    let done = run_folder(&w.app, files, "a", overwrite, &actor()).await.unwrap();
    common::charged_elsewhere(&w.pool, false).await;
    done
}

/// Cards from another system are still charged there until somebody says that Harbor does.
async fn harbor_charges(w: &billing_help::World) {
    sqlx::query("UPDATE platform.run_by SET runner = 'here', charge_from = '2020-01-01' WHERE club_id = $1 AND area = 'payments'")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
}

async fn removed(w: &billing_help::World, n: usize) -> Uuid {
    let method: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
    let left = w.done("POST", &format!("/v1/billing/methods/{method}"), json!({ "action": "remove" })).await;
    assert_eq!(left["methods"], json!([]));
    method
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_removed_card_is_not_exported_and_no_import_brings_it_back(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    let rows = |files: &harbor_core::check::Folder| csv::Reader::from_reader(files["payment_methods.csv"].as_slice()).records().count();
    let (before, _) = harbor::export::folder(&w.pool).await.unwrap();
    assert_eq!(rows(&before), 1);
    let method = removed(&w, 0).await;
    let (after, _) = harbor::export::folder(&w.pool).await.unwrap();
    assert_eq!(rows(&after), 0);

    let ended = "SELECT count(*) FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND p.ended_at IS NOT NULL AND NOT p.is_default";
    let of = |i: &harbor::imports::Import| {
        let c = i.counts.iter().find(|c| c.file == "payment_methods").unwrap();
        (c.created, c.updated, c.same, c.kept, c.refused)
    };
    // The row that was loaded, the row with a new label, and the same reference under another id.
    let same = "Ta0,Pa0,Ca,demo,tok_good_a0,card,Visa ending 4242,true";
    let relabelled = "Ta0,Pa0,Ca,demo,tok_good_a0,card,Visa,true";
    let renamed = "Tb0,Pa0,Ca,demo,tok_good_a0,card,Visa,true";
    for (n, (row, counts)) in [(same, (0, 0, 1, 0, 0)), (relabelled, (0, 0, 0, 1, 0)), (renamed, (0, 0, 0, 0, 1))].into_iter().enumerate() {
        for overwrite in [false, true] {
            let done = sent(&w, &cards(&[row]), overwrite).await;
            assert_eq!((done.state.as_str(), of(&done)), ("done", counts), "row {n}, overwrite {overwrite}: {:?}", done.failure);
            assert!(done.reconcile.unwrap().agrees, "row {n}, overwrite {overwrite}");
            assert_eq!((w.number(ended).await, w.number("SELECT count(*) FROM billing.payment_method WHERE $1::uuid IS NOT NULL").await), (1, 1));
        }
    }
    // Nor does an export that was made while it was still there.
    let before = before.into_iter().filter(|(name, _)| ["harbor.json", "clubs.csv", "people.csv", "payment_methods.csv"].contains(&name.as_str())).collect();
    let done = sent(&w, &before, true).await;
    assert_eq!((of(&done).1, w.number(ended).await), (0, 1), "{:?}", done.failure);

    // Another card of the member comes in and is the one to charge.
    let other = "Tc0,Pa0,Ca,demo,tok_good_c0,card,Visa ending 1111,true";
    let done = sent(&w, &cards(&[relabelled, other]), true).await;
    assert_eq!(of(&done), (1, 0, 0, 1, 0));
    let account = w.get(&format!("/v1/billing/accounts/{}", w.accounts[0])).await;
    assert_eq!((account["methods"].as_array().unwrap().len(), account["methods"][0]["label"].as_str()), (1, Some("Visa ending 1111")));
    harbor_charges(&w).await;
    invoice(&w, 0, 1_000).await;
    let paid = charge(&w, 0, 1_000).await;
    let with: Uuid = sqlx::query_scalar("SELECT method_id FROM billing.payment WHERE id = $1::uuid").bind(id(&paid)).fetch_one(&w.pool).await.unwrap();
    assert_ne!(with, method);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn removing_the_usual_card_says_what_is_used_from_then_on(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    let first: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method").fetch_one(&w.pool).await.unwrap();
    let rows = [
        "Ta0,Pa0,Ca,demo,tok_good_a0,card,Visa ending 4242,true",
        "Tb0,Pa0,Ca,demo,tok_good_b0,card,Visa ending 1111,false",
        "Tc0,Pa0,Ca,demo,tok_good_c0,bank,Account ending 22,false",
    ];
    sent(&w, &cards(&rows), false).await;
    let named = |label: &'static str| sqlx::query_scalar::<_, Uuid>("SELECT id FROM billing.payment_method WHERE label = $1").bind(label).fetch_one(&w.pool);
    let (second, third) = (named("Visa ending 1111").await.unwrap(), named("Account ending 22").await.unwrap());
    let person: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let desk = with_key(&app, &["people.read", "memberships.read", "billing.read"]).await;
    let seen = || async {
        let member = desk.get(&format!("/v1/people/{person}")).await.body;
        let list = desk.get("/v1/people?standing=no_payment_method").await.body.to_string();
        let flag = member["flags"].as_array().unwrap().iter().find(|f| f["code"] == "no_payment_method").map(|f| f["text"].as_str().unwrap().to_string());
        (
            member["accounts"][0]["pays_with"].as_str().map(String::from),
            member["accounts"][0]["way_to_pay"].as_str().unwrap().to_string(),
            list.contains(&person.to_string()),
            flag,
        )
    };
    let remove = |id: Uuid, instead: Option<Uuid>| (format!("/v1/billing/methods/{id}"), json!({ "action": "remove", "instead": instead }));

    // One that is gone, or the one being removed, cannot take over, and then nothing is removed.
    for wrong in [first, Uuid::now_v7()] {
        let (path, body) = remove(first, Some(wrong));
        assert_eq!(w.ask("POST", &path, body).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(seen().await, (Some("Visa ending 4242".into()), "chosen".into(), false, None));

    let (path, body) = remove(first, Some(second));
    let left = w.done("POST", &path, body).await;
    assert_eq!((left["way_to_pay"].as_str(), left["methods"][0]["id"].as_str()), (Some("chosen"), Some(second.to_string().as_str())));
    assert_eq!(seen().await, (Some("Visa ending 1111".into()), "chosen".into(), false, None));

    // Nothing is named, so nothing is chosen, and that is said everywhere before a run is.
    let (path, _) = remove(second, None);
    let left = w.done("POST", &path, json!({ "action": "remove" })).await;
    assert_eq!((left["way_to_pay"].as_str(), left["methods"].as_array().unwrap().len()), (Some("none_chosen"), 1));
    assert_eq!(seen().await, (None, "none_chosen".into(), true, Some("No way to pay is chosen for One Club.".into())));
    harbor_charges(&w).await;
    let run = w.looked(false).await;
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}")).await["odd"][0]["key"], "no_method");

    let left = w.done("POST", &format!("/v1/billing/methods/{third}"), json!({ "action": "use" })).await;
    assert_eq!(left["way_to_pay"], "chosen");
    let (path, body) = remove(third, None);
    assert_eq!(w.done("POST", &path, body).await["way_to_pay"], "none_stored");
    assert_eq!(seen().await.3, Some("No way to pay is stored for One Club.".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_removed_card_is_never_charged_again(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["declined", "good"]).await;
    w.billed().await;
    let method = removed(&w, 0).await;
    removed(&w, 1).await;
    // From here on it would be paid.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good_again' WHERE id = $1").bind(method).execute(&w.pool).await.unwrap();
    let tries = "SELECT count(*) FROM billing.payment WHERE club_id = $1";
    assert_eq!(w.number(tries).await, 2);

    let made = invoice(&w, 1, 2_000).await;
    let today = harbor::billing::settings::today("America/New_York");
    w.done(
        "POST",
        &format!("/v1/invoices/{}/installments", id(&made)),
        json!({ "parts": [{ "due_on": today, "amount_minor": 1_000 }, { "due_on": today + chrono::Days::new(30), "amount_minor": 1_000 }] }),
    )
    .await;
    for days in [0, 3, 11] {
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
        sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
        debts::installments(&crate::common::program(&app).await, w.club).await.unwrap();
        debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
    }
    for asked in [json!(null), json!(method)] {
        let r = w
            .ask(
                "POST",
                "/v1/payments",
                json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored", "more_than_owed": true, "method_id": asked }),
            )
            .await;
        assert_eq!((r.status, r.body["detail"].as_str()), (StatusCode::CONFLICT, Some("There is no way to pay on file.")));
    }
    let again = w.ask("POST", &format!("/v1/billing/methods/{method}"), json!({ "action": "use" })).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    let e = sqlx::query("UPDATE billing.payment_method SET is_default = true WHERE id = $1").bind(method).execute(&w.pool).await.unwrap_err();
    assert!(e.to_string().contains("removed_is_not_the_default"), "{e}");
    assert_eq!((w.number(tries).await, w.provider_took().await), (2, PRICE));

    // Everybody who looks is told that there is nothing to charge.
    let person: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let desk = with_key(&app, &["people.read", "memberships.read", "billing.read"]).await;
    let member = desk.get(&format!("/v1/people/{person}")).await;
    assert_eq!(member.status, StatusCode::OK, "{}", member.body);
    assert!(member.body["accounts"][0]["pays_with"].is_null(), "{}", member.body);
    let list = desk.get("/v1/people?standing=no_payment_method").await;
    assert_eq!((list.status, list.body.to_string().contains(&person.to_string())), (StatusCode::OK, true), "{}", list.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_journal_is_even_every_day(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "declined"]).await;
    w.billed().await;
    let (from, to) = month();
    let journal = w.desk.get(&format!("/v1/billing/journal.csv?club_id={}&from={from}&to={to}", w.club)).await;
    assert_eq!(journal.status, StatusCode::OK);
    let text = String::from_utf8(journal.bytes).unwrap();
    let mut rows = csv::Reader::from_reader(text.as_bytes());
    let headings = rows.headers().unwrap().clone();
    let at = |name: &str| headings.iter().position(|h| h == name).unwrap_or_else(|| panic!("{name} in {headings:?}"));
    let (debit, credit) = (at("debit"), at("credit"));
    let cents = |t: &str| if t.is_empty() { 0 } else { harbor_core::money::parse(t, "USD").unwrap() };
    let (mut d, mut c, mut n) = (0, 0, 0);
    for row in rows.records() {
        let row = row.unwrap();
        d += cents(&row[debit]);
        c += cents(&row[credit]);
        n += 1;
    }
    assert!(n >= 3 && d == c && d >= PRICE * 2, "{text}");
    let overview = w.get(&format!("/v1/billing?club_id={}&sums=true", w.club)).await;
    let sums = &overview["sums"];
    assert_eq!(
        (overview["debts"].as_i64(), sums["collected_minor"].as_i64(), sums["on_the_way_minor"].as_i64()),
        (Some(1), Some(PRICE), Some(PRICE)),
        "{overview}"
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_itself_refuses_what_must_never_happen(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let refused = |sql: &'static str| {
        let pool = w.pool.clone();
        async move {
            let mut tx = pool.begin().await.unwrap();
            let done = sqlx::raw_sql(sql).execute(&mut *tx).await;
            assert!(done.is_err() || tx.commit().await.is_err(), "{sql}");
        }
    };
    refused("UPDATE billing.ledger_entry SET amount_minor = amount_minor + 1").await;
    refused("DELETE FROM billing.ledger_entry").await;
    refused("UPDATE billing.invoice SET number = 7").await;
    refused("DELETE FROM billing.invoice_line").await;
    refused("INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id) SELECT gen_random_uuid(), id, 1, 'payment', gen_random_uuid() FROM billing.invoice").await;
    refused("INSERT INTO billing.refund (id, payment_id, amount_minor, currency, reason, state, actor) SELECT gen_random_uuid(), id, amount_minor + 1, currency, 'x', 'sent', '{}' FROM billing.payment").await;
    refused("UPDATE billing.payment SET state = 'sent'; INSERT INTO billing.payment SELECT * FROM billing.payment").await;
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_charges_what_a_failed_provider_call_left_behind(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["lost"]).await;
    let run = w.billed().await;
    assert_eq!(w.last(0).await.1, "unknown");
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}")).await["state"], "done");
    payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
    // The provider never had it, so it is given up and the member owes it.
    assert_eq!((w.last(0).await.1.as_str(), w.owes(0).await), ("missed", PRICE));
    assert_eq!(w.get("/v1/billing/debts").await["count"], 1);
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_demo_has_money_in_it_and_adds_up(pool: PgPool) {
    let app = app(pool.clone());
    let done = harbor::imports::run_folder(&app, &harbor::demo::tidewater(260, false, common::day()), "demo", false, &common::actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    harbor::billing::demo::fill(&app).await.unwrap();
    let states: Vec<(String, i64)> = sqlx::query_as("SELECT state, count(*) FROM billing.run GROUP BY 1 ORDER BY 1").fetch_all(&pool).await.unwrap();
    assert_eq!(states, [("done".into(), 1), ("ready".into(), 4)]);
    for sql in [
        "SELECT count(*) FROM billing.debt_case WHERE state = 'open'",
        "SELECT count(*) FROM billing.payout_line WHERE problem IS NOT NULL",
        "SELECT count(*) FROM billing.split",
        "SELECT count(*) FROM billing.payment WHERE how = 'check'",
    ] {
        let n: i64 = sqlx::query_scalar(sql).fetch_one(&pool).await.unwrap();
        assert!(n > 0, "{sql}");
    }
    let sum: i64 = sqlx::query_scalar("SELECT sum(amount_minor)::bigint FROM billing.ledger_entry").fetch_one(&pool).await.unwrap();
    assert_eq!(sum, 0);
    // Once is enough.
    harbor::billing::demo::fill(&app).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.run").fetch_one(&pool).await.unwrap(), 5);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cards_and_bank_debits_can_go_through_accounts_of_their_own(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let settings = format!("/v1/clubs/{}/billing", w.club);
    let first = w.get(&settings).await["providers"][0].clone();
    let part = |id: Value, name: &str, kinds: Value| json!({ "provider": { "id": id, "provider": "demo", "name": name, "kinds": kinds, "key_name": "", "settings": {}, "on": true } });
    // Two for the same thing would leave Harbor guessing.
    assert_eq!(w.ask("POST", &settings, part(Value::Null, "Bank debits", json!(["bank"]))).await.status, StatusCode::CONFLICT);
    w.set(part(first["id"].clone(), "Cards", json!(["card"]))).await;
    w.set(part(Value::Null, "Bank debits", json!(["bank"]))).await;
    w.billed().await;
    let through: Vec<(String, String)> =
        sqlx::query_as("SELECT p.how, v.name FROM billing.payment p JOIN billing.provider_account v ON v.id = p.provider_account_id ORDER BY 1 DESC")
            .fetch_all(&w.pool)
            .await
            .unwrap();
    assert_eq!(through, [("card".into(), "Cards".into()), ("bank".into(), "Bank debits".into())]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_charge_is_looked_up_and_never_sent_again(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    invoice(&w, 0, 5_000).await;
    // Harbor stopped after a charge was saved and before it was sent.
    let mut tx = w.pool.begin().await.unwrap();
    let payer = harbor::billing::invoices::hold(&mut tx, w.accounts[0]).await.unwrap();
    let actor = common::actor();
    let want = payments::Want { amount: 5_000, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor };
    assert!(matches!(payments::begin_charge(&w.app, &mut tx, &payer, want).await.unwrap(), payments::Began::Asked(..)));
    tx.commit().await.unwrap();
    // Nobody comes back for two days, and by then the provider may have forgotten the key.
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '2 days'").execute(&w.pool).await.unwrap();
    payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
    assert_eq!(w.provider_took().await, 0);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'missed'").await, 1);
    assert_eq!(w.owes(0).await, 5_000);
    w.sound().await;
}

/// Says who may be charged, in place of the answer every club starts with.
async fn may_be_charged(pool: &PgPool, yes: bool) {
    let sql = if yes { "SELECT true" } else { "SELECT false" };
    let sql = format!("CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$ {sql} $$");
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_asks_again_whether_it_may_be_sent(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"; 3]).await;
    for n in 0..3 {
        invoice(&w, n, 5_000).await;
    }
    let mut asks = Vec::new();
    for account in &w.accounts {
        let mut tx = w.pool.begin().await.unwrap();
        let payer = harbor::billing::invoices::hold(&mut tx, *account).await.unwrap();
        let actor = common::actor();
        let want = payments::Want { amount: 5_000, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor };
        let payments::Began::Asked(_, ask) = payments::begin_charge(&w.app, &mut tx, &payer, want).await.unwrap() else { panic!("it was allowed then") };
        tx.commit().await.unwrap();
        asks.push(*ask);
    }
    may_be_charged(&w.pool, false).await;
    // One is about to leave for the first time. The questions of the others may still be on their way.
    payments::send(&crate::common::program(&app).await, asks.remove(0)).await.unwrap();
    payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
    assert_eq!((w.last(0).await.1.as_str(), w.last(1).await.1.as_str(), w.last(2).await.1.as_str()), ("missed", "unknown", "unknown"));
    assert_eq!(w.provider_took().await, 0);
    may_be_charged(&w.pool, true).await;
    let once_more = async |n: usize| {
        let pay = json!({ "account_id": w.accounts[n], "amount_minor": 5_000, "how": "stored", "again": true });
        w.ask("POST", "/v1/payments", pay).await.status
    };
    assert_eq!((once_more(1).await, once_more(2).await), (StatusCode::CONFLICT, StatusCode::CONFLICT));

    // The question of the last one arrives between two rounds. That of the other never left.
    may_be_charged(&w.pool, false).await;
    let ask = asks.pop().unwrap();
    let said = provider::answer(&crate::common::program(&app).await.files, &HashMap::new(), &ask, &provider::Gate::open()).await.unwrap();
    payments::heard(&crate::common::program(&app).await, &payments::Heard { ask, said }).await.unwrap();
    for _ in 0..2 {
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        assert_eq!((w.last(1).await.1.as_str(), w.owes(1).await), ("missed", 5_000));
        assert_eq!((w.last(2).await.1.as_str(), w.owes(2).await), ("paid", 0));
        assert_eq!(w.provider_took().await, 5_000);
    }
    may_be_charged(&w.pool, true).await;
    assert_eq!(once_more(1).await, StatusCode::CREATED);
    assert_eq!((w.owes(1).await, w.provider_took().await), (0, 10_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_billed_charged_or_chased_who_may_not_be_charged(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    invoice(&w, 0, 5_000).await;
    may_be_charged(&w.pool, false).await;
    w.billed().await;
    harbor::billing::debts::installments(&crate::common::program(&app).await, w.club).await.unwrap();
    sqlx::query("UPDATE billing.club_settings SET grace_days = 0").execute(&w.pool).await.unwrap();
    harbor::billing::debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
    let r = w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored", "more_than_owed": true })).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(w.provider_took().await, 0);
    for nothing in [
        "SELECT count(*) FROM billing.payment WHERE club_id = $1",
        "SELECT count(*) FROM billing.debt_case WHERE club_id = $1",
        "SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND run_id IS NOT NULL",
        "SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.state <> 'held'",
    ] {
        assert_eq!(w.number(nothing).await, 0, "{nothing}");
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_heard_of_before_its_payments_is_matched_when_they_are(pool: PgPool) {
    let w = world(app(pool), &["silent", "silent"]).await;
    w.billed().await;
    let ids = [w.last(0).await.0, w.last(1).await.0];
    let line = |n: usize, gross_minor: i64| PayoutLine {
        what: None,
        line_ref: n.to_string(),
        kind: "payment".into(),
        provider_ref: Some(format!("demo_{}", ids[n].simple())),
        payment_ref: None,
        gross_minor,
        fee_minor: 0,
    };
    let lines = vec![line(0, PRICE), line(1, PRICE - 200)];
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 2 * PRICE - 200, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "payout").await, StatusCode::OK);
    let problems = async || -> Vec<(String, i64)> {
        let all = w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await;
        all["problems"].as_array().unwrap().iter().map(|p| (p["problem"].as_str().unwrap().into(), p["unmatched_minor"].as_i64().unwrap())).collect()
    };
    assert_eq!(problems().await.len(), 2);
    for (n, payment) in ids.into_iter().enumerate() {
        assert_eq!(w.notice(paid(payment, PRICE), &n.to_string()).await, StatusCode::OK);
    }
    assert_eq!(problems().await, [("amount".to_string(), -200)], "matched by itself, and the short one says by how much");
    assert_eq!(w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'clearing'").await, 0);
    // The line that is left can still be settled.
    let all = w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await;
    let path = format!("/v1/billing/payout-lines/{}/settle", id(&all["problems"][0]));
    w.done("POST", &path, json!({ "to": "differences", "note": "Asked the provider" })).await;
    assert_eq!(w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'unmatched'").await, 0);
    w.sound().await;
}

#[derive(Clone, Copy, PartialEq)]
enum Then {
    Arrives,
    Fails,
    Bounces,
    IsRefunded,
    RefundFails,
}

/// Each debit is on its way when the payout is read. Whether the payout or the notice comes first makes no difference.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_and_a_notice_match_in_either_order(pool: PgPool) {
    let w = world(app(pool), &["pending"; 10]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank'").execute(&w.pool).await.unwrap();
    w.billed().await;
    for (n, then) in [Then::Arrives, Then::Fails, Then::Bounces, Then::IsRefunded, Then::RefundFails].into_iter().enumerate() {
        let mut ends = Vec::new();
        for (n, payout_first) in [(2 * n, true), (2 * n + 1, false)] {
            let (payment, _, payment_ref) = w.last(n).await;
            let payment_ref = payment_ref.unwrap();
            let refund = Uuid::now_v7();
            let sums = async || {
                let of = |code: &'static str| {
                    sqlx::query_scalar::<_, i64>("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = $1")
                        .bind(code)
                        .fetch_one(&w.pool)
                };
                (of("clearing").await.unwrap(), of("unmatched").await.unwrap())
            };
            let before = sums().await;
            let says = async |about: About, name: &str| assert_eq!(w.notice(about, &format!("{name} {n}")).await, StatusCode::OK);
            let about_refund = |outcome| About::Refund { reference: Some(refund), provider_ref: format!("re_{n}"), outcome };
            if matches!(then, Then::IsRefunded | Then::RefundFails) {
                says(paid(payment, PRICE), "paid").await;
                sqlx::query("INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor) VALUES ($1, $2, $3, $4, 'USD', 'Moved away', false, 'sent', '{}')")
                    .bind(refund)
                    .bind(payment)
                    .bind(w.accounts[n])
                    .bind(PRICE)
                    .execute(&w.pool)
                    .await
                    .unwrap();
                says(about_refund(RefundOutcome::Accepted { provider_ref: format!("re_{n}") }), "accepted").await;
            }
            let line = |kind: &str, provider_ref: String, gross_minor| PayoutLine {
                what: None,
                line_ref: kind.into(),
                kind: kind.into(),
                provider_ref: Some(provider_ref),
                payment_ref: None,
                gross_minor,
                fee_minor: 0,
            };
            let mut lines = vec![line("payment", payment_ref.clone(), PRICE)];
            match then {
                Then::Bounces => lines.push(line("dispute", format!("dp_{}", payment.simple()), -PRICE)),
                Then::IsRefunded | Then::RefundFails => lines.push(line("refund", format!("re_{n}"), -PRICE)),
                Then::Arrives | Then::Fails => {}
            }
            let net_minor = lines.iter().map(|l| l.gross_minor).sum();
            let payout = About::Payouts(vec![Payout { provider_ref: format!("po_{n}"), arrived_on: month().0, net_minor, currency: "USD".into(), lines }]);
            let notices = async || match then {
                Then::Arrives => says(paid(payment, PRICE), "paid").await,
                Then::Fails => {
                    let outcome = Outcome::Declined { provider_ref: Some(payment_ref.clone()), code: "R01".into(), text: "Not enough money".into() };
                    says(About::Charge { reference: Some(payment), provider_ref: payment_ref.clone(), outcome }, "failed").await;
                }
                Then::Bounces => {
                    says(paid(payment, PRICE), "paid").await;
                    says(dispute(payment, PRICE, "lost"), "back").await;
                }
                Then::IsRefunded => says(about_refund(RefundOutcome::Done { provider_ref: format!("re_{n}") }), "done").await,
                Then::RefundFails => says(about_refund(RefundOutcome::Failed { provider_ref: None, why: "The account is closed.".into() }), "failed").await,
            };
            if payout_first {
                says(payout, "payout").await;
                notices().await;
            } else {
                notices().await;
                says(payout, "payout").await;
            }
            let open: Vec<String> = sqlx::query_scalar(
                "SELECT l.kind || ' ' || l.problem FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_ref = $1 AND l.problem IS NOT NULL AND l.settled_by IS NULL ORDER BY 1",
            )
            .bind(format!("po_{n}"))
            .fetch_all(&w.pool)
            .await
            .unwrap();
            // Money that never arrived at Harbor's side and is in the payout is a real difference.
            assert_eq!(open, if then == Then::Fails { vec!["payment not_paid_here"] } else { vec![] }, "{n}");
            let after = sums().await;
            ends.push((after.0 - before.0, after.1 - before.1));
        }
        assert_eq!(ends[0], ends[1], "{n}: the books are the same in either order");
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_regular_work_looks_again_and_leaves_what_a_person_settled(pool: PgPool) {
    let w = world(app(pool), &["pending", "pending"]).await;
    w.billed().await;
    let line = |provider_ref: String| PayoutLine {
        what: None,
        line_ref: provider_ref.clone(),
        kind: "payment".into(),
        provider_ref: Some(provider_ref),
        payment_ref: None,
        gross_minor: PRICE,
        fee_minor: 0,
    };
    let lines = vec![line(w.last(0).await.2.unwrap()), line(w.last(1).await.2.unwrap())];
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 2 * PRICE, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "payout").await, StatusCode::OK);
    let settled: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.payout_line WHERE payment_id = $1").bind(w.last(1).await.0).fetch_one(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/billing/payout-lines/{settled}/settle"), json!({ "to": "other_income", "note": "Asked the provider" })).await;
    assert_eq!(w.notice(paid(w.last(1).await.0, PRICE), "paid").await, StatusCode::OK);
    // Nobody was told of this one when it changed.
    sqlx::query("UPDATE billing.payment SET state = 'paid', taken_minor = $2 WHERE id = $1")
        .bind(w.last(0).await.0)
        .bind(PRICE)
        .execute(&w.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        matching::ask_payouts(&crate::common::program(&w.app).await, w.club).await.unwrap();
        let notes: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT l.settled_note FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_ref = 'po_1' ORDER BY l.id",
        )
        .fetch_all(&w.pool)
        .await
        .unwrap();
        assert_eq!(notes, [Some("Found later".to_string()), Some("Asked the provider".to_string())]);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_heard_of_before_a_refund_or_a_dispute_is_matched_when_they_are(pool: PgPool) {
    let w = world(app(pool), &["norefund", "good"]).await;
    w.billed().await;
    let ids = [w.last(0).await.0, w.last(1).await.0];
    w.done("POST", &format!("/v1/payments/{}/refunds", ids[0]), json!({ "reason": "Moved away" })).await;
    let refund: Uuid = sqlx::query_scalar("SELECT id FROM billing.refund").fetch_one(&w.pool).await.unwrap();
    let line = |kind: &str, provider_ref: String| PayoutLine {
        what: None,
        line_ref: kind.into(),
        kind: kind.into(),
        provider_ref: Some(provider_ref),
        payment_ref: None,
        gross_minor: -PRICE,
        fee_minor: 0,
    };
    let lines = vec![line("refund", "re_late".into()), line("dispute", format!("dp_{}", ids[1].simple()))];
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: -2 * PRICE, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "payout").await, StatusCode::OK);
    let open = async || w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await["problems"].as_array().unwrap().len();
    assert_eq!(open().await, 2);
    let done = About::Refund { reference: Some(refund), provider_ref: "re_late".into(), outcome: RefundOutcome::Done { provider_ref: "re_late".into() } };
    assert_eq!(w.notice(done, "refund").await, StatusCode::OK);
    assert_eq!(open().await, 1);
    assert_eq!(w.notice(dispute(ids[1], PRICE, "open"), "dispute").await, StatusCode::OK);
    assert_eq!(open().await, 0);
    assert_eq!(w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'unmatched'").await, 0);
}

/// Takes in two notices of which neither has seen the other: the first has done all its work and is not saved when the
/// second begins.
async fn at_once(w: &billing_help::World, name: &str, first: About, second: About) {
    let names = [format!("{name} first"), format!("{name} second")];
    let mut gate = w.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(1, 1)").execute(&mut *gate).await.unwrap();
    let waiting = async |n: i64| {
        let waits = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
        sqlx::query_scalar::<_, i64>(waits).fetch_one(&w.pool).await.unwrap() >= n
    };
    let begun = tokio::sync::Notify::new();
    let ended = std::sync::atomic::AtomicBool::new(false);
    let one = async { assert_eq!(w.notice(first, &names[0]).await, StatusCode::OK, "{name}") };
    let other = async {
        begun.notified().await;
        assert_eq!(w.notice(second, &names[1]).await, StatusCode::OK, "{name}");
        ended.store(true, std::sync::atomic::Ordering::SeqCst);
    };
    let open = async {
        for n in 0.. {
            if waiting(1).await {
                break;
            }
            assert!(n < 200, "{name}: the first never came to its end");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        begun.notify_one();
        for n in 0.. {
            if ended.load(std::sync::atomic::Ordering::SeqCst) || waiting(2).await {
                break;
            }
            assert!(n < 200, "{name}: the second neither ended nor waited");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        gate.commit().await.unwrap();
    };
    tokio::join!(one, other, open);
}

/// The first of the two stops before it is saved, until the test lets it go on.
async fn the_first_is_held(pool: &PgPool) {
    sqlx::raw_sql(
        "CREATE FUNCTION public.held() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(1, 1); RETURN NULL; END $$;
         CREATE TRIGGER held AFTER UPDATE ON billing.provider_notice FOR EACH ROW WHEN (NEW.notice_id LIKE '% first') EXECUTE FUNCTION public.held();
         CREATE CONSTRAINT TRIGGER held AFTER INSERT ON billing.payout DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
           WHEN (NEW.provider_ref LIKE '%, payout first') EXECUTE FUNCTION public.held()",
    )
    .execute(pool)
    .await
    .unwrap();
}

fn in_a_payout(name: &str, lines: &[(&str, String, i64)]) -> About {
    let line = |(kind, provider_ref, gross_minor): &(&str, String, i64)| PayoutLine {
        what: None,
        line_ref: format!("{kind} {provider_ref}"),
        kind: (*kind).into(),
        provider_ref: Some(provider_ref.clone()),
        payment_ref: None,
        gross_minor: *gross_minor,
        fee_minor: 0,
    };
    let net_minor = lines.iter().map(|l| l.2).sum();
    About::Payouts(vec![Payout {
        provider_ref: name.into(),
        arrived_on: month().0,
        net_minor,
        currency: "USD".into(),
        lines: lines.iter().map(line).collect(),
    }])
}

const NO_PLACE: &str = "SELECT o.provider_ref || ': ' || l.kind || ' ' || l.problem FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id
     JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1 AND l.problem IS NOT NULL ORDER BY 1";
const UNMATCHED: &str = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'unmatched'";

/// A payout and what it is made of arrive in the same moment. Whichever is saved first, each line has its place at once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_and_a_notice_in_the_same_moment_find_each_other(pool: PgPool) {
    let w = world(app(pool), &["silent", "silent", "silent", "silent", "norefund", "norefund", "good", "good"]).await;
    w.billed().await;
    the_first_is_held(&w.pool).await;
    for (kind, first) in [("taken", 0), ("not collected", 2), ("given back", 4), ("disputed", 6)] {
        for (n, payout_first) in [(first, true), (first + 1, false)] {
            let name = format!("{kind}, {}", if payout_first { "payout first" } else { "notice first" });
            let payment = w.last(n).await.0;
            let its = format!("demo_{}", payment.simple());
            if ["given back", "disputed"].contains(&kind) {
                // The payment itself was paid out some days before.
                let before = in_a_payout(&format!("{name}, before"), &[("payment", its.clone(), PRICE)]);
                assert_eq!(w.notice(before, &format!("{name}, before")).await, StatusCode::OK);
            }
            let (lines, notice) = match kind {
                "taken" => (vec![("payment", its, PRICE)], paid(payment, PRICE)),
                "not collected" => (vec![("payment", its.clone(), PRICE), ("dispute", format!("capture:{its}"), -PRICE)], paid(payment, PRICE)),
                "given back" => {
                    w.done("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Moved away" })).await;
                    let refund = sqlx::query_scalar("SELECT id FROM billing.refund WHERE payment_id = $1").bind(payment).fetch_one(&w.pool).await.unwrap();
                    let provider_ref = format!("re_{n}");
                    let outcome = RefundOutcome::Done { provider_ref: provider_ref.clone() };
                    (vec![("refund", provider_ref.clone(), -PRICE)], About::Refund { reference: Some(refund), provider_ref, outcome })
                }
                _ => (vec![("dispute", format!("dp_{}", payment.simple()), -PRICE)], dispute(payment, PRICE, "open")),
            };
            let payout = in_a_payout(&name, &lines);
            let (one, other) = if payout_first { (payout, notice) } else { (notice, payout) };
            at_once(&w, &name, one, other).await;
        }
    }
    assert_eq!(w.text(NO_PLACE).await, Vec::<String>::new());
    assert_eq!(w.number(UNMATCHED).await, 0);
    w.sound().await;
}

/// Whatever kept a line from its payment, the next regular work puts it right, once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_regular_work_finds_the_payment_a_line_has_missed(pool: PgPool) {
    let w = world(app(pool), &["silent"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    let its = format!("demo_{}", payment.simple());
    assert_eq!(w.notice(in_a_payout("po_1", &[("payment", its.clone(), PRICE)]), "payout").await, StatusCode::OK);
    // The notice cannot see the line.
    sqlx::query("UPDATE billing.payout_line SET provider_ref = 'away'").execute(&w.pool).await.unwrap();
    assert_eq!(w.notice(paid(payment, PRICE), "paid").await, StatusCode::OK);
    sqlx::query("UPDATE billing.payout_line SET provider_ref = $1").bind(&its).execute(&w.pool).await.unwrap();
    assert_eq!((w.text(NO_PLACE).await, w.number(UNMATCHED).await), (vec!["po_1: payment unknown".to_string()], -PRICE));
    for _ in 0..2 {
        assert!(harbor::billing::daily(&crate::common::program(&w.app).await).await.is_empty());
        assert_eq!((w.text(NO_PLACE).await, w.number(UNMATCHED).await), (Vec::<String>::new(), 0));
        assert_eq!(w.number("SELECT count(*) FROM billing.ledger_txn WHERE club_id = $1 AND kind = 'payout_line_found'").await, 1);
    }
    w.sound().await;
}

/// A dispute whose notice was lost still took money, and the payout names it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_that_only_a_payout_names_counts_like_its_notice(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.payment SET how = 'bank' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let ids = [w.last(0).await, w.last(1).await, w.last(2).await];
    let line = |n: usize| PayoutLine {
        what: None,
        line_ref: n.to_string(),
        kind: "dispute".into(),
        provider_ref: Some(format!("dp_{}", ids[n].0.simple())),
        payment_ref: ids[n].2.clone(),
        gross_minor: -PRICE,
        fee_minor: 1_500,
    };
    let payout = |name: &str, currency: &str, lines: Vec<PayoutLine>| {
        let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
        About::Payouts(vec![Payout { provider_ref: name.into(), arrived_on: month().0, net_minor, currency: currency.into(), lines }])
    };
    for copy in ["one", "two"] {
        assert_eq!(w.notice(payout("po_1", "USD", vec![line(0), line(1)]), copy).await, StatusCode::OK);
    }
    let states = "SELECT d.state FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1 ORDER BY 1";
    assert_eq!(w.text(states).await, ["lost", "open"], "a bank has the last word, and a card is held");
    let open = async || w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await["problems"].as_array().unwrap().len();
    assert_eq!(open().await, 0);
    let held = "SELECT coalesce(billing.why_not(m.account_id, m.id, 'run'), '') FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 ORDER BY 1";
    assert_eq!(w.text(held).await.iter().filter(|w| w.is_empty()).count(), 1, "only who disputed nothing is charged by itself");
    // Its notice comes after all.
    assert_eq!(w.notice(dispute(ids[0].0, PRICE, "open"), "late").await, StatusCode::OK);
    assert_eq!(w.text(states).await, ["lost", "open"]);

    // What was taken in another currency is left for a person.
    assert_eq!(w.notice(payout("po_2", "EUR", vec![line(2)]), "euro").await, StatusCode::OK);
    assert_eq!((w.text(states).await.len(), open().await), (2, 1));
    w.sound().await;
}

/// The payout itself says that a debit was not collected and that a refund came back. No notice says so, or it comes later.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_alone_tells_what_did_not_come(pool: PgPool) {
    for notice in ["none", "before", "after"] {
        let w = billing_help::club(app(pool.clone()), notice, &["good", "good"]).await;
        w.billed().await;
        let ids = [w.last(0).await, w.last(1).await];
        let refs = ids.clone().map(|i| i.2.unwrap());
        w.done("POST", &format!("/v1/payments/{}/refunds", ids[1].0), json!({ "reason": "Moved away" })).await;
        let (refund, refund_ref): (Uuid, String) =
            sqlx::query_as("SELECT id, provider_ref FROM billing.refund WHERE payment_id = $1").bind(ids[1].0).fetch_one(&w.pool).await.unwrap();
        let line = |line_ref: &str, kind: &str, provider_ref: &str, gross_minor| PayoutLine {
            what: None,
            line_ref: line_ref.into(),
            kind: kind.into(),
            provider_ref: Some(provider_ref.into()),
            payment_ref: None,
            gross_minor,
            fee_minor: 0,
        };
        let not_collected = format!("capture:{}", refs[0]);
        let lines = vec![
            line("1", "payment", &refs[0], PRICE),
            line("2", "dispute", &not_collected, -PRICE),
            line("3", "payment", &refs[1], PRICE),
            line("4", "refund", &refund_ref, -PRICE),
            line("5", "refund", &refund_ref, PRICE),
        ];
        let payout = Payout { provider_ref: format!("po_{notice}"), arrived_on: month().0, net_minor: PRICE, currency: "USD".into(), lines };
        let notices = async || {
            let not_come = About::Dispute {
                payment_ref: refs[0].clone(),
                provider_ref: not_collected.clone(),
                amount_minor: PRICE,
                state: "open".into(),
                reason: None,
                code: Some("capture_failed".into()),
                answer_by: None,
            };
            assert_eq!(w.notice(not_come, "not come").await, StatusCode::OK);
            let outcome = RefundOutcome::Failed { provider_ref: None, why: "The card is closed.".into() };
            let came_back = About::Refund { reference: Some(refund), provider_ref: refund_ref.clone(), outcome };
            assert_eq!(w.notice(came_back, "came back").await, StatusCode::OK);
        };
        if notice == "before" {
            notices().await;
        }
        assert_eq!(w.notice(About::Payouts(vec![payout]), "payout").await, StatusCode::OK);
        if notice == "after" {
            notices().await;
        }
        for _ in 0..2 {
            let disputes: Vec<(String, i64)> =
                sqlx::query_as("SELECT d.state, d.counted_minor FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1")
                    .bind(w.club)
                    .fetch_all(&w.pool)
                    .await
                    .unwrap();
            assert_eq!(disputes, [("open".to_string(), PRICE)], "{notice}");
            assert_eq!(
                w.text("SELECT r.state FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1").await,
                ["failed"],
                "{notice}"
            );
            let all = w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await;
            assert_eq!(all["problems"], json!([]), "{notice}");
            assert_eq!(w.credit(1).await, PRICE, "{notice}: the club holds the money of the refund again");
            matching::ask_payouts(&crate::common::program(&w.app).await, w.club).await.unwrap();
        }
        w.sound().await;
    }
}

/// Money the provider paid out, took back, and got after all. The payout is the only word of all three.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_comes_after_all_counts_once(pool: PgPool) {
    for meanwhile in ["nothing", "cash", "owed", "owed and cash", "owed and charged"] {
        let w = billing_help::club(app(pool.clone()), &meanwhile.replace(' ', "-"), &["good"]).await;
        w.billed().await;
        let (payment, _, payment_ref) = w.last(0).await;
        let payment_ref = payment_ref.unwrap();
        let line = |kind: &str, provider_ref: String, gross_minor| PayoutLine {
            what: None,
            line_ref: kind.into(),
            kind: kind.into(),
            provider_ref: Some(provider_ref),
            payment_ref: None,
            gross_minor,
            fee_minor: 0,
        };
        let settled = |n: u8, provider_ref: &str| Payout {
            provider_ref: format!("po_{n}"),
            arrived_on: month().0,
            net_minor: PRICE,
            currency: "USD".into(),
            lines: vec![line("payment", provider_ref.into(), PRICE)],
        };
        let reversed = Payout {
            net_minor: -PRICE,
            provider_ref: "po_2".into(),
            lines: vec![line("dispute", format!("capture:{payment_ref}"), -PRICE)],
            ..settled(2, &payment_ref)
        };
        let reads =
            async |payouts: Vec<Payout>| assert_eq!(w.notice(About::Payouts(payouts), &Uuid::now_v7().to_string()).await, StatusCode::OK, "{meanwhile}");
        let look = async || w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap_or_default().to_string();
        reads(vec![settled(1, &payment_ref)]).await;
        reads(vec![reversed.clone()]).await;
        // The same reports once more change nothing.
        reads(vec![settled(1, &payment_ref), reversed]).await;
        let words = look().await;
        assert!(words.contains("missing since") && words.contains("can still arrive") && words.contains("pay twice"), "{meanwhile}: {words}");
        assert_eq!(w.ask("POST", &format!("/v1/payments/{payment}/looked"), json!({})).await.status, StatusCode::CONFLICT, "{meanwhile}");
        let took = w.provider_took().await;
        for _ in 0..2 {
            payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
            debts::daily(&crate::common::program(&w.app).await, w.club).await.unwrap();
        }
        let stored = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored", "more_than_owed": true, "again": true });
        let no = w.ask("POST", "/v1/payments", stored).await;
        assert_eq!(no.status, StatusCode::CONFLICT, "{meanwhile}: somebody decides first");
        assert!(no.body.to_string().contains("missing at the provider"), "{meanwhile}: {}", no.body);
        assert_eq!((w.provider_took().await, w.owes(0).await), (took, 0), "{meanwhile}");

        let decide = format!("/v1/billing/failures/{payment}");
        if meanwhile.starts_with("owed") {
            w.done("POST", &decide, json!({ "action": "not_collected", "reason": "The payer will bring cash" })).await;
            assert_eq!(w.owes(0).await, PRICE, "{meanwhile}");
            let kept = "SELECT after ->> 'reason' FROM platform.audit_log WHERE action = 'payment_failure.decided' AND subject_id = $1";
            assert_eq!(sqlx::query_scalar::<_, String>(kept).bind(payment).fetch_one(&w.pool).await.unwrap(), "The payer will bring cash", "{meanwhile}");
        }
        let mut other = None;
        if meanwhile.ends_with("cash") {
            let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "more_than_owed": true, "again": true });
            other = Some(id(&w.done("POST", "/v1/payments", cash).await));
        }
        if meanwhile.ends_with("charged") {
            let stored = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored" });
            other = Some(id(&w.done("POST", "/v1/payments", stored).await));
        }
        let took = w.provider_took().await;
        reads(vec![settled(3, &payment_ref)]).await;
        reads(vec![settled(3, &payment_ref)]).await;

        let twice = other.is_some();
        assert_eq!((w.owes(0).await, w.credit(0).await), (0, if twice { PRICE } else { 0 }), "{meanwhile}");
        let words = look().await;
        assert!(!words.contains("missing"), "{meanwhile}: {words}");
        assert_eq!(words.contains("came twice"), twice, "{meanwhile}: {words}");
        if let Some(other) = &other {
            assert!(words.contains(other) && words.contains(&payment.to_string()), "{meanwhile}: {words}");
        }
        let books = async |clearing: i64, placed: &[&str]| {
            assert_eq!((w.owes(0).await, w.credit(0).await), (0, if twice { PRICE } else { 0 }), "{meanwhile}");
            assert_eq!(w.provider_took().await, took, "{meanwhile}");
            let refunds = "SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1";
            assert_eq!(w.number(refunds).await, 0, "{meanwhile}: nothing goes back by itself");
            assert_eq!(w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await["problems"], json!([]), "{meanwhile}");
            let left = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'clearing'";
            assert_eq!(w.number(left).await, clearing, "{meanwhile}");
            let lines = "SELECT l.payment_id::text FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
                         WHERE v.club_id = $1 AND l.kind = 'payment' ORDER BY o.provider_ref";
            assert_eq!(w.text(lines).await, placed, "{meanwhile}");
        };
        let first = payment.to_string();
        if meanwhile.ends_with("charged") {
            // The second charge is at the provider until a payout brings it.
            books(PRICE, &[&first, &first]).await;
            let (second, _, second_ref) = w.last(0).await;
            assert_eq!(Some(second.to_string()), other, "{meanwhile}");
            reads(vec![settled(4, &second_ref.unwrap())]).await;
            books(0, &[&first, &first, &second.to_string()]).await;
            assert_eq!(look().await, words, "{meanwhile}");
        } else {
            books(0, &[&first, &first]).await;
        }
        w.sound().await;
    }
}
