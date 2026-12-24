//! How long the notices that waited take, once the payments they are about are there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::io::Write;
use std::time::Instant;

use billing_help::world;
use common::app;
use harbor::billing::payments;
use harbor::billing::provider::{About, Outcome};
use serde_json::to_value;
use sqlx::PgPool;
use uuid::Uuid;

fn say(line: &str) {
    std::io::stderr().write_all(format!("MEASURED {line}\n").as_bytes()).unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn notices_that_match(pool: PgPool) {
    let start = Instant::now();
    let w = world(app(pool), &vec!["good"; 11_000]).await;
    say(&format!("11000 members are there after {:?}", start.elapsed()));
    w.billed().await;
    say(&format!("and billed after {:?}", start.elapsed()));
    let account = w.provider().await.0;
    let paid: Vec<(Uuid, String, i64)> =
        sqlx::query_as("SELECT id, provider_ref, taken_minor FROM billing.payment WHERE state = 'paid' ORDER BY id").fetch_all(&w.pool).await.unwrap();
    assert_eq!(paid.len(), 11_000);
    // One in three has only the word of a person so far.
    let typed: Vec<Uuid> = paid.iter().skip(2).step_by(3).map(|p| p.0).collect();
    sqlx::query("INSERT INTO billing.put_back (id, why, went_on_at, went_on_by) VALUES ($1, 'older', now(), '{}')")
        .bind(Uuid::nil())
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO billing.put_back_ask (id, put_back_id, asked, asked_at, state) SELECT id, $2, '{}', now(), 'listed' FROM unnest($1::uuid[]) id")
        .bind(&typed)
        .bind(Uuid::nil())
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.payment SET found_ref = provider_ref WHERE id = ANY($1)").bind(&typed).execute(&w.pool).await.unwrap();
    let mut done = 0;
    for many in [1_000, 10_000] {
        for (n, (id, number, amount)) in paid.iter().enumerate().skip(done).take(many) {
            let about = match n % 3 {
                0 => About::Dispute {
                    payment_ref: number.clone(),
                    reference: None,
                    provider_ref: format!("DIS{n}"),
                    amount_minor: *amount,
                    state: "lost".into(),
                    reason: None,
                    code: None,
                    answer_by: None,
                },
                1 => About::Warned { payment_ref: number.clone(), reference: None, kind: "fraud_report".into(), code: None, answer_by: None },
                _ => About::Charge {
                    reference: Some(*id),
                    provider_ref: number.clone(),
                    outcome: Outcome::Paid { provider_ref: number.clone(), amount_minor: *amount, currency: "USD".into() },
                },
            };
            sqlx::query("INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, about) VALUES ($1, $2, 'test', 'waiting', $3)")
                .bind(account)
                .bind(format!("N{n}"))
                .bind(to_value(about).unwrap())
                .execute(&w.pool)
                .await
                .unwrap();
        }
        done += many;
        sqlx::query("ANALYZE").execute(&w.pool).await.unwrap();
        let start = Instant::now();
        let end = payments::left_waiting(&w.app).await;
        say(&format!("{many} notices that match: {:?}, {:?}", start.elapsed(), end.is_ok()));
        let left: Vec<(String, i64)> =
            sqlx::query_as("SELECT outcome, count(*) FROM billing.provider_notice GROUP BY 1 ORDER BY 1").fetch_all(&w.pool).await.unwrap();
        say(&format!("they are now {left:?}"));
        let start = Instant::now();
        payments::left_waiting(&w.app).await.unwrap();
        say(&format!("once more with nothing left: {:?}", start.elapsed()));
    }
    let lost: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.dispute WHERE state = 'lost'").fetch_one(&w.pool).await.unwrap();
    let typed: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.payment WHERE found_ref IS NOT NULL").fetch_one(&w.pool).await.unwrap();
    let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.provider_notice WHERE outcome = 'waiting'").fetch_one(&w.pool).await.unwrap();
    assert_eq!((lost, typed, waiting), (3_667, 0, 0));
    w.sound().await;
}
