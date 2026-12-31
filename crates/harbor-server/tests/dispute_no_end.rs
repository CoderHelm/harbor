//! A dispute whose end the provider never told waits for a person, and the provider keeps the last word.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, dispute, paid, send};
use chrono::{Duration, Utc};
use common::{app, program, with_key};
use harbor::billing::provider::About;
use harbor::billing::{debts, payments};
use harbor::{auth, watch};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Any one of these is told twice.
async fn told(w: &World, about: About) {
    for _ in 0..2 {
        assert_eq!(w.notice(about.clone(), &Uuid::now_v7().to_string()).await, StatusCode::OK);
    }
}

/// A payment that is disputed, with the last day to answer so many days ago.
async fn disputed(pool: &PgPool, name: &str, days: i64) -> (World, Uuid) {
    let w = billing_help::club(app(pool.clone()), name, &["silent"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    told(&w, paid(payment, PRICE)).await;
    let About::Dispute { payment_ref, provider_ref, amount_minor, state, reason, code, .. } = dispute(payment, PRICE, "open") else { unreachable!() };
    let answer_by = Some(Utc::now() - Duration::days(days));
    told(&w, About::Dispute { payment_ref, provider_ref, amount_minor, state, reason, code, answer_by }).await;
    (w, payment)
}

async fn entry(w: &World, payment: Uuid) -> Value {
    w.get(&format!("/v1/billing/failures?held=true&payment_id={payment}")).await[0].clone()
}

async fn alarm(w: &World) -> bool {
    watch::overdue(&program(&w.app).await).await.unwrap().contains(&("dispute_without_end", 1))
}

fn say(action: &str) -> Value {
    json!({ "action": action, "reason": "It says so at the provider" })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn once_the_time_to_answer_is_long_over_a_person_says_how_it_ended(pool: PgPool) {
    let (w, payment) = disputed(&pool, "time", 2).await;
    let path = format!("/v1/billing/failures/{payment}");
    assert!(entry(&w, payment).await["no_end"].is_null() && !alarm(&w).await, "the news can still be on its way");
    for action in ["won", "lost"] {
        assert_eq!(w.ask("POST", &path, say(action)).await.status, StatusCode::CONFLICT, "{action}");
    }
    sqlx::query("UPDATE billing.payment_failure SET answer_by = answer_by - interval '2 days'").execute(&w.pool).await.unwrap();
    let shown = entry(&w, payment).await;
    assert_eq!((&shown["no_end"], &shown["held"]), (&json!("ended"), &json!(true)));
    assert!(alarm(&w).await);
    assert_eq!(w.owes(0).await, 0, "Harbor decides nothing by itself");
    let key = with_key(&w.app, auth::PERMISSIONS).await;
    assert_eq!(send(&key, "POST", &path, say("lost"), None).await.status, StatusCode::FORBIDDEN);
    w.done("POST", &path, say("lost")).await;
    assert_eq!((w.owes(0).await, alarm(&w).await), (PRICE, false));
    assert_eq!(w.ask("POST", &path, say("won")).await.status, StatusCode::CONFLICT, "said once");
    let by = "SELECT count(*) FROM platform.audit_log WHERE action = 'dispute.lost' AND actor ->> 'kind' = 'staff'";
    assert_eq!(sqlx::query_scalar::<_, i64>(by).fetch_one(&w.pool).await.unwrap(), 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_provider_says_later_counts_once_and_is_listed(pool: PgPool) {
    let cases: [(&str, &[&str], i64, bool); 11] = [
        ("won", &["won"], 0, false),
        ("won", &["lost"], PRICE, true),
        ("won", &["ended"], PRICE, true),
        ("won", &["ended", "won"], 0, false),
        ("won", &["won", "ended"], 0, false),
        ("lost", &["lost"], PRICE, false),
        ("lost", &["ended"], PRICE, false),
        ("lost", &["won"], 0, true),
        ("lost", &["ended", "won"], 0, true),
        ("lost", &["won", "ended"], 0, false),
        ("lost", &["back"], 0, true),
    ];
    for (n, (recorded, news, owes, listed)) in cases.into_iter().enumerate() {
        let (w, payment) = disputed(&pool, &format!("late{n}"), 4).await;
        let case = format!("{recorded} here, then {news:?}");
        w.done("POST", &format!("/v1/billing/failures/{payment}"), say(recorded)).await;
        assert_eq!((w.owes(0).await, w.credit(0).await), (if recorded == "won" { 0 } else { PRICE }, 0), "{case}");
        for state in news {
            told(&w, dispute(payment, PRICE, state)).await;
        }
        assert_eq!((w.owes(0).await, w.credit(0).await), (owes, 0), "{case}");
        let look = w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap_or_default().to_owned();
        let ends = if owes == 0 { "won" } else { "lost" };
        assert_eq!(look.contains(&format!(" recorded {recorded} on ")) && look.contains(&format!("The provider says {ends}.")), listed, "{case}: {look}");
        w.sound().await;
    }
}

/// What staff can tell the payer fits what is so at that moment.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_payer_is_told_changes_with_the_dispute(pool: PgPool) {
    let open = "Your bank is looking into a payment to us at your request. We will not charge this payment method until that is settled.";
    let stopped = "We do not charge this way to pay until we have talked.";
    let say_to = async |w: &World, payment: Uuid| w.get(&format!("/v1/billing/failures?payment_id={payment}")).await[0]["to_say"].clone();

    let (w, payment) = disputed(&pool, "stands", 4).await;
    assert_eq!(say_to(&w, payment).await, open);
    w.done("POST", &format!("/v1/billing/failures/{payment}"), say("won")).await;
    assert_eq!(say_to(&w, payment).await, "Your bank decided that the payment stands. Nothing is owed for it.");

    let (w, payment) = disputed(&pool, "back", 4).await;
    common::age_bills(&w.pool, w.club, 40).await;
    let path = format!("/v1/billing/failures/{payment}");
    w.done("POST", &path, say("lost")).await;
    assert_eq!(say_to(&w, payment).await, format!("Your bank gave this payment back to you, so 129.00 USD is owed again. {stopped}"));
    debts::daily(&program(&w.app).await, w.club).await.unwrap();
    let debts = w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await;
    assert_eq!(debts["debts"][0]["to_say"], format!("Your bank gave this payment back to you, so it is owed again. {stopped}"));

    let cash = json!({ "account_id": w.accounts[0], "amount_minor": 10_000, "how": "cash" });
    w.done("POST", "/v1/payments", cash).await;
    assert_eq!(say_to(&w, payment).await, format!("Your bank gave this payment back to you, so 29.00 USD is owed again. {stopped}"));
    w.done("POST", &path, say("allow")).await;
    assert_eq!(say_to(&w, payment).await, "Your bank gave this payment back to you, so 29.00 USD is owed again.");
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 2_900, "how": "cash" })).await;
    assert_eq!(say_to(&w, payment).await, "Your bank gave this payment back to you.");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_end_that_the_provider_told_is_not_said_again(pool: PgPool) {
    for (n, (state, owes)) in [("won", 0), ("ended", PRICE)].into_iter().enumerate() {
        let (w, payment) = disputed(&pool, &format!("told{n}"), 4).await;
        told(&w, dispute(payment, PRICE, state)).await;
        for action in ["won", "lost"] {
            assert_eq!(w.ask("POST", &format!("/v1/billing/failures/{payment}"), say(action)).await.status, StatusCode::CONFLICT, "{state} {action}");
        }
        assert_eq!(w.owes(0).await, owes, "{state}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answered_dispute_waits_a_hundred_and_twenty_days(pool: PgPool) {
    let (w, payment) = disputed(&pool, "answered", 4).await;
    told(&w, dispute(payment, PRICE, "answered")).await;
    // One that says only that it was answered opens nothing.
    let mut other = dispute(payment, 0, "answered");
    if let About::Dispute { provider_ref, .. } = &mut other {
        *provider_ref = "asked-only".into();
    }
    told(&w, other).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, 1);
    for (days, no_end) in [(0, None), (119, None), (121, Some("answered"))] {
        sqlx::query("UPDATE billing.provider_notice SET received_at = now() - make_interval(days => $1) WHERE outcome = 'answered'")
            .bind(days)
            .execute(&w.pool)
            .await
            .unwrap();
        assert_eq!(entry(&w, payment).await["no_end"].as_str(), no_end, "{days}");
        assert_eq!(alarm(&w).await, no_end.is_some(), "{days}");
    }
    payments::left_unread(&program(&w.app).await).await.unwrap();
    w.done("POST", &format!("/v1/billing/failures/{payment}"), say("won")).await;
    assert_eq!((w.owes(0).await, alarm(&w).await), (0, false));
    w.sound().await;
}
