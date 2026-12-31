//! Bills by hand made before a step stay as they are when it runs, and more can be made after it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, membership, month, world};
use chrono::{Days, Months, NaiveDate};
use common::app;
use serde_json::json;
use sqlx::PgPool;

const PRICE: i64 = 12_900;

fn ago(months: u32) -> NaiveDate {
    month().0 - Months::new(months)
}

fn function(step: &str, name: &str) -> String {
    let from = step.find(&format!("CREATE FUNCTION billing.{name}()")).unwrap();
    let to = from + step[from..].find("END $$;").unwrap() + "END $$;".len();
    step[from..to].replacen("CREATE", "CREATE OR REPLACE", 1)
}

async fn all_rows(w: &World) -> Vec<(String, i64, Option<String>)> {
    let tables: Vec<String> = sqlx::query_scalar("SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname IN ('billing', 'memberships', 'platform', 'people', 'catalog') ORDER BY 1")
        .fetch_all(&w.pool).await.unwrap();
    let mut out = Vec::new();
    for t in tables {
        let sql =
            format!("SELECT count(*), md5(string_agg(j::text, '|' ORDER BY j::text)) FROM (SELECT to_jsonb(x) - 'given_back' - 'extra' AS j FROM {t} x) y");
        let (n, sum) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_one(&w.pool).await.unwrap();
        out.push((t, n, sum));
    }
    out
}

async fn waits(w: &World) -> Vec<(String, String, i64)> {
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let text = |m: &serde_json::Value, k: &str| m[k].as_str().unwrap().to_string();
    found["months"].as_array().unwrap().iter().map(|m| (text(m, "membership_id"), text(m, "month"), m["amount_minor"].as_i64().unwrap())).collect()
}

async fn decide(w: &World, n: usize, act: &str, amount: i64) {
    let path = format!("/v1/billing/unbilled/{}/{}/{act}", membership(w, n).await, ago(2));
    w.done("POST", &path, json!({ "amount_minor": amount, "reason": "On us" })).await;
}

async fn ends(w: &World, n: usize, day: Option<NaiveDate>) {
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = CASE WHEN $2 < now()::date THEN 'ended' ELSE 'active' END WHERE account_id = $1")
        .bind(w.accounts[n])
        .bind(day)
        .execute(&w.pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_step_leaves_older_bills_alone_and_the_program_before_goes_on(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    for (step, name) in
        [(include_str!("../migrations/0006_billing.sql"), "not_billed_before"), (include_str!("../migrations/0085_missed_days.sql"), "not_settled_by_hand")]
    {
        sqlx::raw_sql(sqlx::AssertSqlSafe(function(step, name))).execute(&w.pool).await.unwrap();
    }
    // The table as it was before the step.
    sqlx::raw_sql(
        "ALTER TABLE billing.missed_days DROP CONSTRAINT missed_given_back_once, DROP CONSTRAINT missed_once, DROP CONSTRAINT missed_given_back_not_billed, DROP COLUMN given_back, DROP COLUMN extra,
           ADD CONSTRAINT missed_once EXCLUDE USING gist (membership_id WITH =, (coalesce(addon_id, change_id, membership_id)) WITH =,
             ((change_id IS NOT NULL)::int) WITH =, daterange(first_day, last_day, '[]') WITH &&)",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
        .bind(w.club)
        .bind(ago(2) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    assert_eq!(waits(&w).await.len(), 6);
    ends(&w, 1, Some(ago(2) + Days::new(9))).await;
    let id = membership(&w, 1).await.to_string();
    let ten = waits(&w).await.into_iter().find(|m| m.0 == id).unwrap().2;
    decide(&w, 0, "bill", PRICE).await;
    decide(&w, 1, "bill", ten).await;
    decide(&w, 2, "let-go", PRICE).await;

    let before = all_rows(&w).await;
    sqlx::raw_sql(include_str!("../migrations/0121_settled_days.sql")).execute(&w.pool).await.unwrap();
    assert_eq!(all_rows(&w).await, before);

    decide(&w, 3, "bill", PRICE).await;
    decide(&w, 4, "let-go", PRICE).await;
    let left = membership(&w, 5).await.to_string();
    for _ in 0..2 {
        w.billed().await;
        assert_eq!(waits(&w).await, [(left.clone(), ago(2).to_string(), PRICE)]);
    }
    w.sound().await;
}
