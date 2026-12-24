//! What the lists of 0077 add to a settled payment and to a payout of 5,000.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Instant;

use billing_help::{World, world};
use common::app;
use harbor::billing::provider::{About, Payout, PayoutLine};
use sqlx::PgPool;

async fn sql(w: &World, text: String) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(&w.pool).await.unwrap();
}

async fn lists(w: &World, on: bool) {
    let what = if on { "ENABLE" } else { "DISABLE" };
    sql(w, format!("ALTER TABLE billing.payment {what} TRIGGER payment_not_banked_first, {what} TRIGGER payment_not_banked_next;
        ALTER TABLE billing.payout_line {what} TRIGGER payout_line_banked, {what} TRIGGER payout_usual_next; ALTER TABLE billing.payout {what} TRIGGER payout_usual_first")).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_lists_cost(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let provider = w.provider().await.0;
    // Three months of 2,000 payments behind it, in 60 payouts.
    sql(&w, format!("INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, created_at, settled_at)
        SELECT md5('old' || n)::uuid, '{c}', '{a}', '{provider}', 'card', 12900, 12900, 'USD', 'paid', 'run', 'demo', 'old_' || n, '{{}}', now() - interval '3 days' - n % 60 * interval '1 day', now() - interval '3 days' - n % 60 * interval '1 day' FROM generate_series(1, 6000) n;
        INSERT INTO billing.payout (id, provider_account_id, provider_ref, arrived_on, net_minor, currency) SELECT md5('out' || d)::uuid, '{provider}', 'old_' || d, current_date - 1 - d, 1290000, 'USD' FROM generate_series(0, 59) d;
        INSERT INTO billing.payout_line (id, payout_id, line_ref, kind, provider_ref, gross_minor, fee_minor, payment_id) SELECT md5('line' || n)::uuid, md5('out' || n % 60)::uuid, n::text, 'payment', 'old_' || n, 12900, 0, md5('old' || n)::uuid FROM generate_series(1, 6000) n;
        ANALYZE", c = w.club, a = w.accounts[0])).await;
    let mut single = [Vec::new(), Vec::new()];
    let mut files = [Vec::new(), Vec::new()];
    for round in 0..6 {
        for on in [round % 2 == 0, round % 2 == 1] {
            lists(&w, on).await;
            // One payment after the other, taken at the desk and booked in full.
            for _ in 0..200 {
                let from = Instant::now();
                w.done("POST", "/v1/payments", serde_json::json!({ "account_id": w.accounts[0], "amount_minor": 100, "how": "cash" })).await;
                single[usize::from(on)].push(from.elapsed().as_micros());
            }
            let name = format!("{round}{on}");
            sql(&w, format!("INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, created_at, settled_at)
                SELECT md5('{name}' || n)::uuid, '{c}', '{a}', '{provider}', 'card', 12900, 12900, 'USD', 'paid', 'run', 'demo', '{name}_' || n, '{{}}', now() - interval '1 day', now() - interval '1 day' FROM generate_series(1, 5000) n",
                c = w.club, a = w.accounts[0])).await;
            let lines = (1..=5000)
                .map(|n| PayoutLine {
                    line_ref: n.to_string(),
                    kind: "payment".into(),
                    provider_ref: Some(format!("{name}_{n}")),
                    payment_ref: None,
                    gross_minor: 12_900,
                    fee_minor: 0,
                })
                .collect();
            let payout = Payout {
                provider_ref: name.clone(),
                arrived_on: harbor::billing::settings::today("America/New_York"),
                net_minor: 12_900 * 5_000,
                currency: "USD".into(),
                lines,
            };
            let from = Instant::now();
            assert_eq!(w.notice(About::Payouts(vec![payout]), &name).await, 200);
            let took = from.elapsed().as_millis();
            let there: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_ref = $1 AND l.problem IS NULL",
            )
            .bind(&name)
            .fetch_one(&w.pool)
            .await
            .unwrap();
            assert_eq!(there, 5_000);
            files[usize::from(on)].push(took);
        }
    }
    for (on, name) in [(0, "without"), (1, "with")] {
        single[on].sort_unstable();
        files[on].sort_unstable();
        println!(
            "MEASURED {name}: one payment {} us middle, {} us for 95 of 100; a payout of 5,000 {:?} ms",
            single[on][single[on].len() / 2],
            single[on][single[on].len() * 95 / 100],
            files[on]
        );
    }
    panic!("the numbers are above");
}
