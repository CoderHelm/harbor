//! Days that were billed and cost something else now are settled by the next bill, once.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::panic::{AssertUnwindSafe, resume_unwind};

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, change, club, days_in_month, dispute, membership, month, on, paid, send, world};
use chrono::{Days, Months};
use common::club::ruled;
use common::{Client, app, with_key, with_person};
use futures_util::FutureExt;
use harbor::billing::provider::{About, Outcome};
use harbor::billing::{check, payments, runs, stops};
use harbor_core::membership::What;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// What days of this month cost at a price: the running share at the last less the one before the first.
fn share(price: i64, from: i64, to: i64) -> i64 {
    price * to / days_in_month() - price * (from - 1) / days_in_month()
}

fn freeze(until: u64, fee_minor: i64) -> What {
    What::Freeze { until: Some(on(until)), code: "ordinary".into(), fee_minor, once_on: None, extends: false, note: None }
}

async fn undo(w: &World, change: Uuid) {
    let sql = "UPDATE memberships.membership_change SET state = 'undone', undone_at = now(), undone_by = made_by WHERE id = $1";
    assert_eq!(sqlx::query(sql).bind(change).execute(&w.pool).await.unwrap().rows_affected(), 1);
}

async fn price(w: &World, n: usize, amount_minor: i64) -> What {
    let plan_id = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
    What::Price { plan_id, amount_minor, reason: "list_price".into(), note: None, approved_by: None, until: None }
}

/// Bills the month after this one, and gives what the preview said.
async fn next_month(w: &World) -> Value {
    let run = w.looked_at(month().0 + Months::new(1), false).await;
    let seen = w.get(&format!("/v1/billing/runs/{run}")).await;
    w.say_start(run).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    seen
}

async fn found(w: &World, run: Uuid) -> check::RunCheck {
    check::check(&mut w.pool.acquire().await.unwrap(), run).await.unwrap()
}

/// What an account has paid, less what it has left as credit, with what it still owes.
async fn paid_for(w: &World, n: usize) -> i64 {
    let taken: i64 = sqlx::query_scalar("SELECT coalesce(sum(taken_minor), 0)::bigint FROM billing.payment WHERE account_id = $1 AND state = 'paid'")
        .bind(w.accounts[n])
        .fetch_one(&w.pool)
        .await
        .unwrap();
    taken + w.owes(n).await - w.credit(n).await
}

/// Every correction of a club, in order.
async fn corrections(w: &World) -> Vec<(String, i64, i64)> {
    sqlx::query_as("SELECT c.how, c.net_minor, c.tax_minor FROM billing.correction c JOIN billing.billed_days d ON d.id = c.billed_days_id WHERE d.club_id = $1 ORDER BY c.id")
        .bind(w.club)
        .fetch_all(&w.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_of_billed_days_is_a_line_on_the_next_bill(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let run = w.billed().await;
    change(&w, 0, on(11), freeze(20, 0)).await;
    let back = share(PRICE, 11, 20);
    let c = found(&w, run).await;
    assert_eq!(c.corrected_next.iter().map(|l| (l.account_id, l.amount_minor)).collect::<Vec<_>>(), [(w.accounts[0], -back)]);
    assert!(c.listed.is_empty(), "nobody has to do anything");

    let seen = next_month(&w).await;
    assert_eq!(seen["corrections"], json!({ "count": 1, "less_minor": -back, "more_minor": 0, "to_credit_minor": 0 }));
    assert_eq!(seen["total_minor"], json!(PRICE * 2 - back));
    assert_eq!((paid_for(&w, 0).await, paid_for(&w, 1).await), (PRICE * 2 - back, PRICE * 2));
    assert_eq!(w.credit(0).await, 0);
    let words = w.text("SELECT l.description FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE i.club_id = $1 AND l.correction_id IS NOT NULL").await;
    assert_eq!(words, [format!("One Club, {} 11 to 20, frozen", month().0.format("%b"))]);

    // Nothing is left for another run.
    assert_eq!(next_month(&w).await["corrections"]["count"], 0);
    assert_eq!(corrections(&w).await, [("bill".to_string(), -back, 0)]);
    assert!(found(&w, run).await.corrected_next.is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_change_settles_only_what_is_new(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let first = change(&w, 0, on(11), freeze(20, 0)).await;
    w.billed().await;
    // No bill was left to take it off.
    assert_eq!(w.credit(0).await, share(PRICE, 11, 20));
    let raised = price(&w, 0, 15_900).await;
    change(&w, 0, on(21), raised).await;
    w.billed().await;
    let more = share(15_900, 21, days_in_month()) - share(PRICE, 21, days_in_month());
    assert_eq!(corrections(&w).await, [("credit".to_string(), -share(PRICE, 11, 20), 0), ("bill".to_string(), more, 0)]);
    assert_eq!(paid_for(&w, 0).await, PRICE - share(PRICE, 11, 20) + more);
    // The freeze was a mistake, so the days are owed again.
    undo(&w, first).await;
    w.billed().await;
    assert_eq!(paid_for(&w, 0).await, PRICE + more);
    w.sound().await;
}

/// Somebody whose days cost less and has a bill, one who has none to take it off, one whose days cost more, and one who left.
async fn changed(app: harbor::app::App, name: &str) -> (World, [i64; 4]) {
    let w = club(app, name, &["good"; 4]).await;
    w.billed().await;
    change(&w, 0, on(6), freeze(15, 1_000)).await;
    change(&w, 1, on(1), freeze(28, 0)).await;
    let raised = price(&w, 2, 15_900).await;
    change(&w, 2, on(9), raised).await;
    sqlx::query("UPDATE memberships.membership SET ends_on = $2 WHERE account_id = $1").bind(w.accounts[3]).bind(on(10)).execute(&w.pool).await.unwrap();
    let owed = [
        PRICE - share(PRICE, 6, 15) + share(1_000, 6, 15),
        PRICE - share(PRICE, 1, 28),
        share(PRICE, 1, 8) + share(15_900, 9, days_in_month()),
        share(PRICE, 1, 10),
    ];
    (w, owed)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn killed_at_any_step_every_correction_is_made_once(pool: PgPool) {
    let app = app(pool);
    let mut steps = 0;
    for n in 1.. {
        let round = AssertUnwindSafe(killed_at(&app, n)).catch_unwind().await;
        match round {
            Ok(true) => break,
            Ok(false) => steps += 1,
            Err(why) => {
                println!("{}", as_it_stands(&app, n).await);
                resume_unwind(why);
            }
        }
    }
    assert!(steps > 15, "it was killed at only {steps} places");
}

/// What a round left behind, when it went wrong: how far its runs came, every correction, and what the books say of each payer.
async fn as_it_stands(app: &harbor::app::App, n: usize) -> String {
    let all: Vec<Value> = sqlx::query_scalar(
        "WITH c AS (SELECT id FROM platform.club ORDER BY created_at DESC, id DESC LIMIT 1)
         SELECT jsonb_build_object('run', r.state, 'why', r.failure, 'tries', (SELECT tries FROM billing.run_work WHERE run_id = r.id), 'payers', (SELECT jsonb_object_agg(x.state, x.n) FROM (SELECT state, count(*) AS n FROM billing.run_item WHERE run_id = r.id GROUP BY state) x))
           FROM billing.run r WHERE r.club_id IN (SELECT id FROM c)
         UNION ALL SELECT jsonb_build_object('correction', x.how, 'net', x.net_minor, 'tax', x.tax_minor, 'times', count(*), 'days', d.first_day || ' to ' || d.last_day)
           FROM billing.correction x JOIN billing.billed_days d ON d.id = x.billed_days_id WHERE d.club_id IN (SELECT id FROM c) GROUP BY x.how, x.net_minor, x.tax_minor, d.id
         UNION ALL SELECT jsonb_build_object('payer', a.n, 'books', (SELECT jsonb_object_agg(l.ledger_code, l.minor) FROM (SELECT ledger_code, sum(amount_minor) AS minor FROM billing.ledger_entry WHERE account_id = a.id GROUP BY 1) l),
             'payments', (SELECT jsonb_agg(jsonb_build_array(p.state, p.amount_minor) ORDER BY p.id) FROM billing.payment p WHERE p.account_id = a.id))
           FROM (SELECT id, row_number() OVER (ORDER BY id) AS n FROM billing.account WHERE club_id IN (SELECT id FROM c)) a",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap_or_else(|e| vec![json!({ "not readable": e.to_string() })]);
    let lines: Vec<String> = all.iter().map(Value::to_string).collect();
    format!("stopped at step {n}, and then again at {}\n{}", 1 + n % 5, lines.join("\n"))
}

/// One round of its own: a run killed at the step, killed again, and then left to end. Whether it ended before that step.
async fn killed_at(app: &harbor::app::App, n: usize) -> bool {
    let (w, owed) = changed(app.clone(), &format!("c{n}x")).await;
    let run = w.started().await;
    // The worker does this on a thread of the usual size.
    assert!(size_of_val(&runs::bill(&crate::common::program(app).await, run, None)) < 16 * 1024);
    let finished = stops::run(n, runs::bill(&crate::common::program(app).await, run, None)).await;
    if finished.is_none() {
        w.nobody_at_a_run().await;
        if stops::run(1 + n % 5, runs::bill(&crate::common::program(app).await, run, None)).await.is_none() {
            w.nobody_at_a_run().await;
            assert!(runs::bill(&crate::common::program(app).await, run, None).await.unwrap());
        }
    }
    payments::loose_ends(&crate::common::program(app).await, w.club, None).await.unwrap();
    w.sound().await;
    for (account, owed) in owed.iter().enumerate() {
        assert_eq!(paid_for(&w, account).await, *owed, "stop {n}");
        assert_eq!(w.owes(account).await, 0, "stop {n}");
    }
    assert_eq!(corrections(&w).await.len(), 4, "stop {n}");
    // The one who left has no bill to come.
    let left = found(&w, run).await.credit_left;
    assert_eq!(left.iter().map(|l| (l.account_id, l.amount_minor)).collect::<Vec<_>>(), [(w.accounts[3], PRICE - owed[3])], "stop {n}");
    finished.is_some()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn workers_at_once_make_a_correction_once(pool: PgPool) {
    let app = app(pool);
    let (w, owed) = changed(app.clone(), "a").await;
    let run = w.started().await;
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let app = app.clone();
            tokio::spawn(async move { runs::bill(&crate::common::program(&app).await, run, None).await })
        })
        .collect();
    for worker in workers {
        assert!(worker.await.unwrap().unwrap());
    }
    payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
    w.sound().await;
    assert_eq!(corrections(&w).await.len(), 4);
    for (account, owed) in owed.iter().enumerate() {
        assert_eq!(paid_for(&w, account).await, *owed);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_refuses_the_same_correction_again(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    change(&w, 0, on(11), freeze(20, 0)).await;
    w.billed().await;
    let copy = "INSERT INTO billing.correction (id, billed_days_id, account_id, tax_category, ledger_code, was_net_minor, was_tax_minor, net_minor, tax_minor, how, given_id, run_id, made_of)
      SELECT gen_random_uuid(), billed_days_id, account_id, tax_category, ledger_code, was_net_minor, was_tax_minor, net_minor, tax_minor, 'given', run_id, run_id, made_of FROM billing.correction";
    let e = sqlx::query(copy).execute(&w.pool).await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().constraint(), Some("corrected_once"));
    // One that is on no bill is refused when it is saved.
    let alone = "INSERT INTO billing.correction (id, billed_days_id, account_id, tax_category, ledger_code, was_net_minor, was_tax_minor, net_minor, tax_minor, how, run_id, made_of)
      SELECT gen_random_uuid(), billed_days_id, account_id, tax_category, ledger_code, was_net_minor + net_minor, 0, 5, 0, 'bill', run_id, made_of FROM billing.correction";
    assert!(sqlx::query(alone).execute(&w.pool).await.unwrap_err().to_string().contains("on no bill"));
    assert!(sqlx::query("DELETE FROM billing.correction").execute(&w.pool).await.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_a_person_gave_back_already_counts(pool: PgPool) {
    let w = world(app(pool), &["good"; 4]).await;
    let run = w.billed().await;
    let back = share(PRICE, 11, 20);
    let give = |n: usize, body: Value| {
        let path = format!("/v1/billing/accounts/{}/credit", w.accounts[n]);
        let w = &w;
        async move { w.done("POST", &path, body).await }
    };
    // For these days, for something else, and without a word. The last one gets a credit note on the bill itself.
    give(0, json!({ "amount_minor": back, "reason": "Frozen too late", "membership_id": membership(&w, 0).await })).await;
    give(1, json!({ "amount_minor": 1_000, "reason": "Locker broken", "something_else": true })).await;
    give(2, json!({ "amount_minor": 1_000, "reason": "Sorry" })).await;
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[3]).fetch_one(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": 1_500, "reason": "Frozen too late" })).await;
    for n in 0..4 {
        change(&w, n, on(11), freeze(20, 0)).await;
    }
    let c = found(&w, run).await;
    assert_eq!(c.listed.iter().map(|l| (l.account_id, l.reason.as_str())).collect::<Vec<_>>(), [(w.accounts[2], "credit_unclear")]);
    let credit = c.listed[0].credit_id.unwrap();

    w.billed().await;
    let credits = |n: usize| w.credit(n);
    assert_eq!((credits(0).await, credits(1).await, credits(2).await, credits(3).await), (back, back + 1_000, 1_000, back));

    // Now somebody says that it was for those days.
    w.done("POST", &format!("/v1/billing/credits/{credit}"), json!({ "membership_id": membership(&w, 2).await })).await;
    w.billed().await;
    w.billed().await;
    assert_eq!(w.credit(2).await, back);
    assert!(found(&w, run).await.listed.is_empty());
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_another_system_billed_are_only_named(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    change(&w, 0, month().0 - Days::new(5), freeze(3, 0)).await;
    let run = w.billed().await;
    assert_eq!(paid_for(&w, 0).await, share(PRICE, 4, days_in_month()));
    let c = found(&w, run).await;
    assert_eq!(c.old_days.iter().map(|l| (l.account_id, l.days, l.amount_minor)).collect::<Vec<_>>(), [(w.accounts[0], 5, 0)]);
    w.billed().await;
    assert!(corrections(&w).await.is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_corrected_while_the_payment_for_the_days_is_open(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "silent"]).await;
    let run = w.billed().await;
    let back = share(PRICE, 11, 20);
    for n in 0..3 {
        change(&w, n, on(11), freeze(20, 0)).await;
    }
    let (won, lost) = (w.last(0).await.0, w.last(1).await.0);
    assert_eq!(w.notice(dispute(won, PRICE, "open"), "a").await, StatusCode::OK);
    assert_eq!(w.notice(dispute(lost, PRICE, "lost"), "b").await, StatusCode::OK);
    w.billed().await;
    assert!(corrections(&w).await.is_empty());
    let c = found(&w, run).await;
    let listed: Vec<(Uuid, &str, i64)> = c.listed.iter().map(|l| (l.account_id, l.reason.as_str(), l.amount_minor)).collect();
    assert_eq!(listed, [(w.accounts[0], "payment_open", -back), (w.accounts[1], "payment_open", -back), (w.accounts[2], "unknown", PRICE)]);

    // The dispute is won, so the days are paid and can be put right.
    assert_eq!(w.notice(dispute(won, PRICE, "won"), "c").await, StatusCode::OK);
    w.billed().await;
    assert_eq!(corrections(&w).await, [("credit".to_string(), -back, 0)]);
    assert_eq!(w.credit(0).await, back);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_correction_is_taxed_as_the_days_were(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let rate = |rate_ppm: i64, starts_on: chrono::NaiveDate| json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": rate_ppm, "starts_on": starts_on } });
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(rate(80_000, month().0 - Months::new(12))).await;
    sqlx::query("UPDATE billing.club_settings SET default_tax = 'sales' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    w.billed().await;
    assert_eq!(paid_for(&w, 0).await, PRICE + 1_032);
    w.set(rate(100_000, month().0 + Months::new(1))).await;
    change(&w, 0, on(11), freeze(20, 0)).await;
    let back = share(PRICE, 11, 20);
    // 8 percent of what is left, to the nearest cent, was owed. 10 percent is for the next month only.
    let tax = ((PRICE - back) * 80_000 + 500_000) / 1_000_000 - 1_032;
    next_month(&w).await;
    assert_eq!(corrections(&w).await, [("bill".to_string(), -back, tax)]);
    assert_eq!(paid_for(&w, 0).await, PRICE + 1_032 - back + tax + PRICE + 1_290);
}

/// Many changes, taken back and made again, with runs between them that are killed anywhere. Each day is worked out here by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_changes_every_day_is_paid_once(pool: PgPool) {
    #[derive(Clone, Copy)]
    enum Did {
        Froze(i64),
        /// The same, at a cost for all of it together.
        FrozeOnce(i64),
        Free,
        Price(i64),
    }
    let app = app(pool);
    let w = world(app.clone(), &["good"; 6]).await;
    w.billed().await;
    let mut seed: u64 = 20_301;
    let mut pick = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    // By account, for each stretch of four days: what was done to it, and the change that did it.
    let mut done: Vec<Vec<Option<(Did, Uuid)>>> = vec![vec![None; 7]; w.accounts.len()];
    for round in 0..25 {
        for _ in 0..3 {
            let (n, slot) = (pick(6) as usize, pick(7) as usize);
            // A cost that is on a bill keeps its change from being undone.
            if matches!(done[n][slot], Some((Did::FrozeOnce(_), _))) {
                continue;
            }
            if let Some((_, id)) = done[n][slot].take() {
                undo(&w, id).await;
                continue;
            }
            let (from, to) = (slot as u64 * 4 + 1, slot as u64 * 4 + 4);
            let did = match pick(5) {
                0 => Did::Froze(0),
                4 if pick(3) == 0 => Did::FrozeOnce(700),
                1 => Did::Froze(1_000),
                2 => Did::Free,
                _ => Did::Price(9_000 + pick(9_000) as i64),
            };
            let what = match did {
                Did::Froze(fee) => freeze(to, fee),
                Did::FrozeOnce(fee_minor) => {
                    What::Freeze { until: Some(on(to)), code: "ordinary".into(), fee_minor, once_on: Some(on(from)), extends: false, note: None }
                }
                Did::Free => What::FreeDays { until: on(to) },
                Did::Price(minor) => price(&w, n, minor).await,
            };
            done[n][slot] = Some((did, change(&w, n, on(from), what).await));
        }
        let run = w.started().await;
        if stops::run(1 + pick(60) as usize, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none() {
            w.nobody_at_a_run().await;
            assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
        }
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        for (n, slots) in done.iter().enumerate() {
            let mut at = PRICE;
            let once = slots.iter().flatten().map(|d| if let Did::FrozeOnce(fee) = d.0 { fee } else { 0 });
            let mut owed = once.sum();
            for day in 1..=days_in_month() {
                let did = slots.get((day as usize - 1) / 4).copied().flatten().map(|d| d.0);
                if let Some(Did::Price(minor)) = did {
                    at = minor;
                }
                owed += match did {
                    Some(Did::Froze(fee)) => share(fee, day, day),
                    Some(Did::Free | Did::FrozeOnce(_)) => 0,
                    _ => share(at, day, day),
                };
            }
            assert_eq!((paid_for(&w, n).await, w.owes(n).await), (owed, 0), "round {round}, account {n}");
        }
        w.sound().await;
    }
    assert_eq!(
        w.provider_took().await,
        w.number("SELECT coalesce(sum(taken_minor), 0)::bigint FROM billing.payment WHERE club_id = $1 AND state = 'paid'").await
    );
}

/// The sum the desk is told is the sum the next run takes, to the cent, with what the freeze gives back for days that were paid.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_sum_said_at_the_desk_is_the_sum_that_is_taken(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    ruled(&w.pool, "freeze_policy", Some("ordinary"), json!({ "monthly_fee": { "amount_minor": 1500, "currency": "USD" } })).await;
    w.billed().await;
    let before = w.provider_took().await;
    let id = membership(&w, 0).await;
    let desk = with_person(&w.app, &["memberships.read", "memberships.sell", "memberships.write", "people.read"]).await;
    let today = harbor::billing::settings::today("America/New_York");
    let until = month().0 + Months::new(2);
    let ask = json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": today, "until": until, "reason": "Asked at the desk" });
    let seen = desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask.clone())).await;
    assert_eq!(seen.status, StatusCode::OK, "{}", seen.body);
    let made = send(&desk, "POST", &format!("/v1/memberships/{id}/changes"), ask, seen.body["version"].as_i64()).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);

    // The rest of this month was paid at the price and is owed at the fee.
    let day = (today - month().0).num_days() + 1;
    let too_much = share(PRICE, day, days_in_month()) - share(1_500, day, days_in_month());
    assert_eq!((&seen.body["paid_ahead_minor"], &seen.body["paid_elsewhere_minor"]), (&json!(too_much), &json!(0)));
    let next = &seen.body["after"]["next_payment"];
    let parts: i64 = next["parts"].as_array().unwrap().iter().map(|p| p["amount_minor"].as_i64().unwrap()).sum();
    assert_eq!(next["amount_minor"].as_i64(), Some(parts), "the parts add up: {next}");
    assert_eq!(next["amount_minor"].as_i64(), Some((1_500 - too_much).max(0)), "{next}");
    next_month(&w).await;
    assert_eq!(Some(w.provider_took().await - before), next["amount_minor"].as_i64(), "taken is what was said");
    assert_eq!(paid_for(&w, 0).await, PRICE - too_much + 1_500, "every day is paid once");
}

/// A freeze from today, as the desk asks about it, and what the rest of this month costs less by it.
async fn asked(w: &World, n: usize) -> (Value, i64) {
    asked_by(w, &w.desk, n).await
}

async fn asked_by(w: &World, who: &Client, n: usize) -> (Value, i64) {
    let today = harbor::billing::settings::today("America/New_York");
    let ask = json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": today, "until": month().0 + Months::new(2), "reason": "Asked at the desk" });
    let seen = who.send("POST", &format!("/v1/memberships/{}/changes/preview", membership(w, n).await), Some(ask)).await;
    assert_eq!(seen.status, StatusCode::OK, "{}", seen.body);
    let day = (today - month().0).num_days() + 1;
    (seen.body, share(PRICE, day, days_in_month()) - share(1_500, day, days_in_month()))
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_says_what_waits_and_why(pool: PgPool) {
    let mut w = world(app(pool), &["good", "good", "silent", "good"]).await;
    w.desk = with_person(&w.app, &[EVERYTHING, &["memberships.read", "memberships.sell", "memberships.write"]].concat()).await;
    sqlx::query("UPDATE memberships.policy SET freeze_fee_minor = 1500").execute(&w.pool).await.unwrap();
    w.billed().await;
    assert_eq!(asked(&w, 0).await.0["held_back"], json!([]), "nothing waits when the days are paid");
    assert_eq!(w.notice(dispute(w.last(0).await.0, PRICE, "open"), "a").await, StatusCode::OK);
    assert_eq!(w.notice(dispute(w.last(1).await.0, PRICE, "lost"), "b").await, StatusCode::OK);
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[3]), json!({ "amount_minor": 1_000, "reason": "Sorry" })).await;
    let given = harbor::billing::settings::today("America/New_York");
    let ends = [
        ("dispute", ", once the dispute is settled.".to_string()),
        ("paid", ", once the open bill for them is paid.".to_string()),
        ("answer", ", once the payment has an answer.".to_string()),
        ("credit", format!(", unless the credit of 10.00 USD from {given} was for them. Someone has to say so under Billing runs.")),
    ];
    // Who cannot see the payments learns that something waits, and not what became of them.
    let blind = with_person(&w.app, &["memberships.read", "memberships.sell"]).await;
    for (n, (waits_for, end)) in ends.into_iter().enumerate() {
        let (seen, back) = asked(&w, n).await;
        let text = format!("{} USD back for days already billed{end}", harbor_core::money::format(back, "USD"));
        assert_eq!(seen["held_back"], json!([{ "waits_for": waits_for, "amount_minor": back, "text": text, "person_id": null }]));
        let (less, _) = asked_by(&w, &blind, n).await;
        let (waits_for, end) = if n == 3 { ("billing", "once Billing has looked at it.") } else { ("payment", "once the payment for them is settled.") };
        let text = format!("{} USD back for days already billed, {end}", harbor_core::money::format(back, "USD"));
        assert_eq!(less["held_back"], json!([{ "waits_for": waits_for, "amount_minor": back, "text": text, "person_id": null }]));
        // It is in no other sum. The credit that was given pays the next bill as before.
        let next = 1_500 - if n == 3 { 1_000 } else { 0 };
        assert_eq!((&seen["paid_ahead_minor"], &seen["after"]["next_payment"]["amount_minor"]), (&json!(0), &json!(next)), "{waits_for}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_says_that_days_of_another_club_are_settled_by_hand(pool: PgPool) {
    let app = app(pool);
    let mut w = club(app.clone(), "a", &["good"]).await;
    let there = club(app, "b", &[]).await;
    w.desk = with_person(&w.app, &[EVERYTHING, &["memberships.read", "memberships.sell", "memberships.write"]].concat()).await;
    sqlx::query("UPDATE memberships.policy SET freeze_fee_minor = 1500").execute(&w.pool).await.unwrap();
    w.billed().await;
    let today = harbor::billing::settings::today("America/New_York");
    let path = format!("/v1/memberships/{}/changes", membership(&w, 0).await);
    let ask = json!({ "kind": "transfer_club", "club_id": there.club, "on": today, "reason": "Moved house" });
    let seen = w.desk.send("POST", &format!("{path}/preview"), Some(ask.clone())).await;
    assert_eq!((seen.status, &seen.body["held_back"]), (StatusCode::OK, &json!([])), "{}", seen.body);
    let made = send(&w.desk, "POST", &path, ask, seen.body["version"].as_i64()).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let (seen, back) = asked(&w, 0).await;
    let payer: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let sum = format!("{} USD back for days already billed at Tidewater a. Harbor doesn't give this back by itself.", harbor_core::money::format(back, "USD"));
    let text = format!("{sum} Open Payments, then choose More, Give credit.");
    assert_eq!(seen["held_back"], json!([{ "waits_for": "other_club", "amount_minor": back, "text": text, "person_id": payer }]));
    let blind = with_person(&w.app, &["memberships.read", "memberships.sell"]).await;
    let text = format!("{sum} Billing can give it as credit.");
    assert_eq!(asked_by(&w, &blind, 0).await.0["held_back"], json!([{ "waits_for": "other_club", "amount_minor": back, "text": text, "person_id": null }]));
    assert_eq!(seen["paid_ahead_minor"], 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_billed_in_another_currency_are_named_without_a_sum(pool: PgPool) {
    let app = app(pool);
    let mut w = club(app.clone(), "a", &["good"]).await;
    let there = club(app, "b", &[]).await;
    w.desk = with_person(&w.app, &[EVERYTHING, &["memberships.read", "memberships.sell", "memberships.write"]].concat()).await;
    sqlx::query("UPDATE memberships.policy SET freeze_fee_minor = 1500").execute(&w.pool).await.unwrap();
    let run = w.billed().await;
    sqlx::query("UPDATE platform.club SET currency = 'EUR' WHERE id = $1").bind(there.club).execute(&w.pool).await.unwrap();
    let account_id = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) SELECT $1, person_id, $2, 'EUR' FROM billing.account WHERE id = $3")
        .bind(account_id)
        .bind(there.club)
        .bind(w.accounts[0])
        .execute(&w.pool)
        .await
        .unwrap();
    // The number is the same in both, and it is still not the same money.
    let moved = What::TransferClub { from_club: w.club, club_id: there.club, account_id, currency: "EUR".into(), amount_minor: PRICE, published: None };
    change(&w, 0, harbor::billing::settings::today("America/New_York"), moved).await;
    let listed = found(&w, run).await.listed;
    assert_eq!(listed.iter().map(|l| (l.reason.as_str(), l.amount_minor)).collect::<Vec<_>>(), [("other_club", 0)]);
    assert!(listed[0].note.as_deref().unwrap().ends_with("These days were billed in USD, and the other club has another currency."));
    let (seen, _) = asked(&w, 0).await;
    let text = "Days billed in USD at Tidewater a are settled there.";
    assert_eq!(seen["held_back"], json!([{ "waits_for": "other_club", "amount_minor": null, "text": text, "person_id": null }]));
}

/// However it ends, the next run puts the days right without anybody, and once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_waited_is_put_right_by_itself_however_it_ends(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "silent", "silent", "good", "silent"]).await;
    let run = w.billed().await;
    let back = share(PRICE, 11, 20);
    let rest = share(PRICE, 11, days_in_month());
    let mut payments = Vec::new();
    for n in 0..7 {
        // The last two leave, so nothing else is billed for them any more.
        let what = if n < 5 { freeze(20, 0) } else { What::Cancel { asked_on: on(1) } };
        change(&w, n, on(11), what).await;
        payments.push(w.last(n).await.0);
    }
    for (n, state) in [(0, "open"), (1, "lost"), (2, "lost"), (5, "open")] {
        assert_eq!(w.notice(dispute(payments[n], PRICE, state), &format!("first {n}")).await, StatusCode::OK);
    }
    w.billed().await;
    assert!(corrections(&w).await.is_empty(), "everything waits");
    assert_eq!(found(&w, run).await.listed.len(), 7);

    // Won, paid in another way, and written off.
    for n in [0, 5] {
        assert_eq!(w.notice(dispute(payments[n], PRICE, "won"), &format!("won {n}")).await, StatusCode::OK);
    }
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[1], "amount_minor": PRICE, "how": "cash" })).await;
    let debts = w.get("/v1/billing/debts").await;
    let debt = debts["debts"].as_array().unwrap().iter().find(|d| d["account_id"] == json!(w.accounts[2])).unwrap()["id"].as_str().unwrap().to_string();
    let asked = w.done("POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "amount_minor": null, "reason": "Moved abroad" })).await;
    let other = with_person(&w.app, &["billing.read", "billing.refund"]).await;
    let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
    let r = send(&other, "POST", &path, json!({ "approve": true }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // Answered at last: paid, refused, and paid.
    for n in [3, 6] {
        assert_eq!(w.notice(paid(payments[n], PRICE), &format!("paid {n}")).await, StatusCode::OK);
    }
    let provider_ref = format!("demo_{}", payments[4].simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: "insufficient_funds".into(), text: "Not enough money".into() };
    let refused = About::Charge { reference: Some(payments[4]), provider_ref, outcome };
    assert_eq!(w.notice(refused, "refused 4").await, StatusCode::OK);

    for _ in 0..2 {
        w.billed().await;
        let mut stand = Vec::new();
        for n in 0..7 {
            stand.push(w.credit(n).await - w.owes(n).await);
        }
        // Whose bill was written off paid nothing, and whose card was refused owes only what is left.
        assert_eq!(stand, [back, back, 0, back, back - PRICE, rest, rest]);
    }
    w.sound().await;
}

/// Billed to the tenth of the month elsewhere, so this run bills the rest of it, and the desk says so.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_says_the_rest_of_a_month_that_was_billed_in_part(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let id = membership(&w, 0).await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE id = $1").bind(id).bind(on(10)).execute(&w.pool).await.unwrap();
    let desk = with_key(&w.app, &["memberships.read"]).await;
    let said = desk.get(&format!("/v1/memberships/{id}")).await.body["outlook"]["next_payment"]["amount_minor"].as_i64();
    let run = w.looked(false).await;
    let owed = w.get(&format!("/v1/billing/runs/{run}")).await["net_minor"].as_i64();
    assert_eq!(owed, Some(share(PRICE, 11, days_in_month())));
    assert_eq!(said, owed);
}

/// Billed to the last day of last month and frozen since, without a date. Harbor's first bill must not end the freeze.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_that_came_without_dates_stays(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    sqlx::query("UPDATE memberships.membership SET state = 'frozen' WHERE id = $1").bind(membership(&w, 0).await).execute(&w.pool).await.unwrap();
    w.billed().await;
    w.billed().await;
    next_month(&w).await;
    assert_eq!((w.provider_took().await, corrections(&w).await.len()), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_uses_what_a_correction_gave_back(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    sqlx::query("UPDATE memberships.membership SET ends_on = $2 WHERE account_id = $1").bind(w.accounts[0]).bind(on(10)).execute(&w.pool).await.unwrap();
    let run = w.billed().await;
    let back = w.credit(0).await;
    assert_eq!(back, share(PRICE, 11, days_in_month()));
    let payment = w.last(0).await.0;
    w.done("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "amount_minor": back, "reason": "Left on the tenth", "owes_less": false })).await;
    assert_eq!((w.credit(0).await, w.owes(0).await), (0, 0));
    assert!(found(&w, run).await.credit_left.is_empty());
    assert_eq!(w.provider_took().await, share(PRICE, 1, 10));
    w.sound().await;
}
