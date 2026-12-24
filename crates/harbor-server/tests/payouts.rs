//! Every payout opens to the payments it is made of, and they come to its sum.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, club, month, world};
use chrono::Days;
use common::{Browser, app};
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;

fn line(n: &str, kind: &str, provider_ref: Option<String>, gross_minor: i64, fee_minor: i64) -> PayoutLine {
    PayoutLine { line_ref: n.into(), kind: kind.into(), provider_ref, payment_ref: None, gross_minor, fee_minor }
}

async fn paid_out(w: &World, name: &str, day: u64, lines: Vec<PayoutLine>) {
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
    let payout = Payout { provider_ref: name.into(), arrived_on: month().0 + Days::new(day), net_minor, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), name).await, StatusCode::OK);
}

fn sum(rows: &Value, field: &str) -> i64 {
    rows.as_array().unwrap().iter().map(|r| r[field].as_i64().unwrap_or(0)).sum()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_is_the_sum_of_its_lines(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good", "good"]).await;
    let other = club(app.clone(), "b", &["good"]).await;
    w.billed().await;
    other.billed().await;
    let mut lines = Vec::new();
    for n in 0..3 {
        lines.push(line(&n.to_string(), "payment", w.last(n).await.2, 12_900, 345));
    }
    lines.push(line("fee", "fee", None, -100, 0));
    lines.push(line("who", "payment", Some("demo_nobody".into()), 700, 0));
    paid_out(&w, "po_1", 1, lines).await;
    paid_out(&w, "po_2", 2, vec![line("1", "payment", Some("demo_other".into()), 500, 0)]).await;
    paid_out(&other, "po_3", 3, vec![line("1", "payment", other.last(0).await.2, 12_900, 345)]).await;

    let all = w.get("/v1/money/payouts?limit=2").await;
    assert_eq!((&all["total"], all["rows"].as_array().unwrap().len(), &all["rows"][0]["provider_ref"]), (&json!(3), 2, &json!("po_3")));
    let rest = w.get(&format!("/v1/money/payouts?limit=2&after={}", all["next"].as_str().unwrap())).await;
    assert_eq!(all["sums"][0]["net_minor"].as_i64().unwrap(), sum(&all["rows"], "net_minor") + sum(&rest["rows"], "net_minor"));
    let first = &rest["rows"][0];
    assert_eq!((&first["payments"], &first["lines"], &first["problems"]), (&json!(4), &json!(5), &json!(1)));
    let number = |field: &str| first[field].as_i64().unwrap();
    assert_eq!(number("gross_minor") - number("fee_minor"), number("net_minor"));
    assert_eq!(w.get(&format!("/v1/money/payouts?problems=true&scope=club:{}", w.club)).await["total"], 2);
    assert_eq!(w.get(&format!("/v1/money/payouts?from={}", month().0 + Days::new(3))).await["total"], 1);

    let path = format!("/v1/money/payouts/{}", first["id"].as_str().unwrap());
    let parts = w.get(&path).await["made_of"].clone();
    let kinds: Vec<(&str, i64)> = parts.as_array().unwrap().iter().map(|p| (p["kind"].as_str().unwrap(), p["net_minor"].as_i64().unwrap())).collect();
    assert_eq!(kinds, [("payment", 3 * (12_900 - 345)), ("fee", -100), ("not_matched", 700)]);
    let fees: Vec<Option<i64>> = parts.as_array().unwrap().iter().map(|p| p["fee_minor"].as_i64()).collect();
    assert_eq!(fees, [Some(3 * 345), None, None], "a fee nobody named is not a fee of nothing");
    assert_eq!((sum(&parts, "net_minor"), sum(&parts, "lines")), (number("net_minor"), number("lines")));
    let (mut net, mut seen, mut unnamed, mut after) = (0, 0, false, String::new());
    loop {
        let page = w.get(&format!("{path}?limit=2{after}")).await;
        net += sum(&page["rows"], "gross_minor") - sum(&page["rows"], "fee_minor");
        unnamed |= page["rows"].as_array().unwrap().iter().any(|r| r["gross_minor"] == 700 && r["fee_minor"].is_null());
        seen += page["rows"].as_array().unwrap().len() as i64;
        for row in page["rows"].as_array().unwrap().iter().filter(|r| r["payment_id"].is_string()) {
            assert!(row["invoice"].is_string() && row["payer"].is_string(), "from the payout to the bill: {row}");
        }
        match page["next"].as_str() {
            Some(next) => after = format!("&after={next}"),
            None => break,
        }
    }
    assert!(unnamed, "a fee nobody named is not shown as nothing");
    assert_eq!((net, json!(seen)), (number("net_minor"), first["lines"].clone()));

    Browser::staff(&app, "ada@example.com", &[]).await;
    let clerk = Browser::staff(&app, "grace@example.com", &[("Finance", Some(vec![other.club]))]).await;
    assert_eq!(clerk.get("/v1/money/payouts").await.body["total"], 1);
    assert_eq!(clerk.get(&path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(clerk.get(&format!("/v1/money/payouts?scope=club:{}", w.club)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
}
