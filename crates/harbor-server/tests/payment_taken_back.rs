//! Money that a bank or provider takes back is owed again once, whatever name it comes under.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, dispute, paid};
use common::app;
use harbor::billing::payments;
use harbor::billing::provider::{About, Outcome};
use serde_json::json;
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
