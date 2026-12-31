//! A fee for a late cancel or a no show is billed once, unless somebody lets it go.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, club, membership, missed, month, on, send, world};
use chrono::{Days, NaiveDate};
use common::{Reply, app, with_person};
use harbor::billing::{ahead, payments, runs, stops};
use harbor::memberships::known;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Lets a fee go, as somebody at the desk who may also bill.
async fn waive(w: &World, booking: Uuid) -> Reply {
    let mut may = EVERYTHING.to_vec();
    may.push("bookings.write");
    let desk = with_person(&w.app, &may).await;
    send(&desk, "POST", &format!("/v1/bookings/{booking}/waive-fee"), json!({ "reason": "The train was late" }), None).await
}

/// Bills a fee by hand.
async fn by_hand(w: &World, booking: Uuid, yes: bool) -> Reply {
    send(&w.desk, "POST", &format!("/v1/bookings/{booking}/bill-fee"), json!({ "not_charged_elsewhere": yes }), None).await
}

/// How often the fee for a booking is on a bill, and how often it was given back.
async fn lines(w: &World, booking: Uuid) -> (i64, i64) {
    let sql = "SELECT count(*) FILTER (WHERE once_key = 'booking:' || $1), count(*) FILTER (WHERE once_key = 'booking-back:' || $1) FROM billing.invoice_line";
    sqlx::query_as(sql).bind(booking.to_string()).fetch_one(&w.pool).await.unwrap()
}

async fn check(w: &World, run: Uuid) -> Value {
    w.get(&format!("/v1/billing/runs/{run}/check")).await
}

const PRICE: i64 = 12_900;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_comes_with_the_next_bill_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (first, last) = month();
    let fees = [missed(&w, 0, first - Days::new(3), Some(1_000)).await, missed(&w, 0, last + Days::new(1), Some(700)).await];
    let only_a_session = missed(&w, 1, on(3), None).await;
    let account = w.get(&format!("/v1/billing/accounts/{}", w.accounts[0])).await;
    assert_eq!(account["booking_fees"].as_array().unwrap().len(), 2, "{account}");
    let m = membership(&w, 0).await;
    let told = {
        let mut db = w.pool.acquire().await.unwrap();
        let k = known(&mut db, &[m]).await.unwrap().remove(0);
        ahead::of(&mut db, &k).await.unwrap().next.unwrap().amount_minor
    };
    assert_eq!(told, PRICE + 1_700, "the desk is told the same as the run bills");

    let run = w.looked(false).await;
    let shown = w.get(&format!("/v1/billing/runs/{run}")).await;
    assert_eq!((shown["total_minor"].as_i64(), shown["previous_minor"].as_i64()), (Some(PRICE * 2 + 1_700), Some(PRICE * 2)), "{shown}");
    assert_eq!(shown["by_change"], json!([{ "key": "booking_fee", "count": 1, "amount_minor": 1_700 }]), "{shown}");
    w.say_start(run).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE * 2 + 1_700);
    assert_eq!(check(&w, run).await["booking_fees"], json!([]));

    // Another run for the same month finds nothing more of them.
    w.billed().await;
    w.sound().await;
    for f in fees {
        assert_eq!(lines(&w, f).await, (1, 0));
    }
    assert_eq!(lines(&w, only_a_session).await, (0, 0));
    assert_eq!(w.provider_took().await, PRICE * 2 + 1_700);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn killed_at_any_step_a_fee_is_charged_once(pool: PgPool) {
    let app = app(pool);
    for n in 1.. {
        let w = club(app.clone(), &format!("f{n}x"), &["good"]).await;
        let fee = missed(&w, 0, on(1), Some(1_500)).await;
        let run = w.started().await;
        let finished = stops::run(n, runs::bill(&crate::common::program(&app).await, run, None)).await;
        if finished.is_none() {
            w.nobody_at_a_run().await;
            assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
        }
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        w.sound().await;
        assert_eq!((w.provider_took().await, w.owes(0).await, lines(&w, fee).await), (PRICE + 1_500, 0, (1, 0)), "stop {n}");
        if finished.is_some() {
            assert!(n > 10, "it was killed at only {n} places");
            break;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_let_go_after_the_preview_is_not_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (gone, stays) = (missed(&w, 0, on(1), Some(1_500)).await, missed(&w, 1, on(1), Some(900)).await);
    let run = w.started().await;
    let r = waive(&w, gone).await;
    assert_eq!((r.status, &r.body["credit_note_id"]), (StatusCode::OK, &Value::Null), "{}", r.body);
    assert_eq!(waive(&w, gone).await.status, StatusCode::CONFLICT);
    // Noted after somebody looked, so it waits for the next bill, and nobody is told that it was missed.
    let later = missed(&w, 1, on(2), Some(400)).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!((lines(&w, gone).await, lines(&w, stays).await, lines(&w, later).await), ((0, 0), (1, 0), (0, 0)));
    assert_eq!(w.provider_took().await, PRICE * 2 + 900, "the membership is billed all the same");
    assert_eq!(check(&w, run).await["booking_fees"], json!([]));
    w.billed().await;
    assert_eq!((lines(&w, later).await, w.provider_took().await), ((1, 0), PRICE * 2 + 1_300));
}

/// A run that finds another amount than was looked at bills nothing for it. The next run asks for the fee again, also when the member
/// has left.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_a_run_passed_over_is_billed_by_the_next(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let left = month().0 - Days::new(1);
    let fee = missed(&w, 0, left - Days::new(2), Some(1_500)).await;
    sqlx::query("UPDATE memberships.membership SET ends_on = $1").bind(left).execute(&w.pool).await.unwrap();
    let run = w.started().await;
    sqlx::query("UPDATE bookings.booking SET fee_minor = 900 WHERE id = $1").bind(fee).execute(&w.pool).await.unwrap();
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    let state: String = sqlx::query_scalar("SELECT state FROM billing.run_item WHERE run_id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    assert_eq!((state.as_str(), lines(&w, fee).await), ("gone", (0, 0)));
    w.billed().await;
    assert_eq!((lines(&w, fee).await, w.provider_took().await), ((1, 0), 900));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_billed_fee_is_given_back_once_with_its_own_tax(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": on(1) - Days::new(400) } })).await;
    sqlx::query("UPDATE billing.club_settings SET fee_tax = 'sales'").execute(&w.pool).await.unwrap();
    let fee = missed(&w, 0, on(1), Some(1_500)).await;
    let run = w.billed().await;
    w.sound().await;
    // 8.875% of 15.00 is 1.33. The membership has no tax.
    assert_eq!(w.provider_took().await, PRICE + 1_633);
    assert_eq!(
        w.number("SELECT -coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'other_income'").await,
        1_500
    );

    // Marked as there after all, so the fee is not owed. The check says so until somebody gives it back.
    sqlx::query("UPDATE bookings.booking SET penalty = NULL, fee_minor = NULL WHERE id = $1").bind(fee).execute(&w.pool).await.unwrap();
    let listed = check(&w, run).await;
    assert_eq!(
        (listed["booking_fees"][0]["reason"].as_str(), listed["booking_fees"][0]["amount_minor"].as_i64()),
        (Some("give_back"), Some(1_633)),
        "{listed}"
    );
    let (one, two) = tokio::join!(waive(&w, fee), waive(&w, fee));
    let mut said = [one.status, two.status];
    said.sort();
    assert_eq!(said, [StatusCode::OK, StatusCode::CONFLICT], "{} {}", one.body, two.body);
    w.sound().await;
    assert_eq!((lines(&w, fee).await, w.credit(0).await, w.owes(0).await), ((1, 1), 1_633, 0));
    let tax = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('tax', 'other_income')";
    assert_eq!(w.number(tax).await, 0, "the tax and the income are taken back to the cent");
    assert_eq!(check(&w, run).await["booking_fees"], json!([]));

    // Noted again by mistake, it stays decided. And the rest of the invoice can still be taken off, to the cent.
    sqlx::query("UPDATE bookings.booking SET penalty = 'fee', fee_minor = 1500 WHERE id = $1").bind(fee).execute(&w.pool).await.unwrap();
    w.billed().await;
    assert_eq!(lines(&w, fee).await, (1, 1));
    let invoice: Uuid = sqlx::query_scalar("SELECT invoice_id FROM billing.invoice_line WHERE once_key = 'booking:' || $1")
        .bind(fee.to_string())
        .fetch_one(&w.pool)
        .await
        .unwrap();
    let r = w.done("POST", &format!("/v1/invoices/{invoice}/credit"), json!({ "amount_minor": null, "reason": "All of it" })).await;
    assert_eq!((r["state"].as_str(), r["credited_minor"].as_i64()), (Some("credited"), Some(PRICE + 1_633)), "{r}");
    w.sound().await;
    assert_eq!((w.credit(0).await, w.number(tax).await), (PRICE + 1_633, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_from_before_harbor_took_over_is_never_billed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let old = missed(&w, 0, on(1), Some(1_500)).await;
    sqlx::query("UPDATE bookings.booking SET cancelled_at = now() - interval '3 days' WHERE id = $1").bind(old).execute(&w.pool).await.unwrap();
    let new = missed(&w, 0, on(2), Some(800)).await;
    began(&w).await;
    let run = w.billed().await;
    w.sound().await;
    assert_eq!((lines(&w, old).await, lines(&w, new).await, w.provider_took().await), ((0, 0), (1, 0), PRICE + 800));
    // It is not billed, and nobody has to find that out by themselves.
    let listed = check(&w, run).await;
    let named = |v: &Value| (v["booking_id"].as_str().unwrap().parse::<Uuid>().unwrap(), v["reason"].as_str().unwrap().to_string());
    assert_eq!(listed["booking_fees"].as_array().unwrap().iter().map(named).collect::<Vec<_>>(), [(old, "before_harbor".to_string())], "{listed}");
    assert_eq!(listed["booking_fees_minor"], json!(1_500));
}

/// Harbor charges since yesterday.
async fn began(w: &World) {
    for sql in [
        "CREATE OR REPLACE FUNCTION platform.may_charge_for(club uuid, person uuid, happened_at timestamptz) RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT happened_at >= now() - interval '1 day' $$",
        "CREATE OR REPLACE FUNCTION platform.why_not_charged(club uuid, person uuid, happened_at timestamptz) RETURNS text LANGUAGE sql STABLE AS $$ SELECT CASE WHEN happened_at < now() - interval '1 day' THEN 'before_harbor' END $$",
    ] {
        sqlx::query(sql).execute(&w.pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_harbor_may_not_bill_is_billed_by_hand_once_or_let_go(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (billed, gone, next) = (missed(&w, 0, on(1), Some(1_500)).await, missed(&w, 1, on(1), Some(900)).await, missed(&w, 1, on(2), Some(700)).await);
    for old in [billed, gone] {
        sqlx::query("UPDATE bookings.booking SET cancelled_at = now() - interval '3 days' WHERE id = $1").bind(old).execute(&w.pool).await.unwrap();
    }
    began(&w).await;
    assert_eq!(by_hand(&w, next, true).await.status, StatusCode::CONFLICT, "the next bill has it");
    let r = by_hand(&w, billed, false).await;
    assert_eq!(
        (r.status, r.body["field"].as_str(), lines(&w, billed).await),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("not_charged_elsewhere"), (0, 0)),
        "{}",
        r.body
    );

    let (one, two) = tokio::join!(by_hand(&w, billed, true), by_hand(&w, billed, true));
    let mut said = [one.status, two.status];
    said.sort();
    assert_eq!(said, [StatusCode::CREATED, StatusCode::CONFLICT], "{} {}", one.body, two.body);
    assert_eq!((lines(&w, billed).await, w.owes(0).await), ((1, 0), 1_500));
    assert_eq!(waive(&w, gone).await.status, StatusCode::OK);
    assert_eq!(by_hand(&w, gone, true).await.status, StatusCode::CONFLICT);

    let run = w.billed().await;
    w.sound().await;
    assert_eq!((lines(&w, billed).await, lines(&w, gone).await, lines(&w, next).await), ((1, 0), (0, 0), (1, 0)));
    assert_eq!(check(&w, run).await["booking_fees"], json!([]));
    // One that was billed by hand is given back like any other.
    assert_eq!(waive(&w, billed).await.status, StatusCode::OK);
    assert_eq!(lines(&w, billed).await, (1, 1));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_guest_gets_a_bill_of_their_own(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let fee = missed(&w, 0, on(1), Some(1_500)).await;
    let guest = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name) VALUES ($1, 'Ben', 'Moss')").bind(guest).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE bookings.booking SET person_id = $2 WHERE id = $1").bind(fee).bind(guest).execute(&w.pool).await.unwrap();
    w.billed().await;
    w.sound().await;
    let owed: Vec<(Uuid, i64)> =
        sqlx::query_as("SELECT a.person_id, i.open_minor FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id WHERE i.open_minor > 0")
            .fetch_all(&w.pool)
            .await
            .unwrap();
    assert_eq!((owed, w.provider_took().await), (vec![(guest, 1_500)], PRICE));
}

async fn hold(tx: &mut PgConnection, sql: &'static str, id: Uuid) {
    sqlx::query(sql).bind(id).execute(tx).await.expect("nobody waits in a circle");
}

/// Holds what two people becoming one holds, in the same order. Between the people and the bookings `other` has to be waiting.
async fn meets<T>(w: &World, who: Uuid, booking: Uuid, other: impl Future<Output = T>) -> T {
    let mut tx = w.pool.begin().await.unwrap();
    hold(&mut tx, "SELECT 1 FROM billing.account WHERE person_id = $1 FOR UPDATE", who).await;
    hold(&mut tx, "SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE", who).await;
    let merge = async {
        for _ in 0..600 {
            let waits = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
            if sqlx::query_scalar::<_, i64>(waits).fetch_one(&w.pool).await.unwrap() > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let theirs =
            "SELECT 1 FROM memberships.membership WHERE id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = $1) FOR UPDATE";
        hold(&mut tx, theirs, who).await;
        hold(&mut tx, "UPDATE bookings.booking SET version = version + 1 WHERE id = $1", booking).await;
        tx.commit().await.unwrap();
    };
    tokio::join!(other, merge).0
}

/// The fee of a member for whom somebody else pays, or who pays by themselves.
async fn fee_of(w: &World, who: Uuid, day: NaiveDate, amount: i64) -> Uuid {
    let booking = missed(w, 0, day, Some(amount)).await;
    sqlx::query("UPDATE bookings.booking SET person_id = $1 WHERE id = $2").bind(who).bind(booking).execute(&w.pool).await.unwrap();
    booking
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_and_two_records_becoming_one_take_turns(pool: PgPool) {
    let app = app(pool);
    for payer_too in [true, false] {
        let w = club(app.clone(), if payer_too { "p" } else { "c" }, &["good"]).await;
        let person: Uuid = if payer_too {
            sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap()
        } else {
            let child = Uuid::now_v7();
            sqlx::query("INSERT INTO people.person (id, first_name, last_name) VALUES ($1, 'Kit', 'Moss')").bind(child).execute(&w.pool).await.unwrap();
            let sql = "UPDATE memberships.membership_person SET person_id = $1 WHERE membership_id = $2";
            sqlx::query(sql).bind(child).bind(membership(&w, 0).await).execute(&w.pool).await.unwrap();
            child
        };
        let first = fee_of(&w, person, on(1), 1_500).await;
        let run = w.started().await;
        assert!(meets(&w, person, first, runs::bill(&crate::common::program(&w.app).await, run, None)).await.unwrap());
        assert_eq!((lines(&w, first).await, w.provider_took().await), ((1, 0), PRICE + 1_500));

        // One is on a bill, and the other on none yet.
        let second = fee_of(&w, person, on(2), 700).await;
        for booking in [first, second] {
            let r = meets(&w, person, booking, waive(&w, booking)).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        }
        assert_eq!((lines(&w, first).await, lines(&w, second).await), ((1, 1), (0, 0)));
        w.sound().await;
    }
}
