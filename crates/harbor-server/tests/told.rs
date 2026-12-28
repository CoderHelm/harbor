//! Nobody is charged more than they were told or knew in time. The promises are in docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, change, membership, month, send, world};
use chrono::{Days, Duration, NaiveDate, Utc};
use common::app;
use harbor::app::Job;
use harbor::billing::{by_itself, told};
use harbor_core::membership::{Cadence, Term, What};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

async fn sql(w: &World, text: &'static str) {
    sqlx::raw_sql(text).execute(&w.pool).await.unwrap();
}

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}

/// A club that Harbor bills by itself and that writes to its members. Each of them paid `usual` last time.
async fn tells(pool: PgPool, usual: &[i64]) -> World {
    let w = world(app(pool), &vec!["good"; usual.len()]).await;
    let path = format!("/v1/clubs/{}/billing/by-itself", w.club);
    let r = send(&w.desk, "PUT", &path, json!({ "bills": true, "day": 28, "hour": 0 }), Some(0)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    sqlx::query("INSERT INTO messages.club_rule (club_id, sends_from, quiet_from, quiet_until, most_a_day, postal) VALUES ($1, '2020-01-01', '00:00', '00:00', 50, '1 Pier Road')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    for (n, minor) in usual.iter().enumerate() {
        sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) SELECT $1, person_id, 'email', $2, true FROM billing.account WHERE id = $3")
            .bind(Uuid::now_v7())
            .bind(format!("ada{n}@example.com"))
            .bind(w.accounts[n])
            .execute(&w.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, actor, settled_at) VALUES ($1, $2, $3, 'card', $4, $4, 'USD', 'paid', 'run', '{}', now())")
            .bind(Uuid::now_v7())
            .bind(w.club)
            .bind(w.accounts[n])
            .bind(minor)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    w
}

async fn due(w: &World, at: chrono::DateTime<Utc>) {
    sqlx::query("UPDATE billing.by_itself SET month = $2, once_at = $3 WHERE club_id = $1")
        .bind(w.club)
        .bind(month().0)
        .bind(at)
        .execute(&w.pool)
        .await
        .unwrap();
}

/// The regular work of a quarter of an hour, with its messages.
async fn work(w: &World) {
    for _ in 0..12 {
        by_itself::look(&w.app).await.unwrap();
        let asked = w.number("SELECT count(*) FROM billing.told_month WHERE club_id = $1 AND looked_at IS NULL").await;
        if asked > 0 {
            w.app.run(Job::Told(w.club), None).await.unwrap();
        }
        let open: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, state FROM billing.run WHERE club_id = $1 AND state IN ('previewing', 'running')")
            .bind(w.club)
            .fetch_all(&w.pool)
            .await
            .unwrap();
        if open.is_empty() && asked == 0 {
            w.app.run(Job::Remind, None).await.unwrap();
            w.app.run(Job::Route, None).await.unwrap();
            return;
        }
        for (id, state) in open {
            w.app.run(if state == "running" { Job::Bill(id) } else { Job::Preview(id) }, None).await.unwrap();
        }
    }
    panic!("it never came to an end");
}

/// Eight days before the run everybody is told what is not their usual amount.
async fn eight_days_before(w: &World) {
    due(w, Utc::now() + Duration::days(8)).await;
    work(w).await;
}

/// Time goes by until the hour of the run.
async fn at_the_hour(w: &World) {
    sql(
        w,
        "UPDATE billing.told SET told_on = told_on - 8, charged_from = charged_from - 8, created_at = created_at - interval '8 days';
            UPDATE messages.reminded SET due = (due::date - 8)::text WHERE kind LIKE 'payment_%'",
    )
    .await;
    due(w, Utc::now() - Duration::minutes(1)).await;
    work(w).await;
}

/// So many days later, for whoever waits.
async fn days_later(w: &World, days: i32) {
    sqlx::query("UPDATE billing.told SET told_on = told_on - $1, charged_from = charged_from - $1, created_at = created_at - make_interval(days => $1)")
        .bind(days)
        .execute(&w.pool)
        .await
        .unwrap();
    // What was sent is known by its day, which moves with the rest.
    sqlx::query("UPDATE messages.reminded SET due = (due::date - $1)::text WHERE kind LIKE 'payment_%'").bind(days).execute(&w.pool).await.unwrap();
    sql(w, "UPDATE billing.run SET finished_at = finished_at - interval '1 day'; UPDATE billing.by_itself SET looked_at = now() - interval '1 day'").await;
    work(w).await;
}

async fn price(w: &World, n: usize, amount_minor: i64) -> Uuid {
    let plan_id = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(w, n).await).fetch_one(&w.pool).await.unwrap();
    change(w, n, month().0, What::Price { plan_id, amount_minor, reason: "list_price".into(), note: None, approved_by: None, until: None }).await
}

/// Who was sent the message, and its subject, the oldest first.
async fn sent(w: &World) -> Vec<(String, String)> {
    sqlx::query_as("SELECT address, subject FROM messages.message WHERE kind = 'payment_differs' AND state = 'sent' ORDER BY id")
        .fetch_all(&w.pool)
        .await
        .unwrap()
}

/// The main run of the month.
async fn run(w: &World) -> Value {
    let all = w.get(&format!("/v1/billing/runs?club_id={}", w.club)).await;
    let id = all.as_array().unwrap().iter().rfind(|r| r["rest_of"].is_null()).unwrap()["id"].as_str().unwrap().to_owned();
    w.get(&format!("/v1/billing/runs/{id}")).await
}

async fn held(w: &World) -> Vec<Value> {
    let id = run(w).await["id"].as_str().unwrap().to_owned();
    w.get(&format!("/v1/billing/runs/{id}/items?state=held")).await["items"].as_array().unwrap().clone()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_raised_after_the_message_is_told_first_and_charged_from_its_own_day(pool: PgPool) {
    let w = tells(pool, &[10_000, PRICE, PRICE]).await;
    eight_days_before(&w).await;
    assert_eq!(
        sent(&w).await,
        [("ada0@example.com".into(), "Your next payment is $129.00 instead of $100.00".into())],
        "only who pays another amount than usual"
    );
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1").await, 0, "it is no run");
    price(&w, 0, PRICE + 1_500).await;
    price(&w, 1, PRICE + 500).await;
    at_the_hour(&w).await;
    assert_eq!(w.provider_took().await, PRICE);
    let run = run(&w).await;
    assert_eq!((&run["state"], &run["not_billed_payers"], &run["not_told"]), (&json!("done"), &json!(2), &json!(0)), "{run}");
    let day = today() + Days::new(10);
    for i in held(&w).await {
        assert_eq!((&i["told_on"], &i["charged_from"]), (&json!(today()), &json!(day)), "{i}");
    }
    let new: Vec<String> = sent(&w).await.into_iter().skip(1).map(|m| m.1).collect();
    assert_eq!(new.len(), 2, "{new:?}");
    assert!(new.iter().any(|s| s.contains("$144.00 instead of $100.00")) && new.iter().any(|s| s.contains("$134.00 instead of $129.00")), "{new:?}");

    // The day before nothing is charged, and nobody is told twice.
    days_later(&w, 9).await;
    assert_eq!((w.provider_took().await, sent(&w).await.len()), (PRICE, 3));
    days_later(&w, 1).await;
    assert_eq!(w.provider_took().await, PRICE * 3 + 2_000);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 3);
    days_later(&w, 1).await;
    assert_eq!((w.provider_took().await, sent(&w).await.len()), (PRICE * 3 + 2_000, 3), "once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_lowered_after_the_message_is_charged_at_once(pool: PgPool) {
    let w = tells(pool, &[10_000, PRICE]).await;
    eight_days_before(&w).await;
    price(&w, 0, PRICE - 1_000).await;
    price(&w, 1, PRICE - 2_000).await;
    at_the_hour(&w).await;
    assert_eq!((w.provider_took().await, held(&w).await.len(), sent(&w).await.len()), (PRICE * 2 - 3_000, 0, 1));
}

/// Who made the newest change of a member.
async fn made_by_the_member(w: &World, id: Uuid) {
    sqlx::raw_sql("ALTER TABLE memberships.membership_change DISABLE TRIGGER USER").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE memberships.membership_change SET made_by = '{\"kind\": \"member\"}' WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_member_did_themselves_is_charged_and_what_the_staff_added_is_told_first(pool: PgPool) {
    let w = tells(pool, &[PRICE; 3]).await;
    eight_days_before(&w).await;
    let extra = |minor| What::AddAddon {
        addon_id: Uuid::now_v7(),
        name: "Towels".into(),
        amount_minor: minor,
        cadence: Cadence::Monthly,
        until: None,
        while_frozen: false,
    };
    let own = change(&w, 0, month().0, extra(700)).await;
    made_by_the_member(&w, own).await;
    change(&w, 1, month().0, extra(700)).await;
    // One of each, and both wait.
    let own = change(&w, 2, month().0, extra(700)).await;
    made_by_the_member(&w, own).await;
    price(&w, 2, PRICE + 100).await;
    at_the_hour(&w).await;
    assert_eq!(w.provider_took().await, PRICE + 700);
    let mut waits: Vec<i64> = held(&w).await.iter().map(|i| i["total_minor"].as_i64().unwrap()).collect();
    waits.sort_unstable();
    assert_eq!(waits, [PRICE + 700, PRICE + 800]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_of_plan_by_the_staff_counts_once_the_payer_was_sent_its_message(pool: PgPool) {
    let w = tells(pool, &[PRICE; 3]).await;
    eight_days_before(&w).await;
    let from: Uuid =
        sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap();
    for (n, reason) in [(0, "list_price"), (1, "list_price"), (2, "staff_override")] {
        let term = Term {
            from: month().0,
            plan_id: from,
            plan: "One Club".into(),
            cadence: Cadence::Monthly,
            covers: 1,
            notice_days: 0,
            club_id: w.club,
            account_id: w.accounts[n],
            currency: "USD".into(),
        };
        let what = What::ChangePlan {
            from_plan: from,
            term,
            amount_minor: PRICE + 900,
            reason: reason.into(),
            note: None,
            approved_by: None,
            commitment_ends_on: None,
            keep: None,
        };
        let id = change(&w, n, month().0, what).await;
        if n == 1 {
            continue;
        }
        let event = Uuid::now_v7();
        sqlx::query("INSERT INTO platform.outbox_event (id, type, subject_type, subject_id, sequence, actor, data, routed_at) VALUES ($1, 'membership.change_applied', 'membership', $2, 1, '{}', jsonb_build_object('change_id', $3::uuid), now())")
            .bind(event)
            .bind(membership(&w, n).await)
            .bind(id)
            .execute(&w.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO messages.message (id, person_id, club_id, kind, event_id, channel, address, subject, body, state, due_at) SELECT $1, person_id, club_id, 'membership_changed', $2, 'email', 'a@example.com', 'Changed', '', 'sent', now() FROM billing.account WHERE id = $3")
            .bind(Uuid::now_v7())
            .bind(event)
            .bind(w.accounts[n])
            .execute(&w.pool)
            .await
            .unwrap();
    }
    at_the_hour(&w).await;
    assert_eq!((w.provider_took().await, held(&w).await.len()), (PRICE + 900, 2), "the one with the message, at the list price");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_told_twice_is_charged_the_last_amount_whose_day_has_come(pool: PgPool) {
    let w = tells(pool, &[PRICE]).await;
    eight_days_before(&w).await;
    let first = price(&w, 0, PRICE + 500).await;
    at_the_hour(&w).await;
    days_later(&w, 5).await;
    // One price is called off before another one starts on the same day.
    let undone = "UPDATE memberships.membership_change SET state = 'undone', undone_at = now(), undone_by = $2 WHERE id = $1";
    sqlx::query(undone).bind(first).bind(common::actor()).execute(&w.pool).await.unwrap();
    price(&w, 0, PRICE + 2_000).await;
    days_later(&w, 1).await;
    assert_eq!((w.provider_took().await, sent(&w).await.len()), (0, 2));
    // The day of the first one comes, and the amount is the second one.
    days_later(&w, 5).await;
    assert_eq!((w.provider_took().await, sent(&w).await.len()), (0, 2));
    days_later(&w, 5).await;
    assert_eq!(w.provider_took().await, PRICE + 2_000);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_the_message_everybody_is_charged_as_the_run_says(pool: PgPool) {
    let w = tells(pool, &[10_000, PRICE]).await;
    sql(&w, "INSERT INTO messages.kind_rule (kind, switched_on, email, sms, any_hour) VALUES ('payment_differs', false, true, false, false)").await;
    eight_days_before(&w).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.told WHERE club_id = $1").await, 0);
    price(&w, 1, PRICE + 500).await;
    at_the_hour(&w).await;
    let run = run(&w).await;
    assert_eq!((w.provider_took().await, &run["not_told"]), (PRICE * 2 + 500, &json!(0)), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_could_not_be_told_is_charged_and_counted(pool: PgPool) {
    let w = tells(pool, &[10_000, 10_000, PRICE, PRICE]).await;
    sqlx::query("DELETE FROM people.person_contact WHERE person_id IN (SELECT person_id FROM billing.account WHERE id = ANY($1))")
        .bind(&w.accounts[1..3])
        .execute(&w.pool)
        .await
        .unwrap();
    eight_days_before(&w).await;
    assert_eq!(sent(&w).await.len(), 1);
    // Two without an address, and one whose email came back.
    sql(&w, "UPDATE messages.message SET state = 'came_back' WHERE kind = 'payment_differs' AND state = 'sent'").await;
    for n in 0..3 {
        price(&w, n, PRICE + 500).await;
    }
    at_the_hour(&w).await;
    let run = run(&w).await;
    assert_eq!((w.provider_took().await, &run["not_told"]), (PRICE * 4 + 1_500, &json!(2)), "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payers_who_share_a_membership_wait_together(pool: PgPool) {
    let w = tells(pool, &[PRICE / 2, PRICE + PRICE / 2, PRICE]).await;
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, share_ppm, starts_on) VALUES ($1, $2, $3, 500000, '2020-01-01')")
        .bind(Uuid::now_v7())
        .bind(membership(&w, 0).await)
        .bind(w.accounts[1])
        .execute(&w.pool)
        .await
        .unwrap();
    eight_days_before(&w).await;
    price(&w, 1, PRICE + 500).await;
    at_the_hour(&w).await;
    assert_eq!(w.provider_took().await, PRICE);
    let held = held(&w).await;
    assert_eq!((held.len(), held.iter().filter(|i| i["told_on"].is_null()).count()), (2, 1), "{held:?}");
    days_later(&w, 10).await;
    assert_eq!(w.provider_took().await, PRICE * 3 + 500);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_the_days_reach_into_the_next_month_nobody_is_told_a_day_that_does_not_hold(pool: PgPool) {
    let w = tells(pool, &[PRICE, PRICE]).await;
    eight_days_before(&w).await;
    sql(&w, "INSERT INTO messages.kind_rule (kind, switched_on, email, sms, any_hour, ahead) VALUES ('payment_differs', true, true, false, false, 90)").await;
    price(&w, 0, PRICE + 500).await;
    at_the_hour(&w).await;
    assert_eq!((w.provider_took().await, held(&w).await.len()), (PRICE, 1));
    assert_eq!(w.number("SELECT count(*) FROM billing.told WHERE club_id = $1 AND again").await, 0);
    // The look at the next month takes both, and says so.
    let both = "SELECT cardinality(months)::bigint FROM billing.told t JOIN billing.account a ON a.id = t.account_id WHERE t.club_id = $1 AND t.tells AND t.amount_minor > 20000";
    assert_eq!(w.number(both).await, 2);
    let body: String =
        sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'payment_differs' ORDER BY id DESC LIMIT 1").fetch_one(&w.pool).await.unwrap();
    assert!(body.contains(&month().0.format("%B %Y").to_string()) && body.contains(&(month().1 + Days::new(1)).format("%B %Y").to_string()), "{body}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_by_a_person_charges_nobody_before_their_day_either(pool: PgPool) {
    let w = tells(pool, &[PRICE, PRICE]).await;
    eight_days_before(&w).await;
    price(&w, 0, PRICE + 500).await;
    sql(&w, "UPDATE billing.told SET told_on = told_on - 8, charged_from = charged_from - 8, created_at = created_at - interval '8 days'").await;
    let id = w.looked(false).await;
    let before = w.get(&format!("/v1/billing/runs/{id}")).await;
    assert_eq!((&before["charged_minor"], &before["not_billed_payers"]), (&json!(PRICE), &json!(1)), "the preview says what is charged: {before}");
    let r = send(&w.desk, "POST", &format!("/v1/billing/runs/{id}"), json!({ "action": "start" }), before["version"].as_i64()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    w.app.run(Job::Bill(id), None).await.unwrap();
    assert_eq!((w.provider_took().await, held(&w).await.len()), (PRICE, 1));
    assert_eq!(w.number("SELECT count(*) FROM billing.told WHERE club_id = $1 AND again AND tells").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_somebody_was_told_goes_after_a_year_and_the_rest_after_its_month(pool: PgPool) {
    let w = tells(pool, &[10_000, PRICE]).await;
    eight_days_before(&w).await;
    sql(&w, "UPDATE billing.told SET month = month - interval '3 months'").await;
    told::tidy(&w.app).await.unwrap();
    assert_eq!(w.text("SELECT tells::text FROM billing.told WHERE club_id = $1").await, ["true"]);
    sql(&w, "UPDATE billing.told SET month = month - interval '12 months'").await;
    told::tidy(&w.app).await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM billing.told WHERE club_id = $1").await, 0);
}
