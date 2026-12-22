//! A fee for a late cancel or a no show is billed, or somebody is told that it was not.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, month, on, world};
use chrono::{Days, NaiveDate};
use common::app;
use sqlx::PgPool;
use uuid::Uuid;

/// A class on a day, and a place in it that cost a fee.
async fn missed(w: &World, n: usize, day: NaiveDate, fee: Option<i64>) -> Uuid {
    let (group, class, session, booking) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO bookings.activity_group (id, name) VALUES ($1, 'Studio')").bind(group).execute(&w.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO bookings.activity (id, group_id, kind, name, minutes, capacity, rule_id)
         SELECT $1, $2, (SELECT min(code) FROM bookings.activity_kind), 'Row', 45, 10, id FROM bookings.booking_rule WHERE is_default",
    )
    .bind(class)
    .bind(group)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, state)
         VALUES ($1, $2, $3, ($4::date + time '12:00') AT TIME ZONE 'America/New_York', ($4::date + time '12:45') AT TIME ZONE 'America/New_York', $4, 10, 'published')",
    )
    .bind(session)
    .bind(class)
    .bind(w.club)
    .bind(day)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bookings.booking (id, session_id, person_id, state, late, penalty, fee_minor, cancelled_at)
         SELECT $1, $2, person_id, 'cancelled', true, CASE WHEN $4::bigint IS NULL THEN 'lose_session' ELSE 'fee' END, $4, now() FROM billing.account WHERE id = $3",
    )
    .bind(booking)
    .bind(session)
    .bind(w.accounts[n])
    .bind(fee)
    .execute(&w.pool)
    .await
    .unwrap();
    booking
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn fees_on_no_bill_are_listed_with_their_sum(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (first, last) = month();
    let old = missed(&w, 0, first - Days::new(3), Some(1_000)).await;
    let new = missed(&w, 1, on(2), Some(1_500)).await;
    missed(&w, 1, on(3), None).await;
    missed(&w, 0, last + Days::new(1), Some(700)).await;
    let run = w.billed().await;
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let listed: Vec<_> = check["booking_fees"].as_array().unwrap().iter().map(|f| (f["booking_id"].clone(), f["amount_minor"].as_i64().unwrap())).collect();
    assert_eq!(listed, [(serde_json::json!(old), 1_000), (serde_json::json!(new), 1_500)], "{check}");
    assert_eq!(check["booking_fees_minor"], 2_500);
    let left: i32 = sqlx::query_scalar("SELECT left_over FROM billing.run WHERE id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    assert_eq!(left, 2);
}
