//! Adyen's report of disputes says what its notices say, and each dispute counts once whichever is read first.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use adyen_help::{ACCOUNT, Mover, files, item, moved};
use axum::http::StatusCode;
use common::app;
use serde_json::{Value, json};
use sqlx::PgPool;

const PRICE: i64 = 12_900;
const DISPUTES: &str = "SELECT provider_ref || ' ' || state FROM billing.dispute ORDER BY 1";
const LEFT_OUT: &str = "SELECT notice_id FROM billing.provider_notice WHERE outcome = 'left_out' ORDER BY 1";

/// Harbor collects here, and charged both members.
async fn charged(pool: PgPool, mute: bool) -> Mover {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let run = m.looked().await;
    m.act(&m.boss, run, json!({ "action": "approve" })).await;
    m.act(&m.desk, run, json!({ "action": "start", "first": 9 })).await;
    m.fake.books.lock().unwrap().mute = mute;
    m.bill(run).await;
    m.fake.books.lock().unwrap().mute = false;
    m
}

/// The report of a day, with the notice that it is ready.
async fn reported(m: &Mover, day: &str, rows: &[(&str, &str, &str)]) -> StatusCode {
    let mut csv = String::from(
        "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Record Date,Dispute Currency,Dispute Amount,Record Type,Dispute PSP Reference,Dispute Reason,CB Reason Code,NoF Reason Code,Payment Currency\n",
    );
    for (payment, record, dispute) in rows {
        csv += &format!("Tidewater,{ACCOUNT},{payment},,visa,2030-05-06 04:00:00,USD,129.00,{record},{dispute},\"Not recognized, says the bank\",10.4,,USD\n");
    }
    m.fake.books.lock().unwrap().report = csv;
    let name = format!("dispute_report_{day}.csv");
    let url = format!("{}/reports/download/MerchantAccount/{ACCOUNT}/{name}", m.fake.host);
    m.notice(&[item("REPORT_AVAILABLE", &name, "", "", 0, true, json!({ "reason": url }))]).await
}

async fn shown(m: &Mover) -> Value {
    m.get(&m.at("billing")).await["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "adyen").unwrap().clone()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_no_notice_said_is_found_in_the_report(pool: PgPool) {
    let m = charged(pool, false).await;
    let t = m.fake.taken();
    assert!(shown(&m).await["looked_at"].is_null());
    // One was told already, one is about a payment the old system took, and one about nothing Harbor keeps.
    assert_eq!(m.notice(&[item("CHARGEBACK", "DIS1", &t[0].psp, &t[0].reference, PRICE, true, json!({}))]).await, StatusCode::OK);
    let rows = [
        (t[0].psp.as_str(), "Chargeback", "DIS1"),
        (t[1].psp.as_str(), "NotificationOfFraud", "NOF1"),
        (t[1].psp.as_str(), "Chargeback", "DIS2"),
        (t[1].psp.as_str(), "InformationSupplied", "DIS2"),
        ("OLD1", "Chargeback", "DIS3"),
        ("WHO", "Chargeback", "DIS4"),
    ];
    for day in ["2030_05_06", "2030_05_07"] {
        assert_eq!(reported(&m, day, &rows).await, StatusCode::OK);
    }
    assert_eq!(m.notice(&[item("CHARGEBACK", "DIS2", &t[1].psp, &t[1].reference, PRICE, true, json!({}))]).await, StatusCode::OK);
    assert_eq!(m.texts(DISPUTES).await, ["DIS1 open", "DIS2 open", "DIS3 open"]);
    assert_eq!(m.texts(LEFT_OUT).await, ["CHARGEBACK:DIS4:true"]);
    assert_eq!(m.number("SELECT count(*) FROM billing.provider_notice WHERE notice_id = 'NOTIFICATION_OF_FRAUD:NOF1:true' AND outcome = 'taken'").await, 1);
    assert_eq!(
        m.texts("SELECT notice_id FROM billing.provider_notice WHERE outcome = 'answered' AND payment_id IS NOT NULL").await,
        ["INFORMATION_SUPPLIED:DIS2:true"]
    );
    let p = shown(&m).await;
    assert!(p["looked_at"].is_string());
    assert_eq!((&p["found"], &p["left_out"]), (&json!(4), &json!(1)));
    assert_eq!(m.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line").await, 0);

    assert_eq!(reported(&m, "2030_05_08", &[(&t[0].psp, "ChargebackReversed", "DIS1"), (&t[1].psp, "PreArbitrationLost", "DIS2")]).await, StatusCode::OK);
    assert_eq!(m.texts(DISPUTES).await, ["DIS1 won", "DIS2 lost", "DIS3 open"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_left_out_counts_once_its_payment_is_known(pool: PgPool) {
    let m = charged(pool, true).await;
    assert_eq!(m.number("SELECT count(*) FROM billing.payment WHERE provider_ref IS NOT NULL").await, 0, "no answer came");
    let payment = &m.texts("SELECT id::text FROM billing.payment ORDER BY id").await[0];
    assert_eq!(reported(&m, "2030_05_06", &[("LATE1", "Chargeback", "DIS1")]).await, StatusCode::OK);
    assert_eq!((m.texts(DISPUTES).await.len(), m.texts(LEFT_OUT).await.len()), (0, 1));
    assert_eq!(m.notice(&[item("AUTHORISATION", "LATE1", "", payment, PRICE, true, json!({}))]).await, StatusCode::OK);
    assert_eq!(m.texts(DISPUTES).await, ["DIS1 open"]);
    assert_eq!(m.texts(LEFT_OUT).await.len(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_report_that_cannot_be_read_is_not_taken_for_read(pool: PgPool) {
    let m = charged(pool, false).await;
    let psp = m.fake.taken()[0].psp.clone();
    assert_ne!(reported(&m, "2030_05_06", &[(&psp, "Chargeback", "DIS1"), (&psp, "Chargeback", "")]).await, StatusCode::OK);
    assert_eq!(m.texts(DISPUTES).await.len(), 0);
    assert_eq!(reported(&m, "2030_05_06", &[(&psp, "Chargeback", "DIS1"), (&psp, "Chargeback", "DIS2")]).await, StatusCode::OK);
    assert_eq!(m.texts(DISPUTES).await.len(), 2);
}
