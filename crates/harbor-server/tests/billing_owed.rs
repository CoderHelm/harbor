//! What a membership owes, what the preview shows, what is billed and what the check finds are one number.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, change, days_in_month, membership, month, on, world};
use chrono::{Days, Months, NaiveDate};
use common::{actor, app};
use harbor::billing::{check, runs};
use harbor_core::membership::{Cadence, What};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

// The amounts below are worked out by hand from the rule in `harbor_core::membership`: some days cost the
// running share at the last of them less the running share before the first, each rounded down to a cent.
// Ten days of 129.00 in a month of 31 are 12900 * 10 / 31 = 4161, and the other 21 days are 12900 - 4161 = 8739.

/// A company with an agreement to pay half.
async fn company(w: &World) -> (Uuid, Uuid) {
    let (company, agreement) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO people.company (id, name) VALUES ($1, 'Gull Boatyard')").bind(company).execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, basis_points, starts_on) VALUES ($1, $2, 'Half', 'Staff', 5000, '2020-01-01')")
        .bind(agreement)
        .bind(company)
        .execute(&w.pool)
        .await
        .unwrap();
    (company, agreement)
}

/// What memberships say is owed for the month, by membership, whoever pays it.
async fn said(w: &World) -> Vec<(Uuid, i64)> {
    let (first, last) = month();
    let due = harbor::memberships::due(&mut w.pool.acquire().await.unwrap(), first, last, 1, None, 100).await.unwrap();
    due.iter()
        .map(|d| {
            let days: i64 = d.periods.iter().flat_map(|p| &p.lines).map(|l| l.amount_minor + l.company_minor).sum();
            (d.membership_id, days + d.once.iter().map(|c| c.amount_minor).sum::<i64>())
        })
        .collect()
}

/// Looks at the month, bills it, and holds the four answers against each other. Gives what each membership was billed.
async fn agree(w: &World) -> Vec<i64> {
    let said = said(w).await;
    let run = w.looked(false).await;
    let seen = w.get(&format!("/v1/billing/runs/{run}")).await;
    let whole: i64 = said.iter().map(|s| s.1).sum();
    assert_eq!(seen["net_minor"].as_i64(), Some(whole), "the preview: {seen}");
    let by_change: i64 = seen["by_change"].as_array().unwrap().iter().map(|c| c["amount_minor"].as_i64().unwrap()).sum();
    assert_eq!(whole - seen["previous_minor"].as_i64().unwrap(), by_change, "every cent of the change: {seen}");

    w.say_start(run).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    let billed: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT m.id, coalesce(sum(l.net_minor), 0)::bigint FROM memberships.membership m LEFT JOIN billing.invoice_line l ON l.membership_id = m.id GROUP BY m.id ORDER BY m.id",
    )
    .fetch_all(&w.pool)
    .await
    .unwrap();
    assert_eq!(billed, said, "what is on the bills");

    let found = check::check(&mut w.pool.acquire().await.unwrap(), run).await.unwrap();
    let listed: Vec<(&str, i64)> = found.listed.iter().map(|l| (l.reason.as_str(), l.amount_minor)).collect();
    assert!(listed.is_empty(), "the check lists {listed:?}");
    assert_eq!(found.billed.iter().map(|b| b.amount_minor).sum::<i64>(), whole, "the check");

    // Another run finds nothing left, so nothing is billed a second time.
    let again = w.looked(false).await;
    assert_eq!(w.get(&format!("/v1/billing/runs/{again}")).await["net_minor"], 0);
    let mut out = Vec::new();
    for n in 0..w.accounts.len() {
        let id = membership(w, n).await;
        out.push(billed.iter().find(|b| b.0 == id).unwrap().1);
    }
    out
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_a_new_price_an_extra_and_free_days(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let freeze = What::Freeze { until: Some(on(20)), code: "ordinary".into(), fee_minor: 1_000, once_on: None, extends: true, note: None };
    change(&w, 0, on(11), freeze).await;
    let id = membership(&w, 1).await;
    let plan: Uuid = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    let raised = What::Price { plan_id: plan, amount_minor: 15_900, reason: "list_price".into(), note: None, approved_by: None, until: None };
    change(&w, 1, on(15), raised).await;
    let locker =
        What::AddAddon { addon_id: Uuid::now_v7(), name: "Locker".into(), amount_minor: 1_500, cadence: Cadence::Monthly, until: None, while_frozen: true };
    change(&w, 2, on(1), locker).await;
    change(&w, 3, on(8), What::FreeDays { until: on(14) }).await;

    // Ten days, ten frozen ones and the rest. 14 days and the rest at the new price. Seven days, and the rest after seven free ones.
    let (frozen, raised, free) = match days_in_month() {
        28 => (4_607 + 357 + 3_686, 6_450 + 7_950, 3_225 + 6_450),
        29 => (4_448 + 345 + 4_004, 6_227 + 8_225, 3_113 + 6_673),
        30 => (4_300 + 333 + 4_300, 6_020 + 8_480, 3_010 + 6_880),
        _ => (4_161 + 323 + 4_578, 5_825 + 8_720, 2_912 + 7_075),
    };
    assert_eq!(agree(&w).await, [frozen, raised, 12_900 + 1_500, free, 12_900]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_year_is_billed_whole_when_it_begins(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (first, _) = month();
    // One year begins this month, and the other began last month under the old system.
    for (n, months) in [(0, 12), (1, 13)] {
        let id = membership(&w, n).await;
        let plan = Uuid::now_v7();
        sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Yearly', 'yearly')").bind(plan).execute(&w.pool).await.unwrap();
        let began = first - Months::new(months);
        let paid = began + Months::new(if n == 0 { 12 } else { 24 }) - Days::new(1);
        sqlx::query("UPDATE memberships.membership SET plan_id = $2, starts_on = $3, billed_through = $4 WHERE id = $1")
            .bind(id)
            .bind(plan)
            .bind(began)
            .bind(paid)
            .execute(&w.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE memberships.membership_price_line SET starts_on = $2, amount_minor = 120000 WHERE membership_id = $1")
            .bind(id)
            .bind(began)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    assert_eq!(agree(&w).await, [120_000, 0]);
    let to: NaiveDate = sqlx::query_scalar("SELECT last_day FROM billing.billed_days").fetch_one(&w.pool).await.unwrap();
    assert_eq!(to, first + Months::new(12) - Days::new(1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_year_that_began_long_ago_with_nothing_recorded_is_named(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Yearly', 'yearly')").bind(w.club).execute(&w.pool).await.unwrap();
    // It began five months ago, and nobody knows whether the old system took the money.
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET plan_id = $2, billed_through = NULL WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let run = w.billed().await;
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE, "nobody is charged for a guess");
    let found = check::check(&mut w.pool.acquire().await.unwrap(), run).await.unwrap();
    let listed: Vec<(Uuid, &str, i64)> = found.listed.iter().map(|l| (l.account_id, l.reason.as_str(), l.days)).collect();
    assert_eq!(listed, [(w.accounts[0], "no_last_day", days_in_month())]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_price_is_not_a_price_of_nothing(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let set = |sql: &'static str, n: usize| sqlx::query(sql).bind(w.accounts[n]).execute(&w.pool);
    set("UPDATE memberships.membership_price_line SET amount_minor = 0 WHERE membership_id = (SELECT id FROM memberships.membership WHERE account_id = $1)", 0)
        .await
        .unwrap();
    set("DELETE FROM memberships.membership_price_line WHERE membership_id = (SELECT id FROM memberships.membership WHERE account_id = $1)", 1).await.unwrap();
    let run = w.billed().await;
    assert_eq!(w.provider_took().await, PRICE);
    let found = check::check(&mut w.pool.acquire().await.unwrap(), run).await.unwrap();
    let listed: Vec<(Uuid, &str, i64)> = found.listed.iter().map(|l| (l.account_id, l.reason.as_str(), l.days)).collect();
    assert_eq!(listed, [(w.accounts[1], "no_price", days_in_month())]);
    assert_eq!(found.excused.iter().map(|t| (t.key.as_str(), t.count)).collect::<Vec<_>>(), [("free", 1)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn prices_and_freezes_that_were_brought_along_count(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let (first, last) = month();
    // A free month, a lower price for ten days, and another price from the 16th on.
    for (n, from, to, amount) in [(0, first, Some(last), 0), (1, first, Some(on(10)), 9_900), (2, on(16), None, 15_000)] {
        sqlx::query("INSERT INTO memberships.brought_price (id, membership_id, starts_on, ends_on, amount_minor) VALUES (gen_random_uuid(), $1, $2, $3, $4)")
            .bind(membership(&w, n).await)
            .bind(from)
            .bind(to)
            .bind(amount)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) VALUES (gen_random_uuid(), $1, $2, $3)")
        .bind(membership(&w, 3).await)
        .bind(first - Days::new(20))
        .bind(on(10))
        .execute(&w.pool)
        .await
        .unwrap();
    // The first ten days and the rest. The first 15 days and the rest. Only the days after the freeze.
    let (lower, later, frozen) = match days_in_month() {
        28 => (3_535 + 8_293, 6_910 + 6_965, 12_900 - 4_607),
        29 => (3_413 + 8_452, 6_672 + 7_242, 12_900 - 4_448),
        30 => (3_300 + 8_600, 6_450 + 7_500, 12_900 - 4_300),
        _ => (3_193 + 8_739, 6_241 + 7_742, 12_900 - 4_161),
    };
    assert_eq!(agree(&w).await, [0, lower, later, frozen, 12_900]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_pays_its_half_until_the_middle_of_the_month(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (company_id, agreement_id) = company(&w).await;
    let share = |until| What::StartShare { agreement_id, company_id, company: "Gull Boatyard".into(), basis_points: 5_000, until };
    change(&w, 0, on(1), share(Some(on(15)))).await;
    assert_eq!(agree(&w).await, [PRICE, PRICE], "payer and company together pay the whole");

    let theirs: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(i.total_minor), 0)::bigint FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.company_id = $1",
    )
    .bind(company_id)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(theirs, PRICE * 15 / days_in_month() / 2);
    assert_eq!(w.provider_took().await, PRICE * 2 - theirs, "the member is charged for the rest only");
    let list = w.get("/v1/billing/companies").await;
    assert_eq!((list[0]["name"].as_str(), list[0]["owes_minor"].as_i64()), (Some("Gull Boatyard"), Some(theirs)), "{list}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn leaving_early_is_paid_exactly_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let made = change(&w, 0, on(21), What::BuyOut { asked_on: on(3), fee_minor: 5_000 }).await;
    // It is more than such a fee ever was here, so a person says first that it is right.
    let path = format!("/v1/billing/runs/{}", w.looked(false).await);
    let price = w.get(&path).await["prices"][0].clone();
    assert_eq!((&price["kind"], &price["price_minor"]), (&json!("fee"), &json!(5_000)));
    w.done("POST", &format!("{path}/prices"), json!({ "about_id": price["about_id"], "price_minor": 5_000, "is_right": true })).await;
    let billed = agree(&w).await;
    assert_eq!(billed, [PRICE * 20 / days_in_month() + 5_000]);
    let keys: Vec<String> = sqlx::query_scalar("SELECT once_key FROM billing.invoice_line WHERE once_key LIKE 'once:%'").fetch_all(&w.pool).await.unwrap();
    assert_eq!(keys, [format!("once:{made}")]);
    // The month after finds nothing left of it either.
    let next = w.done("POST", "/v1/billing/runs", json!({ "club_id": w.club, "month": month().0 + Months::new(1) })).await;
    let next: Uuid = next["id"].as_str().unwrap().parse().unwrap();
    runs::preview(&crate::common::program(&w.app).await, next).await.unwrap();
    assert_eq!(w.get(&format!("/v1/billing/runs/{next}")).await["net_minor"], 0);
    let copy = sqlx::query(
        "INSERT INTO billing.invoice_line (id, invoice_id, position, description, net_minor, tax_minor, tax_category, ledger_code, membership_id, once_key)
         SELECT gen_random_uuid(), invoice_id, 9, 'again', 0, 0, tax_category, ledger_code, membership_id, once_key FROM billing.invoice_line WHERE once_key LIKE 'once:%'",
    );
    assert!(copy.execute(&w.pool).await.is_err(), "the database refuses a second one");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_that_costs_something_once_is_billed_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let once = |until: Option<NaiveDate>| What::Freeze { until, code: "ordinary".into(), fee_minor: 1_000, once_on: Some(on(11)), extends: true, note: None };
    let made = change(&w, 0, on(11), once(Some(on(20)))).await;
    // The other one goes on past the end of the month, and is ended early in the next.
    change(&w, 1, on(11), once(Some(month().1 + Days::new(40)))).await;
    let n = days_in_month();
    let live = PRICE * 10 / n;
    assert_eq!(agree(&w).await, [PRICE - (PRICE * 20 / n - live) + 1_000, live + 1_000]);
    change(&w, 1, month().1 + Days::new(1), What::Unfreeze).await;

    let next = w.done("POST", "/v1/billing/runs", json!({ "club_id": w.club, "month": month().0 + Months::new(1) })).await;
    let next: Uuid = next["id"].as_str().unwrap().parse().unwrap();
    runs::preview(&w.app, next).await.unwrap();
    assert_eq!(w.get(&format!("/v1/billing/runs/{next}")).await["net_minor"], PRICE * 2, "the cost of the freeze is not asked for again");

    // It is on a bill, so taking the freeze back would leave the money behind.
    let version: i32 =
        sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    let desk = common::with_person(&w.app, &["memberships.sell"]).await.with("idempotency-key", "once").with("if-match", &format!("\"{version}\""));
    let no = desk.send("POST", &format!("/v1/membership-changes/{made}/undo"), Some(json!({}))).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_called_off_after_the_preview_waits_for_another_look(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let locker =
        What::AddAddon { addon_id: Uuid::now_v7(), name: "Locker".into(), amount_minor: 1_500, cadence: Cadence::Monthly, until: None, while_frozen: true };
    let made = change(&w, 0, on(1), locker).await;
    let run = w.started().await;
    sqlx::query("UPDATE memberships.membership_change SET state = 'undone', undone_at = now(), undone_by = $2 WHERE id = $1")
        .bind(made)
        .bind(actor())
        .execute(&w.pool)
        .await
        .unwrap();
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE, "only the one that did not change");
    let found = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!((found["listed"][0]["reason"].as_str(), found["listed"].as_array().unwrap().len()), (Some("not_billed"), 1), "{found}");

    let run = w.billed().await;
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE * 2, "and then without the extra");
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}/check")).await["listed"], json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_is_shared_in_one_way_only(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (company, agreement) = company(&w).await;
    let share = |id: Uuid| {
        sqlx::query("INSERT INTO memberships.membership_share (membership_id, agreement_id, company_id, basis_points, starts_on) VALUES ($1, $2, $3, 5000, '2020-01-01')")
            .bind(id)
            .bind(agreement)
            .bind(company)
            .execute(&w.pool)
    };
    let (one, two) = (membership(&w, 0).await, membership(&w, 1).await);
    let fixed = |id: Uuid| json!({ "membership_id": id, "company_id": company, "amount_minor": 4_000, "starts_on": "2020-01-01" });
    share(one).await.unwrap();
    let r = w.ask("POST", "/v1/billing/splits", fixed(one)).await;
    assert!(r.status == StatusCode::CONFLICT && r.body.to_string().contains("would both pay"), "{} {}", r.status, r.body);
    w.done("POST", "/v1/billing/splits", fixed(two)).await;
    assert_eq!(share(two).await.unwrap_err().as_database_error().unwrap().constraint(), Some("shared_one_way"));
    let part = json!({ "membership_id": two, "company_id": company, "share_ppm": 500_000, "starts_on": "2020-01-01" });
    let r = w.ask("POST", "/v1/billing/splits", part).await;
    assert!(r.status == StatusCode::UNPROCESSABLE_ENTITY && r.body.to_string().contains("by an agreement"), "{} {}", r.status, r.body);
}
