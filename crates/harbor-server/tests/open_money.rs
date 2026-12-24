//! What does not add up is listed until it does, with who takes care of it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, club, month, world};
use common::{Browser, app, with_person};
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn open(w: &World) -> Value {
    let all = w.get("/v1/money/open").await;
    let counted: i64 = all["kinds"].as_array().unwrap().iter().map(|k| k["count"].as_i64().unwrap()).sum();
    assert_eq!(json!(counted), all["total"], "every row has its kind");
    for kind in all["kinds"].as_array().unwrap() {
        let rows = all["rows"].as_array().unwrap().iter().filter(|r| r["kind"] == kind["kind"] && r["currency"].is_string());
        let sum: i64 = rows.map(|r| r["amount_minor"].as_i64().unwrap_or(0)).sum();
        let said: i64 = kind["sums"].as_array().unwrap().iter().map(|s| s["amount_minor"].as_i64().unwrap()).sum();
        assert_eq!(sum, said, "{kind}");
    }
    let off: i64 = sqlx::query_scalar("SELECT billing.mend_not_banked($1)").bind(w.club).fetch_one(&w.pool).await.unwrap();
    assert_eq!(off, 0, "the list of payments that are not in the bank is the one of the payments");
    all
}

fn kinds(all: &Value) -> Vec<(&str, i64)> {
    all["kinds"].as_array().unwrap().iter().map(|k| (k["kind"].as_str().unwrap(), k["count"].as_i64().unwrap())).collect()
}

async fn days_pass(w: &World, days: i32) {
    for sql in [
        "UPDATE billing.payment SET settled_at = settled_at - make_interval(days => $1)",
        "UPDATE billing.not_banked SET since = since - make_interval(days => $1)",
    ] {
        sqlx::query(sql).bind(days).execute(&w.pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_on_its_way_for_too_long_is_listed_until_it_arrives(pool: PgPool) {
    let w = world(app(pool), &["good", "good", ""]).await;
    w.billed().await;
    let cash = json!({ "account_id": w.accounts[2], "amount_minor": 5_000, "how": "cash" });
    let cash = w.done("POST", "/v1/payments", cash).await["id"].clone();
    assert!(kinds(&open(&w).await).is_empty(), "a week is usual");
    days_pass(&w, 8).await;
    let late = open(&w).await;
    assert_eq!(kinds(&late), [("on_its_way", 2), ("not_deposited", 1)]);
    assert_eq!(late["kinds"][0]["sums"], json!([{ "currency": "USD", "amount_minor": 25_800 }]));

    // What was given back is not missing.
    let (first, second) = (w.last(0).await, w.last(1).await);
    w.done("POST", &format!("/v1/payments/{}/refunds", first.0), json!({ "reason": "Twice" })).await;
    assert_eq!(kinds(&open(&w).await), [("on_its_way", 1), ("not_deposited", 1)]);

    let line = |provider_ref: Option<String>, n: &str| PayoutLine {
        line_ref: n.into(),
        kind: "payment".into(),
        provider_ref,
        payment_ref: None,
        gross_minor: 12_900,
        fee_minor: 0,
    };
    let lines = vec![line(second.2, "1"), line(Some("demo_nobody".into()), "2")];
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 25_800, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, StatusCode::OK);
    let deposit = json!({ "club_id": w.club, "kind": "cash", "amount_minor": 5_000, "received_on": month().0, "payment_ids": [cash] });
    w.done("POST", "/v1/billing/deposits", deposit).await;
    let left = open(&w).await;
    assert_eq!(kinds(&left), [("payout_line", 1)]);
    assert_eq!((&left["rows"][0]["why"], &left["rows"][0]["reference"]), (&json!("unknown"), &json!("demo_nobody")));
    let settle = format!("/v1/billing/payout-lines/{}/settle", left["rows"][0]["subject_id"].as_str().unwrap());
    w.done("POST", &settle, json!({ "to": "differences", "note": "Asked the provider" })).await;
    assert!(kinds(&open(&w).await).is_empty());
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_takes_care_and_everybody_sees_who(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    days_pass(&w, 8).await;
    let id = w.last(0).await.0;
    let staff: uuid::Uuid = sqlx::query_scalar("SELECT id FROM platform.staff_user LIMIT 1").fetch_one(&w.pool).await.unwrap();
    let path = format!("/v1/money/open/on_its_way/{id}");
    assert_eq!(open(&w).await["kinds"][0]["nobody"], 1);
    w.done("POST", &path, json!({ "staff_id": staff, "note": " Asked them on Monday " })).await;
    let taken = open(&w).await;
    assert_eq!((&taken["rows"][0]["staff_id"], &taken["rows"][0]["note"]), (&json!(staff), &json!("Asked them on Monday")));
    assert_eq!((&taken["kinds"][0]["nobody"], &w.get("/v1/money/open?who=nobody").await["total"]), (&json!(0), &json!(0)));
    assert_eq!(w.get(&format!("/v1/money/open?who={staff}&kind=on_its_way")).await["total"], 1);
    w.done("POST", &path, json!({})).await;
    assert_eq!(w.get("/v1/money/open?who=nobody").await["total"], 1);
    let said: Vec<String> = sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE subject_id = $1 AND subject_type = 'open_money' ORDER BY id")
        .bind(id)
        .fetch_all(&w.pool)
        .await
        .unwrap();
    assert_eq!(said, ["open_money.taken", "open_money.left"]);

    assert_eq!(w.ask("POST", &format!("/v1/money/open/deposit/{id}"), json!({})).await.status, StatusCode::NOT_FOUND);
    assert_eq!(w.ask("POST", &path, json!({ "staff_id": id })).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let reader = with_person(&w.app, &["billing.read"]).await;
    assert_eq!(billing_help::send(&reader, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(reader.get("/v1/money/open?scope=club:nowhere").await.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_closed_keeps_the_reason_and_the_name(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.billed().await;
    days_pass(&w, 8).await;
    let id = w.last(0).await.0;
    let path = format!("/v1/money/open/on_its_way/{id}/close");
    let entries = "SELECT count(*) FROM billing.ledger_line WHERE club_id = $1";
    let (before, owed) = (w.number(entries).await, w.owes(0).await);
    assert_eq!(w.ask("POST", &path, json!({ "reason": " " })).await.status, StatusCode::UNPROCESSABLE_ENTITY, "why has to be said");
    w.done("POST", &path, json!({ "reason": "Paid out by check in May" })).await;
    assert_eq!(kinds(&open(&w).await), [("on_its_way", 1)]);
    let closed = w.get("/v1/money/open?closed=true").await;
    let row = &closed["rows"][0];
    assert_eq!((&closed["total"], &row["closed_why"]), (&json!(1), &json!("Paid out by check in May")));
    assert!(row["closed_by"].as_str().is_some_and(|by| !by.is_empty()) && row["closed_at"].is_string());
    assert_eq!((w.number(entries).await, w.owes(0).await), (before, owed), "no money moved");
    let said: Value = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'open_money.closed'").fetch_one(&w.pool).await.unwrap();
    assert_eq!((&said["reason"], &said["amount_minor"]), (&json!("Paid out by check in May"), &json!(12_900)));

    // It was closed for this sum and no other.
    w.done("POST", &format!("/v1/payments/{id}/refunds"), json!({ "amount_minor": 900, "reason": "Closed pool" })).await;
    assert_eq!(kinds(&open(&w).await), [("on_its_way", 2)]);

    let wire = json!({ "club_id": w.club, "kind": "wire", "amount_minor": 900, "received_on": month().0, "payment_ids": [] });
    let wire = w.done("POST", "/v1/billing/deposits", wire).await["id"].as_str().unwrap().to_string();
    let r = w.ask("POST", &format!("/v1/money/open/deposit/{wire}/close"), json!({ "reason": "Fine" })).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "money without an owner needs one");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_sees_or_closes_what_is_open_at_another_club(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good"]).await, club(app.clone(), "b", &["good", "good"]).await);
    here.billed().await;
    there.billed().await;
    days_pass(&here, 8).await;
    Browser::staff(&app, "ada@example.com", &[]).await;
    let desk = Browser::staff(&app, "grace@example.com", &[("Finance", Some(vec![here.club]))]).await;
    let mine = desk.get("/v1/money/open").await.body;
    assert_eq!((&mine["total"], kinds(&mine), &mine["rows"][0]["club_id"]), (&json!(1), vec![("on_its_way", 1)], &json!(here.club)));
    assert_eq!(here.get("/v1/money/open").await["total"], 3);
    assert_eq!(desk.get(&format!("/v1/money/open?scope=club:{}", there.club)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let theirs = format!("/v1/money/open/on_its_way/{}", there.last(0).await.0);
    assert_eq!(desk.post(&theirs, json!({})).await.status, StatusCode::NOT_FOUND);
    assert_eq!(desk.post(&format!("{theirs}/close"), json!({ "reason": "Fine" })).await.status, StatusCode::NOT_FOUND);
}
