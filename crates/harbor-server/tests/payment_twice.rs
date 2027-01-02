//! The same money is never taken twice and never given back twice: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::time::Duration;

use adyen_help::{ACCOUNT, files, item, moved};
use axum::http::StatusCode;
use billing_help::{World, away_after_the_answer, back_again, paid, world};
use common::app;
use harbor::billing::provider::{About, Answer, Ask, Charge, Gate, Outcome, RefundOutcome, What, answer};
use harbor::billing::{debts, payments, runs};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn id(v: &Value) -> Uuid {
    v["id"].as_str().unwrap().parse().unwrap()
}

async fn invoice(w: &World, amount: i64) -> Uuid {
    id(&w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": amount }] })).await)
}

async fn charge(w: &World, amount: i64) -> Uuid {
    id(&w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": "stored" })).await)
}

async fn refund(w: &World, payment: Uuid, amount: Option<i64>) -> StatusCode {
    w.ask("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "amount_minor": amount, "reason": "Moved away" })).await.status
}

async fn credited(w: &World, invoice: Uuid, amount: i64) {
    w.done("POST", &format!("/v1/invoices/{invoice}/credit"), json!({ "amount_minor": amount, "reason": "Closed pool" })).await;
}

/// The last refund comes back from the provider.
async fn comes_back(w: &World, name: &str) {
    let refund: Uuid = sqlx::query_scalar("SELECT id FROM billing.refund ORDER BY id DESC LIMIT 1").fetch_one(&w.pool).await.unwrap();
    let outcome = RefundOutcome::Failed { provider_ref: None, why: "The card is closed.".into() };
    assert_eq!(w.notice(About::Refund { reference: Some(refund), provider_ref: format!("back_{name}"), outcome }, name).await, StatusCode::OK);
}

async fn tries(w: &World) -> i64 {
    w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await
}

async fn stand(w: &World) -> (i64, i64) {
    (w.owes(0).await, w.credit(0).await)
}

/// Lets days go by for every open debt.
async fn pass(w: &World, days: i32) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    debts::daily(&crate::common::program(&w.app).await, w.club).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_uses_the_credit_a_credit_note_gave(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let bill = invoice(&w, 10_000).await;
    // Two payments for one invoice, so that neither counts the credit of the other.
    let (first, second) = (charge(&w, 6_000).await, charge(&w, 4_000).await);
    credited(&w, bill, 10_000).await;
    assert_eq!(stand(&w).await, (0, 10_000));
    assert_eq!(refund(&w, first, Some(2_000)).await, StatusCode::CREATED);
    assert_eq!(stand(&w).await, (0, 8_000));
    assert_eq!(refund(&w, first, None).await, StatusCode::CREATED);
    assert_eq!(stand(&w).await, (0, 4_000));
    assert_eq!(refund(&w, second, None).await, StatusCode::CREATED);
    assert_eq!((stand(&w).await, w.provider_took().await), ((0, 0), 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_is_not_credited_twice_whatever_the_size_of_the_refund(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let bill = invoice(&w, 10_000).await;
    let payment = charge(&w, 10_000).await;
    credited(&w, bill, 3_000).await;
    let off = "SELECT coalesce(sum(total_minor), 0)::bigint FROM billing.invoice WHERE credits_id IS NOT NULL AND club_id = $1";
    // The credit is larger than the first refund, and smaller than the second.
    assert_eq!(refund(&w, payment, Some(2_000)).await, StatusCode::CREATED);
    assert_eq!((stand(&w).await, w.number(off).await), ((0, 1_000), 3_000));
    assert_eq!(refund(&w, payment, Some(5_000)).await, StatusCode::CREATED);
    assert_eq!((stand(&w).await, w.number(off).await), ((0, 0), 7_000));
    // The second one comes back, and goes out again.
    comes_back(&w, "back").await;
    assert_eq!((stand(&w).await, w.number(off).await), ((0, 5_000), 7_000));
    assert_eq!(refund(&w, payment, Some(5_000)).await, StatusCode::CREATED);
    assert_eq!((stand(&w).await, w.number(off).await), ((0, 0), 7_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_that_was_spent_is_owed_again_when_the_money_goes_back_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let bill = invoice(&w, 10_000).await;
    let payment = charge(&w, 10_000).await;
    credited(&w, bill, 10_000).await;
    invoice(&w, 4_000).await;
    assert_eq!(stand(&w).await, (0, 6_000), "the credit paid the next bill");
    assert_eq!(refund(&w, payment, None).await, StatusCode::CREATED);
    assert_eq!(stand(&w).await, (4_000, 0));
    assert!(w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap().contains("owe it again"));
    w.sound().await;

    let lines: Vec<(String, String, i64, String)> = sqlx::query_as(
        "SELECT action, actor ->> 'kind', (after ->> 'amount_minor')::bigint, after ->> 'currency' FROM platform.audit_log
         WHERE subject_id = $1 AND action IN ('payment.paid', 'payment.refunded') ORDER BY occurred_at, id",
    )
    .bind(payment)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    let said = |action: &str, who: &str| (action.to_string(), who.to_string(), 10_000, "USD".to_string());
    assert_eq!(lines, [said("payment.paid", "provider"), said("payment.refunded", "staff")], "the provider is never a person, and a person is named");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_came_back_and_goes_out_again_leaves_no_credit(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 5_000).await;
    let payment = charge(&w, 5_000).await;
    for n in ["one", "two"] {
        assert_eq!(refund(&w, payment, None).await, StatusCode::CREATED);
        assert_eq!(stand(&w).await, (0, 0), "{n}");
        comes_back(&w, n).await;
        assert_eq!(stand(&w).await, (0, 5_000), "{n}");
    }
    assert_eq!(refund(&w, payment, None).await, StatusCode::CREATED);
    assert_eq!(stand(&w).await, (0, 0));
    w.sound().await;
}

#[tokio::test]
async fn a_question_that_is_refused_never_says_that_nothing_was_taken() {
    let folder = tempfile::tempdir().unwrap();
    let files = harbor::files::Files::Folder(folder.path().into());
    let old = Charge {
        reference: Uuid::now_v7(),
        token: "pm_1".into(),
        payer: None,
        amount_minor: 100,
        currency: "USD".into(),
        kind: "card".into(),
        asked_at: chrono::Utc::now() - chrono::TimeDelta::days(2),
        scheduled: true,
    };
    let new = Charge { asked_at: chrono::Utc::now(), ..old.clone() };
    for provider in ["stripe", "adyen"] {
        for (what, unknown) in [(What::ChargeState(new.clone()), true), (What::Charge(old.clone()), true), (What::Charge(new.clone()), false)] {
            let ask =
                Ask { id: Uuid::now_v7(), provider_account: Uuid::now_v7(), provider: provider.into(), key_name: "missing".into(), settings: json!({}), what };
            let said = answer(&files, &HashMap::new(), &ask, &Gate::open()).await.unwrap();
            assert_eq!(matches!(said, Answer::Unknown { .. }), unknown, "{provider}");
            assert_eq!(matches!(said, Answer::Refused { .. }), !unknown, "{provider}");
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_was_given_up_and_went_out_counts(pool: PgPool) {
    let w = world(app(pool), &["norefund"]).await;
    invoice(&w, 5_000).await;
    let payment = charge(&w, 5_000).await;
    assert_eq!(refund(&w, payment, None).await, StatusCode::CREATED);
    let one: Uuid = sqlx::query_scalar("SELECT id FROM billing.refund WHERE state = 'failed'").fetch_one(&w.pool).await.unwrap();
    for n in ["1", "2"] {
        let out = About::Refund { reference: Some(one), provider_ref: "re_1".into(), outcome: RefundOutcome::Done { provider_ref: "re_1".into() } };
        assert_eq!(w.notice(out, n).await, StatusCode::OK);
    }
    let now = w.get(&format!("/v1/payments/{payment}")).await;
    assert_eq!((now["refunded_minor"].as_i64(), now["refunds"][0]["state"].as_str()), (Some(5_000), Some("done")));
    assert!(now["look"].as_str().unwrap().contains("went out after all"));
    assert_eq!(
        w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'clearing'").await,
        0,
        "it left once"
    );
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_is_not_taken_beside_a_card_payment_without_an_answer(pool: PgPool) {
    let w = world(app(pool), &["lost"]).await;
    invoice(&w, 5_000).await;
    let card = charge(&w, 5_000).await;
    assert_eq!(w.last(0).await.1, "unknown");
    let cash = |even: bool| json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "cash", "even_if_open": even });
    let no = w.ask("POST", "/v1/payments", cash(false)).await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.body.to_string().contains("no final answer"), "{}", no.body);
    assert_eq!(w.ask("POST", "/v1/payments", cash(true)).await.status, StatusCode::CREATED);

    // The card payment was saved and never asked for. It would work now, but nothing is owed any more.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET state = 'sent' WHERE id = $1").bind(card).execute(&w.pool).await.unwrap();
    payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
    assert_eq!((w.provider_took().await, stand(&w).await), (0, (0, 0)));
    assert_eq!(w.get(&format!("/v1/payments/{card}")).await["state"], "missed");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn more_than_is_owed_is_only_taken_when_that_is_meant(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 5_000).await;
    for how in ["stored", "cash"] {
        let ask = |more: bool, amount: i64| json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": how, "more_than_owed": more, "again": true });
        let no = w.ask("POST", "/v1/payments", ask(false, 5_001)).await;
        assert_eq!(no.status, StatusCode::UNPROCESSABLE_ENTITY, "{how}");
        assert!(no.body.to_string().contains("50.00 USD"), "{}", no.body);
        assert_eq!(w.ask("POST", "/v1/payments", ask(false, 5_000)).await.status, StatusCode::CREATED, "{how}");
        assert_eq!(w.ask("POST", "/v1/payments", ask(false, 1)).await.status, StatusCode::UNPROCESSABLE_ENTITY, "{how}");
        assert_eq!(w.ask("POST", "/v1/payments", ask(true, 5_000)).await.status, StatusCode::CREATED, "{how}");
        // The credit pays the next bill, and the one after it is open again.
        invoice(&w, 5_000).await;
        assert_eq!(stand(&w).await, (0, 0), "{how}");
        invoice(&w, 5_000).await;
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_pays_by_invoice_now_is_not_charged_for_an_old_debt(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    assert_eq!(tries(&w).await, 1);
    sqlx::query("UPDATE billing.account SET collect = 'invoice'").execute(&w.pool).await.unwrap();
    pass(&w, 3).await;
    pass(&w, 7).await;
    assert_eq!(tries(&w).await, 1);
    // Staff can still charge the card when the payer asks for it.
    charge(&w, PRICE).await;
    assert_eq!(tries(&w).await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn account_credit_is_used_before_a_card_is_charged(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 5_000).await;
    let payment = charge(&w, 5_000).await;
    assert_eq!(refund(&w, payment, None).await, StatusCode::CREATED);
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_declined'").execute(&w.pool).await.unwrap();
    w.billed().await;
    assert_eq!(stand(&w).await, (PRICE, 0));
    comes_back(&w, "back").await;
    assert_eq!(stand(&w).await, (PRICE, 5_000), "they owe and have credit at once");
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good_again'").execute(&w.pool).await.unwrap();
    pass(&w, 3).await;
    assert_eq!(w.number("SELECT amount_minor FROM billing.payment WHERE club_id = $1 ORDER BY id DESC LIMIT 1").await, PRICE - 5_000);
    assert_eq!(stand(&w).await, (0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_that_is_cancelled_is_not_paid(pool: PgPool) {
    for order in ["paid first", "cancelled first"] {
        let name = order.split(' ').next().unwrap();
        let w = billing_help::club(app(pool.clone()), name, &["silent"]).await;
        w.billed().await;
        let payment = w.last(0).await.0;
        let provider_ref = format!("demo_{}", payment.simple());
        // Only the provider's own reference is in this one.
        let cancelled = About::Charge {
            reference: None,
            provider_ref: provider_ref.clone(),
            outcome: Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: "cancelled".into(), text: "Stopped at the desk".into() },
        };
        let cancelled_by_name = About::Charge {
            reference: Some(payment),
            provider_ref: "other".into(),
            outcome: match &cancelled {
                About::Charge { outcome, .. } => outcome.clone(),
                _ => unreachable!(),
            },
        };
        let mut notices = vec![paid(payment, PRICE), if order == "paid first" { cancelled } else { cancelled_by_name }];
        if order == "cancelled first" {
            notices.reverse();
        }
        for (n, about) in notices.into_iter().enumerate() {
            assert_eq!(w.notice(about, &format!("{order} {n}")).await, StatusCode::OK);
        }
        assert_eq!(stand(&w).await, (PRICE, 0), "{order}");
        assert_eq!(
            w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'clearing'").await,
            0,
            "{order}"
        );
        let failures = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
        assert_eq!(failures.as_array().unwrap().len(), 1, "{order}: a person is told");
        pass(&w, 3).await;
        assert_eq!(tries(&w).await, 1, "{order}: nothing is charged by itself");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_records_become_one_while_money_moves(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let people: Vec<Uuid> =
        sqlx::query_scalar("SELECT person_id FROM billing.account ORDER BY array_position($1, id)").bind(&w.accounts).fetch_all(&w.pool).await.unwrap();
    let editor = common::with_person(&w.app, &["people.read", "people.write"]).await;
    let both = editor.get(&format!("/v1/people/{}/merge/{}", people[0], people[1])).await.body;
    let body = json!({ "other_id": people[1], "other_version": both["other"]["version"], "reason": "Same birth date and address" });
    let path = format!("/v1/people/{}/merge", people[0]);

    // Somebody bills the second account, and has to look at the person before they are done.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[1]).execute(&mut *tx).await.unwrap();
    let merge = billing_help::send(&editor, "POST", &path, body, both["keep"]["version"].as_i64());
    let work = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        sqlx::query("SET LOCAL lock_timeout = '2s'").execute(&mut *tx).await.unwrap();
        sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR KEY SHARE").bind(people[1]).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    let (merged, ()) = tokio::join!(merge, work);
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_used_of_a_gift_card_is_not_given_back(pool: PgPool) {
    let w = world(app(pool), &["good", ""]).await;
    let card = w.done("POST", "/v1/billing/gift-cards", json!({ "account_id": w.accounts[0], "amount_minor": 10_000, "how": "bill" })).await;
    let payment = charge(&w, 10_000).await;
    let path = format!("/v1/billing/accounts/{}/gift-card", w.accounts[1]);
    let part = |amount: i64| json!({ "code": card["code"], "amount_minor": amount, "more_than_owed": true });
    w.done("POST", &path, part(4_000)).await;
    assert_eq!(refund(&w, payment, Some(10_000)).await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refund(&w, payment, Some(1_000)).await, StatusCode::CREATED);
    // What is left on it still works.
    w.done("POST", &path, part(2_000)).await;
    assert_eq!(refund(&w, payment, None).await, StatusCode::CREATED);
    assert_eq!(w.number("SELECT sum(amount_minor)::bigint FROM billing.refund WHERE state = 'done' AND $1::uuid IS NOT NULL").await, 4_000);
    assert_eq!(w.ask("POST", &path, part(1)).await.status, StatusCode::CONFLICT);
    assert_eq!(refund(&w, payment, None).await, StatusCode::CONFLICT);
    assert_eq!(w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'gift_cards'").await, 0);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_showed_no_way_to_pay_looks_for_none(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    // The first membership names a card of somebody else.
    sqlx::query("UPDATE memberships.membership SET payment_method_id = (SELECT id FROM billing.payment_method WHERE account_id = $2) WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(w.accounts[1])
        .execute(&w.pool)
        .await
        .unwrap();
    let run = w.looked(false).await;
    let how = "SELECT i.how FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 ORDER BY i.how";
    assert_eq!(w.text(how).await, ["card", "none"]);
    w.say_start(run).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    assert_eq!((tries(&w).await, w.owes(0).await, w.owes(1).await), (1, PRICE, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_lets_one_charge_through_when_two_come_at_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let method: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method").fetch_one(&w.pool).await.unwrap();
    // Neither holds the account first. One is with the stored card and one at a card reader.
    let insert = |method: Option<Uuid>| {
        sqlx::query(
            "INSERT INTO billing.payment (id, club_id, account_id, method_id, how, amount_minor, currency, state, cause, actor) VALUES ($1, $2, $3, $4, 'card', 100, 'USD', 'sent', 'desk', '{}')",
        )
        .bind(Uuid::now_v7())
        .bind(w.club)
        .bind(w.accounts[0])
        .bind(method)
    };
    let mut first = w.pool.begin().await.unwrap();
    let mut second = w.pool.begin().await.unwrap();
    assert_eq!(insert(Some(method)).execute(&mut *first).await.unwrap().rows_affected(), 1);
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        first.commit().await.unwrap();
    };
    let (late, ()) = tokio::join!(insert(None).execute(&mut *second), commit);
    assert_eq!(late.unwrap().rows_affected(), 0);
    second.commit().await.unwrap();
    assert_eq!(tries(&w).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_finds_its_payer_at_every_club_of_the_merchant_account(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    let other = billing_help::club(m.app.clone(), "b", &["good", "good"]).await;
    m.fake.switch_on(&m.pool, other.club, ACCOUNT, &["bank"]).await;
    sqlx::query(
        "UPDATE billing.payment_method SET provider = 'adyen', payer_ref = CASE WHEN account_id = $1 THEN 'FAR1' ELSE 'SHOP2' END WHERE account_id = ANY($2)",
    )
    .bind(other.accounts[0])
    .bind(&other.accounts)
    .execute(&m.pool)
    .await
    .unwrap();
    let from = |payer: &str| json!({ "additionalData": { "shopperReference": payer, "shopperInteraction": "ContAuth" } });
    // All of them arrive at the address of the first club.
    let items = [
        item("AUTHORISATION", "FAR", "", "old-1", 700, true, from("FAR1")),
        item("AUTHORISATION", "TWO", "", "old-2", 800, true, from("SHOP2")),
        item("AUTHORISATION", "NONE", "", "old-3", 900, true, from("SOMEBODY")),
    ];
    assert_eq!(m.notice(&items).await, StatusCode::OK);
    let far: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.old_payment WHERE payment_ref = 'FAR'").fetch_one(&m.pool).await.unwrap();
    assert_eq!(far, other.accounts[0]);
    let listed = m.get("/v1/billing/notices").await;
    let mut listed: Vec<(&str, &str)> = listed.as_array().unwrap().iter().map(|n| (n["provider_ref"].as_str().unwrap(), n["why"].as_str().unwrap())).collect();
    listed.sort_unstable();
    assert_eq!(listed, [("NONE", "not_ours"), ("TWO", "several")]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_with_two_ways_to_pay_is_told_what_all_bills_come_to(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    // The membership is paid with a card that is not the usual one.
    let other: Uuid = sqlx::query_scalar(
        "INSERT INTO billing.payment_method (id, account_id, kind, provider, token_ref, label, is_default) VALUES (gen_random_uuid(), $1, 'card', 'demo', 'tok_good_other', 'Visa ending 1111', false) RETURNING id",
    )
    .bind(w.accounts[0])
    .fetch_one(&w.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE memberships.membership SET payment_method_id = $1").bind(other).execute(&w.pool).await.unwrap();
    let person: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let desk = common::with_person(&w.app, &["people.read", "memberships.read", "billing.read"]).await;
    let told = desk.get(&format!("/v1/people/{person}/memberships")).await.body[0]["outlook"]["next_payment"]["amount_minor"].as_i64();
    w.billed().await;
    let took: i64 = w.number("SELECT sum(amount_minor)::bigint FROM billing.payment WHERE club_id = $1 AND state = 'paid'").await;
    assert_eq!((told, took), (Some(PRICE), PRICE));
    let with: Vec<Uuid> = sqlx::query_scalar("SELECT method_id FROM billing.payment").fetch_all(&w.pool).await.unwrap();
    assert_eq!(with, [other]);
    w.sound().await;
}

/// Whatever somebody pays a bill with, one that is paid takes nothing more, although the next bill is open.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_way_to_pay_a_bill_takes_it_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (locker, half) = (invoice(&w, 5_000).await, invoice(&w, 6_000).await);
    invoice(&w, PRICE).await;
    let pay = |how: &str, bill: Uuid, amount: i64| json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": how, "invoice_id": bill });
    w.done("POST", "/v1/payments", pay("stored", locker, 5_000)).await;
    w.done("POST", "/v1/payments", pay("cash", half, 2_000)).await;
    let (owed, taken) = (w.owes(0).await, w.provider_took().await);
    assert_eq!((owed, taken), (PRICE + 4_000, 5_000));

    let key = common::with_key(&w.app, &["billing.read", "billing.write"]).await;
    // A key charges no card at all, so it is only asked for what was paid elsewhere.
    for (who, by, ways) in [("a person", &w.desk, &["stored", "cash", "check", "wire"][..]), ("a key", &key, &["cash", "check", "wire"])] {
        for how in ways {
            let paid = billing_help::send(by, "POST", "/v1/payments", pay(how, locker, 5_000), None).await;
            assert_eq!(paid.status, StatusCode::CONFLICT, "{who}, {how}: {}", paid.body);
            let more = billing_help::send(by, "POST", "/v1/payments", pay(how, half, 6_000), None).await;
            assert_eq!((more.status, more.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("amount_minor")), "{who}, {how}: {}", more.body);
        }
    }
    // Money that came by itself cannot be refused, but whoever says what it was for is told.
    let today = harbor::billing::settings::today("America/New_York");
    let came = json!({ "club_id": w.club, "kind": "wire", "amount_minor": 5_000, "received_on": today, "payment_ids": [] });
    let deposit = id(&w.done("POST", "/v1/billing/deposits", came).await);
    let path = format!("/v1/billing/deposits/{deposit}/match");
    let of_bill = w.ask("POST", &path, json!({ "account_id": w.accounts[0], "invoice_id": locker })).await;
    assert_eq!(of_bill.status, StatusCode::CONFLICT, "{}", of_bill.body);
    assert_eq!((w.owes(0).await, w.provider_took().await), (owed, taken));
    w.done("POST", &path, json!({ "account_id": w.accounts[0] })).await;
    assert_eq!(w.owes(0).await, owed - 5_000);

    // Credit pays what is owed and no more, and the part of a plan that was paid at the desk is not charged on its day.
    let plan = invoice(&w, 9_000).await;
    let parts = json!({ "parts": [{ "due_on": today, "amount_minor": 4_000 }, { "due_on": today + chrono::Days::new(60), "amount_minor": 5_000 }] });
    w.done("POST", &format!("/v1/invoices/{plan}/installments"), parts).await;
    w.done("POST", "/v1/payments", pay("cash", plan, 4_000)).await;
    let before = tries(&w).await;
    debts::installments(&crate::common::program(&w.app).await, w.club).await.unwrap();
    assert_eq!((tries(&w).await, w.credit(0).await), (before, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_leaves_late_is_not_sent_for_a_bill_paid_meanwhile(pool: PgPool) {
    let w = world(app(pool), &["lost"]).await;
    let locker = invoice(&w, 5_000).await;
    let pay = |how: &str| json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": how, "invoice_id": locker, "even_if_open": true });
    let card = id(&w.done("POST", "/v1/payments", pay("stored")).await);
    w.done("POST", "/v1/payments", pay("cash")).await;
    invoice(&w, PRICE).await;
    // The card would work now, and the charge was saved and never sent.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET state = 'sent' WHERE id = $1").bind(card).execute(&w.pool).await.unwrap();
    for _ in 0..2 {
        payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
        assert_eq!((w.provider_took().await, w.owes(0).await), (0, PRICE));
        assert_eq!(w.get(&format!("/v1/payments/{card}")).await["state"], "missed");
        // The charge, the look for it, and the charge that did not leave any more.
        let asked: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.provider_ask WHERE subject_id = $1").bind(card).fetch_one(&w.pool).await.unwrap();
        assert_eq!(asked, 3);
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn pressed_twice_without_a_bill_the_second_is_told_first(pool: PgPool) {
    let w = world(app(pool), &["good", "declined"]).await;
    invoice(&w, 5_000).await;
    let pay = |more: Value| {
        let mut body = json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored", "owed_minor": 5_000 });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let first = id(&w.done("POST", "/v1/payments", pay(json!({}))).await);
    // The month is billed just then, so the second would take a part of that.
    invoice(&w, PRICE).await;
    let late = w.ask("POST", "/v1/payments", pay(json!({}))).await;
    assert_eq!(late.status, StatusCode::CONFLICT, "{}", late.body);
    assert!(late.body.to_string().contains("129.00 USD now"), "{}", late.body);
    for how in ["stored", "cash"] {
        let blind = w.ask("POST", "/v1/payments", pay(json!({ "owed_minor": null, "how": how }))).await;
        assert_eq!((blind.status, blind.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("again")), "{how}: {}", blind.body);
        let told = blind.body["detail"].as_str().unwrap();
        assert!(told.starts_with("50.00 USD was taken from them at ") && told.contains(" by ") && told.ends_with("Nothing was taken now."), "{told}");
    }
    assert_eq!((w.owes(0).await, w.provider_took().await), (PRICE, 5_000));
    w.done("POST", "/v1/payments", pay(json!({ "owed_minor": PRICE, "again": true }))).await;
    assert_eq!((w.owes(0).await, w.provider_took().await), (PRICE - 5_000, 10_000));
    // One that was given back can be taken again.
    assert_eq!(refund(&w, first, None).await, StatusCode::CREATED);

    // The same amount of a gift card, twice.
    let card = w.done("POST", "/v1/billing/gift-cards", json!({ "account_id": w.accounts[0], "amount_minor": 9_000, "how": "cash" })).await;
    let path = format!("/v1/billing/accounts/{}/gift-card", w.accounts[0]);
    let part = |again: bool| json!({ "code": card["code"], "amount_minor": 1_000, "again": again });
    w.done("POST", &path, part(false)).await;
    assert_eq!(w.ask("POST", &path, part(false)).await.body["field"], "again");
    w.done("POST", &path, part(true)).await;
    w.sound().await;

    // The button of a debt charges what is due. A moment after a payment that is something new.
    w.billed().await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good_too' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let debt: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.debt_case WHERE account_id = $1 AND state = 'open'").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap();
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[1], "amount_minor": 2_900, "how": "cash" })).await;
    let told = w.ask("POST", &format!("/v1/billing/debts/{debt}/charge"), json!({})).await;
    assert_eq!((told.status, w.owes(1).await), (StatusCode::CONFLICT, 10_000), "{}", told.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_sales_of_one_price_with_a_bill_each_are_not_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    for how in ["stored", "stored", "cash", "cash"] {
        let towel = invoice(&w, 5_000).await;
        w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": how, "invoice_id": towel })).await;
    }
    assert_eq!((w.owes(0).await, w.credit(0).await, w.provider_took().await), (0, 0, 10_000));
    w.sound().await;
}

/// A part of a bill fits it twice, so the amount alone does not stop the second one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_of_a_bill_pressed_twice_is_asked_about(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let mut owed = 0;
    for how in ["stored", "cash", "check", "wire"] {
        let (bill, amount) = (invoice(&w, 20_000).await, 5_000);
        owed += 20_000;
        let pay = |more: Value| {
            let mut body = json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": how, "invoice_id": bill });
            body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            body
        };
        w.done("POST", "/v1/payments", pay(json!({}))).await;
        owed -= amount;
        let told = w.ask("POST", "/v1/payments", pay(json!({}))).await;
        assert_eq!((told.status, told.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("again")), "{how}: {}", told.body);
        assert!(told.body["detail"].as_str().unwrap().ends_with("Nothing was taken now."), "{}", told.body);
        // What they saw is compared when it is sent, also by whoever means it once more.
        let late = w.ask("POST", "/v1/payments", pay(json!({ "owed_minor": owed + amount, "again": true }))).await;
        assert_eq!(late.status, StatusCode::CONFLICT, "{how}: {}", late.body);
        assert_eq!(w.owes(0).await, owed, "{how}");
        w.done("POST", "/v1/payments", pay(json!({ "owed_minor": owed, "again": true }))).await;
        owed -= amount;
        assert_eq!(w.owes(0).await, owed, "{how}");
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_without_a_bill_counts_and_one_for_another_bill_does_not(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (one, other) = (invoice(&w, 20_000).await, invoice(&w, 20_000).await);
    let pay = |bill: Option<Uuid>, amount: i64| json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": "cash", "invoice_id": bill });
    w.done("POST", "/v1/payments", pay(Some(one), 3_000)).await;
    w.done("POST", "/v1/payments", pay(Some(other), 3_000)).await;
    w.done("POST", "/v1/payments", pay(None, 4_000)).await;
    let told = w.ask("POST", "/v1/payments", pay(Some(other), 4_000)).await;
    assert_eq!((told.status, told.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("again")), "{}", told.body);
    assert_eq!(w.owes(0).await, 30_000);
    // Later it is a payment like any other.
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 minutes', settled_at = settled_at - interval '11 minutes'")
        .execute(&w.pool)
        .await
        .unwrap();
    w.done("POST", "/v1/payments", pay(Some(other), 4_000)).await;
    assert_eq!(w.owes(0).await, 26_000);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_who_take_a_part_of_one_bill_at_the_same_moment_take_it_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    for (how, left) in [("cash", 15_000), ("stored", 30_000)] {
        let bill = invoice(&w, 20_000).await;
        let pay = || json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": how, "invoice_id": bill });
        let (one, other) = tokio::join!(w.ask("POST", "/v1/payments", pay()), w.ask("POST", "/v1/payments", pay()));
        let (took, told) = if one.status == StatusCode::CREATED { (one, other) } else { (other, one) };
        assert_eq!(took.status, StatusCode::CREATED, "{how}: {}", took.body);
        // A card that has no answer yet is the other reason.
        assert!(told.body["field"] == "again" || (how == "stored" && told.status == StatusCode::CONFLICT), "{how}: {} {}", told.status, told.body);
        assert_eq!(w.owes(0).await, left, "{how}");
    }
    w.sound().await;
}

/// Two screens show the same, and both people say that they mean it once more.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_screens_that_both_mean_it_take_it_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 20_000).await;
    charge(&w, 5_000).await;
    let pay = || json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored", "owed_minor": 15_000, "again": true });
    let (one, other) = tokio::join!(w.ask("POST", "/v1/payments", pay()), w.ask("POST", "/v1/payments", pay()));
    let (took, told) = if one.status == StatusCode::CREATED { (one, other) } else { (other, one) };
    assert_eq!((took.status, told.status), (StatusCode::CREATED, StatusCode::CONFLICT), "{}", told.body);
    // While the first has no answer yet, what is owed has not changed and that is the reason.
    let why = told.body["detail"].as_str().unwrap();
    assert!(why.contains("still on its way") || (why.contains("100.00 USD now") && why.contains("150.00 USD when")), "{why}");
    let late = w.ask("POST", "/v1/payments", pay()).await;
    let why = late.body["detail"].as_str().unwrap();
    assert_eq!(late.status, StatusCode::CONFLICT);
    assert!(why.contains("100.00 USD now") && why.contains("150.00 USD when"), "{why}");
    assert_eq!((w.owes(0).await, w.provider_took().await, tries(&w).await), (10_000, 10_000, 2));
    w.sound().await;
}

/// From here on this table cannot be written, as when the database stops in that moment.
async fn cannot_write(pool: &PgPool, table: &str) {
    let sql = format!(
        "CREATE OR REPLACE FUNCTION public.cannot() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'not now'; END $$;
         CREATE TRIGGER cannot BEFORE UPDATE ON {table} FOR EACH ROW EXECUTE FUNCTION public.cannot()"
    );
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

async fn can_write(pool: &PgPool, table: &str) {
    sqlx::raw_sql(AssertSqlSafe(format!("DROP TRIGGER cannot ON {table}"))).execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_could_not_be_written_down_is_never_called_nothing(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    invoice(&w, 5_000).await;
    let pay = json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored" });
    cannot_write(&w.pool, "billing.payment").await;
    let said = w.ask("POST", "/v1/payments", pay.clone()).await;
    assert_eq!((said.status, said.body["state"].as_str()), (StatusCode::CREATED, Some("sent")), "{}", said.body);
    assert_eq!(w.provider_took().await, 5_000);
    // Pressed again, and then a night in which it still cannot be written.
    assert_eq!(w.ask("POST", "/v1/payments", pay.clone()).await.status, StatusCode::CONFLICT);
    assert!(payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.is_err());
    assert_eq!((tries(&w).await, w.provider_took().await, w.owes(0).await), (1, 5_000, 5_000));
    can_write(&w.pool, "billing.payment").await;
    for _ in 0..2 {
        payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
    }
    assert_eq!((tries(&w).await, w.provider_took().await, w.owes(0).await, w.credit(0).await), (1, 5_000, 0, 0));

    let payment = id(&said.body);
    let back = json!({ "amount_minor": 2_000, "reason": "Moved away" });
    let path = format!("/v1/payments/{payment}/refunds");
    cannot_write(&w.pool, "billing.refund").await;
    let said = w.ask("POST", &path, back).await;
    assert_eq!((said.status, said.body["refunds"][0]["state"].as_str()), (StatusCode::CREATED, Some("sent")), "{}", said.body);
    assert_eq!(refund(&w, payment, Some(3_001)).await, StatusCode::UNPROCESSABLE_ENTITY, "what is on its way back is not left to give");
    can_write(&w.pool, "billing.refund").await;
    for _ in 0..2 {
        payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
    }
    let refunds: Vec<(String, i64)> = sqlx::query_as("SELECT state, amount_minor FROM billing.refund").fetch_all(&w.pool).await.unwrap();
    assert_eq!(refunds, [("done".to_string(), 2_000)]);
    w.sound().await;
}

/// The settings of a club get another shape, as an update can give them, while connections are open that have read them.
async fn new_shape(pool: &PgPool, column: &str) {
    let sql = format!("ALTER TABLE billing.club_settings ALTER COLUMN {column} TYPE varchar(500)");
    sqlx::query(AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_of_the_database_under_a_server_at_work_costs_nobody_a_charge(pool: PgPool) {
    let own = harbor::db::options(3).connect_with(pool.connect_options().as_ref().clone()).await.unwrap();
    let w = world(app(own.clone()), &["good"]).await;
    invoice(&w, 9_000).await;
    charge(&w, 1_000).await;
    // Before anything is asked, the request is done again.
    new_shape(&pool, "invoice_note").await;
    charge(&w, 3_000).await;
    assert_eq!((w.provider_took().await, w.owes(0).await), (4_000, 5_000));
    // Between asking and writing the answer down.
    let mut tx = own.begin().await.unwrap();
    let payer = harbor::billing::invoices::hold(&mut tx, w.accounts[0]).await.unwrap();
    let actor = common::actor();
    let want = payments::Want { amount: 5_000, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor };
    let payments::Began::Asked(_, ask) = payments::begin_charge(&w.app, &mut tx, &payer, want).await.unwrap() else { panic!("nothing is in the way") };
    tx.commit().await.unwrap();
    new_shape(&pool, "address").await;
    payments::send(&crate::common::program(&w.app).await, *ask).await.unwrap();
    assert_eq!((w.provider_took().await, w.owes(0).await, tries(&w).await), (9_000, 0, 3));
    w.sound().await;
}

/// Two members with a debt, whose cards work again.
async fn in_debt(pool: PgPool) -> (World, Vec<String>) {
    let w = world(app(pool), &["declined", "declined"]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good_' || id").execute(&w.pool).await.unwrap();
    let debts: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.debt_case WHERE state = 'open' ORDER BY array_position($1::uuid[], account_id)")
        .bind(&w.accounts)
        .fetch_all(&w.pool)
        .await
        .unwrap();
    let buttons = debts.iter().map(|d| format!("/v1/billing/debts/{d}/charge")).collect();
    (w, buttons)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_button_of_a_debt_never_calls_a_charge_nothing(pool: PgPool) {
    let (w, buttons) = in_debt(pool).await;
    // The answer cannot be written down.
    cannot_write(&w.pool, "billing.payment").await;
    let said = w.ask("POST", &buttons[0], json!({})).await;
    assert!(said.status == StatusCode::OK && said.body["debt"].is_object(), "{} {}", said.status, said.body);
    assert_eq!(w.ask("POST", &buttons[0], json!({})).await.status, StatusCode::CONFLICT);
    can_write(&w.pool, "billing.payment").await;
    payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
    assert_eq!((w.owes(0).await, w.credit(0).await, w.provider_took().await), (0, 0, PRICE));
    // It is written down, and only the last look at the debt fails.
    away_after_the_answer(&w.pool, "debt_case").await;
    let said = w.ask("POST", &buttons[1], json!({})).await;
    back_again(&w.pool, "debt_case").await;
    assert!(said.status == StatusCode::OK && said.body["debt"].is_object(), "{} {}", said.status, said.body);
    assert!(!w.ask("POST", &buttons[1], json!({})).await.status.is_success());
    assert_eq!((w.owes(1).await, w.credit(1).await, w.provider_took().await), (0, 0, 2 * PRICE));
    w.sound().await;
}
