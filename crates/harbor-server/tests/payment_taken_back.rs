//! Money that a bank or provider takes back is owed again once, whatever name it comes under.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, dispute, paid};
use common::app;
use harbor::billing::provider::{About, Outcome, RefundOutcome};
use harbor::billing::{debts, payments};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// What a case is called, the kind of the way to pay, and what is heard of it first.
type Way = (&'static str, &'static str, fn(Uuid) -> About);

fn no(payment: Uuid, code: &str) -> About {
    let provider_ref = format!("demo_{}", payment.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: code.into(), text: "Words that decide nothing.".into() };
    About::Charge { reference: Some(payment), provider_ref, outcome }
}

fn named(payment: Uuid, name: &str, amount: i64, state: &str) -> About {
    let About::Dispute { payment_ref, reason, .. } = dispute(payment, amount, state) else { unreachable!() };
    let provider_ref = if name == "capture" { format!("capture:{payment_ref}") } else { name.into() };
    let code = Some(if name == "capture" { "capture_failed" } else { "R01" }.into());
    About::Dispute { payment_ref, provider_ref, amount_minor: amount, state: state.into(), reason, code, answer_by: None }
}

async fn told(w: &World, about: About) {
    assert_eq!(w.notice(about, &Uuid::now_v7().to_string()).await, StatusCode::OK);
}

async fn stand(w: &World) -> (i64, i64) {
    (w.owes(0).await, w.credit(0).await)
}

async fn look(w: &World, payment: Uuid) -> String {
    w.get(&format!("/v1/payments/{payment}")).await["look"].as_str().unwrap_or_default().into()
}

/// A payment of the usual price that was taken.
async fn taken(pool: &PgPool, name: &str, kind: &'static str) -> (World, Uuid) {
    let w = billing_help::club(app(pool.clone()), name, &["silent"]).await;
    sqlx::query("UPDATE billing.payment_method SET kind = $1 WHERE account_id = ANY($2)").bind(kind).bind(&w.accounts).execute(&w.pool).await.unwrap();
    w.billed().await;
    let payment = w.last(0).await.0;
    told(&w, paid(payment, PRICE)).await;
    assert_eq!(stand(&w).await, (0, 0));
    (w, payment)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_return_under_two_names_is_owed_once(pool: PgPool) {
    let ways: [Way; 3] =
        [("returned", "bank", |p| no(p, "R01")), ("cancelled", "card", |p| no(p, "cancelled")), ("capture", "card", |p| named(p, "capture", PRICE, "open"))];
    for (way, kind, first) in ways {
        for turned in [false, true] {
            let case = format!("{way} {turned}");
            let (w, payment) = taken(&pool, &case.replace(' ', "-"), kind).await;
            let mut both = [first(payment), named(payment, "D1", PRICE, "lost")];
            if turned {
                both.reverse();
            }
            for about in both {
                told(&w, about).await;
                assert!(w.owes(0).await <= PRICE, "{case}");
            }
            assert_eq!(stand(&w).await, (PRICE, 0), "{case}");
            assert_eq!(
                w.number(
                    "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('clearing', 'disputes')"
                )
                .await,
                0,
                "{case}: it left once"
            );
            let seen = w.get(&format!("/v1/payments/{payment}")).await;
            assert_eq!(seen["disputes"].as_array().unwrap().len(), 2, "{case}: both notices are kept");
            w.sound().await;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn disputes_for_parts_add_up_to_what_was_taken_and_no_further(pool: PgPool) {
    let (w, payment) = taken(&pool, "parts", "card").await;
    told(&w, named(payment, "D1", 10_000, "lost")).await;
    told(&w, named(payment, "D2", 2_900, "lost")).await;
    assert_eq!(stand(&w).await, (PRICE, 0));

    let (w, payment) = taken(&pool, "above", "card").await;
    told(&w, named(payment, "D1", 10_000, "open")).await;
    told(&w, named(payment, "D2", 4_000, "lost")).await;
    assert_eq!(stand(&w).await, (0, 0));
    assert!(look(&w, payment).await.contains("40.00"), "a person sees that the amounts do not fit");
    // The first one was won, so the second can only have been one of its own.
    told(&w, named(payment, "D1", 10_000, "won")).await;
    assert_eq!(stand(&w).await, (4_000, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_taking_heard_before_the_win_is_owed_once(pool: PgPool) {
    let (w, payment) = taken(&pool, "order", "card").await;
    for (name, state) in [("D1", "open"), ("D1-second", "lost"), ("D1", "back"), ("D1", "open"), ("D1-second", "lost")] {
        told(&w, named(payment, name, PRICE, state)).await;
        assert!(w.owes(0).await <= PRICE, "{name} {state}");
    }
    assert_eq!(stand(&w).await, (PRICE, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_end_of_the_time_to_answer_takes_nothing_by_itself(pool: PgPool) {
    for (n, (states, owes)) in
        [(&["open", "back", "ended"][..], 0), (&["open", "ended"][..], PRICE), (&["open", "ended", "back"][..], 0)].into_iter().enumerate()
    {
        let (w, payment) = taken(&pool, &format!("ended{n}"), "card").await;
        for state in states {
            told(&w, named(payment, "D1", PRICE, state)).await;
        }
        assert_eq!(stand(&w).await, (owes, 0), "{states:?}");
        if states.ends_with(&["back", "ended"]) {
            assert!(look(&w, payment).await.contains("time to answer"), "a person looks at it");
        }
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_never_lets_more_be_taken_back_than_was_paid(pool: PgPool) {
    let (w, payment) = taken(&pool, "database", "card").await;
    let add = |name: &'static str, amount: i64| {
        sqlx::query("INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, state) VALUES ($1, $2, $3, $4, 'lost')")
            .bind(Uuid::now_v7())
            .bind(payment)
            .bind(name)
            .bind(amount)
    };
    assert!(add("X1", PRICE + 1).execute(&w.pool).await.is_err());
    add("X2", PRICE - 100).execute(&w.pool).await.unwrap();
    let (a, b) = tokio::join!(add("X3", 100).execute(&w.pool), add("X4", 100).execute(&w.pool));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1, "two at once take turns");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_that_is_collected_after_all_counts(pool: PgPool) {
    let not_collected = |sure: bool| json!({ "action": "not_collected", "reason": "Their support says so", "provider_says_final": sure });
    for case in ["nothing else", "cash", "a retry"] {
        let (w, payment) = taken(&pool, &case.replace(' ', "-"), "card").await;
        told(&w, named(payment, "capture", PRICE, "open")).await;
        let path = format!("/v1/billing/failures/{payment}");
        assert_eq!(w.ask("POST", &path, not_collected(false)).await.status, StatusCode::CONFLICT, "the provider still tries");
        w.done("POST", &path, not_collected(true)).await;
        assert_eq!(stand(&w).await, (PRICE, 0));

        let pay = |how: &str| json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": how });
        let mut retry = None;
        if case == "cash" {
            w.done("POST", "/v1/payments", pay("cash")).await;
        } else if case == "a retry" {
            // Saved, and it has not left yet.
            sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_lost' WHERE account_id = $1").bind(w.accounts[0]).execute(&w.pool).await.unwrap();
            let id: Uuid = w.done("POST", "/v1/payments", pay("stored")).await["id"].as_str().unwrap().parse().unwrap();
            sqlx::query("UPDATE billing.payment SET state = 'sent' WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
            sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good' WHERE account_id = $1").bind(w.accounts[0]).execute(&w.pool).await.unwrap();
            retry = Some(id);
        }
        for _ in 0..2 {
            told(&w, named(payment, "capture", PRICE, "won")).await;
        }
        assert_eq!(stand(&w).await, (0, if case == "cash" { PRICE } else { 0 }), "{case}");
        let look = look(&w, payment).await;
        assert!(look.contains("collected this after all"), "{case}: {look}");
        assert_eq!(look.contains("another payment"), case != "nothing else", "{case}: {look}");
        if let Some(retry) = retry {
            let before = w.provider_took().await;
            payments::loose_ends(&crate::common::program(&w.app).await, w.club, None).await.unwrap();
            assert_eq!(w.provider_took().await, before, "nothing more is taken");
            assert_eq!(w.get(&format!("/v1/payments/{retry}")).await["state"], "missed");
        }
        assert_eq!(w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await, json!([]), "{case}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_ten_days_a_payment_that_was_not_collected_needs_no_confirmation(pool: PgPool) {
    let (w, payment) = taken(&pool, "late", "card").await;
    told(&w, named(payment, "capture", PRICE, "open")).await;
    sqlx::query("UPDATE billing.dispute SET created_at = created_at - interval '10 days 1 hour'").execute(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": "not_collected", "reason": "Ten days are over" })).await;
    assert_eq!(stand(&w).await, (PRICE, 0));
    w.sound().await;
}

/// Eleven days after the provider said that it could not collect a payment, without another word.
async fn time_is_over(pool: &PgPool, name: &str) -> (World, Uuid) {
    let (w, payment) = taken(pool, name, "card").await;
    told(&w, named(payment, "capture", PRICE, "open")).await;
    sqlx::query("UPDATE billing.dispute SET created_at = created_at - interval '11 days' WHERE payment_id = $1").bind(payment).execute(&w.pool).await.unwrap();
    (w, payment)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_said_of_a_payment_that_was_not_collected_goes_with_the_time(pool: PgPool) {
    let (w, payment) = taken(&pool, "words", "card").await;
    let looked = format!("/v1/payments/{payment}/looked");
    let to_look_at = format!("/v1/payments?club_id={}&state=look", w.club);
    told(&w, named(payment, "capture", PRICE, "open")).await;
    let early = look(&w, payment).await;
    assert!(early.contains("until") && early.contains("do not charge it again"), "{early}");
    w.done("POST", &looked, json!({})).await;
    assert_eq!(look(&w, payment).await, "");
    assert_eq!(w.get(&to_look_at).await["payments"], json!([]));

    sqlx::query("UPDATE billing.dispute SET created_at = created_at - interval '10 days'").execute(&w.pool).await.unwrap();
    let late = look(&w, payment).await;
    let reference = format!("demo_{}", payment.simple());
    assert!(late.contains("ask the provider") && late.contains(&reference), "{late}");
    assert!(!late.contains("do not charge it again"), "{late}");
    assert_eq!(w.get(&to_look_at).await["payments"][0]["look"], json!(late), "looking at it once is not enough");
    assert_eq!(w.get(&format!("/v1/billing?club_id={}", w.club)).await["look"], 1);
    assert_eq!(w.ask("POST", &looked, json!({})).await.status, StatusCode::CONFLICT, "it takes a decision now");
    let allow = json!({ "action": "allow", "reason": "They asked" });
    assert_eq!(w.ask("POST", &format!("/v1/billing/failures/{payment}"), allow).await.status, StatusCode::CONFLICT, "nobody knows yet whether it is paid");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_whose_time_is_over_comes_before_a_later_deadline(pool: PgPool) {
    let w = billing_help::club(app(pool.clone()), "order", &["silent", "silent"]).await;
    w.billed().await;
    let (payment, other) = (w.last(0).await.0, w.last(1).await.0);
    for (id, name) in [(payment, "capture"), (other, "D1")] {
        told(&w, paid(id, PRICE)).await;
        told(&w, named(id, name, PRICE, "open")).await;
    }
    sqlx::query("UPDATE billing.dispute SET created_at = created_at - interval '11 days' WHERE payment_id = $1").bind(payment).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_failure SET answer_by = now() + interval '1 day' WHERE payment_id = $1").bind(other).execute(&w.pool).await.unwrap();
    let list = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|f| f["payment_id"].as_str().unwrap()).collect();
    assert_eq!(ids, [payment.to_string(), other.to_string()]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_after_the_time_is_over_counts_once_before_and_after_the_decision(pool: PgPool) {
    // What was decided, and what is owed after it and after the money came late.
    for (decided, owes) in [(None, PRICE), (Some("collected"), 0), (Some("not_collected"), PRICE)] {
        for news in ["won", "open"] {
            let case = format!("{} {news}", decided.unwrap_or("nothing"));
            let (w, payment) = time_is_over(&pool, &case.replace([' ', '_'], "-")).await;
            let before = w.provider_took().await;
            assert_eq!(stand(&w).await, (0, 0), "{case}: it is not owed while nobody knows");
            if let Some(action) = decided {
                w.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": action, "reason": "Their support says so" })).await;
                assert_eq!(stand(&w).await, (owes, 0), "{case}");
            }
            for _ in 0..2 {
                told(&w, named(payment, "capture", PRICE, news)).await;
            }
            let after = if news == "open" && decided == Some("not_collected") { PRICE } else { 0 };
            assert_eq!(stand(&w).await, (after, 0), "{case}");
            harbor::billing::debts::daily(&crate::common::program(&w.app).await, w.club).await.unwrap();
            assert_eq!(w.provider_took().await, before, "{case}: nothing is charged by itself");
            w.sound().await;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_pages_of_what_needs_a_look_leave_nobody_out(pool: PgPool) {
    let w = billing_help::club(app(pool.clone()), "pages", &["silent"; 7]).await;
    w.billed().await;
    let mut ids = Vec::new();
    for n in 0..7 {
        ids.push(w.last(n).await.0);
    }
    // Two that nobody has to look at, one of them on its way since yesterday.
    for n in [0, 1, 2, 3] {
        told(&w, paid(ids[n], PRICE)).await;
    }
    for n in [1, 2] {
        told(&w, named(ids[n], "capture", PRICE, "open")).await;
    }
    sqlx::query("UPDATE billing.dispute SET created_at = created_at - interval '11 days'").execute(&w.pool).await.unwrap();
    for (n, set) in [
        (1, "look = 'Look at it.'"),
        (2, "look = NULL"),
        (3, "look = 'Look at it.'"),
        (4, "state = 'pending', look = NULL, created_at = now() - interval '11 days'"),
        (5, "state = 'unknown', provider_ref = NULL, look = NULL, created_at = now() - interval '3 days'"),
        (6, "state = 'pending', look = NULL, created_at = now() - interval '1 day'"),
    ] {
        let sql = format!("UPDATE billing.payment SET {set} WHERE id = $1");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(ids[n]).execute(&w.pool).await.unwrap();
    }
    let mut expected = ids[1..6].to_vec();
    expected.sort_unstable_by(|a, b| b.cmp(a));
    let list = format!("/v1/payments?club_id={}&state=look", w.club);
    for limit in 1..=5 {
        let (mut seen, mut after) = (Vec::new(), String::new());
        loop {
            let page = w.get(&format!("{list}&limit={limit}{after}")).await;
            seen.extend(page["payments"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().parse::<Uuid>().unwrap()));
            let Some(next) = page["next"].as_str() else { break };
            after = format!("&after={next}");
        }
        assert!(seen == expected, "{limit} on a page");
    }
    for (n, (account, id)) in w.accounts.iter().zip(&ids).enumerate() {
        let page = w.get(&format!("{list}&limit=1&account_id={account}")).await;
        let found = page["payments"].as_array().unwrap().first().map(|p| p["id"] == json!(id));
        assert_eq!(found, (1..6).contains(&n).then_some(true), "payer {n}");
        assert!(page["next"].is_null(), "payer {n}");
    }
}

/// A payment without an answer that came after all, once the same was paid in cash.
async fn came_twice(pool: &PgPool, name: &str) -> (World, Uuid) {
    let w = billing_help::club(app(pool.clone()), name, &["silent"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "even_if_open": true, "again": true });
    w.done("POST", "/v1/payments", cash).await;
    told(&w, paid(payment, PRICE)).await;
    assert_eq!((stand(&w).await, still_twice(&w).await), ((0, PRICE), Some(PRICE)));
    (w, payment)
}

/// What the list of payments to look at says is still there of money that came twice.
async fn still_twice(w: &World) -> Option<i64> {
    let list = w.get(&format!("/v1/payments?account_id={}&state=look", w.accounts[0])).await;
    list["payments"].as_array().unwrap().iter().find_map(|p| p["twice_minor"].as_i64())
}

/// The tab To look at of the list of payments: what each is now, and why it is there.
async fn tab(w: &World) -> Vec<(String, String)> {
    let page = w.get("/v1/payments/page?where=status:any:look").await;
    let says = |p: &Value, what: &str| p[what].as_str().unwrap_or_default().to_string();
    page["rows"].as_array().unwrap().iter().map(|p| (says(p, "standing"), says(p, "in_short"))).collect()
}

fn row(standing: &str, in_short: &str) -> Vec<(String, String)> {
    vec![(standing.into(), in_short.into())]
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_came_twice_is_listed_until_all_of_it_was_given_back(pool: PgPool) {
    let (w, payment) = came_twice(&pool, "back").await;
    let (looked, refunds) = (format!("/v1/payments/{payment}/looked"), format!("/v1/payments/{payment}/refunds"));
    assert!(look(&w, payment).await.contains("129.00 USD is still on this account"));
    assert_eq!(tab(&w).await, row("paid", "Paid twice"));
    for (amount, left) in [(5_000, Some(PRICE - 5_000)), (PRICE - 5_000, None)] {
        assert_eq!(w.ask("POST", &looked, json!({})).await.status, StatusCode::CONFLICT);
        w.done("POST", &refunds, json!({ "amount_minor": amount, "reason": "Paid twice" })).await;
        assert_eq!((still_twice(&w).await, w.owes(0).await), (left, 0));
    }
    assert_eq!((stand(&w).await, look(&w, payment).await.as_str()), ((0, 0), ""), "nobody has to press anything once it is given back");
    assert!(tab(&w).await.is_empty());

    // The bank returns the last refund.
    let (refund, its): (Uuid, String) =
        sqlx::query_as("SELECT id, provider_ref FROM billing.refund ORDER BY id DESC LIMIT 1").fetch_one(&w.pool).await.unwrap();
    let outcome = RefundOutcome::Failed { provider_ref: Some(its.clone()), why: "The account is closed.".into() };
    told(&w, About::Refund { reference: Some(refund), provider_ref: its, outcome }).await;
    assert_eq!((w.credit(0).await, still_twice(&w).await), (PRICE - 5_000, Some(PRICE - 5_000)));
    assert!(look(&w, payment).await.starts_with("Not given back: 79.00 USD"));
    assert_eq!(tab(&w).await, row("partly_refunded", "A refund came back"));
    assert_eq!(w.ask("POST", &looked, json!({})).await.status, StatusCode::CONFLICT);
    w.sound().await;
}

/// What is said later about the same payment does not hide that it came twice.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_does_not_hide_that_money_came_twice(pool: PgPool) {
    for (end, left) in [("won", Some(PRICE)), ("lost", None)] {
        let (w, payment) = came_twice(&pool, end).await;
        told(&w, named(payment, "D1", PRICE, "open")).await;
        assert!(look(&w, payment).await.contains("disputes this payment"), "{end}");
        let keep = w.ask("POST", &format!("/v1/payments/{payment}/keep-credit"), json!({ "reason": "They asked" })).await;
        assert_eq!((keep.status, still_twice(&w).await), (StatusCode::CONFLICT, Some(PRICE)), "{end}: the bank has the money");
        told(&w, named(payment, "D1", PRICE, end)).await;
        assert_eq!(still_twice(&w).await, left, "{end}");
        w.sound().await;
    }
}

async fn towels(w: &World) {
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 2_000 }] })).await;
}

const CREDIT_LINES: &str = "SELECT count(*) FROM platform.audit_log WHERE action = 'credit.used' AND after ->> 'club_id' = $1::text";

/// The bank takes back a part of a payment that came twice. Nobody has to decide about the rest any more, so it pays.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_bank_leaves_of_money_that_came_twice_pays_what_is_owed(pool: PgPool) {
    let (w, payment) = came_twice(&pool, "left").await;
    towels(&w).await;
    told(&w, named(payment, "D1", 5_000, "open")).await;
    assert_eq!((stand(&w).await, still_twice(&w).await), ((2_000, PRICE), Some(PRICE)), "while it is disputed it waits");
    // The same news twice pays once.
    for _ in 0..2 {
        told(&w, named(payment, "D1", 5_000, "lost")).await;
        assert_eq!((stand(&w).await, still_twice(&w).await), ((0, PRICE - 7_000), None));
        assert_eq!(w.number(CREDIT_LINES).await, 2, "the towels, and what the bank took back");
    }
    assert_eq!(w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1 AND state = 'open'").await, 0);
    w.sound().await;
}

/// News is written down also while a charge has no answer. The credit waits for the regular work then.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_bank_leaves_waits_while_a_charge_is_on_its_way(pool: PgPool) {
    let (w, payment) = came_twice(&pool, "beside").await;
    towels(&w).await;
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 2_000, "how": "stored" })).await;
    let (second, state, _) = w.last(0).await;
    assert!(second != payment && state != "paid", "it has no answer");
    told(&w, named(payment, "D1", 5_000, "lost")).await;
    assert_eq!((stand(&w).await, w.number(CREDIT_LINES).await), ((7_000, PRICE), 0));
    told(&w, paid(second, 2_000)).await;
    assert_eq!(stand(&w).await, (5_000, PRICE), "the card paid the towels");
    debts::daily(&common::program(&w.app).await, w.club).await.unwrap();
    assert_eq!(stand(&w).await, (0, PRICE - 5_000));
    w.sound().await;
}

/// Money the member never agreed to pay is theirs, so it waits for somebody in the same way.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn more_than_was_asked_for_is_listed_until_somebody_decides(pool: PgPool) {
    let w = billing_help::club(app(pool.clone()), "more", &["silent"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    told(&w, paid(payment, PRICE + 500)).await;
    assert_eq!((stand(&w).await, still_twice(&w).await), ((0, 500), Some(500)));
    assert!(look(&w, payment).await.starts_with("More was taken than was asked for: 5.00 USD is still on this account."));
    assert_eq!(tab(&w).await, row("paid", "Too much was taken"));
    let looked = w.ask("POST", &format!("/v1/payments/{payment}/looked"), json!({})).await;
    assert_eq!((looked.status, looked.body["type"].as_str()), (StatusCode::CONFLICT, Some("paid_twice")));
    let towels = json!({ "account_id": w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 2_000 }] });
    w.done("POST", "/v1/invoices", towels.clone()).await;
    assert_eq!(stand(&w).await, (2_000, 500), "it pays no other bill by itself");
    w.done("POST", &format!("/v1/payments/{payment}/keep-credit"), json!({ "reason": "They said so" })).await;
    assert_eq!(still_twice(&w).await, None);
    assert!(tab(&w).await.is_empty(), "kept as credit, so nobody has to look at it");
    assert_eq!(stand(&w).await, (1_500, 0), "it pays what is owed at once");
    w.done("POST", "/v1/invoices", towels).await;
    assert_eq!(stand(&w).await, (3_500, 0));
    w.sound().await;
}

/// Money that goes back, whoever sent it. The page of the member and its paper say who has to pay, and only when somebody has to.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_says_what_became_of_money_that_went_back(pool: PgPool) {
    const PART: i64 = 4_300;
    for (case, kind, title, heading, open, put) in [
        ("refund", "card", "Receipt", "Paid and taken off", 0, &[("payment", PRICE), ("refund", -PART), ("taken_off", PART)][..]),
        ("refund-all", "card", "Receipt", "Paid and taken off", 0, &[("payment", PRICE), ("refund", -PRICE), ("taken_off", PRICE)]),
        ("refund-owed", "card", "Invoice", "Paid", PART, &[("payment", PRICE), ("refund_owed", -PART)]),
        (
            "note-then-refund",
            "card",
            "Receipt",
            "Paid and taken off",
            0,
            &[("payment", PRICE), ("refund", -PART), ("taken_off", PART), ("to_credit", -PART), ("to_credit", PART)],
        ),
        (
            "note-then-refund-owed",
            "card",
            "Receipt",
            "Paid and taken off",
            0,
            &[("payment", PRICE), ("refund", -PART), ("taken_off", PART), ("to_credit", -PART), ("to_credit", PART)],
        ),
        ("returned", "bank", "Invoice", "Paid", PRICE, &[("dispute", -PRICE), ("payment", PRICE)]),
        ("dispute-open", "card", "Receipt", "Paid", 0, &[("payment", PRICE)]),
        ("dispute-lost", "card", "Invoice", "Paid", PRICE, &[("dispute", -PRICE), ("payment", PRICE)]),
        ("dispute-lost-then-won", "card", "Receipt", "Paid", 0, &[("dispute", -PRICE), ("dispute", PRICE), ("payment", PRICE)]),
    ] {
        let (w, payment) = taken(&pool, case, kind).await;
        let bill: Uuid = sqlx::query_scalar("SELECT invoice_id FROM billing.settlement WHERE source_id = $1").bind(payment).fetch_one(&w.pool).await.unwrap();
        let person: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
        let refund = async |amount: i64, owes_less: bool| {
            let why = json!({ "amount_minor": amount, "reason": "The pool was closed", "owes_less": owes_less });
            w.done("POST", &format!("/v1/payments/{payment}/refunds"), why).await;
        };
        if case.starts_with("note") {
            w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": PART, "reason": "The pool was closed" })).await;
        }
        match case {
            "refund" | "note-then-refund" => refund(PART, true).await,
            "refund-all" => refund(PRICE, true).await,
            "refund-owed" | "note-then-refund-owed" => refund(PART, false).await,
            "returned" => told(&w, named(payment, "R1", PRICE, "lost")).await,
            _ => {
                told(&w, named(payment, "D1", PRICE, "open")).await;
                if case != "dispute-open" {
                    told(&w, named(payment, "D1", PRICE, "lost")).await;
                }
                if case == "dispute-lost-then-won" {
                    told(&w, named(payment, "D1", PRICE, "won")).await;
                }
            }
        }
        // The ledger and the page say the same.
        assert_eq!(w.owes(0).await, open, "{case}");
        let mut db = w.pool.acquire().await.unwrap();
        let page = serde_json::to_value(harbor::developer::bills::read(&mut db, person, bill).await.unwrap()).unwrap();
        let mut parts: Vec<(&str, i64)> =
            page["put"].as_array().unwrap().iter().map(|p| (p["kind"].as_str().unwrap(), p["amount_minor"].as_i64().unwrap())).collect();
        parts.sort_unstable();
        assert_eq!((page["open_minor"].as_i64(), parts.as_slice()), (Some(open), put), "{case}");

        let (name, bytes) = harbor::developer::bills::written(&mut db, person, bill).await.unwrap();
        let text = common::pdf::text(&bytes);
        let number = page["number"].as_str().unwrap();
        assert_eq!(name, format!("{title}-{number}.pdf"), "{case}");
        assert!(text.starts_with(&format!("{title}\n{number}\n")) && text.contains(&format!("\n{title} {number}, as it stood on ")), "{case}: {text}");
        assert!(text.contains(&format!("\n{heading}\n")), "{case}: {text}");
        let usd = |n: i64| format!("{}${}.{:02}", if n < 0 { "-" } else { "" }, n.abs() / 100, n.abs() % 100);
        for (kind, amount) in put {
            let what = match (*kind, *amount > 0) {
                ("payment", _) => continue,
                ("refund", _) => "Refund",
                ("refund_owed", _) => "Given back, to pay again",
                ("taken_off", _) => "Taken off by the club",
                ("dispute", false) => "Payment returned",
                ("dispute", true) => "Payment came after all",
                ("to_credit", false) => "Kept as credit",
                ("to_credit", true) => "Taken from your credit",
                other => panic!("{other:?}"),
            };
            assert!(text.contains(&format!("{what}\n{}\n", usd(*amount))), "{case}: {what} is not in {text}");
        }
        assert_eq!(text.contains("\nRefund\n"), put.iter().any(|p| p.0 == "refund"), "{case}: {text}");
        assert_eq!(text.contains("Still to pay"), open > 0, "{case}: {text}");
        if open > 0 {
            assert!(text.contains(&format!("Still to pay\n{}\n", usd(open))), "{case}: {text}");
        }
        w.sound().await;
    }
}
