//! What follows a payment that did not work or came back: docs/payments/when-a-payment-fails.md
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{THE_PAYMENT, World, dispute, month, paid, payer_first, world};
use chrono::{DateTime, Duration, Utc};
use common::app;
use harbor::billing::provider::{About, NOT_COLLECTED, Outcome, Payout, PayoutLine, RefundOutcome};
use harbor::billing::{self, debts, failures, matching};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn no(payment: Uuid, code: &str) -> About {
    let provider_ref = format!("demo_{}", payment.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: code.into(), text: "Words that decide nothing.".into() };
    About::Charge { reference: Some(payment), provider_ref, outcome }
}

fn returned(payment: Uuid, code: &str) -> About {
    let About::Dispute { payment_ref, provider_ref, amount_minor, reason, .. } = dispute(payment, PRICE, "lost") else { unreachable!() };
    About::Dispute { payment_ref, provider_ref, amount_minor, state: "lost".into(), reason, code: Some(code.into()), answer_by: None }
}

/// Lets days go by for every open debt, and does the daily work twice.
async fn pass(w: &World, days: i32) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    for _ in 0..2 {
        debts::daily(&crate::common::program(&w.app).await, w.club).await.unwrap();
    }
}

async fn tries(w: &World, n: usize) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM billing.payment WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

/// Members whose payment waits for a notice, billed for the month.
async fn waiting(pool: PgPool, many: usize, kind: &'static str) -> World {
    let w = world(app(pool), &vec!["pending"; many]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = $1").bind(kind).execute(&w.pool).await.unwrap();
    w.billed().await;
    w
}

async fn staff_charge(w: &World, n: usize) -> StatusCode {
    w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": PRICE, "how": "stored", "more_than_owed": true, "again": true }))
        .await
        .status
}

/// Every code, what follows by itself after the third day, and whether staff may still charge it.
async fn table(w: &World, codes: &[(&str, bool, bool)], back: bool) {
    for (n, (code, ..)) in codes.iter().enumerate() {
        let (payment, state, _) = w.last(n).await;
        assert_eq!(state, "pending");
        let about = if back {
            w.notice(paid(payment, PRICE), &format!("paid {code}")).await;
            returned(payment, code)
        } else {
            no(payment, code)
        };
        assert_eq!(w.notice(about, &format!("no {code}")).await, StatusCode::OK);
        assert_eq!(w.owes(n).await, PRICE, "{code}: it is owed");
    }
    pass(w, 3).await;
    for (n, (code, again, by_hand)) in codes.iter().enumerate() {
        assert_eq!(tries(w, n).await, 1 + i64::from(*again), "{code}: tried again by itself");
        if !again {
            let done = staff_charge(w, n).await;
            assert_eq!(done == StatusCode::CREATED, *by_hand, "{code}: staff may charge it: {done}");
        }
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_debit_that_came_back_is_only_sent_again_when_its_code_allows_it(pool: PgPool) {
    let codes = [
        ("R01", true, true),
        ("R09", true, true),
        ("R02", false, false),
        ("R03", false, false),
        ("R04", false, false),
        ("R12", false, false),
        ("R13", false, false),
        ("R14", false, false),
        ("R15", false, false),
        ("R16", false, false),
        ("R20", false, false),
        ("R34", false, false),
        ("R05", false, false),
        ("R07", false, false),
        ("R08", false, false),
        ("R10", false, false),
        ("R11", false, false),
        ("R29", false, false),
        ("R51", false, false),
        ("R06", false, true),
        ("R17", false, true),
        ("R31", false, true),
        ("R99", false, true),
    ];
    table(&waiting(pool, codes.len(), "bank").await, &codes, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_is_only_charged_again_when_its_code_allows_it(pool: PgPool) {
    let codes = [
        ("12 raw:51", true, true),
        ("2 raw:05", true, true),
        ("9 raw:91", true, true),
        ("4", true, true),
        ("5 raw:41", false, false),
        ("5 raw:43", false, false),
        ("5 raw:04", false, false),
        ("2 raw:46", false, false),
        ("8 raw:14", false, false),
        ("23 raw:57", false, false),
        ("26 raw:R0", false, false),
        ("26 raw:R1", false, false),
        ("26 raw:R3", false, false),
        ("2 advice:03", false, false),
        ("2 advice:21", false, false),
        ("6", false, false),
        ("46", false, false),
        ("38", false, true),
        ("31", false, true),
        ("77", false, true),
        ("refused", false, true),
    ];
    table(&waiting(pool, codes.len(), "card").await, &codes, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_returned_debit_is_sent_again_twice_and_no_more(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let comes_back = async |name: &str| {
        let payment = w.last(0).await.0;
        w.notice(paid(payment, PRICE), &format!("paid {name}")).await;
        // The debt was settled for a while, and is the same debt when the money goes back.
        assert_eq!(w.owes(0).await, 0);
        assert_eq!(w.notice(returned(payment, "R01"), &format!("back {name}")).await, StatusCode::OK);
        assert_eq!(w.owes(0).await, PRICE);
    };
    comes_back("first").await;
    pass(&w, 3).await;
    assert_eq!(tries(&w, 0).await, 2);
    comes_back("second").await;
    pass(&w, 7).await;
    assert_eq!(tries(&w, 0).await, 3);
    comes_back("third").await;
    pass(&w, 7).await;
    pass(&w, 14).await;
    assert_eq!((tries(&w, 0).await, staff_charge(&w, 0).await), (3, StatusCode::CONFLICT));
    let first = w.number("SELECT count(*) FROM billing.payment p WHERE club_id = $1 AND retry_of = (SELECT id FROM billing.payment WHERE account_id = p.account_id ORDER BY id LIMIT 1)").await;
    assert_eq!(first, 2, "both are counted for the first debit");
    // The database says no as well, whoever asks.
    let forced = sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, method_id, how, amount_minor, currency, state, cause, provider, actor)
         SELECT gen_random_uuid(), club_id, account_id, method_id, how, amount_minor, currency, 'sent', 'staff', provider, actor FROM billing.payment LIMIT 1",
    )
    .execute(&w.pool)
    .await;
    assert_eq!(forced.unwrap().rows_affected(), 0);
    let why = "SELECT billing.why_not(account_id, id, 'staff') FROM billing.payment_method";
    assert_eq!(sqlx::query_scalar::<_, Option<String>>(why).fetch_one(&w.pool).await.unwrap().as_deref(), Some("bank_limit"));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debit_is_not_sent_again_after_thirty_days(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let payment = w.last(0).await.0;
    w.notice(paid(payment, PRICE), "1").await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '31 days'").execute(&w.pool).await.unwrap();
    w.notice(returned(payment, "R01"), "2").await;
    pass(&w, 3).await;
    assert_eq!((tries(&w, 0).await, w.owes(0).await), (1, PRICE));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_rests_after_six_refusals_whoever_asked(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    for _ in 0..5 {
        assert_eq!(staff_charge(&w, 0).await, StatusCode::CREATED);
    }
    assert_eq!((tries(&w, 0).await, staff_charge(&w, 0).await), (6, StatusCode::CONFLICT));
    pass(&w, 3).await;
    assert_eq!(tries(&w, 0).await, 6);
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '31 days'").execute(&w.pool).await.unwrap();
    assert_eq!(staff_charge(&w, 0).await, StatusCode::CREATED);
}

/// The database as an earlier version left it, which kept the code of a refused payment and the disputes, and nothing more.
async fn as_before(w: &World) {
    for sql in [
        "DELETE FROM billing.payment_failure",
        "UPDATE billing.payment SET retry_of = NULL",
        "UPDATE billing.payment_method SET finished = NULL, finished_cause = NULL",
    ] {
        sqlx::query(sql).execute(&w.pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_failed_before_an_update_still_counts_after_it(pool: PgPool) {
    let [stolen, forbidden, no_money, disputed, works_again, late_dispute, tired, no_code] = [0, 1, 2, 3, 4, 5, 6, 7];
    let mut tokens = ["pending"; 8];
    tokens[tired] = "declined";
    let w = world(app(pool), &tokens).await;
    w.billed().await;
    for (n, code) in [(stolen, "5 raw:41"), (forbidden, "26 raw:R0"), (no_money, "12 raw:51"), (works_again, "5 raw:41"), (no_code, "12 raw:51")] {
        assert_eq!(w.notice(no(w.last(n).await.0, code), &format!("no {n}")).await, StatusCode::OK);
    }
    sqlx::query("UPDATE billing.payment SET decline_code = NULL WHERE account_id = $1").bind(w.accounts[no_code]).execute(&w.pool).await.unwrap();
    for n in [disputed, late_dispute] {
        w.notice(paid(w.last(n).await.0, PRICE), &format!("paid {n}")).await;
    }
    w.notice(dispute(w.last(disputed).await.0, PRICE, "open"), "asked").await;
    for _ in 0..5 {
        assert_eq!(staff_charge(&w, tired).await, StatusCode::CREATED);
    }
    // These two were charged again and it worked. One of them was taken back after that.
    let first = w.last(late_dispute).await.0;
    sqlx::query("UPDATE billing.payment_method SET finished = NULL, finished_cause = NULL").execute(&w.pool).await.unwrap();
    for n in [works_again, late_dispute] {
        assert_eq!(staff_charge(&w, n).await, StatusCode::CREATED);
        w.notice(paid(w.last(n).await.0, PRICE), &format!("paid again {n}")).await;
    }
    w.notice(dispute(first, PRICE, "lost"), "lost").await;
    for account in &w.accounts {
        w.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Towels", "amount_minor": 500 }] })).await;
    }
    common::age_bills(&w.pool, w.club, 30).await;
    as_before(&w).await;
    let mut before = vec![];
    for n in 0..tokens.len() {
        before.push(tries(&w, n).await);
    }
    assert_eq!(before, [1, 1, 1, 1, 2, 2, 6, 1]);

    // The new version works already and has not read them yet.
    pass(&w, 0).await;
    pass(&w, 3).await;
    for (n, before) in before.iter().enumerate() {
        assert_eq!(staff_charge(&w, n).await, StatusCode::CONFLICT, "{n}: nobody charges it before it is read");
        assert_eq!(tries(&w, n).await, *before, "{n}: the provider is not asked");
    }

    let written = async || {
        w.text("SELECT to_jsonb(f)::text FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1 ORDER BY f.id").await
    };
    harbor::db::migrate(&w.pool).await.unwrap();
    let once = written().await;
    assert_eq!(once.len(), 13, "one for each payment that failed or was taken back");
    harbor::db::migrate(&w.pool).await.unwrap();
    assert_eq!(written().await, once);

    pass(&w, 7).await;
    let expected = [
        (stolen, 0, false),
        (forbidden, 0, false),
        (no_money, 1, true),
        (disputed, 0, true),
        (works_again, 1, true),
        (late_dispute, 0, true),
        (tired, 0, false),
        (no_code, 0, true),
    ];
    for (n, more, by_hand) in expected {
        assert_eq!(tries(&w, n).await, before[n] + more, "{n}: charged by itself");
        if more == 0 {
            assert_eq!(staff_charge(&w, n).await == StatusCode::CREATED, by_hand, "{n}: staff may charge it");
        }
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_waits_for_an_earlier_failure_to_be_read_goes_on_by_itself(pool: PgPool) {
    let w = world(app(pool), &["pending", "pending", "good"]).await;
    // Last month both had too little money.
    for n in 0..2 {
        let ask = json!({ "account_id": w.accounts[n], "amount_minor": PRICE, "how": "stored", "more_than_owed": true });
        w.done("POST", "/v1/payments", ask).await;
        assert_eq!(w.notice(no(w.last(n).await.0, "12 raw:51"), &format!("no {n}")).await, StatusCode::OK);
    }
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '20 days', settled_at = settled_at - interval '20 days'")
        .execute(&w.pool)
        .await
        .unwrap();
    as_before(&w).await;
    let unreadable = w.last(1).await.0;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION cannot() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'not this one'; END $$;
         CREATE TRIGGER cannot BEFORE INSERT ON billing.payment_failure FOR EACH ROW WHEN (NEW.payment_id = '{unreadable}') EXECUTE FUNCTION cannot();"
    )))
    .execute(&w.pool)
    .await
    .unwrap();

    // The run meets both before they are read.
    let run = w.billed().await;
    let items = async || {
        let sql = "SELECT i.state, i.note, i.held_back FROM billing.run_item i WHERE i.run_id = $1 ORDER BY array_position($2::uuid[], i.account_id)";
        sqlx::query_as::<_, (String, Option<String>, bool)>(sql).bind(run).bind(&w.accounts).fetch_all(&w.pool).await.unwrap()
    };
    let before = items().await;
    for item in &before[..2] {
        assert!(item.0 == "declined" && item.2 && item.1.as_ref().unwrap().contains("not read yet"), "{item:?}");
    }
    assert_eq!((tries(&w, 0).await, tries(&w, 1).await, w.owes(2).await), (1, 1, 0));

    // One of them cannot be read. The other is, and its bill is charged without anybody doing anything.
    harbor::db::migrate(&w.pool).await.unwrap();
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!((tries(&w, 0).await, tries(&w, 1).await), (2, 1));
    w.notice(paid(w.last(0).await.0, PRICE), "paid").await;
    assert_eq!((w.owes(0).await, items().await[0].0.as_str()), (0, "paid"));

    // The one that is left stands on the list of debts for a person, with the reason.
    common::age_bills(&w.pool, w.club, 30).await;
    pass(&w, 0).await;
    let list = w.get(&format!("/v1/billing/debts?club_id={}&filter=person", w.club)).await;
    let debts = list["debts"].as_array().unwrap();
    assert_eq!((debts.len(), &debts[0]["account_id"]), (1, &json!(w.accounts[1])), "{list}");
    assert!(debts[0]["cannot_charge"].as_str().unwrap().contains("not read yet"), "{list}");
    assert_eq!((tries(&w, 1).await, staff_charge(&w, 1).await), (1, StatusCode::CONFLICT));

    // Once it can be read, it goes on by itself as well.
    sqlx::raw_sql("DROP TRIGGER cannot ON billing.payment_failure").execute(&w.pool).await.unwrap();
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(tries(&w, 1).await, 2);
    w.notice(paid(w.last(1).await.0, PRICE), "paid too").await;
    assert_eq!((w.owes(1).await, tries(&w, 1).await), (0, 2), "each month is charged once");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debit_that_was_sent_again_twice_before_an_update_is_not_sent_after_it(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    for days in [3, 7, 0] {
        assert_eq!(w.notice(no(w.last(0).await.0, "R01"), &format!("before {days}")).await, StatusCode::OK);
        if days > 0 {
            pass(&w, days).await;
        }
    }
    assert_eq!(tries(&w, 0).await, 3);
    as_before(&w).await;
    // The daily work reads it as well, for what the earlier version wrote while the database was changed.
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    pass(&w, 14).await;
    assert_eq!((tries(&w, 0).await, staff_charge(&w, 0).await), (3, StatusCode::CONFLICT));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_charged_by_itself_from_the_moment_a_payment_is_questioned(pool: PgPool) {
    for (n, state) in ["warned", "open", "back", "lost", "won"].into_iter().enumerate() {
        let w = billing_help::club(app(pool.clone()), &format!("club{n}"), &["good"]).await;
        w.billed().await;
        let payment = w.last(0).await.0;
        let warned = About::Warned { payment_ref: format!("demo_{}", payment.simple()), kind: "inquiry".into(), code: Some("28".into()), answer_by: None };
        assert_eq!(w.notice(warned, "asked").await, StatusCode::OK);
        let steps: Vec<&str> = match state {
            "warned" => vec![],
            "open" => vec!["open"],
            other => vec!["open", other],
        };
        for step in steps {
            assert_eq!(w.notice(dispute(payment, PRICE, step), step).await, StatusCode::OK);
        }
        let failures = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
        assert_eq!(failures.as_array().unwrap().len(), usize::from(state != "won"), "{state}");
        // Something else is owed that the steps would charge for.
        w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 500 }] })).await;
        common::age_bills(&w.pool, w.club, 30).await;
        pass(&w, 0).await;
        pass(&w, 3).await;
        assert_eq!(tries(&w, 0).await, if state == "won" { 2 } else { 1 }, "{state}");
        // Whoever is held back until a person decides is counted once, in every place that counts them.
        let held = usize::from(state != "won");
        let (one, clubs, page) =
            (w.get(&format!("/v1/billing?club_id={}", w.club)).await, w.get("/v1/billing/clubs").await, w.get("/v1/billing/clubs/page").await);
        let at = |all: &Value, id: &str| all.as_array().unwrap().iter().find(|c| c[id] == json!(w.club)).unwrap()["needs_person"].clone();
        let list = w.get(&format!("/v1/billing/debts?club_id={}&filter=person", w.club)).await["debts"].as_array().unwrap().len();
        assert_eq!((&one["needs_person"], at(&clubs, "club_id"), at(&page["rows"], "id"), list), (&json!(held), json!(held), json!(held), held), "{state}");
        w.sound().await;
    }
}

/// A dispute that can be answered until `days` from now, if the provider says so.
fn until(payment: Uuid, state: &str, days: Option<i64>) -> About {
    let About::Dispute { payment_ref, provider_ref, amount_minor, state, reason, code, .. } = dispute(payment, PRICE, state) else { unreachable!() };
    About::Dispute { payment_ref, provider_ref, amount_minor, state, reason, code, answer_by: days.map(in_days) }
}

/// Whole seconds, as providers write it.
fn in_days(days: i64) -> DateTime<Utc> {
    DateTime::from_timestamp((Utc::now() + Duration::days(days)).timestamp(), 0).unwrap()
}

/// Until when a payment can be answered, whether the bank waits for it, and how many must be answered soon.
async fn answer(w: &World, payment: Uuid) -> (Option<i64>, bool, i64) {
    let list = w.get(&format!("/v1/billing/failures?payment_id={payment}")).await;
    let days = list[0]["answer_by"].as_str().map(|t| (t.parse::<DateTime<Utc>>().unwrap() - Utc::now() + Duration::hours(1)).num_days());
    let soon = w.get(&format!("/v1/billing?club_id={}", w.club)).await["answer_soon"].as_i64().unwrap();
    assert_eq!(w.get("/v1/billing/clubs").await[0]["answer_soon"], soon);
    (days, list[0]["to_answer"].as_bool().unwrap(), soon)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_day_to_answer_a_dispute_is_shown_and_counted_when_it_is_near(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    // What came, and what is known after it.
    for (n, (state, days, known)) in [
        ("open", Some(9), (Some(9), true, 0)),
        ("open", None, (Some(9), true, 0)),
        ("open", Some(2), (Some(2), true, 1)),
        ("open", Some(12), (Some(12), true, 0)),
        ("open", Some(1), (Some(1), true, 1)),
        ("lost", None, (None, false, 0)),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(w.notice(until(payment, state, days), &format!("{n}")).await, StatusCode::OK);
        assert_eq!(answer(&w, payment).await, known, "{n}");
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_hourly_work_reads_the_last_day_to_answer_a_dispute(pool: PgPool) {
    let w = no_answer(pool, 2).await;
    let provider = w.provider().await.0;
    for (n, days) in [(0, Some(2)), (1, None)] {
        let payment = w.last(n).await.0;
        assert_eq!(w.notice(paid(payment, PRICE), &format!("paid {n}")).await, StatusCode::OK);
        let mut about = serde_json::to_value(until(payment, "open", days)).unwrap();
        // An earlier version kept notices without the day.
        if days.is_none() {
            about.as_object_mut().unwrap().values_mut().next().unwrap().as_object_mut().unwrap().remove("answer_by").unwrap();
        }
        sqlx::query("INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, about) VALUES ($1, $2, 'test', 'waiting', $3)")
            .bind(provider)
            .bind(format!("left {n}"))
            .bind(about)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(answer(&w, w.last(0).await.0).await, (Some(2), true, 1));
    assert_eq!(answer(&w, w.last(1).await.0).await, (None, true, 1));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_day_of_a_question_holds_for_the_dispute_that_follows_unless_it_is_over(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.billed().await;
    for (n, asked, known) in [(0, 2, Some(2)), (1, -1, None)] {
        let payment = w.last(n).await.0;
        let ask =
            |days: i64| About::Warned { payment_ref: format!("demo_{}", payment.simple()), kind: "inquiry".into(), code: None, answer_by: Some(in_days(days)) };
        assert_eq!(w.notice(ask(8), &format!("asked {n}")).await, StatusCode::OK);
        assert_eq!(answer(&w, payment).await.0, Some(8));
        assert_eq!(w.notice(ask(asked), &format!("changed {n}")).await, StatusCode::OK);
        assert_eq!(w.text("SELECT action FROM platform.audit_log WHERE action = 'payment.questioned' AND $1::uuid IS NOT NULL").await.len(), n + 1);
        assert_eq!(w.notice(until(payment, "open", None), &format!("disputed {n}")).await, StatusCode::OK);
        let (day, waits, _) = answer(&w, payment).await;
        assert_eq!((day, waits), (known, true));
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_is_lost_after_the_money_had_come_back(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    for state in ["open", "back", "lost", "lost"] {
        w.notice(dispute(payment, PRICE, state), &Uuid::now_v7().to_string()).await;
    }
    assert_eq!(w.owes(0).await, PRICE, "it left once more, and once only");
    pass(&w, 3).await;
    assert_eq!(tries(&w, 0).await, 1);
    // A person looked, and the payer wants to pay with it after all.
    let path = format!("/v1/billing/failures/{payment}");
    w.done("POST", &path, json!({ "action": "allow", "reason": "They called, it was a mistake" })).await;
    assert_eq!(w.ask("POST", &path, json!({ "action": "allow", "reason": "Again" })).await.status, StatusCode::CONFLICT);
    pass(&w, 4).await;
    assert_eq!(tries(&w, 0).await, 2);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_account_that_is_finished_is_finished_for_everybody_who_pays_with_it(pool: PgPool) {
    let w = waiting(pool, 3, "bank").await;
    let payments = [w.last(0).await.0, w.last(1).await.0, w.last(2).await.0];
    for (n, payment) in payments.iter().enumerate() {
        w.notice(paid(*payment, PRICE), &format!("paid {n}")).await;
    }
    sqlx::query("UPDATE billing.payment_method SET same_account = 'one' WHERE account_id = ANY($1)").bind(&w.accounts[..2]).execute(&w.pool).await.unwrap();
    w.notice(returned(payments[0], "R10"), "back").await;
    assert_eq!((staff_charge(&w, 1).await, staff_charge(&w, 2).await), (StatusCode::CONFLICT, StatusCode::CREATED));
    // Agreeing again counts for the one who did.
    w.done("POST", &format!("/v1/billing/failures/{}", payments[0]), json!({ "action": "allow", "reason": "Signed a new form at the desk" })).await;
    assert_eq!((staff_charge(&w, 0).await, staff_charge(&w, 1).await), (StatusCode::CREATED, StatusCode::CONFLICT));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_and_a_return_that_cross_are_never_both_hidden(pool: PgPool) {
    let w = waiting(pool, 4, "bank").await;
    let words = async |payment: Uuid| w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap_or_default().to_string();
    for n in 0..4 {
        let payment = w.last(n).await.0;
        w.notice(paid(payment, PRICE), &format!("paid {n}")).await;
        let refund = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor)
             VALUES ($1, $2, $4, $3, 'USD', 'Moved away', false, 'sent', '{}')",
        )
        .bind(refund)
        .bind(payment)
        .bind(PRICE)
        .bind(w.accounts[n])
        .execute(&w.pool)
        .await
        .unwrap();
        let state = async || sqlx::query_scalar::<_, String>("SELECT state FROM billing.refund WHERE id = $1").bind(refund).fetch_one(&w.pool).await.unwrap();
        let provider_ref = format!("re_{refund}");
        let says = async |outcome: RefundOutcome, name: &str| {
            let about = About::Refund { reference: Some(refund), provider_ref: provider_ref.clone(), outcome };
            assert_eq!(w.notice(about, &format!("{name} {n}")).await, StatusCode::OK);
        };
        let done = || RefundOutcome::Done { provider_ref: provider_ref.clone() };
        if n == 3 {
            // The refund went out first.
            says(done(), "out").await;
            assert_eq!((state().await.as_str(), w.owes(n).await), ("done", PRICE));
        }
        w.notice(returned(payment, "R01"), &format!("back {n}")).await;
        if n < 3 {
            // Nobody knows yet whether the refund goes out as well.
            assert_eq!((state().await.as_str(), w.owes(n).await), ("sent", PRICE));
            assert!(words(payment).await.contains("may still go out"));
            says(RefundOutcome::Accepted { provider_ref: provider_ref.clone() }, "taken").await;
            let kept = w.get(&format!("/v1/payments/{payment}")).await["refunds"][0]["failure"].to_string();
            assert!(kept.contains("Do not give it back again"), "{kept}");
        }
        if n == 1 {
            says(RefundOutcome::Failed { provider_ref: None, why: "The payment was returned.".into() }, "not out").await;
            assert_eq!((state().await.as_str(), w.owes(n).await), ("failed", PRICE));
            assert!(words(payment).await.contains("The refund did not go out"));
        }
        if n == 2 {
            says(done(), "out").await;
        }
        if n >= 2 {
            // The payer has the money twice, and somebody has to see that.
            assert_eq!((state().await.as_str(), w.owes(n).await), ("done", PRICE * 2));
            assert!(words(payment).await.contains("refunded and also taken back"));
        }
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_answer_and_the_notice_together_say_what_one_alone_does_not(pool: PgPool) {
    for order in [["refused", "5 raw:43"], ["5 raw:43", "refused"], ["2", "2 raw:43"]] {
        let w = billing_help::club(app(pool.clone()), &order.join("").replace([' ', ':'], ""), &["pending"]).await;
        w.billed().await;
        let payment = w.last(0).await.0;
        for code in order {
            w.notice(no(payment, code), code).await;
        }
        assert_eq!(
            w.text("SELECT f.cause FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1").await,
            ["closed"]
        );
        assert_eq!(staff_charge(&w, 0).await, StatusCode::CONFLICT);
    }
}

/// A return that comes long after everything about the payment was settled.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_return_months_later_finds_its_payer_whatever_happened_since(pool: PgPool) {
    let w = waiting(pool, 5, "bank").await;
    let payments: [Uuid; 4] = [w.last(0).await.0, w.last(1).await.0, w.last(2).await.0, w.last(3).await.0];
    for (n, payment) in payments.iter().enumerate() {
        w.notice(paid(*payment, PRICE), &format!("paid {n}")).await;
    }
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '14 months'").execute(&w.pool).await.unwrap();

    // The first one left, and the second one became one record with the last.
    sqlx::query("UPDATE memberships.membership SET state = 'ended', ends_on = current_date - 1 WHERE account_id = $1")
        .bind(w.accounts[0])
        .execute(&w.pool)
        .await
        .unwrap();
    let people: Vec<Uuid> =
        sqlx::query_scalar("SELECT person_id FROM billing.account ORDER BY array_position($1, id)").bind(&w.accounts).fetch_all(&w.pool).await.unwrap();
    let editor = common::with_person(&w.app, &["people.read", "people.write"]).await;
    let both = editor.get(&format!("/v1/people/{}/merge/{}", people[4], people[1])).await.body;
    let body = json!({ "other_id": people[1], "other_version": both["other"]["version"], "reason": "Same birth date and address" });
    let merged = billing_help::send(&editor, "POST", &format!("/v1/people/{}/merge", people[4]), body, both["keep"]["version"].as_i64()).await;
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.body);
    // The third one's bill was taken back, and the fourth one got all of the money back.
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[2]).fetch_one(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": PRICE, "reason": "They were away" })).await;
    let refund = json!({ "amount_minor": PRICE, "reason": "They were away", "owes_less": true });
    w.done("POST", &format!("/v1/payments/{}/refunds", payments[3]), refund).await;

    let mut before = Vec::new();
    for n in [0, 4, 2, 3] {
        before.push(w.owes(n).await - w.credit(n).await);
    }
    for (n, payment) in payments.iter().enumerate() {
        for again in ["once", "twice"] {
            assert_eq!(w.notice(returned(*payment, "R10"), &format!("back {n} {again}")).await, StatusCode::OK);
        }
    }
    for (n, before) in [0, 4, 2, 3].into_iter().zip(before) {
        assert_eq!(w.owes(n).await - w.credit(n).await - before, PRICE, "payer {n}: what was taken back counts once");
    }
    let failures = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
    assert_eq!(failures.as_array().unwrap().len(), 4);
    let look = w.get(&format!("/v1/payments/{}", payments[3])).await["look"].as_str().unwrap().to_string();
    assert!(look.contains("twice"), "{look}");
    let made = "SELECT count(*) FROM billing.payment WHERE club_id = $1";
    let was = w.number(made).await;
    pass(&w, 14).await;
    assert_eq!(w.number(made).await, was, "nothing is charged for it");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debit_that_hangs_is_shown_once_and_charged_once(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let payment = w.last(0).await.0;
    let look = async || w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().map(String::from);
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(look().await, None);
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 days'").execute(&w.pool).await.unwrap();
    for _ in 0..2 {
        harbor::billing::daily(&crate::common::program(&w.app).await).await;
    }
    assert!(look().await.unwrap().contains("longer than usual"));
    assert_eq!((tries(&w, 0).await, w.last(0).await.1.as_str()), (1, "pending"));
    assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'payment.pending_long' AND $1::uuid IS NOT NULL").await, 1);
    let debts = "SELECT count(*) FROM billing.debt_case d JOIN billing.account a ON a.id = d.account_id WHERE a.club_id = $1";
    assert_eq!(w.number(debts).await, 0, "it is no debt");
    w.notice(paid(payment, PRICE), "paid").await;
    assert_eq!(w.owes(0).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn new_details_from_a_bank_or_card_network_are_no_failure(pool: PgPool) {
    let w = waiting(pool, 2, "bank").await;
    let payment = w.last(0).await.0;
    let methods = async |n: usize| w.get(&format!("/v1/billing/accounts/{}", w.accounts[n])).await["methods"].clone();
    let changed = About::NewDetails { payment_ref: Some(format!("demo_{}", payment.simple())), payer: None, code: "C07".into() };
    assert_eq!(w.notice(changed, "changed").await, StatusCode::OK);
    assert_eq!((methods(0).await[0]["new_details"].as_bool(), methods(1).await[0]["new_details"].as_bool()), (Some(true), Some(false)));
    w.notice(paid(payment, PRICE), "paid").await;
    assert_eq!((w.owes(0).await, staff_charge(&w, 0).await), (0, StatusCode::CREATED));

    // A card that ran out is good again when the network sends the new date, and stays one card.
    let token: String = sqlx::query_scalar(
        "UPDATE billing.payment_method SET kind = 'card', finished = 'another', finished_cause = 'expired', expires_on = current_date - 1 WHERE account_id = $1 RETURNING token_ref",
    )
    .bind(w.accounts[1])
    .fetch_one(&w.pool)
    .await
    .unwrap();
    let expires_on = Some(chrono::Utc::now().date_naive() + chrono::Months::new(36));
    let renewed = About::Renewed { token, label: Some("Visa ending 2222".into()), last_four: Some("2222".into()), expires_on };
    assert_eq!(w.notice(renewed, "renewed").await, StatusCode::OK);
    let now = methods(1).await;
    assert_eq!((now.as_array().unwrap().len(), now[0]["label"].as_str(), now[0]["finished"].is_null()), (1, Some("Visa ending 2222"), true), "{now}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_stops_when_the_trouble_is_not_the_members(pool: PgPool) {
    let made = "SELECT count(*) FROM billing.payment WHERE club_id = $1";
    // The provider answers nobody, or turns everybody down for one and the same reason.
    for (name, behaves, least) in [("quiet", "timeout", 5), ("same", "stolen", 10)] {
        let w = billing_help::club(app(pool.clone()), name, &[behaves; 40]).await;
        let run = w.started().await;
        harbor::billing::runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
        let paused = w.get(&format!("/v1/billing/runs/{run}")).await;
        assert_eq!((paused["state"].as_str(), paused["failure"].is_string()), (Some("paused"), true), "{name}: {paused}");
        let first = w.number(made).await;
        assert!((least..40).contains(&first), "{name}: {first} were asked");
        // Somebody looked, and it goes on from there.
        let on = json!({ "action": "resume" });
        let on = billing_help::send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), on, paused["version"].as_i64()).await;
        assert_eq!((on.status, on.body["failure"].is_null()), (StatusCode::OK, true), "{}", on.body);
        harbor::billing::runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
        assert!(w.number(made).await > first, "{name}");
        let twice = "SELECT count(*) - count(DISTINCT account_id) FROM billing.payment WHERE club_id = $1";
        assert_eq!(w.number(twice).await, 0, "{name}: nobody is charged twice");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_why_and_what_to_say_and_hear_before_too_many_come_back(pool: PgPool) {
    let w = waiting(pool, 3, "bank").await;
    let payment = w.last(0).await.0;
    w.notice(paid(payment, PRICE), "paid").await;
    assert_eq!(w.get("/v1/billing/return-rates").await[0]["warning"], false);
    w.notice(returned(payment, "R10"), "back").await;
    let rate = &w.get("/v1/billing/return-rates").await[0];
    assert_eq!((rate["debits"].as_i64(), rate["unauthorized"].as_i64(), rate["administrative"].as_i64()), (Some(3), Some(1), Some(0)));
    assert_eq!((rate["unauthorized_ppm"].as_i64(), rate["over"].as_bool()), (Some(333_333), Some(true)));

    common::age_bills(&w.pool, w.club, 40).await;
    pass(&w, 0).await;
    let debts = w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await;
    let debt = debts["debts"].as_array().unwrap().iter().find(|d| d["account_id"] == json!(w.accounts[0])).unwrap();
    assert_eq!(debt["needs_person"], true, "{debt}");
    let say = debt["to_say"].as_str().unwrap();
    assert!(!say.contains("declined") && !say.contains("R10"), "{say}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_the_database_did_not_save_says_so_and_is_made_once_it_can(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let made = "CREATE FUNCTION public.vanish() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$";
    sqlx::raw_sql(made).execute(&w.pool).await.unwrap();
    let on = format!(
        "CREATE TRIGGER vanish BEFORE INSERT ON billing.payment FOR EACH ROW WHEN (NEW.account_id = '{}') EXECUTE FUNCTION public.vanish()",
        w.accounts[0]
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(on)).execute(&w.pool).await.unwrap();
    let run = w.billed().await;
    let item = async || {
        let sql = "SELECT state, note, held_back FROM billing.run_item WHERE run_id = $1 AND account_id = $2";
        sqlx::query_as::<_, (String, Option<String>, bool)>(sql).bind(run).bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap()
    };
    let (state, note, held_back) = item().await;
    assert!(state == "declined" && held_back && note.as_ref().unwrap().contains("could not be saved"), "{state} {note:?}");
    let press = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored" });
    let said = w.ask("POST", "/v1/payments", press).await;
    assert_eq!(said.status, StatusCode::CONFLICT);
    assert!(said.body["detail"].as_str().unwrap().contains("could not be saved"), "{}", said.body);
    common::age_bills(&w.pool, w.club, 30).await;
    for days in [0, 3, 7] {
        pass(&w, days).await;
    }
    assert_eq!((tries(&w, 0).await, tries(&w, 1).await, w.owes(0).await, w.owes(1).await), (0, 1, PRICE, 0));
    assert!(item().await.1.unwrap().contains("could not be saved"));
    let list = w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await;
    assert_eq!((list["debts"].as_array().unwrap().len(), &list["debts"][0]["account_id"]), (1, &json!(w.accounts[0])), "{list}");
    assert!(!list.to_string().contains("on its way"), "{list}");

    sqlx::raw_sql("DROP TRIGGER vanish ON billing.payment").execute(&w.pool).await.unwrap();
    for _ in 0..3 {
        pass(&w, 1).await;
    }
    assert_eq!((tries(&w, 0).await, w.owes(0).await, item().await.0.as_str()), (1, 0, "paid"));
    w.sound().await;
}

/// Saves a charge the way the release before this one does.
async fn older_release_saves(w: &World, cause: &str) -> Option<Option<chrono::NaiveDate>> {
    sqlx::query_scalar(
        "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
         SELECT $3, a.club_id, m.account_id, m.id, a.id, m.kind, 12900, 'USD', 'sent', $2, 'demo', '{}' FROM billing.payment_method m JOIN billing.account o ON o.id = m.account_id JOIN billing.provider_account a ON a.club_id = o.club_id
         WHERE m.account_id = $1 ON CONFLICT DO NOTHING RETURNING tried_on",
    )
    .bind(w.accounts[0])
    .bind(cause)
    .bind(Uuid::now_v7())
    .fetch_optional(&w.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_try_a_day_also_holds_for_the_release_before_this_one(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT billing.today($1)").bind(w.club).fetch_one(&w.pool).await.unwrap();
    assert_eq!(older_release_saves(&w, "retry").await, Some(Some(today)));
    assert_eq!(w.notice(no(w.last(0).await.0, "12 raw:51"), "no").await, StatusCode::OK);
    for cause in ["retry", "run", "installment"] {
        assert_eq!(older_release_saves(&w, cause).await, None, "{cause}: a second try on that day");
    }
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 1").execute(&w.pool).await.unwrap();
    assert_eq!(older_release_saves(&w, "retry").await, Some(Some(today)));
    assert_eq!(w.notice(no(w.last(0).await.0, "12 raw:51"), "no again").await, StatusCode::OK);
    assert_eq!(older_release_saves(&w, "staff").await, Some(None), "a person decides for themselves");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_daily_work_takes_the_payer_before_a_payment_that_hangs(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let payment = w.last(0).await.0;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 days'").execute(&w.pool).await.unwrap();
    payer_first(&w.pool, w.accounts[0], THE_PAYMENT, payment, failures::daily(&crate::common::program(&w.app).await, w.club)).await.unwrap();
    assert!(w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap().contains("longer than usual"));
    assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'payment.pending_long' AND $1::uuid IS NOT NULL").await, 1);

    // The answer came while the work waited, so nothing hangs any more.
    sqlx::query("UPDATE billing.payment SET hangs_since = NULL").execute(&w.pool).await.unwrap();
    let now_paid = "UPDATE billing.payment SET state = 'paid', taken_minor = amount_minor, settled_at = now() WHERE id = $1";
    payer_first(&w.pool, w.accounts[0], now_paid, payment, failures::daily(&crate::common::program(&w.app).await, w.club)).await.unwrap();
    assert_eq!(w.get(&format!("/v1/payments/{payment}")).await["look"], json!(null));
    assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'payment.pending_long' AND $1::uuid IS NOT NULL").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_daily_work_takes_the_payer_before_a_refund_nobody_knows_of(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    w.done("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Moved away" })).await;
    sqlx::query("UPDATE billing.refund SET state = 'unknown', provider_ref = NULL, settled_at = NULL, created_at = created_at - interval '3 days'")
        .execute(&w.pool)
        .await
        .unwrap();
    payer_first(&w.pool, w.accounts[0], THE_PAYMENT, payment, failures::daily(&crate::common::program(&w.app).await, w.club)).await.unwrap();
    assert!(w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap().contains("whether a refund went out"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_earlier_failure_is_read_later_when_its_payer_is_held(pool: PgPool) {
    let w = waiting(pool, 2, "card").await;
    for n in 0..2 {
        assert_eq!(w.notice(no(w.last(n).await.0, "12 raw:51"), &format!("no {n}")).await, StatusCode::OK);
    }
    as_before(&w).await;
    let written = "SELECT count(*) FROM billing.payment_failure WHERE $1::uuid IS NOT NULL";
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let update = harbor::db::migrate(&w.pool);
    tokio::time::timeout(std::time::Duration::from_secs(20), update).await.expect("the update waits for nobody").unwrap();
    assert_eq!(w.number(written).await, 1);
    tx.commit().await.unwrap();
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(w.number(written).await, 2);
}

/// The step that begins the list of what is not read, while the release before it goes on writing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_falls_between_an_update_and_the_release_before_it(pool: PgPool) {
    let w = waiting(pool, 4, "card").await;
    let step = include_str!("../migrations/0088_what_was_never_told.sql");
    let step = &step[step.find("CREATE TABLE billing.unread (").unwrap()..];
    let before = "DROP TABLE billing.unread CASCADE; DROP FUNCTION billing.to_read CASCADE; DROP FUNCTION billing.mend_unread";
    sqlx::raw_sql(before).execute(&w.pool).await.unwrap();
    let refused = "UPDATE billing.payment SET state = 'declined', decline_code = '12 raw:51', settled_at = now() WHERE id = $1";
    let disputed = "INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, counted_minor, state) SELECT gen_random_uuid(), id, id::text, amount_minor, 0, 'open' FROM billing.payment WHERE id = $1";
    let mut payments = vec![];
    for n in 0..4 {
        payments.push(w.last(n).await.0);
    }
    let somebody_waits = async || {
        for n in 0.. {
            if lock_waits(&w.pool).await > 0 {
                break;
            }
            assert!(n < 200, "nobody waited");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };

    // One is saved before, two are written and not saved when the step begins, and one comes before the step is saved.
    sqlx::query(refused).bind(payments[0]).execute(&w.pool).await.unwrap();
    let mut older = w.pool.begin().await.unwrap();
    sqlx::query(refused).bind(payments[1]).execute(&mut *older).await.unwrap();
    sqlx::query(disputed).bind(payments[2]).execute(&mut *older).await.unwrap();
    let mut update = w.pool.begin().await.unwrap();
    let saved = async {
        somebody_waits().await;
        older.commit().await.unwrap();
    };
    tokio::join!(sqlx::raw_sql(step).execute(&mut *update), saved).0.unwrap();
    let saved = async {
        somebody_waits().await;
        update.commit().await.unwrap();
    };
    tokio::join!(sqlx::query(disputed).bind(payments[3]).execute(&w.pool), saved).0.unwrap();
    payments.sort();
    let listed = async || sqlx::query_scalar::<_, Uuid>("SELECT payment_id FROM billing.unread_failure ORDER BY 1").fetch_all(&w.pool).await.unwrap();
    assert_eq!(listed().await, payments);

    // The look goes through all of them, however few it takes at a time.
    sqlx::query("DELETE FROM billing.unread").execute(&w.pool).await.unwrap();
    let (mut after, mut found) = (Uuid::nil(), vec![]);
    loop {
        let (upto, missing): (Option<Uuid>, Vec<Uuid>) =
            sqlx::query_as("SELECT upto, missing FROM billing.mend_unread($1, 1)").bind(after).fetch_one(&w.pool).await.unwrap();
        found.extend(missing);
        let Some(upto) = upto else { break };
        after = upto;
    }
    assert_eq!((found, listed().await), (payments.clone(), payments));
}

/// One payout of these lines, each with its kind, its reference and its amount.
fn payout(lines: &[(&str, String, i64)]) -> About {
    let lines: Vec<PayoutLine> = lines
        .iter()
        .enumerate()
        .map(|(n, (kind, provider_ref, gross_minor))| PayoutLine {
            what: None,
            line_ref: n.to_string(),
            kind: (*kind).into(),
            provider_ref: Some(provider_ref.clone()),
            payment_ref: None,
            gross_minor: *gross_minor,
            fee_minor: 0,
        })
        .collect();
    let net_minor = lines.iter().map(|l| l.gross_minor).sum();
    About::Payouts(vec![Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor, currency: "USD".into(), lines }])
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_takes_its_payers_in_the_order_everybody_does(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.billed().await;
    let mut payers = vec![];
    for (n, account) in w.accounts.iter().enumerate() {
        payers.push((*account, w.last(n).await.2.unwrap()));
    }
    payers.sort();
    let [(first, _), (second, _)] = &payers[..] else { unreachable!() };
    let lines: Vec<_> = payers.iter().rev().map(|(_, r)| ("dispute", format!("{NOT_COLLECTED}{r}"), -PRICE)).collect();
    let the_other = "SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE NOWAIT";
    assert_eq!(payer_first(&w.pool, *first, the_other, *second, w.notice(payout(&lines), "payout")).await, StatusCode::OK);
    assert_eq!(w.number("SELECT count(*) FROM billing.dispute WHERE $1::uuid IS NOT NULL").await, 2);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_line_of_a_payout_that_waits_is_taken_after_its_payer(pool: PgPool) {
    let w = waiting(pool, 1, "bank").await;
    let payment = w.last(0).await.0;
    let provider_ref = format!("demo_{}", payment.simple());
    sqlx::query("UPDATE billing.payment SET provider_ref = $1").bind(&provider_ref).execute(&w.pool).await.unwrap();
    assert_eq!(w.notice(payout(&[("payment", provider_ref, PRICE)]), "payout").await, StatusCode::OK);
    let line: Uuid = sqlx::query_scalar("SELECT id FROM billing.payout_line WHERE problem = 'not_paid_here'").fetch_one(&w.pool).await.unwrap();
    let the_line = "SELECT 1 FROM billing.payout_line WHERE id = $1 FOR UPDATE NOWAIT";
    payer_first(&w.pool, w.accounts[0], the_line, line, matching::ask_payouts(&crate::common::program(&w.app).await, w.club)).await.unwrap();
    assert_eq!(w.notice(paid(payment, PRICE), "paid").await, StatusCode::OK);
    assert_eq!(w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await["problems"], json!([]));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_about_an_old_payment_takes_the_payer_first(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let old: Uuid = sqlx::query_scalar(
        "INSERT INTO billing.old_payment (id, account_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref)
         VALUES (gen_random_uuid(), $1, current_date - 30, 'card', 'recurring', 'paid', $2, 'demo', 'old_1') RETURNING id",
    )
    .bind(w.accounts[0])
    .bind(PRICE)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    let about = About::Dispute {
        payment_ref: "old_1".into(),
        provider_ref: "dp_old".into(),
        amount_minor: PRICE,
        state: "open".into(),
        reason: None,
        code: None,
        answer_by: None,
    };
    let the_old_one = "SELECT 1 FROM billing.old_payment WHERE id = $1 FOR UPDATE NOWAIT";
    assert_eq!(payer_first(&w.pool, w.accounts[0], the_old_one, old, w.notice(about, "disputed")).await, StatusCode::OK);
    assert_eq!(w.text("SELECT d.state FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, ["open"]);
}

/// What can be heard of a payment before it is known to be paid.
fn news(payment: Uuid, what: &str, by_our_name: bool) -> About {
    let provider_ref = format!("demo_{}", payment.simple());
    let payment_ref = if by_our_name { payment.to_string() } else { provider_ref.clone() };
    match what {
        "warned" => About::Warned { payment_ref, kind: "inquiry".into(), code: None, answer_by: None },
        "not collected" => About::Dispute {
            payment_ref,
            provider_ref: format!("capture:{provider_ref}"),
            amount_minor: PRICE,
            state: "open".into(),
            reason: None,
            code: Some("capture_failed".into()),
            answer_by: None,
        },
        _ => {
            let About::Dispute { provider_ref, amount_minor, state, reason, code, answer_by, .. } = dispute(payment, PRICE, "open") else { unreachable!() };
            About::Dispute { payment_ref, provider_ref, amount_minor, state, reason, code, answer_by }
        }
    }
}

const NEWS: [&str; 3] = ["not collected", "disputed", "warned"];

/// Members whose charge got no answer, so Harbor does not know the provider's reference either.
async fn no_answer(pool: PgPool, many: usize) -> World {
    let w = waiting(pool, many, "card").await;
    sqlx::query("UPDATE billing.payment SET state = 'unknown', provider_ref = NULL").execute(&w.pool).await.unwrap();
    w
}

async fn lock_waits(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'").fetch_one(pool).await.unwrap()
}

/// The first notice has done all its work and is not saved yet when the second one comes. It is saved once the second one is through, or waits for it.
async fn cross(w: &World, first: (About, &str), second: (About, &str)) {
    let mut held = w.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(7)").execute(&mut *held).await.unwrap();
    let hold = format!(
        "CREATE OR REPLACE FUNCTION billing.hold_first() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(7); RETURN NEW; END $$;
         CREATE OR REPLACE TRIGGER hold_first BEFORE UPDATE ON billing.provider_notice FOR EACH ROW WHEN (OLD.outcome = 'taken' AND NEW.notice_id = '{}') EXECUTE FUNCTION billing.hold_first();",
        first.1
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(hold)).execute(&w.pool).await.unwrap();
    let other = async {
        for n in 0.. {
            if lock_waits(&w.pool).await > 0 {
                break;
            }
            assert!(n < 200, "the first notice was not held");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let mut second = std::pin::pin!(w.notice(second.0, second.1));
        let through = loop {
            tokio::select! {
                status = &mut second => break Some(status),
                () = tokio::time::sleep(std::time::Duration::from_millis(50)) => if lock_waits(&w.pool).await > 1 { break None },
            }
        };
        held.commit().await.unwrap();
        match through {
            Some(status) => status,
            None => second.await,
        }
    };
    assert_eq!(tokio::join!(w.notice(first.0, first.1), other), (StatusCode::OK, StatusCode::OK));
}

/// What of the news was not acted on exactly once.
async fn not_heard(w: &World, payment: Uuid, what: &str) -> Option<String> {
    let found: (String, i64, i64, i64) = sqlx::query_as(
        "SELECT state, (SELECT count(*) FROM billing.payment_failure WHERE payment_id = p.id), (SELECT count(*) FROM billing.dispute WHERE payment_id = p.id),
           (SELECT count(*) FROM billing.provider_notice WHERE outcome = 'waiting' AND about::text LIKE '%' || replace(p.id::text, '-', '') || '%') FROM billing.payment p WHERE id = $1",
    )
    .bind(payment)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    let wanted = ("paid".to_string(), 1, i64::from(what != "warned"), 0);
    (found != wanted).then(|| format!("{what}: {found:?}"))
}

async fn crossed(pool: PgPool, news_first: bool) {
    let w = no_answer(pool, 6).await;
    let mut lost = vec![];
    for n in 0..6 {
        let (what, by_our_name) = (NEWS[n / 2], n % 2 == 1);
        let payment = w.last(n).await.0;
        let (came, taken) = (format!("news {n}"), format!("paid {n}"));
        let (news, paid) = ((news(payment, what, by_our_name), came.as_str()), (paid(payment, PRICE), taken.as_str()));
        if news_first {
            cross(&w, news, paid).await
        } else {
            cross(&w, paid, news).await
        }
        lost.extend(not_heard(&w, payment, what).await.map(|l| format!("{l}, by our name: {by_our_name}")));
    }
    assert_eq!(lost, Vec::<String>::new());
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_that_is_being_saved_while_its_payment_is_taken_is_heard(pool: PgPool) {
    crossed(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_that_comes_while_its_payment_is_being_taken_is_heard(pool: PgPool) {
    crossed(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_daily_work_hears_what_was_left_waiting_and_counts_it_once(pool: PgPool) {
    let w = no_answer(pool, 5).await;
    let keep = "INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, about, received_at) VALUES ($1, $2, 'test', 'waiting', $3, now() - interval '1 day')";
    let provider = w.provider().await.0;
    sqlx::query(keep).bind(provider).bind("a bad one").bind(json!({ "nobody": "knows" })).execute(&w.pool).await.unwrap();
    for (n, what) in NEWS.into_iter().enumerate() {
        let payment = w.last(n).await.0;
        assert_eq!(w.notice(paid(payment, PRICE), &format!("paid {n}")).await, StatusCode::OK);
        let about = serde_json::to_value(news(payment, what, n == 1)).unwrap();
        sqlx::query(keep).bind(provider).bind(format!("left {n}")).bind(about).execute(&w.pool).await.unwrap();
    }
    // This one is not paid, so it goes on waiting.
    let open = w.last(3).await.0;
    assert_eq!(w.notice(news(open, "disputed", false), "early").await, StatusCode::OK);
    // This one names only the dispute it goes on with.
    let dispute_ref = format!("dp_{}", w.last(1).await.0.simple());
    let won = About::Dispute {
        payment_ref: dispute_ref.clone(),
        provider_ref: dispute_ref,
        amount_minor: PRICE,
        state: "won".into(),
        reason: None,
        code: None,
        answer_by: None,
    };
    sqlx::query(keep).bind(provider).bind("won").bind(serde_json::to_value(won).unwrap()).execute(&w.pool).await.unwrap();
    // An earlier system took this one, and may have settled it since. A person decides.
    let theirs = w.last(4).await.0;
    assert_eq!(w.notice(paid(theirs, PRICE), "theirs").await, StatusCode::OK);
    sqlx::query("UPDATE billing.payment SET cause = 'history' WHERE id = $1").bind(theirs).execute(&w.pool).await.unwrap();
    let about = serde_json::to_value(news(theirs, "disputed", false)).unwrap();
    sqlx::query(keep).bind(provider).bind("of theirs").bind(about).execute(&w.pool).await.unwrap();
    tokio::join!(async { billing::daily(&crate::common::program(&w.app).await).await }, async { billing::daily(&crate::common::program(&w.app).await).await });
    billing::daily(&crate::common::program(&w.app).await).await;
    for (n, what) in NEWS.into_iter().enumerate() {
        assert_eq!(not_heard(&w, w.last(n).await.0, what).await, None);
    }
    assert_eq!(
        w.text("SELECT d.state FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1 ORDER BY 1").await,
        ["open", "won"]
    );
    assert_eq!(w.number("SELECT sum(counted_minor)::bigint FROM billing.dispute WHERE $1::uuid IS NOT NULL").await, 2 * PRICE);
    assert_eq!(
        w.text("SELECT notice_id FROM billing.provider_notice WHERE outcome = 'waiting' AND $1::uuid IS NOT NULL ORDER BY 1").await,
        ["a bad one", "early", "of theirs"]
    );
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debit_that_was_not_collected_is_not_paid_because_it_had_been_allowed(pool: PgPool) {
    let w = waiting(pool, 4, "bank").await;
    let mut all = vec![];
    for n in 0..4 {
        all.push(w.last(n).await.0);
    }
    let not_collected = |payment| no(payment, "R01 capture_failed");
    // Given up by Harbor before anything was heard.
    sqlx::query("UPDATE billing.payment SET state = 'missed' WHERE id = $1").bind(all[1]).execute(&w.pool).await.unwrap();
    for (n, state) in [(0, "declined"), (1, "missed")] {
        assert_eq!(w.notice(not_collected(all[n]), &format!("failed {n}")).await, StatusCode::OK);
        for again in ["paid", "paid again"] {
            assert_eq!(w.notice(paid(all[n], PRICE), &format!("{again} {n}")).await, StatusCode::OK);
            assert_eq!(w.last(n).await.1, state, "{again}");
        }
    }
    // The money itself is no older news: it stands in a payout, for a person to look at.
    let provider_ref = format!("demo_{}", all[0].simple());
    let line = PayoutLine {
        what: None,
        line_ref: "1".into(),
        kind: "payment".into(),
        provider_ref: Some(provider_ref),
        payment_ref: None,
        gross_minor: PRICE,
        fee_minor: 0,
    };
    let payout =
        Payout { provider_ref: "po_1".into(), arrived_on: chrono::Utc::now().date_naive(), net_minor: PRICE, currency: "USD".into(), lines: vec![line] };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "payout").await, StatusCode::OK);
    assert_eq!(w.text("SELECT problem FROM billing.payout_line WHERE $1::uuid IS NOT NULL").await, ["not_paid_here"]);
    // A second one under the same name was taken, and so was one whose first answer was a plain no.
    assert_eq!(w.notice(not_collected(all[2]), "failed 2").await, StatusCode::OK);
    let About::Charge { reference, .. } = paid(all[2], PRICE) else { unreachable!() };
    let outcome = Outcome::Paid { provider_ref: "demo_other".into(), amount_minor: PRICE, currency: "USD".into() };
    assert_eq!(w.notice(About::Charge { reference, provider_ref: "demo_other".into(), outcome }, "other").await, StatusCode::OK);
    assert_eq!(w.notice(no(all[3], "R01"), "failed 3").await, StatusCode::OK);
    assert_eq!(w.notice(paid(all[3], PRICE), "paid 3").await, StatusCode::OK);
    for n in [2, 3] {
        assert_eq!(w.last(n).await.1, "paid");
    }
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE look IS NOT NULL AND club_id = $1").await, 2);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_that_says_not_collected_first_is_heard_once_the_payment_is_known(pool: PgPool) {
    let w = no_answer(pool, 1).await;
    let payment = w.last(0).await.0;
    let lines = [("dispute", format!("{NOT_COLLECTED}demo_{}", payment.simple()), -PRICE)];
    assert_eq!(w.notice(payout(&lines), "payout").await, StatusCode::OK);
    assert_eq!(w.notice(paid(payment, PRICE), "paid").await, StatusCode::OK);
    assert_eq!(not_heard(&w, payment, "not collected").await, None);
    w.sound().await;
}
