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
use harbor::billing::{debts, pay_links, runs};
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
    let reply = Client::new(&w.app).send("POST", &format!("/v1/method-links/{what}"), Some(json!({ "secret": secret }))).await;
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

/// Lets time go by for the open page, and does what Harbor does every few minutes.
async fn minutes_later(w: &World, minutes: i32) {
    sqlx::query("UPDATE billing.payment SET created_at = created_at - make_interval(mins => $1) WHERE cause = 'link'")
        .bind(minutes)
        .execute(&w.pool)
        .await
        .unwrap();
    let ago = "UPDATE billing.method_link SET asked_at = asked_at - make_interval(mins => $1), closing_at = closing_at - make_interval(mins => $1),
      gone_at = gone_at - make_interval(mins => $1), listed_at = listed_at - make_interval(mins => $1)";
    sqlx::query(ago).bind(minutes).execute(&w.pool).await.unwrap();
    pay_links::follow(&w.app).await.unwrap();
}

/// The same club with its page at Adyen, opened and not paid yet.
async fn at_adyen(pool: PgPool) -> (World, Mover, String, Uuid) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    let fake = Fake::start().await;
    // The card on file stays with the demo provider and would work by now, so whatever charges it is seen.
    sqlx::query("UPDATE billing.provider_account SET kinds = '{bank}'").execute(&w.pool).await.unwrap();
    let provider = fake.switch_on(&w.pool, w.club, ACCOUNT, &["card"]).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good', kind = 'bank'").execute(&w.pool).await.unwrap();
    let key = || with_key(&w.app, &["billing.read"]);
    let (app, pool, desk, boss, lead) = (w.app.clone(), w.pool.clone(), key().await, key().await, key().await);
    let m = Mover { app, pool, fake, desk, boss, lead, club: w.club, provider };
    let open = on_page(&w, "open", &secret).await;
    assert_eq!((open["state"].as_str(), open["url"].as_str()), (Some("ready"), Some("https://test.adyen.link/PLINK1")), "{open}");
    let (page, ..) = w.last(0).await;
    (w, m, secret, page)
}

fn says(m: &Mover, status: &str) {
    m.fake.books.lock().unwrap().pages[0].status = status.into();
}

fn authorised(page: Uuid, psp: &str, good: bool) -> Value {
    item("AUTHORISATION", psp, "", &page.to_string(), PRICE, good, json!({ "reason": "Refused", "additionalData": { "paymentLinkId": "PLINK1" } }))
}

/// A run, a step of the debt and staff all want the money. Nobody gets it.
async fn nobody_charges(w: &World) {
    let before = tries(w).await;
    let run = w.looked(false).await;
    w.say_start(run).await;
    runs::bill(&w.app, run, None).await.unwrap();
    pass(w, 3).await;
    let staff = w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored" })).await;
    assert_eq!(staff.status, StatusCode::CONFLICT, "{}", staff.body);
    assert_eq!((tries(w).await, w.provider_took().await), (before, 0), "nothing else is charged");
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
async fn a_page_is_given_up_when_the_provider_says_twice_that_it_is_closed(pool: PgPool) {
    let (w, m, secret, page) = at_adyen(pool).await;
    let asked = m.fake.books.lock().unwrap().pages[0].asked.clone();
    assert_eq!((asked["amount"]["value"].as_i64(), asked["reference"].as_str()), (Some(PRICE), Some(page.to_string().as_str())));
    assert_eq!((&asked["reusable"], asked.get("storePaymentMethodMode")), (&json!(false), None));
    assert!(!asked.to_string().contains(&secret), "the provider never sees it");

    minutes_later(&w, 30).await;
    assert_eq!((state(&w, &secret).await.as_str(), m.fake.books.lock().unwrap().pages[0].patched), ("ready", 0));
    minutes_later(&w, 31).await;
    assert_eq!((state(&w, &secret).await.as_str(), m.fake.books.lock().unwrap().pages[0].patched), ("closing", 1));
    minutes_later(&w, 20).await;
    let closed = on_page(&w, "open", &secret).await;
    assert_eq!((closed["state"].as_str(), &closed["url"]), (Some("closing"), &Value::Null), "nobody is asked for the money twice");
    nobody_charges(&w).await;

    // Asked again after the wait, it is still closed.
    minutes_later(&w, 11).await;
    assert_eq!(state(&w, &secret).await, "new");
    assert_eq!(w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await["debts"][0]["cause"], "no_money", "nobody was turned down on the page");
    let paid = w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" })).await;
    assert_eq!((paid["state"].as_str(), state(&w, &secret).await.as_str()), (Some("paid"), "settled"));

    // A notice against all that was said is still money the club has.
    assert_eq!(m.notice(&[authorised(page, "LATE1", true)]).await, StatusCode::OK);
    let told = w.get(&format!("/v1/payments/{page}")).await;
    assert_eq!((told["state"].as_str(), told["look"].is_string()), (Some("paid"), true), "{told}");
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, PRICE), "it is theirs, and a person sees it");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_browser_that_was_closed_and_a_notice_a_day_late_charge_nobody_twice(pool: PgPool) {
    let (w, m, secret, page) = at_adyen(pool).await;
    // They paid, and never came back. The notice is stuck.
    says(&m, "completed");
    nobody_charges(&w).await;
    for _ in 0..5 {
        minutes_later(&w, 240).await;
        assert_eq!(state(&w, &secret).await, "on_its_way");
        nobody_charges(&w).await;
    }
    let look = |p: Value| p["look"].as_str().map(String::from);
    assert_eq!(look(w.get(&format!("/v1/payments/{page}")).await), None, "it is not a day yet");
    minutes_later(&w, 300).await;
    assert!(look(w.get(&format!("/v1/payments/{page}")).await).unwrap().contains("was paid"));
    let go = json!({ "looked_there": true, "reason": "Found nothing" });
    assert_eq!(w.ask("POST", &format!("/v1/payments/{page}/let-go"), go).await.status, StatusCode::CONFLICT, "the provider says that it was paid");
    // An older try is heard of first.
    assert_eq!(m.notice(&[authorised(page, "NO1", false)]).await, StatusCode::OK);
    assert_eq!(state(&w, &secret).await, "on_its_way");
    for _ in 0..2 {
        assert_eq!(m.notice(&[authorised(page, "YES1", true)]).await, StatusCode::OK);
    }
    assert_eq!((state(&w, &secret).await.as_str(), w.owes(0).await, w.credit(0).await), ("done", 0, 0));
    assert_eq!(look(w.get(&format!("/v1/payments/{page}")).await), None);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_closed_while_somebody_pays_on_it_counts_as_paid(pool: PgPool) {
    let (w, m, secret, page) = at_adyen(pool).await;
    m.fake.books.lock().unwrap().pages[0].closes = false;
    // The desk wants to take cash, so the page is closed first. The payer is in the middle of paying there.
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" });
    let no = w.ask("POST", "/v1/payments", cash.clone()).await;
    assert_eq!((no.status, m.fake.books.lock().unwrap().pages[0].patched), (StatusCode::CONFLICT, 1), "{}", no.body);
    says(&m, "paymentPending");
    minutes_later(&w, 45).await;
    assert_eq!(state(&w, &secret).await, "on_its_way", "what the closing answered is not relied on");
    says(&m, "completed");
    minutes_later(&w, 45).await;
    nobody_charges(&w).await;
    // Even a provider that contradicts itself does not let go.
    says(&m, "expired");
    for _ in 0..3 {
        minutes_later(&w, 90).await;
    }
    assert_eq!(state(&w, &secret).await, "on_its_way");
    assert_eq!(w.ask("POST", "/v1/payments", cash).await.status, StatusCode::CONFLICT);
    assert_eq!(m.notice(&[authorised(page, "YES1", true)]).await, StatusCode::OK);
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_answer_for_hours_lets_go_of_nobody_until_a_person_has_looked(pool: PgPool) {
    let (w, m, secret, page) = at_adyen(pool).await;
    m.fake.books.lock().unwrap().down = true;
    let go = |looked: bool| json!({ "looked_there": looked, "reason": "Not in their list of payments" });
    let path = format!("/v1/payments/{page}/let-go");
    for _ in 0..4 {
        minutes_later(&w, 300).await;
        assert_eq!(state(&w, &secret).await, "closing");
        nobody_charges(&w).await;
        assert_eq!(w.ask("POST", &path, go(true)).await.status, StatusCode::CONFLICT, "Harbor still asks");
    }
    minutes_later(&w, 300).await;
    assert!(w.get(&format!("/v1/payments/{page}")).await["look"].is_string(), "a person is told after a day");
    nobody_charges(&w).await;
    assert_eq!(w.ask("POST", &path, go(false)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(m.desk.send("POST", &path, Some(go(true))).await.status, StatusCode::FORBIDDEN);
    let gone = w.done("POST", &path, go(true)).await;
    assert_eq!((gone["state"].as_str(), state(&w, &secret).await.as_str()), (Some("missed"), "new"));
    let kept = w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.let_go' AND $1::uuid IS NOT NULL").await;
    assert_eq!(kept, 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_adyen_never_answered_about_is_asked_for_again_under_its_key(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    let fake = Fake::start().await;
    fake.switch_on(&w.pool, w.club, ACCOUNT, &["card"]).await;
    fake.books.lock().unwrap().down = true;
    assert_eq!(on_page(&w, "open", &secret).await["state"], "failed");
    let before = tries(&w).await;
    fake.books.lock().unwrap().down = false;
    assert_eq!(on_page(&w, "open", &secret).await["state"], "ready");
    assert_eq!((tries(&w).await, fake.books.lock().unwrap().pages.len()), (before, 1), "it is the same payment");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_tabs_that_both_pay_are_both_counted(pool: PgPool) {
    let (w, m, secret, page) = at_adyen(pool).await;
    let again = on_page(&w, "open", &secret).await;
    assert_eq!((again["url"].as_str(), m.fake.books.lock().unwrap().pages.len()), (Some("https://test.adyen.link/PLINK1"), 1), "both have the same page");
    // Nothing says that Adyen takes a page only once, so both may come.
    for psp in ["YES1", "YES2", "YES1", "YES2"] {
        assert_eq!(m.notice(&[authorised(page, psp, true)]).await, StatusCode::OK);
    }
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, PRICE));
    let paid = w.text("SELECT provider_ref || ' ' || (look IS NOT NULL) FROM billing.payment WHERE club_id = $1 AND cause = 'link' ORDER BY 1").await;
    assert_eq!(paid, ["YES1 false", "YES2 true"], "the second one is listed to be given back");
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
    // The desk is told that a page is open, and it is closed. If they take the money all the same, somebody has to look.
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
async fn no_link_to_pay_while_another_system_charges(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    let account: Uuid = m.account(1).await;
    let no = m.ask("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert_eq!(m.number("SELECT count(*) FROM billing.method_link").await, 0);
}
