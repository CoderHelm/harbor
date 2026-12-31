//! The last day of a membership is moved, earlier and later, after its days were billed or let go. Each day is paid for once.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, membership, month, world};
use chrono::{Days, Months, NaiveDate};
use common::app;
use serde_json::json;
use sqlx::PgPool;

const PRICE: i64 = 12_900;

/// The first day of a month that is over.
fn ago(months: u32) -> NaiveDate {
    month().0 - Months::new(months)
}

fn end_of(month: NaiveDate) -> NaiveDate {
    month + Months::new(1) - Days::new(1)
}

/// Nobody was billed for the month before the last one, and the bills after it passed over it.
async fn passed_over(w: &World) -> NaiveDate {
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
        .bind(w.club)
        .bind(ago(2) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    ago(2)
}

async fn ends(w: &World, n: usize, day: Option<NaiveDate>) {
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = CASE WHEN $2::date IS NULL THEN 'active' ELSE 'ended' END WHERE account_id = $1")
        .bind(w.accounts[n])
        .bind(day)
        .execute(&w.pool)
        .await
        .unwrap();
}

/// What the page says a member still owes for a month that nobody billed.
async fn waits(w: &World, n: usize, month: NaiveDate) -> i64 {
    let id = membership(w, n).await;
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let own = |m: &&serde_json::Value| m["membership_id"] == json!(id) && m["month"] == json!(month);
    found["months"].as_array().unwrap().iter().filter(own).map(|m| m["amount_minor"].as_i64().unwrap()).sum()
}

async fn decide(w: &World, n: usize, month: NaiveDate, act: &str, amount: i64) {
    let path = format!("/v1/billing/unbilled/{}/{month}/{act}", membership(w, n).await);
    w.done("POST", &path, json!({ "amount_minor": amount, "reason": "On us" })).await;
}

/// All that was billed for a month and not given back, on bills by hand too. It is the same with every way of writing it down.
async fn billed_for(w: &World, n: usize, month: NaiveDate) -> i64 {
    let bills = "SELECT coalesce(sum(CASE i.kind WHEN 'credit_note' THEN -1 ELSE 1 END * (l.net_minor + l.tax_minor)), 0)::bigint
         FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id LEFT JOIN billing.correction c ON c.id = l.correction_id LEFT JOIN billing.billed_days d ON d.id = coalesce(l.billed_days_id, c.billed_days_id)
         WHERE l.membership_id = $1 AND (d.first_day BETWEEN $2 AND $3 OR (d.id IS NULL AND l.once_key LIKE 'missed:%'))";
    sqlx::query_scalar(bills).bind(membership(w, n).await).bind(month).bind(end_of(month)).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_after_a_bill_by_hand_are_open_when_the_last_day_moves_later(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = passed_over(&w).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    let ten_days = waits(&w, 0, then).await;
    assert!(ten_days > 0 && ten_days < PRICE, "{ten_days}");
    decide(&w, 0, then, "bill", ten_days).await;
    ends(&w, 0, Some(end_of(then))).await;
    assert_eq!(waits(&w, 0, then).await, PRICE - ten_days, "the days that are on no bill");
    decide(&w, 0, then, "bill", PRICE - ten_days).await;
    assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, PRICE));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_a_person_let_go_stay_let_go_and_no_others_do(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w).await;
    decide(&w, 0, then, "let-go", PRICE).await;
    ends(&w, 1, Some(then + Days::new(9))).await;
    let ten_days = waits(&w, 1, then).await;
    decide(&w, 1, then, "let-go", ten_days).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    w.billed().await;
    assert_eq!((waits(&w, 0, then).await, waits(&w, 1, then).await), (0, 0));
    for n in 0..2 {
        ends(&w, n, Some(end_of(then))).await;
    }
    assert_eq!((waits(&w, 0, then).await, waits(&w, 1, then).await), (0, PRICE - ten_days));
    assert_eq!((billed_for(&w, 0, then).await, billed_for(&w, 1, then).await), (0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_were_given_back_are_billed_again_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = passed_over(&w).await;
    decide(&w, 0, then, "bill", PRICE).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    w.billed().await;
    let ten_days = billed_for(&w, 0, then).await;
    assert!(ten_days > 0 && ten_days < PRICE, "the days after the last one are given back: {ten_days}");
    ends(&w, 0, Some(end_of(then))).await;
    for _ in 0..2 {
        w.billed().await;
        assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, PRICE));
    }
    w.sound().await;
}

/// The same for days that a run billed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_a_run_billed_follow_the_last_day(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    passed_over(&w).await;
    let last = ago(1);
    assert_eq!(billed_for(&w, 0, last).await, PRICE);
    let mut seen = Vec::new();
    for day in [last + Days::new(9), end_of(last), last + Days::new(19), last + Days::new(9), end_of(last)] {
        ends(&w, 0, Some(day)).await;
        w.billed().await;
        w.billed().await;
        seen.push(billed_for(&w, 0, last).await);
    }
    assert!(seen[0] < seen[2] && seen[2] < PRICE, "{seen:?}");
    assert_eq!((seen[1], seen[3], seen[4]), (PRICE, seen[0], PRICE));
    w.sound().await;
}
