//! Paying by a link is one more way for the same money to be taken twice: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod adyen_help;
#[allow(dead_code)]
mod billing_help;
mod common;

use adyen_help::{ACCOUNT, Fake, Mover, files, item, moved};
use axum::http::StatusCode;
use billing_help::{World, paid, world};
use common::{Client, app, with_key};
use harbor::billing::provider::{About, Outcome};
use harbor::billing::{debts, payments};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// A club whose one member owes a month, because the card had no money.
async fn in_debt(pool: PgPool) -> World {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    assert_eq!(w.owes(0).await, PRICE);
    w
}

async fn link(w: &World) -> String {
    let made = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[0]), json!({ "kind": "card" })).await;
    made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string()
}

async fn on_page(w: &World, what: &str, secret: &str) -> Value {
    let reply = Client::new(&w.app).send("POST", &format!("/v1/method-links/{what}"), Some(json!({ "secret": secret, "result": "FORGED" }))).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body
}

async fn state(w: &World, secret: &str) -> String {
    on_page(w, "read", secret).await["state"].as_str().unwrap().into()
}

async fn tries(w: &World) -> i64 {
    w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await
}

/// Lets days go by for the open debt.
async fn pass(w: &World, days: i32) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    debts::daily(&w.app, w.club).await.unwrap();
}

async fn hours_later(w: &World, hours: i32) {
    sqlx::query("UPDATE billing.payment SET created_at = created_at - make_interval(hours => $1) WHERE cause = 'link'")
        .bind(hours)
        .execute(&w.pool)
        .await
        .unwrap();
    payments::loose_ends(&w.app, w.club, None).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_pays_what_is_due_once(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    let seen = on_page(&w, "read", &secret).await;
    assert_eq!((seen["state"].as_str(), seen["amount_minor"].as_i64(), seen["words"].is_null()), (Some("new"), Some(PRICE), true), "{seen}");
    assert!(!seen.to_string().contains("Ada"), "it names nobody");

    // Two tabs, and then the card on file is due to be tried again.
    let before = tries(&w).await;
    let _ = tokio::join!(on_page(&w, "open", &secret), on_page(&w, "open", &secret));
    let open = on_page(&w, "open", &secret).await;
    assert_eq!((open["state"].as_str(), open["url"].is_string(), tries(&w).await), (Some("ready"), true, before + 1), "{open}");
    // The card would work by now.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    pass(&w, 3).await;
    assert_eq!((tries(&w).await, w.provider_took().await), (before + 1, 0), "nothing is charged beside an open page");

    // The bank says no, and the page lets them try another card.
    let (page, ..) = w.last(0).await;
    let no = Outcome::Declined { provider_ref: Some("x".into()), code: "insufficient_funds".into(), text: "No".into() };
    w.notice(About::Charge { reference: Some(page), provider_ref: "x".into(), outcome: no }, "no").await;
    assert_eq!(state(&w, &secret).await, "ready");
    w.done("POST", &format!("/v1/payments/{page}/pretend"), json!({ "paid": true })).await;
    w.notice(paid(page, PRICE), "again").await;
    assert_eq!((state(&w, &secret).await.as_str(), w.owes(0).await, w.credit(0).await), ("done", 0, 0));

    // Opened once more, it starts nothing.
    assert_eq!(on_page(&w, "open", &secret).await["state"], "done");
    pass(&w, 4).await;
    assert_eq!(tries(&w).await, before + 1);
    let nothing = w.ask("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[0]), json!({ "kind": "card" })).await;
    assert_eq!(nothing.status, StatusCode::CONFLICT);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_nobody_paid_on_ends_and_a_late_answer_is_shown_to_a_person(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    on_page(&w, "open", &secret).await;
    let (page, ..) = w.last(0).await;
    hours_later(&w, 1).await;
    assert_eq!(state(&w, &secret).await, "closing", "a notice may still say that it was paid");
    assert_eq!(on_page(&w, "open", &secret).await["url"], Value::Null, "and no second page is opened before that");
    hours_later(&w, 1).await;
    assert_eq!(state(&w, &secret).await, "new");
    assert_eq!(w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await["debts"][0]["cause"], "no_money", "nobody was turned down on the page");

    // The steps go on, and only then the notice comes.
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    pass(&w, 3).await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 0));
    w.notice(paid(page, PRICE), "late").await;
    let told = w.get(&format!("/v1/payments/{page}")).await;
    assert_eq!((told["state"].as_str(), told["look"].is_string()), (Some("paid"), true), "{told}");
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, PRICE), "it is theirs, and a person sees it");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_asks_for_what_is_due_when_it_is_opened(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    let cash = |amount: i64, even: bool| json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": "cash", "even_if_open": even });
    w.done("POST", "/v1/payments", cash(2_900, false)).await;
    let open = on_page(&w, "open", &secret).await;
    assert_eq!((open["amount_minor"].as_i64(), open["state"].as_str()), (Some(10_000), Some("ready")), "{open}");
    // The desk is told that a page is open. If they take the money all the same, somebody has to look.
    assert_eq!(w.ask("POST", "/v1/payments", cash(10_000, false)).await.status, StatusCode::CONFLICT);
    let (page, ..) = w.last(0).await;
    w.done("POST", "/v1/payments", cash(10_000, true)).await;
    w.notice(paid(page, 10_000), "both").await;
    assert!(w.get(&format!("/v1/payments/{page}")).await["look"].is_string());
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, 10_000));

    // Whatever comes later, their credit is taken off first.
    assert_eq!(state(&w, &secret).await, "done");
    let bill = json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 50_000 }] });
    w.done("POST", "/v1/invoices", bill).await;
    let owed = on_page(&w, "read", &secret).await["amount_minor"].as_i64().unwrap();
    assert!(owed <= 40_000, "{owed}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_back_from_adyen_is_not_charged_again_before_the_notice(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    let fake = Fake::start().await;
    let provider = fake.switch_on(&w.pool, w.club, ACCOUNT, &["card"]).await;
    let key = || with_key(&w.app, &["billing.read"]);
    let (app, pool, desk, boss, lead) = (w.app.clone(), w.pool.clone(), key().await, key().await, key().await);
    let m = Mover { app, pool, fake, desk, boss, lead, club: w.club, provider };

    let open = on_page(&w, "open", &secret).await;
    assert_eq!(open["url"], "https://test.adyen.link/PL1", "{open}");
    let session = m.fake.books.lock().unwrap().sessions[0].clone();
    let (page, ..) = w.last(0).await;
    assert_eq!((session["amount"]["value"].as_i64(), session["reference"].as_str()), (Some(PRICE), Some(page.to_string().as_str())));
    assert!(session["expiresAt"].is_string() && session.get("storePaymentMethodMode").is_none(), "{session}");
    assert!(!session.to_string().contains(&secret), "the provider never sees it");

    let notice = |psp: &str, good: bool| item("AUTHORISATION", psp, "", &page.to_string(), PRICE, good, json!({ "reason": "Refused" }));
    assert_eq!(m.notice(&[notice("NO1", false)]).await, StatusCode::OK);
    assert_eq!(state(&w, &secret).await, "ready", "Adyen lets them try again on the page");
    assert_eq!(on_page(&w, "back", &secret).await["state"], "ready", "what a browser makes up counts for nothing");

    let went = json!({ "id": "CS1", "reference": page, "status": "completed", "payments": [{ "pspReference": "YES1", "resultCode": "Authorised" }] });
    m.fake.books.lock().unwrap().results.insert(("CS1".into(), "R+/= &1".into()), went);
    let back = Client::new(&w.app).send("POST", "/v1/method-links/back", Some(json!({ "secret": secret, "result": "R+/= &1" }))).await;
    assert_eq!(back.body["state"], "on_its_way", "{}", back.body);
    // The notice takes its time. The page is long over, and still nothing else is charged.
    let before = tries(&w).await;
    hours_later(&w, 5).await;
    pass(&w, 3).await;
    assert_eq!((state(&w, &secret).await.as_str(), tries(&w).await, w.owes(0).await), ("on_its_way", before, PRICE));
    for _ in 0..2 {
        assert_eq!(m.notice(&[notice("YES1", true)]).await, StatusCode::OK);
    }
    assert_eq!((state(&w, &secret).await.as_str(), w.owes(0).await, w.credit(0).await), ("done", 0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_link_to_pay_while_another_system_charges(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    let account: Uuid = m.account(1).await;
    let no = m.ask("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert_eq!(m.number("SELECT count(*) FROM billing.method_link").await, 0);
}
