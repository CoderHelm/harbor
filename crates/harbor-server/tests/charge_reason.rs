//! Why somebody was charged: one sentence, and causes that come to the difference.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, membership, month, world};
use chrono::Months;
use common::app;
use serde_json::{Value, json};
use sqlx::PgPool;

/// Bills a month from the preview to the end.
async fn bill(w: &World, month: chrono::NaiveDate) {
    let run = w.looked_at(month, false).await;
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&w.app, run, None).await.unwrap());
}

async fn why(w: &World, n: usize) -> Value {
    let why = w.get(&format!("/v1/payments/{}/why", w.last(n).await.0)).await;
    if let Some(before) = why["before"].as_object() {
        let causes: i64 = before["causes"].as_array().unwrap().iter().map(|c| c["amount_minor"].as_i64().unwrap()).sum();
        assert_eq!(causes, before["difference_minor"].as_i64().unwrap(), "{why}");
        assert_eq!(why["billed_minor"].as_i64().unwrap() - before["billed_minor"].as_i64().unwrap(), causes, "{why}");
        assert!(!before["causes"].as_array().unwrap().iter().any(|c| c["kind"] == "other"), "{why}");
    }
    let last = harbor::billing::reason::last_charge(&mut w.pool.acquire().await.unwrap(), w.accounts[n]).await.unwrap().unwrap();
    assert_eq!(json!(last.sentence), why["sentence"], "the desk says the same");
    why
}

fn says(why: &Value, what: &str) {
    assert!(why["sentence"].as_str().unwrap().contains(what), "{} does not say {what}", why["sentence"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_says_what_is_different_from_the_month_before(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    let (first, last) = month();
    let next = first + Months::new(1);
    bill(&w, first).await;
    let was = why(&w, 0).await;
    assert_eq!((&was["billed_minor"], &was["before"]), (&json!(12_900), &Value::Null), "Harbor billed nothing before");
    says(&was, "$129.00 was paid by Visa ending 4242 on ");
    says(&was, &format!("for {}.", first.format("%B %Y")));

    for (n, price) in [(0, 13_900), (1, 11_900)] {
        sqlx::query("INSERT INTO memberships.brought_price (id, membership_id, starts_on, amount_minor) VALUES (gen_random_uuid(), $1, $2, $3)")
            .bind(membership(&w, n).await)
            .bind(next)
            .bind(price)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[2]), json!({ "amount_minor": 2_000, "reason": "Closed pool" })).await;
    bill(&w, next).await;

    let more = why(&w, 0).await;
    says(&more, &format!("$10.00 more than in {}: One Club, higher price.", last.format("%B")));
    assert_eq!(more["before"]["causes"][0]["kind"], "price");
    says(&why(&w, 1).await, &format!("$10.00 less than in {}: One Club, lower price.", last.format("%B")));
    let credit = why(&w, 2).await;
    assert_eq!((&credit["amount_minor"], &credit["billed_minor"]), (&json!(10_900), &json!(12_900)));
    says(&credit, "The bill came to $129.00.");
    says(&credit, &format!("The same as in {}.", last.format("%B")));
    says(&why(&w, 3).await, &format!("The same as in {}.", last.format("%B")));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn tax_that_changed_is_a_cause_of_its_own(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (first, _) = month();
    bill(&w, first).await;
    let next = first + Months::new(1);
    w.set(json!({ "tax_category": { "code": "dues", "name": "Dues" } })).await;
    w.set(json!({ "tax_rate": { "category": "dues", "name": "State", "rate_ppm": 100_000, "starts_on": next } })).await;
    let map = "INSERT INTO billing.accounting_map (club_id, plan_id, ledger_code, tax_category) SELECT $1, id, 'income', 'dues' FROM catalog.plan
        ON CONFLICT (club_id, plan_id) DO UPDATE SET tax_category = 'dues'";
    sqlx::query(map).bind(w.club).execute(&w.pool).await.unwrap();
    bill(&w, next).await;
    let more = why(&w, 0).await;
    assert_eq!(more["before"]["causes"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["tax"]);
    says(&more, "$12.90 more than in ");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_and_a_declined_charge_say_what_they_were(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    let lines = json!([{ "description": "Locker", "amount_minor": 5_000 }, { "description": "Towel", "amount_minor": 500 }]);
    let bill = w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": lines })).await;
    w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_500, "how": "stored", "invoice_id": bill["id"] })).await;
    let why = why(&w, 0).await;
    assert_eq!((&why["state"], &why["what"], &why["before"]), (&json!("declined"), &json!("Locker and 1 more"), &Value::Null));
    says(&why, "$55.00 was asked for on ");
    says(&why, "declined by Visa ending 4242, for Locker and 1 more.");
}
