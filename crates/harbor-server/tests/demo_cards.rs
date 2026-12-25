//! The invented club is the same every time it is made: the same people have the same cards, bills, payments and debts.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::Utc;
use common::app;
use harbor::{db, demo};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// Who a payer is, without an id. Two people may have one name.
const WHO: &str = "coalesce((SELECT p.last_name || ', ' || p.first_name || ' ' || (SELECT min(r.source_key) FROM platform.import_record r WHERE r.file = 'people' AND r.target_id = p.id)
    FROM people.person p WHERE p.id = a.person_id), (SELECT k.name FROM people.company k WHERE k.id = a.company_id))";

/// Everything the demo makes up about money, as words.
async fn told(pool: &PgPool) -> Vec<String> {
    let mut out = Vec::new();
    for (what, sql) in [
        (
            "card",
            "concat_ws(' ', m.label, regexp_replace(m.token_ref, '[0-9a-f-]{36}', 'new'), m.is_default, m.expires_on) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id",
        ),
        ("bill", "concat_ws(' ', b.kind, b.total_minor, b.period_start) FROM billing.invoice b JOIN billing.account a ON a.id = b.account_id"),
        (
            "part",
            "concat_ws(' ', s.amount_minor, s.share_ppm, (SELECT min(r.source_key) FROM platform.import_record r WHERE r.file = 'memberships' AND r.target_id = s.membership_id)) FROM billing.split s JOIN billing.account a ON a.id = s.account_id",
        ),
        (
            "payment",
            "concat_ws(' ', m.how, m.state, m.amount_minor, (SELECT f.code FROM billing.payment_failure f WHERE f.payment_id = m.id)) FROM billing.payment m JOIN billing.account a ON a.id = m.account_id",
        ),
        (
            "debt",
            "concat_ws(' ', d.state, d.opened_on, d.promised_on, d.promised_minor, (SELECT o.amount_minor FROM billing.write_off o WHERE o.case_id = d.id)) FROM billing.debt_case d JOIN billing.account a ON a.id = d.account_id",
        ),
        ("billed first", "concat_ws(' ', i.state, i.total_minor) FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id WHERE i.first"),
        (
            "payout",
            "concat_ws(' ', l.problem, l.gross_minor) FROM billing.payout_line l JOIN billing.payment m ON m.provider_ref = l.provider_ref JOIN billing.account a ON a.id = m.account_id",
        ),
    ] {
        let sql = format!("SELECT '{what}: ' || {WHO} || ': ' || {sql} ORDER BY 1");
        let rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(sql)).fetch_all(pool).await.unwrap();
        assert!(!rows.is_empty(), "the demo has no {what}");
        out.extend(rows);
    }
    out
}

/// The demo in a database of its own.
async fn filled(pool: &PgPool) -> (PgPool, String, Vec<String>) {
    let name = format!("harbor_demo_cards_{}", Uuid::now_v7().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(pool).await.unwrap();
    let own = PgPoolOptions::new().max_connections(5).connect_with(pool.connect_options().as_ref().clone().database(&name)).await.unwrap();
    db::migrate(&own).await.unwrap();
    let done = Box::pin(demo::clubs(&app(own.clone()), 1_200, false, true)).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let told = told(&own).await;
    (own, name, told)
}

async fn gone(pool: &PgPool, own: PgPool, name: &str) {
    own.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"))).execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_demos_give_the_same_people_the_same_cards(pool: PgPool) {
    let (first, one, two) = loop {
        let from = Utc::now();
        let (first, second) = (filled(&pool).await, filled(&pool).await);
        gone(&pool, second.0, &second.1).await;
        // The demo counts from today, so two of them are only the same when no club began a new day in between.
        let same_day: bool = sqlx::query_scalar("SELECT bool_and((now() AT TIME ZONE time_zone)::date = ($1 AT TIME ZONE time_zone)::date) FROM platform.club")
            .bind(from)
            .fetch_one(&first.0)
            .await
            .unwrap();
        if same_day {
            break ((first.0, first.1), first.2, second.2);
        }
        gone(&pool, first.0, &first.1).await;
    };

    let only = |a: &[String], b: &[String]| a.iter().filter(|l| !b.contains(l)).take(20).cloned().collect::<Vec<_>>();
    assert_eq!((only(&one, &two), only(&two, &one), one.len()), (vec![], vec![], two.len()));

    // Nobody is told of a next try on a day that is over.
    let over: Vec<String> = sqlx::query_scalar(
        "SELECT concat_ws(' ', s.action, s.after_days, 'days after', d.opened_on) FROM billing.debt_case d JOIN platform.club c ON c.id = d.club_id CROSS JOIN LATERAL billing.steps_left(d) s
         WHERE d.state = 'open' AND d.promised_on IS NULL AND d.opened_on + s.after_days < (now() AT TIME ZONE c.time_zone)::date",
    )
    .fetch_all(&first.0)
    .await
    .unwrap();
    let ahead: i64 =
        sqlx::query_scalar("SELECT count(*) FROM billing.debt_case d CROSS JOIN LATERAL billing.steps_left(d) s WHERE d.state = 'open' AND s.action = 'retry'")
            .fetch_one(&first.0)
            .await
            .unwrap();
    assert!(over.is_empty() && ahead > 0, "{ahead} tries ahead, and over: {over:?}");

    // Whoever opens the list of members meets nobody whose bank gave no answer.
    let top: Vec<String> = sqlx::query_scalar(
        "SELECT coalesce((SELECT string_agg(m.token_ref, ' ') FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id WHERE a.person_id = p.id), '')
         FROM people.person p WHERE EXISTS (SELECT 1 FROM memberships.membership_person c JOIN memberships.membership s ON s.id = c.membership_id WHERE c.person_id = p.id AND s.state = 'active')
         ORDER BY lower(p.last_name), lower(p.first_name), p.id LIMIT 50",
    )
    .fetch_all(&first.0)
    .await
    .unwrap();
    gone(&pool, first.0, &first.1).await;
    assert!(top.len() == 50 && !top.iter().any(|c| c.contains("_silent")), "{top:?}");
    assert_eq!(one.iter().filter(|l| l.contains("_silent")).count(), 1);
}
