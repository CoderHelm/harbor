//! A preview promises what will be charged, also when the payer has account credit. The promises are in docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, change, club, month, on, send, world};
use chrono::Months;
use common::{app, program};
use harbor::billing::payments::SURPLUS;
use harbor::billing::provider::{About, RefundOutcome};
use harbor::billing::{by_itself, runs, stops};
use harbor_core::membership::{Cadence, What};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

async fn gets(w: &World, n: usize, amount: i64) {
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[n]), json!({ "amount_minor": amount, "reason": "Broken shower" })).await;
}

/// Pays in advance, by check.
async fn ahead(w: &World, n: usize, amount: i64) {
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": amount, "how": "check", "more_than_owed": true, "reference": "1041" }))
        .await;
}

async fn run(w: &World, id: Uuid) -> Value {
    w.get(&format!("/v1/billing/runs/{id}")).await
}

/// What each bill of a run comes to, what credit pays of it, and what is charged.
async fn bills(w: &World, id: Uuid) -> Vec<(i64, i64, i64)> {
    let page = w.get(&format!("/v1/billing/runs/{id}/items?limit=200")).await;
    let mut all: Vec<(String, i64, i64, i64)> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let of = |name: &str| i[name].as_i64().unwrap();
            (i["id"].as_str().unwrap().to_string(), of("total_minor"), of("credit_used_minor"), of("charged_minor"))
        })
        .collect();
    all.sort();
    assert_eq!(page["charged_minor"].as_i64().unwrap(), all.iter().map(|b| b.3).sum::<i64>());
    all.into_iter().map(|b| (b.1, b.2, b.3)).collect()
}

fn sums(r: &Value) -> (i64, i64, i64) {
    let of = |name: &str| r[name].as_i64().unwrap();
    (of("total_minor"), of("credit_used_minor"), of("charged_minor"))
}

fn by_how(r: &Value) -> Vec<(String, i64, i64)> {
    r["by_how"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| (h["key"].as_str().unwrap().into(), h["count"].as_i64().unwrap(), h["amount_minor"].as_i64().unwrap()))
        .collect()
}

/// The first payer pays for everybody, each membership with a card of its own.
async fn one_payer(w: &World) {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::raw_sql("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    for sql in [
        "UPDATE memberships.membership m SET payment_method_id = (SELECT id FROM billing.payment_method WHERE account_id = m.account_id) WHERE account_id IN (SELECT id FROM billing.account WHERE club_id = (SELECT club_id FROM billing.account WHERE id = $1))",
        "UPDATE billing.payment_method SET is_default = account_id = $1, account_id = $1 WHERE account_id IN (SELECT id FROM billing.account WHERE club_id = (SELECT club_id FROM billing.account WHERE id = $1))",
        "UPDATE memberships.membership SET account_id = $1 WHERE account_id IN (SELECT id FROM billing.account WHERE club_id = (SELECT club_id FROM billing.account WHERE id = $1))",
    ] {
        sqlx::query(sql).bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    }
    // What is kept beside the books goes with them.
    sqlx::query("SELECT billing.keep_owing(ARRAY(SELECT id FROM billing.account), true)").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn bill(w: &World, id: Uuid) {
    w.say_start(id).await;
    assert!(runs::bill(&program(&w.app).await, id, None).await.unwrap());
}

/// Bills a run that was looked at, and holds what happened against what it said. Gives back what it said.
async fn kept(w: &World, id: Uuid) -> Value {
    let (said, each, took) = (run(w, id).await, bills(w, id).await, w.provider_took().await);
    w.say_start(id).await;
    assert!(runs::bill(&program(&w.app).await, id, None).await.unwrap());
    let after = run(w, id).await;
    assert_eq!(after["state"], "done", "{after}");
    assert_eq!((sums(&after), by_how(&after), bills(w, id).await), (sums(&said), by_how(&said), each), "the run did what its preview said");
    let by_card = by_how(&said).iter().filter(|h| h.0 == "card").map(|h| h.2).sum::<i64>();
    assert_eq!(sums(&said).2, by_card, "nobody is said to be charged who gets an invoice or has no way to pay");
    assert_eq!(w.provider_took().await - took, by_card, "and the cards were charged that much");
    w.sound().await;
    said
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_preview_says_what_is_billed_what_credit_pays_and_what_is_charged(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    gets(&w, 0, 5_000).await;
    // More credit than the bill.
    ahead(&w, 1, PRICE + 700).await;
    sqlx::query("UPDATE billing.account SET collect = 'invoice' WHERE id = $1").bind(w.accounts[2]).execute(&w.pool).await.unwrap();
    gets(&w, 2, 900).await;
    let id = w.looked(false).await;
    let said = kept(&w, id).await;
    assert_eq!(sums(&said), (PRICE * 4, PRICE + 5_900, PRICE * 2 - 5_000));
    let how = by_how(&said);
    assert_eq!(how, [("card".to_string(), 2, PRICE * 2 - 5_000), ("invoice".into(), 1, PRICE - 900), ("credit".into(), 3, PRICE + 5_900)]);
    assert_eq!((w.credit(1).await, w.owes(2).await), (700, PRICE - 900));
    for (which, payers, charged) in [("card", 2, PRICE * 2 - 5_000), ("credit", 3, PRICE - 5_000), ("invoice", 1, 0)] {
        let page = w.get(&format!("/v1/billing/runs/{id}/items?how={which}")).await;
        assert_eq!((page["count"].as_i64(), page["charged_minor"].as_i64()), (Some(payers), Some(charged)), "{which}");
    }
    // The month after holds what is billed against what was billed, not against what was charged.
    let next = run(&w, w.looked_at(month().0 + Months::new(1), false).await).await;
    assert_eq!((next["previous_minor"].as_i64(), next["net_minor"].as_i64()), (Some(PRICE * 4), Some(PRICE * 4)));
    assert_eq!(sums(&next), (PRICE * 4, 700, PRICE * 3 - 700));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_somebody_has_to_look_at_first_is_not_promised(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    ahead(&w, 0, 5_000).await;
    ahead(&w, 0, 300).await;
    sqlx::query("UPDATE billing.payment SET look = $1 WHERE amount_minor = 5000").bind(SURPLUS).execute(&w.pool).await.unwrap();
    let id = w.looked(false).await;
    assert_eq!(sums(&kept(&w, id).await), (PRICE, 300, PRICE - 300));
    assert_eq!(w.credit(0).await, 5_000);
}

async fn locker(w: &World, n: usize, amount: i64) {
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": amount }] })).await;
}

/// Something paid by card and given back, and the bank returns the refund. Gives back the payment.
async fn returned(w: &World, n: usize, amount: i64) -> Uuid {
    let before = w.credit(n).await;
    // What they have already would pay the bill.
    let more = json!({ "account_id": w.accounts[n], "amount_minor": amount, "how": "stored", "more_than_owed": true });
    if before == 0 {
        locker(w, n, amount).await;
    }
    w.done("POST", "/v1/payments", more).await;
    let payment = w.last(n).await.0;
    w.done("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Moved away" })).await;
    let refund: Uuid = sqlx::query_scalar("SELECT id FROM billing.refund WHERE payment_id = $1").bind(payment).fetch_one(&w.pool).await.unwrap();
    let outcome = RefundOutcome::Failed { provider_ref: None, why: "The card is closed.".into() };
    let name = format!("back_{payment}");
    assert_eq!(w.notice(About::Refund { reference: Some(refund), provider_ref: name.clone(), outcome }, &name).await, StatusCode::OK);
    assert_eq!(w.credit(n).await, before + amount);
    payment
}

/// A refund that came back pays the next bill before the card does. Only what is left of it waits to be sent back, and money
/// that came twice stays apart beside it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_came_back_pays_before_the_card_is_charged(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let mut given = Vec::new();
    for (n, amount) in [(0, 5_000), (1, PRICE + 700), (2, 300)] {
        given.push(returned(&w, n, amount).await);
        assert_eq!((w.owes(n).await, w.credit(n).await), (0, amount));
    }
    ahead(&w, 2, 5_000).await;
    sqlx::query("UPDATE billing.payment SET look = $1 WHERE account_id = $2 AND how = 'check'")
        .bind(SURPLUS)
        .bind(w.accounts[2])
        .execute(&w.pool)
        .await
        .unwrap();

    let id = w.looked(false).await;
    let page = w.get(&format!("/v1/billing/runs/{id}/items?limit=200")).await;
    for (n, credit, waits) in [(0, 5_000, 0), (1, PRICE, 0), (2, 300, 5_000)] {
        let item = page["items"].as_array().unwrap().iter().find(|i| i["account_id"] == json!(w.accounts[n])).unwrap();
        assert_eq!((&item["credit_used_minor"], &item["waits_minor"]), (&json!(credit), &json!(waits)), "{n}");
    }
    kept(&w, id).await;
    assert_eq!((w.credit(0).await, w.credit(1).await, w.credit(2).await), (0, 700, 5_000));
    for (n, left) in [(0, Value::Null), (1, json!(700))] {
        assert_eq!(w.get(&format!("/v1/payments/{}", given[n])).await["twice_minor"], left, "{n}");
    }
}

/// Two refunds that came back and money that came twice on one account. After a bill each line says what is still there of it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_has_paid_a_bill_is_not_said_to_be_there(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (first, second) = (returned(&w, 0, 300).await, returned(&w, 0, 500).await);
    ahead(&w, 0, 5_000).await;
    let twice = w.last(0).await.0;
    sqlx::query("UPDATE billing.payment SET look = $1 WHERE id = $2").bind(SURPLUS).bind(twice).execute(&w.pool).await.unwrap();
    let says = async |payment: Uuid| {
        let p = w.get(&format!("/v1/payments/{payment}")).await;
        (p["twice_minor"].as_i64(), p["look"].as_str().unwrap_or_default().to_owned())
    };
    let used = "A refund came back, and none of it is left as account credit.";
    let hold = async |of: &[(Uuid, Option<i64>, &str)], when: &str| {
        for (payment, left, text) in of {
            let (there, look) = says(*payment).await;
            assert!(there == *left && look.starts_with(text), "{when}: {there:?}, {look}");
        }
    };
    let apart = (twice, Some(5_000), "Paid twice: 50.00 USD");
    hold(&[(first, Some(300), "Not given back: 3.00 USD"), (second, Some(500), "Not given back: 5.00 USD"), apart], "before").await;
    locker(&w, 0, 400).await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 5_400));
    let rest = (second, Some(400), "Not given back: 4.00 USD");
    hold(&[(first, None, used), rest, apart], "after the bill").await;
    let page = w.get("/v1/payments/page?where=status:any:look&sort=-paid_twice,-on").await;
    let left: Vec<Option<i64>> = page["rows"].as_array().unwrap().iter().map(|r| r["twice_minor"].as_i64()).collect();
    assert_eq!(left, [Some(5_000), Some(400), None]);
    w.done("POST", &format!("/v1/payments/{first}/looked"), json!({})).await;

    // Credit that is there for another reason brings nothing back.
    w.done("POST", &format!("/v1/payments/{twice}/keep-credit"), json!({ "reason": "They asked for it" })).await;
    gets(&w, 0, 300).await;
    hold(&[(first, None, ""), rest, (twice, None, "")], "after it was kept").await;
    w.done("POST", &format!("/v1/payments/{second}/refunds"), json!({ "amount_minor": 100, "reason": "Moved away" })).await;
    hold(&[(second, Some(300), "Not given back: 3.00 USD")], "after a part was sent back").await;
    locker(&w, 0, 300).await;
    hold(&[(second, None, used)], "after the next bill").await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 5_300));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_came_twice_pays_nothing_until_a_person_has_kept_it(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    for n in [0, 1] {
        ahead(&w, n, 5_000).await;
    }
    sqlx::query("UPDATE billing.payment SET look = $1 WHERE amount_minor = 5000").bind(SURPLUS).execute(&w.pool).await.unwrap();
    // The second one was looked at, and the money stays as credit.
    sqlx::query("UPDATE billing.payment SET look = NULL WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let id = w.looked(false).await;
    let mut said = bills(&w, id).await;
    said.sort();
    assert_eq!(said, [(PRICE, 0, PRICE), (PRICE, 5_000, PRICE - 5_000)]);
    // Whoever is charged while their money waits is named, and stands first.
    assert_eq!(run(&w, id).await["odd"][0], json!({ "key": "waits", "count": 1, "amount_minor": PRICE }));
    let named = w.get(&format!("/v1/billing/runs/{id}/items?odd=waits")).await;
    assert_eq!((&named["count"], &named["items"][0]["account_id"], &named["items"][0]["waits_minor"]), (&json!(1), &json!(w.accounts[0]), &json!(5_000)));
    bill(&w, id).await;
    assert_eq!(w.provider_took().await, PRICE * 2 - 5_000, "the cards are charged what the preview said");
    assert_eq!((w.credit(0).await, w.credit(1).await), (5_000, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_pays_the_same_card_in_the_run_as_in_the_preview(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    one_payer(&w).await;
    gets(&w, 0, 10_000).await;
    ahead(&w, 0, 5_000).await;
    let id = w.looked(false).await;
    assert_eq!(bills(&w, id).await, [(PRICE, PRICE, 0), (PRICE, 2_100, PRICE - 2_100), (PRICE, 0, PRICE)]);
    kept(&w, id).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_from_corrected_days_pays_the_bill_it_comes_with(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.billed().await;
    let extra =
        What::AddAddon { addon_id: Uuid::now_v7(), name: "Towels".into(), amount_minor: 200, cadence: Cadence::Monthly, until: None, while_frozen: true };
    change(&w, 0, month().0 + Months::new(1), extra).await;
    // A freeze from the first of this month into the next one: all that was billed goes back, and the towels are the whole bill.
    let frozen = What::Freeze {
        until: Some(month().0 + Months::new(2) - chrono::Days::new(1)),
        code: "ordinary".into(),
        fee_minor: 0,
        once_on: None,
        extends: false,
        note: None,
    };
    change(&w, 0, on(2), frozen).await;
    let id = w.looked_at(month().0 + Months::new(1), false).await;
    let said = kept(&w, id).await;
    assert!(said["corrections"]["to_credit_minor"].as_i64().unwrap() > 200, "{said}");
    assert_eq!(sums(&said), (PRICE + 200, 200, PRICE));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_that_comes_after_the_preview_is_used_and_the_run_says_so(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let id = w.looked(false).await;
    assert_eq!(sums(&run(&w, id).await), (PRICE, 0, PRICE));
    gets(&w, 0, 4_000).await;
    w.say_start(id).await;
    assert!(runs::bill(&program(&w.app).await, id, None).await.unwrap());
    assert_eq!((sums(&run(&w, id).await), w.provider_took().await), ((PRICE, 4_000, PRICE - 4_000), PRICE - 4_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn much_credit_does_not_look_like_a_fall(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    w.billed().await;
    let path = format!("/v1/clubs/{}/billing/by-itself", w.club);
    assert_eq!(send(&w.desk, "PUT", &path, json!({ "bills": true }), Some(0)).await.status, StatusCode::OK);
    for n in 0..12 {
        gets(&w, n, 9_000).await;
    }
    let next = month().0 + Months::new(1);
    sqlx::query("UPDATE billing.by_itself SET month = $1, once_at = now() - interval '1 minute'").bind(next).execute(&w.pool).await.unwrap();
    let app = program(&w.app).await;
    for _ in 0..4 {
        by_itself::look(&app).await.unwrap();
        let open: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id, state FROM billing.run WHERE state IN ('previewing', 'running')").fetch_all(&w.pool).await.unwrap();
        for (id, state) in open {
            app.run(if state == "running" { harbor::app::Job::Bill(id) } else { harbor::app::Job::Preview(id) }, None).await.unwrap();
        }
    }
    let ran: Uuid = sqlx::query_scalar("SELECT id FROM billing.run WHERE by_itself AND state = 'done'").fetch_one(&w.pool).await.unwrap();
    let ran = run(&w, ran).await;
    assert_eq!((&ran["stopped"], &ran["far_below"], sums(&ran)), (&Value::Null, &Value::Null, (PRICE * 12, 9_000 * 12, (PRICE - 9_000) * 12)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_is_only_compared_uses_no_credit(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    gets(&w, 0, 5_000).await;
    let seen = run(&w, w.looked(true).await).await;
    assert_eq!((&seen["credit_used_minor"], &seen["charged_minor"], by_how(&seen)), (&Value::Null, &Value::Null, vec![("card".to_string(), 1, PRICE)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_stays_on_the_bill_whose_card_did_not_work(pool: PgPool) {
    for (n, token) in ["declined", "lost"].into_iter().enumerate() {
        let w = club(app(pool.clone()), &format!("c{n}"), &["good", "good"]).await;
        one_payer(&w).await;
        gets(&w, 0, 5_000).await;
        let id = w.looked(false).await;
        let each = [(PRICE, 5_000, PRICE - 5_000), (PRICE, 0, PRICE)];
        assert_eq!(bills(&w, id).await, each);
        sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_' || $2 WHERE id = (SELECT method_id FROM billing.run_item WHERE run_id = $1 ORDER BY id LIMIT 1)")
            .bind(id)
            .bind(token)
            .execute(&w.pool)
            .await
            .unwrap();
        bill(&w, id).await;
        let took = |n: usize| {
            let pool = w.pool.clone();
            async move {
                let sql = "SELECT p.amount_minor, p.state FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = $1 ORDER BY i.id OFFSET $2 LIMIT 1";
                sqlx::query_as::<_, (i64, String)>(sql).bind(id).bind(n as i64).fetch_one(&pool).await.unwrap()
            }
        };
        let first = took(0).await;
        assert!(first.0 == PRICE - 5_000 && first.1 != "paid", "{token}: {first:?}");
        assert_eq!(took(1).await, (PRICE, "paid".into()), "{token}: the second card is charged what was said");
        assert_eq!(bills(&w, id).await, each, "{token}");
        assert_eq!(w.credit(0).await, 0);
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_charged_more_than_the_preview_said_because_credit_is_gone(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    gets(&w, 0, 5_000).await;
    let id = w.looked(false).await;
    sqlx::query("UPDATE billing.run SET needs_approval = true, approved_by = '{}' WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
    // The credit pays something else.
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Towel", "amount_minor": 3_000 }] })).await;
    assert_eq!(w.credit(0).await, 2_000);
    bill(&w, id).await;
    assert_eq!(w.provider_took().await, PRICE, "only the other one");
    assert_eq!(w.number("SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.state = 'held'").await, 1);
    w.sound().await;
    // Worked out again, with what is left of it.
    let again = w.looked(false).await;
    assert_eq!(sums(&kept(&w, again).await), (PRICE, 2_000, PRICE - 2_000));
}

/// How far the run came and what became of every payment, for whoever reads a failure.
async fn stands(w: &World) -> Vec<String> {
    w.text(
        "SELECT concat_ws(', ', 'run', r.state, r.failure, i.state, i.note, i.how, i.total_minor, p.state, p.amount_minor, p.decline_text, p.look,
           (SELECT string_agg(concat_ws(' ', k.what, k.created_at, k.answer, k.answered_at), ' then ' ORDER BY k.id) FROM billing.provider_ask k WHERE k.subject_id = p.id))
         FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id LEFT JOIN billing.payment p ON p.run_item_id = i.id WHERE r.club_id = $1 ORDER BY i.id",
    )
    .await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn killed_at_any_step_credit_is_used_once_and_said_once(pool: PgPool) {
    let app = app(pool);
    for n in 1.. {
        let w = club(app.clone(), &format!("k{n}x"), &["good", "good"]).await;
        gets(&w, 0, 5_000).await;
        let id = w.started().await;
        let finished = stops::run(n, runs::bill(&program(&app).await, id, None)).await;
        if finished.is_none() {
            w.nobody_at_a_run().await;
            assert!(runs::bill(&program(&app).await, id, None).await.unwrap());
        }
        let mut each = bills(&w, id).await;
        each.sort();
        assert_eq!(each, [(PRICE, 0, PRICE), (PRICE, 5_000, PRICE - 5_000)], "stop {n}");
        let sums = (w.credit(0).await, w.owes(0).await, w.provider_took().await);
        assert_eq!(sums, (0, 0, PRICE * 2 - 5_000), "stop {n}: {:#?}", stands(&w).await);
        assert_eq!(
            w.number("SELECT count(*) FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id WHERE i.club_id = $1 AND s.kind = 'credit'")
                .await,
            1,
            "stop {n}"
        );
        w.sound().await;
        if finished.is_some() {
            assert!(n > 15, "it was killed at only {n} places");
            break;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_whoever_pays_nothing_at_all_is_said_to_pay_nothing(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    // The first two pay nothing for their own membership, and the first also pays for the third one.
    for sql in [
        "UPDATE memberships.membership_price_line SET amount_minor = 0 WHERE membership_id IN (SELECT id FROM memberships.membership WHERE account_id IN ($1, $2) AND $3::uuid IS NOT NULL)",
        "UPDATE memberships.membership SET account_id = $1, payment_method_id = NULL WHERE account_id = $3 AND $2::uuid IS NOT NULL",
    ] {
        sqlx::query(sql).bind(w.accounts[0]).bind(w.accounts[1]).bind(w.accounts[2]).execute(&w.pool).await.unwrap();
    }
    let id = w.looked(false).await;
    for (mark, account, total) in [("part_free", w.accounts[0], PRICE), ("free", w.accounts[1], 0)] {
        let page = w.get(&format!("/v1/billing/runs/{id}/items?odd={mark}")).await;
        let one = &page["items"][0];
        assert_eq!((&page["count"], &one["account_id"], &one["total_minor"]), (&json!(1), &json!(account), &json!(total)), "{mark}: {page}");
    }
}
