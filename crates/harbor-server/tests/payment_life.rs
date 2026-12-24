//! The life of one payment: every step with its record, and every missing step by its name.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, dispute, month, world};
use common::app;
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn life(w: &World, id: Uuid) -> Value {
    let life = w.get(&format!("/v1/payments/{id}/life")).await;
    let books: i64 = life["books"].as_array().unwrap().iter().map(|l| l["amount_minor"].as_i64().unwrap()).sum();
    assert_eq!(books, 0, "its entries are even: {life}");
    let at: Vec<&str> = life["steps"].as_array().unwrap().iter().map(|s| s["at"].as_str().unwrap()).collect();
    assert!(at.is_sorted(), "in the order of time: {at:?}");
    assert!(!life.to_string().contains("tok_"), "what a card is charged with stays inside");
    life
}

fn all<'a>(life: &'a Value, list: &str, field: &str) -> Vec<&'a str> {
    life[list].as_array().unwrap().iter().filter_map(|x| x[field].as_str()).collect()
}

fn states(life: &Value) -> Vec<&str> {
    life["steps"].as_array().unwrap().iter().filter(|s| s["kind"] == "state").map(|s| s["what"].as_str().unwrap()).collect()
}

fn step<'a>(life: &'a Value, kind: &str) -> &'a Value {
    life["steps"].as_array().unwrap().iter().find(|s| s["kind"] == kind).unwrap_or_else(|| panic!("no {kind} in {life}"))
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_traced_from_its_price_to_the_payout(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let run = w.billed().await;
    let (id, _, provider_ref) = w.last(0).await;

    let first = life(&w, id).await;
    let bill = &first["bills"][0];
    assert_eq!((&first["run"]["id"], &bill["paid_minor"], &bill["total_minor"]), (&json!(run), &json!(12_900), &json!(12_900)));
    let line = &bill["lines"][0];
    assert_eq!((&line["net_minor"], &line["price"]["amount_minor"]), (&json!(12_900), &json!(12_900)));
    assert!(line["membership_id"].is_string() && line["price"]["reason"].is_string(), "{line}");
    assert_eq!(states(&first), ["sent", "paid"]);
    let question = step(&first, "question");
    assert_eq!((&question["what"], &question["answer"]), (&json!("charge"), &json!("paid")));
    assert_eq!(all(&first, "missing", "what"), ["payout", "fee"]);

    let line = PayoutLine { line_ref: "1".into(), kind: "payment".into(), provider_ref, payment_ref: None, gross_minor: 12_900, fee_minor: 345 };
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 12_555, currency: "USD".into(), lines: vec![line] };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, StatusCode::OK);
    let sent = life(&w, id).await;
    let payout = &sent["payouts"][0];
    assert_eq!((&payout["reference"], &payout["fee_minor"], &payout["total_minor"]), (&json!("po_1"), &json!(345), &json!(12_555)));
    assert_eq!(all(&sent, "missing", "what"), ["bank_day"]);

    w.done("POST", &format!("/v1/payments/{id}/refunds"), json!({ "amount_minor": 2_900, "reason": "Closed pool" })).await;
    let refunded = life(&w, id).await;
    let refund = step(&refunded, "refund");
    assert_eq!((&refund["amount_minor"], &refund["answer"], &refund["text"]), (&json!(2_900), &json!("done"), &json!("Closed pool")));
    assert_eq!(refunded["bills"][0]["paid_minor"], 10_000);

    assert_eq!(w.notice(dispute(id, 10_000, "open"), "2").await, StatusCode::OK);
    assert_eq!(w.notice(dispute(id, 10_000, "lost"), "3").await, StatusCode::OK);
    let lost = life(&w, id).await;
    assert_eq!((&step(&lost, "dispute")["answer"], &lost["bills"][0]["paid_minor"]), (&json!("lost"), &json!(0)));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_declined_payment_and_the_one_that_paid_lead_to_each_other(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    let declined = w.last(0).await.0;
    let invoice = life(&w, declined).await["bills"][0]["invoice_id"].clone();
    let body = json!({ "account_id": w.accounts[0], "amount_minor": 12_900, "how": "cash", "invoice_id": invoice });
    let paid: Uuid = w.done("POST", "/v1/payments", body).await["id"].as_str().unwrap().parse().unwrap();

    let first = life(&w, declined).await;
    assert_eq!((states(&first), &first["bills"][0]["paid_minor"]), (vec!["sent", "declined"], &json!(0)));
    assert_eq!(all(&first, "tries", "payment_id"), [paid.to_string()]);
    let failure = step(&first, "failure");
    assert!(failure["to_say"].is_string(), "{failure}");
    assert!(all(&first, "missing", "what").is_empty(), "nothing is to come for a declined payment");

    let second = life(&w, paid).await;
    assert_eq!((all(&second, "tries", "payment_id"), all(&second, "tries", "state")), (vec![declined.to_string().as_str()], vec!["declined"]));
    assert_eq!((&second["bills"][0]["invoice_id"], &second["bills"][0]["paid_minor"]), (&invoice, &json!(12_900)));
    assert!(second["asked_by"].is_string());
    assert_eq!(all(&second, "missing", "what"), ["deposit"]);
    let deposit = json!({ "club_id": w.club, "kind": "cash", "amount_minor": 12_900, "received_on": month().0, "payment_ids": [paid] });
    w.done("POST", "/v1/billing/deposits", deposit).await;
    let banked = life(&w, paid).await;
    assert_eq!((&banked["payouts"][0]["total_minor"], all(&banked, "missing", "what").len()), (&json!(12_900), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_not_written_down_is_named(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let body = json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored" });
    let id: Uuid = w.done("POST", "/v1/payments", body).await["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(all(&life(&w, id).await, "missing", "what"), ["bill", "payout", "fee"]);
    for sql in [
        "ALTER TABLE billing.payment_said DISABLE TRIGGER USER",
        "UPDATE billing.payment_said SET seen = false WHERE state = 'paid'",
        "ALTER TABLE billing.payment_said ENABLE TRIGGER USER",
    ] {
        sqlx::query(sql).execute(&w.pool).await.unwrap();
    }
    assert_eq!(all(&life(&w, id).await, "missing", "what"), ["bill", "payout", "fee", "earlier_states"]);
    sqlx::query("UPDATE billing.payment SET cause = 'history' WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
    assert_eq!(all(&life(&w, id).await, "missing", "what"), ["other_system"]);
}
