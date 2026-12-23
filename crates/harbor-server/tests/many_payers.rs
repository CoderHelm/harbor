//! A run works a club out as a whole and then bills each payer alone. Both come to the same cent, and what
//! changed in the meantime is never charged by what was read before.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Duration;

use billing_help::{World, change, club, days_in_month, membership, missed, month, on, world};
use chrono::Months;
use common::app;
use harbor::billing::{check, runs};
use harbor_core::membership::What;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// What days of this month cost at a price: the running share at the last less the one before the first.
fn share(price: i64, from: i64, to: i64) -> i64 {
    price * to / days_in_month() - price * (from - 1) / days_in_month()
}

async fn sql(w: &World, text: &'static str, ids: &[Uuid]) {
    let mut q = sqlx::query(text);
    for id in ids {
        q = q.bind(id);
    }
    assert!(q.execute(&w.pool).await.unwrap().rows_affected() > 0, "{text}");
}

/// Two members of a company, one paid in dollars and one in euros, and everything else that makes a bill differ from the price.
async fn mixed(pool: PgPool) -> World {
    let w = world(app(pool), &["good", "good", "good", "good", "good", "good", "good", "good", "good", "", "good", "good", "good"]).await;
    let a = |n: usize| w.accounts[n];
    let freeze = What::Freeze { until: Some(on(20)), code: "ordinary".into(), fee_minor: 1_000, extends: false, note: None };
    change(&w, 1, on(11), freeze).await;
    let raised = raised(&w, 2).await;
    change(&w, 2, on(15), raised).await;

    let other: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(a(4)).fetch_one(&w.pool).await.unwrap();
    let part = json!({ "membership_id": membership(&w, 3).await, "person_id": other, "share_ppm": 400_000, "starts_on": month().0 });
    w.done("POST", "/v1/billing/splits", part).await;

    let (company, agreement) = (Uuid::now_v7(), Uuid::now_v7());
    sql(&w, "INSERT INTO people.company (id, name) VALUES ($1, 'Gull Boatyard')", &[company]).await;
    let half = "INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, basis_points, starts_on) VALUES ($1, $2, 'Half', 'Staff', 5000, '2020-01-01')";
    sql(&w, half, &[agreement, company]).await;
    sql(&w, "UPDATE billing.account SET currency = 'EUR' WHERE id = $1", &[a(11)]).await;
    let euros =
        "UPDATE memberships.membership_price_line SET currency = 'EUR' WHERE membership_id IN (SELECT id FROM memberships.membership WHERE account_id = $1)";
    sql(&w, euros, &[a(11)]).await;
    for n in [5, 11] {
        let half = What::StartShare { agreement_id: agreement, company_id: company, company: "Gull Boatyard".into(), basis_points: 5_000, until: None };
        change(&w, n, on(1), half).await;
    }
    let fixed = json!({ "membership_id": membership(&w, 6).await, "company_id": company, "amount_minor": 4_300, "starts_on": month().0 });
    w.done("POST", "/v1/billing/splits", fixed).await;

    let credit = json!({ "amount_minor": 2_000, "reason": "A broken locker", "something_else": true });
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", a(7)), credit).await;
    sql(&w, "UPDATE billing.account SET collect = 'invoice', terms_days = 14 WHERE id = $1", &[a(8)]).await;
    missed(&w, 10, on(1) - chrono::Days::new(3), Some(1_500)).await;
    w
}

async fn raised(w: &World, n: usize) -> What {
    let plan_id = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
    What::Price { plan_id, amount_minor: 15_900, reason: "list_price".into(), note: None, approved_by: None, until: None }
}

/// What each payer was billed in a run. A company comes after the members, by currency.
async fn billed(w: &World, run: Uuid) -> Vec<(String, i64)> {
    // A payer is billed what the preview showed for all of them at once.
    let odd: Vec<(String, Option<String>, i64, Option<i64>)> = sqlx::query_as(
        "SELECT i.state, i.note, i.total_minor, b.total_minor FROM billing.run_item i LEFT JOIN billing.invoice b ON b.id = i.invoice_id
         WHERE i.run_id = $1 AND (i.state IN ('new', 'held', 'gone') OR b.total_minor IS DISTINCT FROM i.total_minor OR b.net_minor <> i.net_minor OR b.currency <> i.currency)",
    )
    .bind(run)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    assert!(odd.is_empty(), "{odd:?}");
    sqlx::query_as(
        "SELECT i.currency::text, sum(i.total_minor)::bigint FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id
           LEFT JOIN unnest($2::uuid[]) WITH ORDINALITY o(id, n) ON o.id = a.id
         WHERE i.run_id = $1 GROUP BY i.account_id, i.currency, o.n ORDER BY o.n NULLS LAST, i.currency DESC",
    )
    .bind(run)
    .bind(&w.accounts)
    .fetch_all(&w.pool)
    .await
    .unwrap()
}

/// Bills a month, and gives what everybody was billed.
async fn bill(w: &World, months: u32) -> Vec<(String, i64)> {
    let run = w.looked_at(month().0 + Months::new(months), false).await;
    w.say_start(run).await;
    assert!(runs::bill(&w.app, run, None).await.unwrap());
    w.sound().await;
    let out = billed(w, run).await;
    let found = check::check(&mut w.pool.acquire().await.unwrap(), run).await.unwrap();
    let left: Vec<&str> = found.listed.iter().map(|l| l.reason.as_str()).filter(|r| *r != "not_paid").collect();
    assert!(left.is_empty(), "the check lists {left:?}");
    out
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_whole_club_and_each_payer_alone_come_to_the_same(pool: PgPool) {
    let w = mixed(pool).await;
    let d = days_in_month();
    let usd = |all: &[i64]| all.iter().map(|a| ("USD".to_string(), *a)).collect::<Vec<_>>();
    let half = PRICE / 2;

    let mut first = usd(&[
        PRICE,
        share(PRICE, 1, 10) + share(1_000, 11, 20) + share(PRICE, 21, d),
        share(PRICE, 1, 14) + share(15_900, 15, d),
        PRICE - 5_160,
        PRICE + 5_160,
        half,
        PRICE - 4_300,
        PRICE,
        PRICE,
        PRICE,
        PRICE + 1_500,
        half,
        PRICE,
        half + 4_300,
        half,
    ]);
    first[11].0 = "EUR".into();
    first[14].0 = "EUR".into();
    assert_eq!(bill(&w, 0).await, first);
    assert_eq!(w.credit(7).await, 0, "the credit went into the bill");

    // Days that were billed cost something else now, for a whole price and for a shared one.
    let freeze = |fee_minor| What::Freeze { until: Some(on(20)), code: "ordinary".into(), fee_minor, extends: false, note: None };
    change(&w, 0, on(11), freeze(0)).await;
    change(&w, 11, on(11), freeze(0)).await;
    let raised = raised(&w, 12).await;
    change(&w, 12, on(21), raised).await;
    let back = share(PRICE, 11, 20);
    // The company pays its half rounded down, and the member the rest.
    let mut second = usd(&[
        PRICE - back,
        PRICE,
        15_900,
        PRICE - 5_160,
        PRICE + 5_160,
        half,
        PRICE - 4_300,
        PRICE,
        PRICE,
        PRICE,
        PRICE,
        PRICE - back - (PRICE - back) / 2,
        15_900 + share(15_900, 21, d) - share(PRICE, 21, d),
        half + 4_300,
        (PRICE - back) / 2,
    ]);
    second[11].0 = "EUR".into();
    second[14].0 = "EUR".into();
    assert_eq!(bill(&w, 1).await, second);
}

/// The state of each payer in a run, and what was billed to them in all.
async fn stand(db: impl PgExecutor<'_>, w: &World, run: Uuid) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT i.state, (SELECT coalesce(sum(b.total_minor), 0)::bigint FROM billing.invoice b WHERE b.account_id = i.account_id)
         FROM billing.run_item i JOIN unnest($2::uuid[]) WITH ORDINALITY o(id, n) ON o.id = i.account_id WHERE i.run_id = $1 ORDER BY o.n",
    )
    .bind(run)
    .bind(&w.accounts)
    .fetch_all(db)
    .await
    .unwrap()
}

/// Enough connections for everybody who waits at once.
async fn wide(pool: &PgPool) -> PgPool {
    PgPoolOptions::new().max_connections(20).connect_with(pool.connect_options().as_ref().clone()).await.unwrap()
}

/// Bills a run in which everybody but the first payer changes after the first one is paid and before their own turn.
async fn bill_and_change(w: &World, run: Uuid, changes: &[(&'static str, Vec<Uuid>)]) {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = ANY($1) FOR UPDATE").bind(&w.accounts[1..]).execute(&mut *tx).await.unwrap();
    let meanwhile = async {
        let mut tries = 0;
        while stand(&mut *tx, w, run).await[0].0 != "paid" {
            tries += 1;
            assert!(tries < 300, "the first payer was not paid");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
        for (text, ids) in changes {
            let mut q = sqlx::query(*text);
            for id in ids {
                q = q.bind(id);
            }
            assert!(q.execute(&mut *tx).await.unwrap().rows_affected() > 0, "{text}");
        }
        tx.commit().await.unwrap();
    };
    let (billed, ()) = tokio::join!(runs::bill(&w.app, run, None), meanwhile);
    billed.unwrap();
    // Whoever had to wait too long for the lock is asked again.
    runs::bill(&w.app, run, None).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_changes_between_two_payers_is_not_charged_as_it_was(pool: PgPool) {
    let w = world(app(wide(&pool).await), &["good"; 7]).await;
    let a = |n: usize| w.accounts[n];
    let run = w.started().await;
    let new_card = Uuid::now_v7();
    let of = "UPDATE memberships.membership SET account_id = $1 WHERE account_id = $2";
    bill_and_change(
        &w,
        run,
        &[
            ("UPDATE billing.payment_method SET is_default = false, ended_at = now() WHERE account_id = $1", vec![a(1)]),
            (
                "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, is_default) VALUES ($1, $2, 'demo', 'tok_good_new', 'card', 'Visa ending 1111', true)",
                vec![new_card, a(1)],
            ),
            ("UPDATE billing.payment_method SET is_default = false, ended_at = now() WHERE account_id = $1", vec![a(2)]),
            ("UPDATE billing.account SET collect = 'invoice', terms_days = 14 WHERE id = $1", vec![a(3)]),
            (of, vec![a(0), a(4)]),
            (
                "INSERT INTO billing.split (id, membership_id, account_id, share_ppm, starts_on) SELECT gen_random_uuid(), id, $1, 400000, '2020-01-01' FROM memberships.membership WHERE account_id = $2",
                vec![a(0), a(5)],
            ),
            (of, vec![a(0), a(6)]),
            ("UPDATE billing.account SET merged_into = $1 WHERE id = $2", vec![a(0), a(6)]),
        ],
    )
    .await;
    let mut all = vec![("held".to_string(), 0); 7];
    all[0] = ("paid".into(), PRICE);
    assert_eq!(stand(&w.pool, &w, run).await, all);
    assert_eq!(w.provider_took().await, PRICE, "nobody was charged by the old answer, nor in somebody else's place");

    // Another look bills all of it, once, to whoever pays now.
    let run = w.looked(false).await;
    w.say_start(run).await;
    assert!(runs::bill(&w.app, run, None).await.unwrap());
    w.sound().await;
    let totals: Vec<i64> = sqlx::query_scalar(
        "SELECT coalesce((SELECT sum(b.total_minor) FROM billing.invoice b WHERE b.account_id = o.id), 0)::bigint FROM unnest($1::uuid[]) WITH ORDINALITY o(id, n) ORDER BY o.n",
    )
    .bind(&w.accounts)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    assert_eq!(totals, [PRICE * 3 + 5_160, PRICE, PRICE, PRICE, 0, PRICE - 5_160, 0]);
    let with: Vec<Option<Uuid>> =
        sqlx::query_scalar("SELECT method_id FROM billing.payment WHERE account_id = $1 AND state = 'paid'").bind(a(1)).fetch_all(&w.pool).await.unwrap();
    assert_eq!(with, [Some(new_card)]);
    assert_eq!(
        w.number("SELECT count(*) FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND a.collect = 'invoice'").await,
        0
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_day_harbor_bills_is_asked_for_each_payer(pool: PgPool) {
    let w = club(app(wide(&pool).await), "f", &["good", "good"]).await;
    let run = w.started().await;
    let later = "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) SELECT gen_random_uuid(), id, 'payments', 'here', now() + interval '3 months' FROM platform.club WHERE id = $1";
    bill_and_change(&w, run, &[(later, vec![w.club])]).await;
    let all = stand(&w.pool, &w, run).await;
    assert_eq!(all[0], ("paid".to_string(), PRICE));
    assert!(["held", "gone"].contains(&all[1].0.as_str()) && all[1].1 == 0, "{all:?}");
    assert_eq!(w.provider_took().await, PRICE);
}
