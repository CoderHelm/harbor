//! A payment is found by whatever somebody has in hand, and only where they may look.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, month, world};
use common::{Browser, app};
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;

/// The payments a search finds, by their ids, page by page.
async fn found(w: &World, search: &str) -> Vec<String> {
    let (mut ids, mut after, mut total) = (Vec::new(), String::new(), 0);
    loop {
        let page = w.get(&format!("/v1/payments/page?limit=2&search={}{after}", search.replace(' ', "%20").replace('$', "%24"))).await;
        ids.extend(page["rows"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()));
        total = total.max(page["total"].as_i64().unwrap());
        match page["next"].as_str() {
            Some(next) => after = format!("&after={next}"),
            None => break,
        }
    }
    assert_eq!(ids.len() as i64, total, "{search}: the count is the one of the rows");
    ids
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_found_by_whatever_somebody_has(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", ""]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.payment_method SET label = 'Visa ending 3270' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let check = json!({ "account_id": w.accounts[3], "amount_minor": 4_200, "how": "check", "reference": "Check 1187" });
    let check = w.done("POST", "/v1/payments", check).await["id"].as_str().unwrap().to_string();
    let (first, second) = (w.last(0).await, w.last(1).await);
    let id = second.0.to_string();

    assert_eq!(found(&w, "").await.len(), 4);
    assert_eq!(found(&w, "129.00").await.len(), 3);
    assert_eq!(found(&w, "$129 3270").await, std::slice::from_ref(&id));
    assert_eq!(found(&w, "3270").await, std::slice::from_ref(&id));
    assert_eq!(found(&w, "ada1").await.len(), 0, "a word with digits is no name");
    assert_eq!(found(&w, "moss").await.len(), 4);
    assert_eq!(found(&w, "42").await, std::slice::from_ref(&check));
    assert_eq!(found(&w, second.2.as_deref().unwrap()).await, std::slice::from_ref(&id));
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT platform.today($1)").bind(w.club).fetch_one(&w.pool).await.unwrap();
    assert_eq!(found(&w, &today.format("%-d %b 3270").to_string()).await, std::slice::from_ref(&id));
    assert_eq!(found(&w, &format!("{} 129.00", today.pred_opt().unwrap())).await.len(), 0);

    let number = w.get(&format!("/v1/payments/{id}")).await["paid"][0]["number"].as_str().unwrap().to_string();
    assert_eq!(found(&w, &number).await, std::slice::from_ref(&id));
    let line = PayoutLine { line_ref: "1".into(), kind: "payment".into(), provider_ref: first.2, payment_ref: None, gross_minor: 12_900, fee_minor: 0 };
    let payout = Payout { provider_ref: "po_77".into(), arrived_on: month().0, net_minor: 12_900, currency: "USD".into(), lines: vec![line] };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, StatusCode::OK);
    assert_eq!(found(&w, "po_77").await, [first.0.to_string()]);

    let by: Value = w.get("/v1/payments/page?search=129.00&way=check").await;
    assert_eq!((&by["total"], &by["understood"][0]["taken_for"][0]), (&json!(0), &json!("amount")));
    assert_eq!(w.get("/v1/payments/page?way=check").await["total"], 1);
    assert_eq!(w.get("/v1/payments/page?state=declined").await["total"], 0);
    for bad in ["search=%21%21", "state=x", "way=x", "after=x", "scope=club:x", "search=1%202%203%204%205%206%207"] {
        assert_eq!(w.desk.get(&format!("/v1/payments/page?{bad}")).await.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_finds_a_payment_of_another_club(pool: PgPool) {
    let here = world(app(pool), &["good"]).await;
    let there = billing_help::club(here.app.clone(), "North", &["good"]).await;
    here.billed().await;
    there.billed().await;
    Browser::staff(&here.app, "ada@example.com", &[]).await;
    let clerk = Browser::staff(&here.app, "grace@example.com", &[("Finance", Some(vec![here.club]))]).await;
    let theirs = there.last(0).await;
    for search in ["129.00".to_string(), "4242".into(), "moss".into(), theirs.2.unwrap()] {
        let page = clerk.get(&format!("/v1/payments/page?search={search}")).await.body;
        assert!(page["rows"].as_array().unwrap().iter().all(|p| p["club_id"] == json!(here.club)), "{search}: {page}");
        assert_eq!(page["total"], page["rows"].as_array().unwrap().len());
    }
    assert_eq!(clerk.get(&format!("/v1/payments/page?scope=club:{}", there.club)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
}
