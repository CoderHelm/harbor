//! Paying by a link is one more way for the same money to be taken twice: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::cell::RefCell;
use std::io::Write;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use adyen_help::{ACCOUNT, Fake, Mover, files, item, moved};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use billing_help::{EVERYTHING, THE_PAYMENT, World, club, month, paid, payer_first, world};
use chrono::{Datelike, Days, Months, NaiveDate};
use common::{Client, with_key, with_person};
use harbor::app::App;
use harbor::billing::provider::{About, Outcome};
use harbor::billing::{debts, ledger, pay_links, runs, stops};
use harbor::documents::long;
use harbor::messages::facts::{Happened, gather};
use harbor::messages::kinds;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// A test that hangs would hold up all that come after it, so it ends this file by its name.
fn app(pool: PgPool) -> App {
    thread_local!(static RUNS: RefCell<Option<Sender<()>>> = const { RefCell::new(None) });
    let (runs, over) = channel::<()>();
    let name = std::thread::current().name().unwrap_or("a test").to_string();
    std::thread::spawn(move || {
        if over.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
            // Not with a macro for printing, which keeps the words for a test that ends.
            let _ = writeln!(std::io::stderr(), "{name} has not ended after a minute");
            std::process::exit(101);
        }
    });
    RUNS.set(Some(runs));
    common::app(pool)
}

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
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
    debts::daily(&crate::common::program(&w.app).await, w.club).await.unwrap();
}

/// Lets time go by for the open page, and does what Harbor does every few minutes.
async fn minutes_later(w: &World, minutes: i32) {
    later(&w.app, minutes).await;
}

async fn later(app: &App, minutes: i32) {
    sqlx::query("UPDATE billing.payment SET created_at = created_at - make_interval(mins => $1) WHERE cause = 'link'")
        .bind(minutes)
        .execute(&app.pool)
        .await
        .unwrap();
    let ago = "UPDATE billing.method_link SET asked_at = asked_at - make_interval(mins => $1), closing_at = closing_at - make_interval(mins => $1),
      gone_at = gone_at - make_interval(mins => $1), listed_at = listed_at - make_interval(mins => $1)";
    sqlx::query(ago).bind(minutes).execute(&app.pool).await.unwrap();
    pay_links::follow(&crate::common::program(app).await).await.unwrap();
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
    let reader = || with_person(&w.app, &["billing.read"]);
    let (app, pool, desk, boss, lead) = (w.app.clone(), w.pool.clone(), reader().await, reader().await, reader().await);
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
    runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    pass(w, 3).await;
    let staff = w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored" })).await;
    assert_eq!(staff.status, StatusCode::CONFLICT, "{}", staff.body);
    assert_eq!((tries(w).await, w.provider_took().await), (before, 0), "nothing else is charged");
}

/// What a payer reads behind `For` when this happens.
async fn read_for(w: &World, kind: &str, (what, id): (&str, Uuid)) -> String {
    let e = Happened { id: Uuid::now_v7(), kind: kind.into(), occurred_at: chrono::Utc::now(), subject_type: what.into(), subject_id: id, data: json!({}) };
    let said = gather(&mut w.pool.acquire().await.unwrap(), kinds::About::Payment, &e).await.unwrap();
    said.unwrap_or_else(|| panic!("nothing is said about {kind}")).values.remove("items").unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_a_payer_reads_about_a_charge_names_the_days_it_is_for(pool: PgPool) {
    let w = world(app(pool), &["good", "declined"]).await;
    let of = |(from, to): (NaiveDate, NaiveDate)| {
        let from = if from.year() == to.year() { from.format("%B %-d").to_string() } else { long(from) };
        format!("One Club, {from} to {}", long(to))
    };
    let (first, end) = month();
    let this = of((first, end));
    let run = w.looked(false).await;
    let coming: Uuid = sqlx::query_scalar("SELECT id FROM billing.run_item WHERE run_id = $1 AND account_id = $2")
        .bind(run)
        .bind(w.accounts[0])
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(read_for(&w, "payment.coming", ("run_item", coming)).await, this);
    w.say_start(run).await;
    runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    let (paid, refused) = (w.last(0).await.0, w.last(1).await.0);
    for (kind, payment) in [("payment.paid", paid), ("payment.refunded", paid), ("dispute.lost", paid), ("payment.declined", refused)] {
        assert_eq!(read_for(&w, kind, ("payment", payment)).await, this, "{kind}");
    }
    assert_eq!(read_for(&w, "debt.message_due", ("account", w.accounts[1])).await, this);

    // The month after is billed as well, and one payment settles both bills.
    let next = first + Months::new(1);
    let run = w.looked_at(next, false).await;
    w.say_start(run).await;
    runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    assert_eq!(w.owes(1).await, 2 * PRICE);
    let both = format!("{this}; {}", of((next, next + Months::new(1) - Days::new(1))));
    let cash = w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[1], "amount_minor": 2 * PRICE, "how": "cash" })).await;
    let cash = cash["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(read_for(&w, "payment.paid", ("payment", cash)).await, both);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_pays_what_is_due_once(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    let seen = on_page(&w, "read", &secret).await;
    assert_eq!((seen["state"].as_str(), seen["amount_minor"].as_i64(), seen["words"].is_null()), (Some("new"), Some(PRICE), true), "{seen}");
    assert!(!seen.to_string().contains("Ada"), "it names nobody");
    let (first, end) = month();
    assert_eq!(seen["days"], json!([{ "from": first, "to": end }]));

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
    let done = on_page(&w, "open", &secret).await;
    assert_eq!((&done["state"], &done["days"]), (&json!("done"), &json!([])));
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
async fn cash_beside_a_page_that_stays_open_needs_a_person_and_a_reason(pool: PgPool) {
    let (w, m, _secret, page) = at_adyen(pool).await;
    m.fake.books.lock().unwrap().down = true;
    let cash = |reason: Value| json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "even_if_open": true, "open_reason": reason });
    let no = w.ask("POST", "/v1/payments", cash(Value::Null)).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("page_open")), "a yes alone is not enough");
    assert_eq!(no.body["detail"], "A page to pay this is still open. Harbor is closing it. Nothing was written down.");
    assert_eq!(w.ask("POST", "/v1/payments", cash(json!(" "))).await.body["field"], "open_reason");
    let key = with_key(&w.app, EVERYTHING).await.with("idempotency-key", common::A_NEW_KEY);
    assert_eq!(key.send("POST", "/v1/payments", Some(cash(json!("They paid here")))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(w.owes(0).await, PRICE);

    let taken = w.done("POST", "/v1/payments", cash(json!("They stand at the desk"))).await;
    assert!(taken["note"].as_str().unwrap().contains("can still come"));
    let told = w.get(&format!("/v1/payments/{page}")).await;
    assert!(told["state"] == "sent" && told["look"].as_str().unwrap().contains("paid twice"));
    assert_eq!(w.ask("POST", &format!("/v1/payments/{page}/looked"), json!({})).await.status, StatusCode::CONFLICT, "it stays listed until it has ended");
    let line = "SELECT count(*) FROM platform.audit_log WHERE action = 'payment.taken_beside' AND after ->> 'reason' = 'They stand at the desk' AND after ->> 'club_id' = $1::text
       AND (after ->> 'amount_minor')::bigint = 12900 AND after ->> 'currency' = 'USD' AND after ->> 'with_id' = (SELECT id::text FROM billing.payment WHERE cause = 'link')";
    assert_eq!(w.number(line).await, 1);
    // They pay there as well.
    m.fake.books.lock().unwrap().down = false;
    assert_eq!(m.notice(&[authorised(page, "YES1", true)]).await, StatusCode::OK);
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, PRICE));
    assert!(w.get(&format!("/v1/payments/{page}")).await["look"].is_string(), "somebody gives one of the two back");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_waits_for_half_an_hour_after_adyen_closed_the_page_and_is_not_taken_once_it_was_paid(pool: PgPool) {
    let (w, m, _secret, page) = at_adyen(pool).await;
    says(&m, "completed");
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" });
    let no = w.ask("POST", "/v1/payments", cash.clone()).await;
    assert_eq!((no.status, no.body["detail"].as_str().unwrap().contains("just paid")), (StatusCode::CONFLICT, true));
    let mut meant = cash.clone();
    meant["open_reason"] = json!("They stand at the desk");
    assert_eq!(w.ask("POST", "/v1/payments", meant).await.status, StatusCode::CONFLICT, "no reason is good enough for money that is there");
    // The provider had said so by mistake, and the page is open again.
    says(&m, "active");
    sqlx::query("UPDATE billing.method_link SET page_state = 'open'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET state = 'sent' WHERE id = $1").bind(page).execute(&w.pool).await.unwrap();
    refused_beside_a_closed_page(&w, &cash).await;
    assert_eq!(m.fake.books.lock().unwrap().pages[0].status, "expired");
    minutes_later(&w, 29).await;
    refused_beside_a_closed_page(&w, &cash).await;
    minutes_later(&w, 2).await;
    w.done("POST", "/v1/payments", cash).await;
    assert_eq!((w.owes(0).await, w.get(&format!("/v1/payments/{page}")).await["state"].as_str()), (0, Some("missed")));
    w.sound().await;
}

async fn refused_beside_a_closed_page(w: &World, cash: &Value) {
    let before = tries(w).await;
    let no = w.ask("POST", "/v1/payments", cash.clone()).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("page_open")));
    assert!(no.body["detail"].as_str().unwrap().starts_with("The page to pay this is closed."), "it says that somebody may still be confirming it");
    let mut sure = cash.clone();
    sure["even_if_open"] = json!(true);
    assert_eq!(w.ask("POST", "/v1/payments", sure.clone()).await.body["type"], "page_open", "a yes without a reason is not enough");
    sure["open_reason"] = json!("They stand at the desk");
    let key = with_key(&w.app, EVERYTHING).await.with("idempotency-key", common::A_NEW_KEY);
    assert_eq!(key.send("POST", "/v1/payments", Some(sure)).await.status, StatusCode::FORBIDDEN, "a key never takes that on");
    assert_eq!((tries(w).await, w.owes(0).await), (before, PRICE), "nothing was written down");
}

/// Somebody took cash with a reason beside a page that was closed, and the payer has confirmed the payment on it since.
async fn shown_as_paid_twice(w: &World, page: Uuid) {
    let told = w.get(&format!("/v1/payments/{page}")).await;
    assert_eq!((told["state"].as_str(), told["twice_minor"].as_i64()), (Some("paid"), Some(PRICE)));
    assert!(told["look"].as_str().unwrap().starts_with("Paid twice: 129.00 USD is still on this account."));
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, PRICE));
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.taken_beside' AND after ->> 'club_id' = $1::text").await, 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_begun_at_adyen_can_be_confirmed_after_the_page_was_closed(pool: PgPool) {
    let (w, m, _secret, page) = at_adyen(pool).await;
    let mut cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" });
    refused_beside_a_closed_page(&w, &cash).await;
    cash["open_reason"] = json!("They stand at the desk");
    w.done("POST", "/v1/payments", cash).await;
    // They confirm it with their bank all the same.
    says(&m, "completed");
    assert_eq!(m.notice(&[authorised(page, "YES1", true)]).await, StatusCode::OK);
    shown_as_paid_twice(&w, page).await;
}

/// The one page at Stripe: how it stands, and the payment on it.
type Session = Arc<Mutex<Value>>;

async fn at_stripe(pool: PgPool) -> (World, Session, String, Uuid) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    let session = Session::default();
    let now = |State(s): State<Session>| async move { Json(s.lock().unwrap().clone()) };
    let make = |State(s): State<Session>| async move {
        let page = json!({ "id": format!("cs_{}", Uuid::now_v7()), "url": "https://checkout.example.com/pay", "status": "open", "payment_intent": null });
        *s.lock().unwrap() = page.clone();
        Json(page)
    };
    let expire = |State(s): State<Session>| async move {
        let mut s = s.lock().unwrap();
        if s["status"] == "open" {
            s["status"] = json!("expired");
        }
        Json(s.clone())
    };
    let routes = Router::new()
        .route("/account", get(|| async { Json(json!({ "id": "acct_1" })) }))
        .route("/checkout/sessions", post(make))
        .route("/checkout/sessions/{id}", get(now))
        .route("/checkout/sessions/{id}/expire", post(expire))
        .with_state(session.clone());
    let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", at.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(at, routes).await.unwrap() });
    sqlx::query("UPDATE billing.provider_account SET kinds = '{bank}'").execute(&w.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'stripe', '{card}', 'pages', $3, 'on')",
    )
    .bind(Uuid::now_v7())
    .bind(w.club)
    .bind(json!({ "test_host": host, "test_keys": { "api_key": "sk_test_pages_1" } }))
    .execute(&w.pool)
    .await
    .unwrap();
    let open = on_page(&w, "open", &secret).await;
    assert_eq!((open["state"].as_str(), open["url"].as_str()), (Some("ready"), Some("https://checkout.example.com/pay")));
    let (page, ..) = w.last(0).await;
    (w, session, secret, page)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_begun_at_stripe_can_be_confirmed_after_the_page_was_closed(pool: PgPool) {
    let (w, session, _secret, page) = at_stripe(pool).await;
    session.lock().unwrap()["payment_intent"] = json!({ "id": "pi_1", "status": "requires_action" });
    let mut cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" });
    refused_beside_a_closed_page(&w, &cash).await;
    assert_eq!(session.lock().unwrap()["status"], "expired");
    cash["open_reason"] = json!("They stand at the desk");
    w.done("POST", "/v1/payments", cash).await;
    // They confirm it with their bank all the same.
    session.lock().unwrap()["payment_intent"] = json!({ "id": "pi_1", "status": "succeeded", "amount_received": PRICE, "currency": "usd" });
    minutes_later(&w, 31).await;
    shown_as_paid_twice(&w, page).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_waits_for_half_an_hour_after_stripe_closed_a_page_without_a_payment(pool: PgPool) {
    let (w, session, _secret, page) = at_stripe(pool).await;
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash" });
    for payment in [Value::Null, json!({ "id": "pi_1", "status": "canceled" })] {
        session.lock().unwrap()["payment_intent"] = payment;
        refused_beside_a_closed_page(&w, &cash).await;
        minutes_later(&w, 14).await;
    }
    refused_beside_a_closed_page(&w, &cash).await;
    minutes_later(&w, 3).await;
    w.done("POST", "/v1/payments", cash).await;
    assert_eq!((w.owes(0).await, w.get(&format!("/v1/payments/{page}")).await["state"].as_str()), (0, Some("missed")));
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
    // Nothing is charged by itself after that, until somebody allows it.
    let held = "SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND billing.why_not(a.id, m.id, 'run') = 'person'";
    assert_eq!(w.number(held).await, 1);
    let before = tries(&w).await;
    let run = w.looked(false).await;
    w.say_start(run).await;
    runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    pass(&w, 3).await;
    assert_eq!((tries(&w).await, w.provider_took().await), (before, 0));
    w.done("POST", &format!("/v1/billing/failures/{page}"), json!({ "action": "allow", "reason": "It was never paid" })).await;
    assert_eq!(w.number(held).await, 0);
    let kept = w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.let_go' AND $1::uuid IS NOT NULL AND after ->> 'reason' IS NOT NULL AND (after ->> 'amount_minor')::bigint > 0").await;
    assert_eq!(kept, 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_nobody_hears_of_is_listed_after_its_payer_is_taken(pool: PgPool) {
    let (w, _m, _secret, page) = at_adyen(pool).await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '25 hours' WHERE id = $1").bind(page).execute(&w.pool).await.unwrap();
    // It was asked about just now, so only the list is left to do.
    sqlx::query("UPDATE billing.method_link SET asked_at = now() WHERE payment_id = $1").bind(page).execute(&w.pool).await.unwrap();
    payer_first(&w.pool, w.accounts[0], THE_PAYMENT, page, pay_links::follow(&crate::common::program(&w.app).await)).await.unwrap();
    assert!(w.get(&format!("/v1/payments/{page}")).await["look"].as_str().unwrap().contains("for a day"));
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
    let cash = |amount: i64, reason: Value| json!({ "account_id": w.accounts[0], "amount_minor": amount, "how": "cash", "open_reason": reason });
    w.done("POST", "/v1/payments", cash(2_900, Value::Null)).await;
    let open = on_page(&w, "open", &secret).await;
    assert_eq!((open["amount_minor"].as_i64(), open["state"].as_str()), (Some(10_000), Some("ready")), "{open}");
    // The desk is told that a page is open, and it is closed. If they take the money all the same, somebody has to look.
    assert_eq!(w.ask("POST", "/v1/payments", cash(10_000, Value::Null)).await.body["type"], "page_open");
    let (page, ..) = w.last(0).await;
    w.done("POST", "/v1/payments", cash(10_000, json!("They stand at the desk"))).await;
    w.notice(paid(page, 10_000), "both").await;
    assert!(w.get(&format!("/v1/payments/{page}")).await["look"].is_string());
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, 10_000));

    // What came twice pays nothing by itself. Once somebody keeps it as credit, it is taken off first.
    assert_eq!(state(&w, &secret).await, "done");
    let bill = json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 50_000 }] });
    w.done("POST", "/v1/invoices", bill).await;
    let asked = async || on_page(&w, "read", &secret).await["amount_minor"].as_i64().unwrap();
    assert_eq!(asked().await, 50_000);
    w.done("POST", &format!("/v1/payments/{page}/keep-credit"), json!({ "reason": "They asked for it" })).await;
    assert_eq!((asked().await, w.credit(0).await), (40_000, 0));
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

/// Two members the month is due for. The first one also owes for a locker, and has the page for it open.
async fn a_page_beside_the_run(pool: PgPool) -> (World, String) {
    let w = world(app(pool), &["good", "good"]).await;
    let bill = json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 5_000 }] });
    w.done("POST", "/v1/invoices", bill).await;
    let secret = link(&w).await;
    let open = on_page(&w, "open", &secret).await;
    assert_eq!((open["state"].as_str(), open["amount_minor"].as_i64()), (Some("ready"), Some(5_000)));
    w.billed().await;
    assert_eq!(w.text("SELECT state FROM billing.run WHERE club_id = $1").await, ["done"]);
    assert_eq!(payments_of(&w).await, ["link sent 5000", "run paid 12900"], "everybody else is charged");
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 3);
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1").await, 0, "nobody turned them down");
    (w, secret)
}

async fn payments_of(w: &World) -> Vec<String> {
    w.text("SELECT cause || ' ' || state || ' ' || amount_minor FROM billing.payment WHERE club_id = $1 ORDER BY 1").await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn dues_that_met_an_open_page_are_charged_once_it_is_let_go(pool: PgPool) {
    let (w, _) = a_page_beside_the_run(pool).await;
    minutes_later(&w, 61).await;
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(payments_of(&w).await, ["link sent 5000", "run paid 12900"], "closed, and not certain yet");
    minutes_later(&w, 31).await;
    for _ in 0..3 {
        harbor::billing::daily(&crate::common::program(&w.app).await).await;
    }
    assert_eq!(payments_of(&w).await, ["link missed 5000", "run paid 12900", "run paid 12900"]);
    assert_eq!((w.owes(0).await, w.provider_took().await), (5_000, 2 * PRICE));
    assert_eq!(w.number("SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.state = 'paid'").await, 2);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn paying_the_older_debt_on_the_page_leaves_the_new_dues_to_be_charged(pool: PgPool) {
    let (w, _) = a_page_beside_the_run(pool).await;
    let page: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment WHERE cause = 'link'").fetch_one(&w.pool).await.unwrap();
    w.notice(paid(page, 5_000), "locker").await;
    assert_eq!(w.owes(0).await, PRICE);
    for _ in 0..3 {
        harbor::billing::daily(&crate::common::program(&w.app).await).await;
    }
    assert_eq!(payments_of(&w).await, ["link paid 5000", "run paid 12900", "run paid 12900"]);
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debt_keeps_the_try_that_met_an_open_page(pool: PgPool) {
    let w = in_debt(pool).await;
    let secret = link(&w).await;
    on_page(&w, "open", &secret).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    let used = "SELECT count(*) FROM billing.debt_step_done d JOIN billing.debt_step s ON s.id = d.step_id WHERE s.club_id = $1 AND s.action = 'retry'";
    pass(&w, 3).await;
    pass(&w, 0).await;
    assert_eq!((w.number(used).await, w.provider_took().await), (0, 0));
    minutes_later(&w, 61).await;
    minutes_later(&w, 31).await;
    for _ in 0..3 {
        pass(&w, 0).await;
    }
    assert_eq!((w.number(used).await, w.provider_took().await, w.owes(0).await), (1, PRICE, 0));
    assert_eq!(payments_of(&w).await, ["link missed 12900", "retry paid 12900", "run declined 12900"]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_goes_back_to_the_old_system_with_a_page_open(options: PgPoolOptions, db: PgConnectOptions) {
    // As many connections as a function on AWS has.
    let pool = options.max_connections(2).connect_with(db).await.unwrap();
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    let account = m.account(1).await;
    let make = format!("/v1/billing/accounts/{account}/pay-link");
    let turn = m.turn(json!({ "what": "club" })).await;
    assert_eq!(m.ask("POST", &make, json!({ "kind": "card" })).await.status, StatusCode::CONFLICT, "the old system may still charge");
    assert_eq!(m.confirm(&turn).await.status, StatusCode::OK);

    let locker = json!({ "account_id": account, "lines": [{ "description": "Locker", "amount_minor": 5_000 }] });
    m.done("POST", "/v1/invoices", locker).await;
    let made = m.done("POST", &make, json!({ "kind": "card" })).await;
    let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let open = async || Client::new(&m.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    let back = async || billing_help::send(&m.lead, "POST", &format!("{turn}/back"), json!({ "reason": "The desk is not ready" }), None).await;
    assert_eq!(open().await.body["state"], "ready");
    for (status, down) in [("active", false), ("paymentPending", false), ("paymentPending", true), ("active", false)] {
        says(&m, status);
        m.fake.books.lock().unwrap().down = down;
        later(&m.app, 5).await;
        let no = back().await;
        assert_eq!(no.status, StatusCode::CONFLICT, "{status} {down}: {}", no.body);
        assert_eq!(m.chargeable().await, ["P1 at C1"], "nothing changed hands");
    }

    pay_links::close_all(&crate::common::program(&m.app).await, m.club).await.unwrap();
    assert_eq!(m.fake.books.lock().unwrap().pages[0].status, "expired");
    assert_eq!(back().await.status, StatusCode::CONFLICT, "it is not certain yet");
    later(&m.app, 31).await;
    assert_eq!(open().await.status, StatusCode::CONFLICT, "and no new page gets in between");
    m.back(&turn).await;
    assert_eq!(m.chargeable().await, [""; 0]);
    sqlx::query("DELETE FROM billing.pages_stopped").execute(&m.pool).await.unwrap();
    assert_eq!(open().await.status, StatusCode::CONFLICT, "the old system charges now");
    harbor::billing::daily(&crate::common::program(&m.app).await).await;
    let pages = m.fake.books.lock().unwrap().pages.len();
    assert_eq!((pages, m.fake.taken().len()), (1, 0));
}

/// Whoever is in the way holds a lock for longer than anybody waits.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_waits_too_long_is_told_and_nothing_changes(options: PgPoolOptions, db: PgConnectOptions) {
    let pool = options.max_connections(2).connect_with(db).await.unwrap();
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    let account = m.account(1).await;
    let turn = m.turn(json!({ "what": "club" })).await;
    assert_eq!(m.confirm(&turn).await.status, StatusCode::OK);
    m.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
    let made = m.done("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let open = async || Client::new(&m.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    let told = |r: common::Reply| {
        assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
        assert_eq!(r.body["detail"], "Somebody is working on this right now. Nothing was changed. Try again in a moment.");
    };

    let mut other = m.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(account).execute(&mut *other).await.unwrap();
    told(open().await);
    other.rollback().await.unwrap();
    assert_eq!(m.number("SELECT count(*) FROM billing.payment").await, 0);

    // Something is being written, so who charges cannot change yet.
    let mut other = m.pool.begin().await.unwrap();
    sqlx::query("SELECT platform.steady()").execute(&mut *other).await.unwrap();
    told(billing_help::send(&m.lead, "POST", &format!("{turn}/back"), json!({ "reason": "The desk is not ready" }), None).await);
    other.rollback().await.unwrap();
    assert_eq!(m.chargeable().await, ["P1 at C1"]);
    assert_eq!(open().await.body["state"], "ready");
}

/// Somebody pays a part for a member of the first group, and has a page open to pay for a locker.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_a_company_has_open_holds_up_everybody_it_pays_for(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    m.proved().await;
    let id = async |key: &'static str| -> Uuid {
        sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source_key = $1").bind(key).fetch_one(&m.pool).await.unwrap()
    };
    let mut turns = Vec::new();
    for key in ["P1", "P2", "P3"] {
        let turn = m.turn(json!({ "what": "people", "who": { "people": [id(key).await] } })).await;
        assert_eq!(m.confirm(&turn).await.status, StatusCode::OK);
        turns.push(turn);
    }
    let payer = m.account(2).await;
    let part = json!({ "membership_id": id("M1").await, "person_id": id("P2").await, "share_ppm": 300_000, "starts_on": "2020-01-01" });
    m.done("POST", "/v1/billing/splits", part).await;
    m.done("POST", "/v1/invoices", json!({ "account_id": payer, "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
    let made = m.done("POST", &format!("/v1/billing/accounts/{payer}/pay-link"), json!({ "kind": "card" })).await;
    let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let open = Client::new(&m.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!(open.body["state"], "ready", "{}", open.body);
    // The same payer as a company, which is in no group.
    let company = "WITH c AS (INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id)
      UPDATE billing.account a SET person_id = NULL, company_id = c.id FROM c WHERE a.id = $1";
    sqlx::query(company).bind(payer).execute(&m.pool).await.unwrap();

    let back = async |turn: &str| billing_help::send(&m.lead, "POST", &format!("{turn}/back"), json!({ "reason": "The desk is not ready" }), None).await;
    let waits = |r: &common::Reply| {
        let says = r.body["detail"].as_str().unwrap_or_default().starts_with("Payments are still on their way for Quayside Books.");
        r.status == StatusCode::CONFLICT && says
    };
    let some = back(&turns[0]).await;
    assert!(waits(&some), "{}", some.body);
    let other = back(&turns[2]).await;
    assert_eq!(other.status, StatusCode::ACCEPTED, "the company pays nothing for them: {}", other.body);
    crate::common::program(&m.app).await.run(harbor::app::Job::Turn(turns[2].rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();

    pay_links::close_all(&crate::common::program(&m.app).await, m.club).await.unwrap();
    let closing = back(&turns[0]).await;
    assert!(waits(&closing), "it may be paid until it is known to be closed: {}", closing.body);
    let who_pays = format!("{}/who-pays", turns[0].split_once("/turns/").unwrap().0);
    for apart in m.lead.get(&who_pays).await.body["memberships"].as_array().unwrap() {
        let right = json!({ "keys": [apart["key"]], "reason": "The company pays from now on" });
        assert_eq!(billing_help::send(&m.lead, "POST", &who_pays, right, None).await.status, StatusCode::OK);
    }
    let whole = m.turn(json!({ "what": "club" })).await;
    let club = back(&whole).await;
    assert!(waits(&club), "{}", club.body);
    later(&m.app, 31).await;
    let after = back(&whole).await;
    assert!(!waits(&after), "{}", after.body);
}

/// A member whose card never has money, and who owes for a locker since today.
async fn for_a_locker(pool: PgPool) -> World {
    let w = world(app(pool), &["declined"]).await;
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored" })).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1 AND state = 'open'").await, 1);
    w
}

/// What Harbor tried by itself today, and on each of the days after, with its work done more than once a day.
async fn days_after(w: &World, days: usize) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for day in 0..=days {
        pass(w, i32::from(day > 0)).await;
        for _ in 0..2 {
            harbor::billing::daily(&crate::common::program(&w.app).await).await;
        }
        let today = "SELECT cause || ' ' || amount_minor FROM billing.payment WHERE club_id = $1 AND tried_on = billing.today($1) ORDER BY id";
        out.push(w.text(today).await);
    }
    out
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_gets_its_links_at_the_address_for_its_bills(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let account: Uuid = sqlx::query_scalar(
        "WITH c AS (INSERT INTO people.company (id, name, bill_email) VALUES (gen_random_uuid(), 'Quayside Books', 'bills@example.com') RETURNING id)
         INSERT INTO billing.account (id, company_id, club_id, currency) SELECT gen_random_uuid(), c.id, $1, 'USD' FROM c RETURNING id",
    )
    .bind(w.club)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    let made = w.done("POST", &format!("/v1/clubs/{}/method-links", w.club), json!({ "account_ids": [account], "kind": "card" })).await;
    assert_eq!((made[0]["payer"].as_str(), made[0]["email"].as_str()), (Some("Quayside Books"), Some("bills@example.com")), "{made}");
}

/// The steps of a new club try again after 3 and after 7 days.
const TRIES: &str =
    "SELECT count(d.payment_id) FROM billing.debt_step_done d JOIN billing.debt_step s ON s.id = d.step_id WHERE s.club_id = $1 AND s.action = 'retry'";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn dues_that_waited_move_the_step_of_a_debt_to_the_next_day(pool: PgPool) {
    let w = for_a_locker(pool).await;
    let secret = link(&w).await;
    on_page(&w, "open", &secret).await;
    w.billed().await;
    pass(&w, 3).await;
    minutes_later(&w, 61).await;
    minutes_later(&w, 31).await;
    let went = days_after(&w, 7).await;
    let none: Vec<String> = vec![];
    assert_eq!(went[0], ["run 12900"]);
    assert_eq!(went[1], ["retry 17900"]);
    assert_eq!(went[4], ["retry 17900"], "the step after a week");
    assert!([2, 3, 5, 6, 7].iter().all(|d| went[*d] == none), "{went:?}");
    assert_eq!(w.number(TRIES).await, 2, "each step was tried once");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn dues_wait_a_day_when_the_step_of_a_debt_was_tried_first(pool: PgPool) {
    let w = for_a_locker(pool).await;
    pass(&w, 3).await;
    w.billed().await;
    let went = days_after(&w, 7).await;
    let none: Vec<String> = vec![];
    assert_eq!(went[0], ["retry 5000"]);
    assert_eq!(went[1], ["run 12900"]);
    assert_eq!(went[4], ["retry 17900"]);
    assert!([2, 3, 5, 6, 7].iter().all(|d| went[*d] == none), "{went:?}");
    assert_eq!(w.number(TRIES).await, 2);
    // A person is not held to one try a day.
    let staff = json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored", "again": true });
    for _ in 0..2 {
        assert_eq!(w.ask("POST", "/v1/payments", staff.clone()).await.status, StatusCode::CREATED);
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_charges_first_on_the_day_a_step_is_due(pool: PgPool) {
    let w = for_a_locker(pool).await;
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&w.pool).await.unwrap();
    let run = w.started().await;
    // The hourly work comes while the run has not reached them yet.
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(w.number(TRIES).await, 0);
    runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    let went = days_after(&w, 7).await;
    let none: Vec<String> = vec![];
    assert_eq!(went[0], ["run 12900"]);
    assert_eq!(went[1], ["retry 17900"]);
    assert_eq!(went[4], ["retry 17900"]);
    assert!([2, 3, 5, 6, 7].iter().all(|d| went[*d] == none), "{went:?}");
    assert_eq!(w.number(TRIES).await, 2);
    w.sound().await;
}

/// Every step of a debt is due by now, and none was taken because a payment was in the way.
async fn all_steps_are_late(pool: PgPool) -> World {
    let w = for_a_locker(pool).await;
    let secret = link(&w).await;
    on_page(&w, "open", &secret).await;
    pass(&w, 21).await;
    pass(&w, 0).await;
    assert_eq!(w.number(STEPS).await, 0);
    assert_eq!(followed(&w).await, [0, 0, 0]);
    minutes_later(&w, 61).await;
    minutes_later(&w, 31).await;
    w
}

const STEPS: &str = "SELECT count(*) FROM billing.debt_step_done d JOIN billing.debt_step s ON s.id = d.step_id WHERE s.club_id = $1";

/// How often they were kept out, listed for a person and told that they still owe.
async fn followed(w: &World) -> [i64; 3] {
    [
        w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'account.blocked' AND $1::uuid IS NOT NULL").await,
        w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'debt.needs_a_person' AND $1::uuid IS NOT NULL").await,
        w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'debt.message_due' AND data ->> 'message' = 'still_owed' AND $1::uuid IS NOT NULL")
            .await,
    ]
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_follows_the_last_step_comes_after_a_real_try(pool: PgPool) {
    let w = all_steps_are_late(pool).await;
    pass(&w, 0).await;
    assert_eq!((w.number(TRIES).await, followed(&w).await), (1, [0, 0, 0]), "both tries became one, and its answer comes first");
    pass(&w, 0).await;
    assert_eq!((w.number(TRIES).await, followed(&w).await), (1, [1, 1, 1]));
    assert_eq!(w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1 AND state = 'open'").await, 1, "the debt goes on");
    days_after(&w, 3).await;
    assert_eq!((w.number(TRIES).await, followed(&w).await), (1, [1, 1, 1]));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_follows_when_the_late_try_works(pool: PgPool) {
    let w = all_steps_are_late(pool).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    days_after(&w, 3).await;
    assert_eq!((w.number(TRIES).await, followed(&w).await, w.owes(0).await), (1, [0, 0, 0], 0));
    assert_eq!(w.text("SELECT state FROM billing.debt_case WHERE club_id = $1").await, ["settled"]);
    w.sound().await;
}

/// A bill of its own for the first payer, beside their membership.
async fn bill(w: &World, amount: i64) -> Uuid {
    let made = w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": amount }] })).await;
    made["id"].as_str().unwrap().parse().unwrap()
}

fn for_bill(w: &World, bill: Uuid, how: &str) -> Value {
    json!({ "account_id": w.accounts[0], "amount_minor": LOCKER, "how": how, "invoice_id": bill, "even_if_open": how == "cash" })
}

const LOCKER: i64 = 5_000;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_is_paid_is_not_charged_again_when_something_else_is_owed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let locker = bill(&w, LOCKER).await;
    let secret = link(&w).await;
    on_page(&w, "open", &secret).await;
    let (page, ..) = w.last(0).await;
    w.done("POST", &format!("/v1/payments/{page}/pretend"), json!({ "paid": true })).await;
    bill(&w, PRICE).await;
    for how in ["stored", "cash", "stored"] {
        let again = w.ask("POST", "/v1/payments", for_bill(&w, locker, how)).await;
        assert_eq!(again.status, StatusCode::CONFLICT, "{how}: {}", again.body);
        assert!(again.body.to_string().contains("paid already"), "{}", again.body);
    }
    assert_eq!((tries(&w).await, w.provider_took().await, w.owes(0).await), (1, 0, PRICE));
    w.sound().await;
}

/// Nothing else is owed either, and it is still the bill that is named.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_was_all_they_owed_is_not_paid_again(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let locker = bill(&w, LOCKER).await;
    w.done("POST", "/v1/payments", for_bill(&w, locker, "stored")).await;
    assert_eq!(w.owes(0).await, 0);
    for how in ["stored", "cash"] {
        for more in [false, true] {
            let mut ask = for_bill(&w, locker, how);
            ask["more_than_owed"] = json!(more);
            let again = w.ask("POST", "/v1/payments", ask).await;
            assert_eq!(again.status, StatusCode::CONFLICT, "{how} {more}: {}", again.body);
            assert_eq!(again.body["detail"], "This bill has been paid already. Nothing was taken.", "{how} {more}");
        }
    }
    assert_eq!((tries(&w).await, w.provider_took().await, w.credit(0).await), (1, LOCKER, 0));
    w.sound().await;
}

/// The page is paid, the run starts and twenty people at the desk press for the same bill, all in one moment.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_presses_at_once_takes_the_money_for_a_bill_once(pool: PgPool) {
    let app = app(pool);
    for round in 0..5 {
        let w = club(app.clone(), &format!("o{round}x"), &["good"]).await;
        let locker = bill(&w, LOCKER).await;
        let run = w.started().await;
        let secret = link(&w).await;
        on_page(&w, "open", &secret).await;
        let (page, ..) = w.last(0).await;
        // Another one is a little ahead in each round.
        let turn = |place: u64| tokio::time::sleep(Duration::from_millis((round + place) % 5 * 15));
        let pays = async {
            turn(2).await;
            w.ask("POST", &format!("/v1/payments/{page}/pretend"), json!({ "paid": true })).await.status.is_success()
        };
        let bills = async {
            turn(1).await;
            runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap()
        };
        let presses = async |place| {
            turn(place).await;
            w.ask("POST", "/v1/payments", for_bill(&w, locker, "stored")).await
        };
        let desk = futures_util::future::join_all((0..20).map(presses));
        let (on_page, _, desk) = tokio::join!(pays, bills, desk);

        let took = desk.iter().filter(|r| r.status == StatusCode::CREATED).count() + usize::from(on_page);
        let all: Vec<(String, String, i64, Option<i64>)> =
            sqlx::query_as("SELECT cause, state, amount_minor, taken_minor FROM billing.payment WHERE club_id = $1 ORDER BY id")
                .bind(w.club)
                .fetch_all(&w.pool)
                .await
                .unwrap();
        assert!(took <= 1, "round {round}: the locker was paid {took} times: {all:?}");
        for r in desk.iter().filter(|r| r.status != StatusCode::CREATED) {
            assert_eq!(r.status, StatusCode::CONFLICT, "round {round}: {}", r.body);
        }
        assert!(all.iter().all(|p| p.0 != "run" || p.2 == PRICE), "round {round}: the run takes what its preview showed: {all:?}");
        assert_eq!(w.credit(0).await, 0, "round {round}: {all:?}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_paid_after_other_money_came_is_shown_although_more_is_owed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let locker = bill(&w, LOCKER).await;
    let secret = link(&w).await;
    on_page(&w, "open", &secret).await;
    let (page, ..) = w.last(0).await;
    // They pay in cash, and the page is paid all the same. The next bill would hide it.
    let mut cash = for_bill(&w, locker, "cash");
    cash["open_reason"] = json!("They stand at the desk");
    w.done("POST", "/v1/payments", cash).await;
    bill(&w, PRICE).await;
    assert_eq!(w.notice(paid(page, LOCKER), "late").await, StatusCode::OK);
    let now = w.get(&format!("/v1/payments/{page}")).await;
    assert_eq!(now["state"], "paid");
    assert!(now["look"].as_str().is_some_and(|l| l.contains("paid twice")), "{now}");
    assert_eq!((w.owes(0).await, w.credit(0).await), (PRICE - LOCKER, 0));
    w.sound().await;
}

/// A club of its own whose one member owes a month and has the page for it open.
async fn page_open_at(app: &App, name: &str) -> (World, String, Uuid) {
    let w = club(app.clone(), name, &["declined", ""]).await;
    w.billed().await;
    let (secret, page) = opened(&w).await;
    (w, secret, page)
}

async fn opened(w: &World) -> (String, Uuid) {
    let secret = link(w).await;
    assert_eq!(on_page(w, "open", &secret).await["state"], "ready");
    (secret, w.last(0).await.0)
}

/// Files from the old system of one of these clubs.
async fn bring(w: &World, name: &str, files: &[(&str, String)]) {
    let files: Vec<(&str, &str)> = files.iter().map(|(file, text)| (*file, text.as_str())).collect();
    let done = harbor::imports::run_folder(&w.app, &common::folder(&files), name, false, &common::actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
}

/// An invoice from before over 40.00: what is open of it, which is their balance as well, and when it is due.
async fn old_invoice(w: &World, name: &str, open: &str, due: chrono::NaiveDate) {
    let first = harbor::billing::settings::today("America/New_York") - chrono::Days::new(40);
    let balance = format!("id,person_id,club_id,amount,currency,as_of\nB1,P{name}0,C{name},{open},USD,{first}\n");
    let invoice = format!("id,payer_person_id,club_id,number,issued_on,due_on,amount,open,currency\nI1,P{name}0,C{name},2041,{first},{due},40.00,{open},USD\n");
    bring(w, name, &[("balances", balance), ("invoices", invoice)]).await;
}

/// Since when a page is being closed, and since when the provider says that it is.
async fn closing(w: &World, page: Uuid) -> (bool, bool) {
    sqlx::query_as("SELECT closing_at IS NOT NULL, gone_at IS NOT NULL FROM billing.method_link WHERE payment_id = $1")
        .bind(page)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// Less is owed since a moment ago, and nobody waited for the provider. The link leads to the page no more, and the regular
/// work closes it.
async fn is_closed_after(w: &World, secret: &str, page: Uuid, way: &str, says: &str) {
    assert_eq!(closing(w, page).await, (false, false), "{way}: nobody waited for the provider");
    let now = on_page(w, "read", secret).await;
    assert_eq!((now["state"].as_str(), &now["url"]), (Some(says), &Value::Null), "{way}");
    pay_links::follow(&common::program(&w.app).await).await.unwrap();
    assert_eq!(closing(w, page).await, (true, true), "{way}: the page is still open");
    let before = tries(w).await;
    minutes_later(w, 31).await;
    let ended: String = sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(page).fetch_one(&w.pool).await.unwrap();
    assert_eq!((ended.as_str(), tries(w).await), ("missed", before), "{way}");
    w.sound().await;
}

/// The one bill of the first member.
async fn the_bill(w: &World) -> Uuid {
    sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1 AND kind = 'invoice'").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_leaves_less_to_pay_closes_the_page(pool: PgPool) {
    let app = app(pool);
    let today = harbor::billing::settings::today("America/New_York");
    let ways = [
        ("all of the bill", "settled"),
        ("a part of it", "closing"),
        ("account credit", "closing"),
        ("a deposit", "settled"),
        ("a write off", "settled"),
        ("in parts", "closing"),
        ("a balance that was brought over", "closing"),
        ("an old invoice with less open", "closing"),
        ("an old invoice that is due later", "settled"),
        ("one person", "settled"),
    ];
    for (n, (way, says)) in ways.into_iter().enumerate() {
        let name = format!("s{n}x");
        let (w, mut secret, mut page) = page_open_at(&app, &name).await;
        if way.starts_with("an old invoice") {
            // It is on the page that is open now.
            w.done("POST", &format!("/v1/invoices/{}/credit", the_bill(&w).await), json!({ "reason": "Not this month" })).await;
            pay_links::follow(&common::program(&w.app).await).await.unwrap();
            minutes_later(&w, 31).await;
            old_invoice(&w, &name, "40.00", today).await;
            (secret, page) = opened(&w).await;
        }
        let (payer, bill) = (w.accounts[0], the_bill(&w).await);
        match way {
            "all of the bill" => drop(w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "reason": "Closed for the month" })).await),
            "a part of it" => drop(w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": 1, "reason": "Closed for a day" })).await),
            "account credit" => {
                let credit = json!({ "amount_minor": 2_000, "reason": "Broken shower", "something_else": true });
                w.done("POST", &format!("/v1/billing/accounts/{payer}/credit"), credit).await;
            }
            "a deposit" => {
                let wire = json!({ "club_id": w.club, "kind": "wire", "amount_minor": PRICE, "received_on": today, "reference": null, "payment_ids": [] });
                let made = w.done("POST", "/v1/billing/deposits", wire).await;
                w.done("POST", &format!("/v1/billing/deposits/{}/match", made["id"].as_str().unwrap()), json!({ "account_id": payer })).await;
            }
            "a write off" => {
                let debts = w.get(&format!("/v1/billing/debts?club_id={}", w.club)).await;
                let theirs = debts["debts"].as_array().unwrap().iter().find(|d| d["account_id"] == json!(payer)).unwrap();
                let debt = theirs["id"].as_str().unwrap();
                let asked = w.done("POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "Moved abroad" })).await;
                let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
                let other = with_person(&w.app, &["billing.read", "billing.refund"]).await;
                assert_eq!(closing(&w, page).await, (false, false), "asking for it settles nothing");
                assert_eq!(billing_help::send(&other, "POST", &path, json!({ "approve": true }), None).await.status, StatusCode::OK);
            }
            "in parts" => {
                let later = |days| today + chrono::Days::new(days);
                let parts = json!({ "parts": [{ "due_on": today, "amount_minor": 4_900 }, { "due_on": later(30), "amount_minor": 8_000 }] });
                w.done("POST", &format!("/v1/invoices/{bill}/installments"), parts).await;
            }
            "a balance that was brought over" => {
                let row = format!("id,person_id,club_id,amount,currency,as_of\nB1,P{name}0,C{name},-20.00,USD,{today}\n");
                bring(&w, &name, &[("balances", row)]).await;
            }
            "an old invoice with less open" => old_invoice(&w, &name, "15.00", today).await,
            "an old invoice that is due later" => old_invoice(&w, &name, "40.00", today + chrono::Days::new(20)).await,
            _ => {
                // The other record of the same person has paid ahead.
                let ahead = json!({ "account_id": w.accounts[1], "amount_minor": 3 * PRICE, "how": "cash", "more_than_owed": true });
                w.done("POST", "/v1/payments", ahead).await;
                let people: Vec<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = ANY($1) ORDER BY array_position($1, id)")
                    .bind(&w.accounts)
                    .fetch_all(&w.pool)
                    .await
                    .unwrap();
                let desk = with_person(&w.app, &["people.read", "people.write"]).await;
                let path = format!("/v1/people/{}/merge", people[0]);
                let both = desk.get(&format!("{path}/{}", people[1])).await.body;
                let same = json!({ "other_id": people[1], "other_version": both["other"]["version"], "reason": "Same card" });
                let desk = desk.with("if-match", &format!("\"{}\"", both["keep"]["version"])).with("idempotency-key", common::A_NEW_KEY);
                let done = desk.send("POST", &path, Some(same)).await;
                assert_eq!(done.status, StatusCode::OK, "{}", done.body);
            }
        }
        is_closed_after(&w, &secret, page, way, says).await;
    }
}

/// `ledger::post` stops in every test when a kind that is not in the list leaves less to pay.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_kind_of_posting_that_leaves_less_to_pay_is_forgotten(pool: PgPool) {
    let ways: Vec<(&str, &str)> = ledger::LESS_TO_PAY.iter().flat_map(|kind| ["receivable", "credit"].map(|code| (*kind, code))).collect();
    let w = world(app(pool), &vec!["declined"; ways.len()]).await;
    w.billed().await;
    let actor = common::actor();
    let on = harbor::billing::settings::today("America/New_York");
    let mut pages = Vec::new();
    for (n, (kind, code)) in ways.into_iter().enumerate() {
        let made = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[n]), json!({ "kind": "card" })).await;
        let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
        assert_eq!(on_page(&w, "open", &secret).await["state"], "ready");
        let p = ledger::Post { club: w.club, kind, source: Uuid::now_v7(), on, currency: "USD", memo: "Less to pay", actor: &actor };
        let mut tx = w.pool.begin().await.unwrap();
        ledger::post(&mut tx, p, &[("goodwill", None, 100), (code, Some(w.accounts[n]), -100)]).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(on_page(&w, "read", &secret).await["url"], Value::Null, "{kind} {code}");
        pages.push((kind, code, w.last(n).await.0));
    }
    pay_links::follow(&common::program(&w.app).await).await.unwrap();
    for (kind, code, page) in pages {
        assert_eq!(closing(&w, page).await, (true, true), "{kind} {code}: the page is still open");
    }
}

/// The books are written in one place. These two write lines of their own, and are among the ways above.
#[test]
fn nothing_else_writes_to_the_books() {
    fn look(folder: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                look(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") && std::fs::read_to_string(&path).unwrap().contains("INSERT INTO billing.ledger_entry") {
                found.push(path.strip_prefix(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().display().to_string());
            }
        }
    }
    let mut found = Vec::new();
    look(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut found);
    found.sort();
    assert_eq!(found, ["billing/ledger.rs", "imports.rs", "merge.rs"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_that_asks_for_no_more_than_is_owed_stays_open(pool: PgPool) {
    let (w, secret, page) = page_open_at(&app(pool), "stays").await;
    let locker = bill(&w, LOCKER).await;
    minutes_later(&w, 5).await;
    assert_eq!((state(&w, &secret).await.as_str(), closing(&w, page).await), ("ready", (false, false)), "more is owed");
    w.done("POST", &format!("/v1/invoices/{locker}/credit"), json!({ "reason": "No locker" })).await;
    minutes_later(&w, 5).await;
    assert_eq!((state(&w, &secret).await.as_str(), closing(&w, page).await), ("ready", (false, false)), "the same is owed");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_settled_page_is_closed_when_the_provider_answers_again_and_a_late_payment_is_listed(pool: PgPool) {
    let (w, m, secret, page) = at_adyen(pool).await;
    let bill = the_bill(&w).await;
    m.fake.books.lock().unwrap().down = true;
    w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "reason": "Closed for the month" })).await;
    assert_eq!((w.owes(0).await, state(&w, &secret).await.as_str()), (0, "settled"));
    minutes_later(&w, 1).await;
    assert_eq!(closing(&w, page).await, (true, false));
    m.fake.books.lock().unwrap().down = false;
    minutes_later(&w, 5).await;
    assert_eq!((closing(&w, page).await, m.fake.books.lock().unwrap().pages[0].status.as_str()), ((true, true), "expired"));
    assert_eq!(state(&w, &secret).await, "settled");
    // They had begun before, and confirm it now. The provider says so twice.
    for _ in 0..2 {
        assert_eq!(m.notice(&[authorised(page, "YES1", true)]).await, StatusCode::OK);
    }
    let told = w.get(&format!("/v1/payments/{page}")).await;
    assert_eq!((told["state"].as_str(), told["twice_minor"].as_i64()), (Some("paid"), Some(PRICE)));
    assert!(told["look"].as_str().unwrap().starts_with("Paid twice: 129.00 USD is still on this account."));
    assert_eq!((w.owes(0).await, w.credit(0).await.abs()), (0, PRICE));
    w.sound().await;
}

/// That credit waits for a person and pays nothing by itself, so the next bill is owed in full.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_from_money_that_came_twice_closes_no_page_and_pays_no_bill(pool: PgPool) {
    let w = club(app(pool), "twice", &["silent"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    let cash =
        json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "even_if_open": true, "open_reason": "The provider does not answer" });
    w.done("POST", "/v1/payments", cash).await;
    assert_eq!(w.notice(paid(payment, PRICE), "late").await, StatusCode::OK);
    let account = format!("/v1/billing/accounts/{}", w.accounts[0]);
    let stands = async || {
        let a = w.get(&account).await;
        [&a["owes_minor"], &a["credit_minor"], &a["still_owed_minor"]].map(|v| v.as_i64().unwrap())
    };
    assert_eq!(stands().await, [0, PRICE, 0]);
    let sold = json!({ "account_id": w.accounts[0], "amount_minor": 3 * LOCKER, "how": "cash" });
    let card = w.done("POST", "/v1/billing/gift-cards", sold).await;
    bill(&w, LOCKER).await;
    assert_eq!(stands().await, [LOCKER, PRICE, LOCKER]);
    let used = w.done("POST", &format!("{account}/gift-card"), json!({ "code": card["code"] })).await;
    assert_eq!((used["used_minor"].as_i64(), used["left_minor"].as_i64()), (Some(LOCKER), Some(2 * LOCKER)));
    assert_eq!(stands().await, [0, PRICE, 0]);

    bill(&w, LOCKER).await;
    let (secret, page) = opened(&w).await;
    minutes_later(&w, 5).await;
    assert_eq!((state(&w, &secret).await.as_str(), closing(&w, page).await), ("ready", (false, false)));
    w.sound().await;
}

/// Money that came twice by a link pays nothing by itself, stands first on the list, and is never named as more than what is left.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_payment_by_link_pays_nothing_until_somebody_decides(pool: PgPool) {
    let (w, m, _, page) = at_adyen(pool).await;
    let month = the_bill(&w).await;
    w.done("POST", &format!("/v1/invoices/{month}/credit"), json!({ "reason": "Closed for the month" })).await;
    minutes_later(&w, 5).await;
    assert_eq!(m.notice(&[authorised(page, "YES1", true)]).await, StatusCode::OK);
    let account = format!("/v1/billing/accounts/{}", w.accounts[0]);
    let stands = async || {
        let (a, p) = (w.get(&account).await, w.get(&format!("/v1/payments/{page}")).await);
        ([&a["owes_minor"], &a["credit_minor"], &a["still_owed_minor"]].map(|v| v.as_i64().unwrap()), p["twice_minor"].as_i64())
    };
    let locker = bill(&w, LOCKER).await;
    assert_eq!(stands().await, ([LOCKER, PRICE, LOCKER], Some(PRICE)), "the bill did not use it");
    w.done("POST", "/v1/payments", for_bill(&w, locker, "cash")).await;
    // A newer payment that somebody has to look at stands after it, also when the list is read in parts.
    sqlx::query("UPDATE billing.payment SET look = 'Look at this.' WHERE id <> $1").bind(page).execute(&w.pool).await.unwrap();
    let list = format!("/v1/payments?account_id={}&state=look", w.accounts[0]);
    let mut seen = Vec::new();
    let mut after = String::new();
    loop {
        let part = w.get(&format!("{list}&limit=1{after}")).await;
        seen.extend(part["payments"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()));
        let Some(next) = part["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    let whole: Vec<String> = w.get(&list).await["payments"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect();
    assert_eq!((seen[0].as_str(), seen.len()), (page.to_string().as_str(), whole.len()));
    assert!(seen.len() > 1 && seen == whole);
    // It is first on the page as well.
    let (tab, mut there) = ("/v1/payments/page?where=status:any:look&sort=-paid_twice,-on&limit=1", Vec::new());
    let mut after = String::new();
    loop {
        let part = w.get(&format!("{tab}{after}")).await;
        there.extend(part["rows"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()));
        let Some(next) = part["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    let (first, mut all) = (there[0] == whole[0], whole.clone());
    there.sort_unstable();
    all.sort_unstable();
    assert!(first && there == all, "{} of {}", there.len(), all.len());

    // A release before this one let a bill use it. What somebody gives later is not taken for it.
    let used = async |amount: i64| {
        let actor = common::actor();
        let on = harbor::billing::settings::today("America/New_York");
        let p = ledger::Post { club: w.club, kind: "credit_used", source: Uuid::now_v7(), on, currency: "USD", memo: "Account credit used", actor: &actor };
        let mut tx = w.pool.begin().await.unwrap();
        ledger::post(&mut tx, p, &[("credit", Some(w.accounts[0]), amount), ("goodwill", None, -amount)]).await.unwrap();
        tx.commit().await.unwrap();
    };
    let given = json!({ "amount_minor": 2_000, "reason": "Broken shower", "something_else": true });
    used(PRICE - 1_000).await;
    w.done("POST", &format!("{account}/credit"), given.clone()).await;
    assert_eq!(stands().await, ([0, 3_000, 0], Some(1_000)));
    let more = w.ask("POST", &format!("/v1/payments/{page}/looked"), json!({})).await;
    assert!(more.body["detail"].as_str().unwrap().contains("10.00 USD is still on this account"), "{}", more.status);
    bill(&w, LOCKER).await;
    assert_eq!(stands().await, ([LOCKER - 2_000, 1_000, LOCKER - 2_000], Some(1_000)), "what was given pays the bill, and the rest stays");
    used(1_000).await;
    assert_eq!(stands().await.1, None);
    w.done("POST", &format!("{account}/credit"), given).await;
    assert_eq!(stands().await.1, None, "nothing of it is left");
}

/// A member whose month was paid in cash and came from the provider as well, so 129.00 waits for a decision.
async fn came_twice(app: &App, name: &str) -> (World, Uuid) {
    let w = club(app.clone(), name, &["silent"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    let cash =
        json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "even_if_open": true, "open_reason": "The provider does not answer" });
    w.done("POST", "/v1/payments", cash).await;
    assert_eq!(w.notice(paid(payment, PRICE), name).await, StatusCode::OK);
    (w, payment)
}

/// Bills paid by what was kept, as Activity has them.
async fn paid_with_kept(w: &World, payment: Uuid) -> Vec<(Uuid, i64)> {
    sqlx::query_as(
        "SELECT subject_id, (after ->> 'amount_minor')::bigint FROM platform.audit_log WHERE action = 'credit.used' AND subject_type = 'invoice' AND after ->> 'with_id' = $1 AND after ->> 'club_id' = $2 ORDER BY id",
    )
    .bind(payment.to_string())
    .bind(w.club.to_string())
    .fetch_all(&w.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_kept_as_credit_pays_what_is_owed_at_once(pool: PgPool) {
    let app = app(pool);
    for (name, bills, paid, left) in [
        ("exactly", &[PRICE][..], &[PRICE][..], (0, 0)),
        ("less", &[LOCKER], &[LOCKER], (0, PRICE - LOCKER)),
        ("more", &[PRICE + 100], &[PRICE], (100, 0)),
        ("two", &[LOCKER, 10_000], &[LOCKER, PRICE - LOCKER], (LOCKER + 10_000 - PRICE, 0)),
        ("nothing", &[], &[], (0, PRICE)),
    ] {
        let (w, payment) = came_twice(&app, name).await;
        let mut open = Vec::new();
        for amount in bills {
            open.push(bill(&w, *amount).await);
        }
        let owed: i64 = bills.iter().sum();
        assert_eq!((w.owes(0).await, w.credit(0).await), (owed, PRICE), "{name}: it waits");
        w.done("POST", &format!("/v1/payments/{payment}/keep-credit"), json!({ "reason": "They said so" })).await;
        assert_eq!((w.owes(0).await, w.credit(0).await), left, "{name}");
        assert_eq!(paid_with_kept(&w, payment).await, open.into_iter().zip(paid.iter().copied()).collect::<Vec<_>>(), "{name}");
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_open_page_is_closed_when_kept_credit_pays_the_bill(pool: PgPool) {
    let app = app(pool);
    for (name, amount, says) in [("all", LOCKER, "settled"), ("part", PRICE + LOCKER, "closing")] {
        let (w, payment) = came_twice(&app, name).await;
        bill(&w, amount).await;
        let (secret, page) = opened(&w).await;
        w.done("POST", &format!("/v1/payments/{payment}/keep-credit"), json!({ "reason": "They said so" })).await;
        assert_eq!((w.owes(0).await, w.credit(0).await), ((amount - PRICE).max(0), (PRICE - amount).max(0)), "{name}");
        is_closed_after(&w, &secret, page, name, says).await;
    }
}

/// The mark comes off, the bills are paid and Activity says so, or nothing of it has happened.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn keeping_credit_killed_at_any_step_is_done_whole_or_not_at_all(pool: PgPool) {
    let (w, payment) = came_twice(&app(pool), "killed").await;
    bill(&w, LOCKER).await;
    bill(&w, 4_000).await;
    let path = format!("/v1/payments/{payment}/keep-credit");
    let lines = "SELECT count(*) FROM platform.audit_log WHERE action IN ('payment.kept_as_credit', 'credit.used') AND after ->> 'club_id' = $1::text";
    for n in 1.. {
        let done = stops::run(n, w.ask("POST", &path, json!({ "reason": "They said so" }))).await;
        if let Some(done) = done {
            assert_eq!((done.status, w.owes(0).await, w.credit(0).await), (StatusCode::OK, 0, PRICE - LOCKER - 4_000));
            assert_eq!(w.number(lines).await, 3);
            assert!(n > 2, "it was killed at only {} places", n - 1);
            break;
        }
        assert_eq!((w.owes(0).await, w.credit(0).await, w.number(lines).await), (LOCKER + 4_000, PRICE, 0), "stop {n}");
        assert_eq!(w.get(&format!("/v1/payments/{payment}")).await["twice_minor"], PRICE, "stop {n}");
        w.sound().await;
    }
    w.sound().await;
}

/// What the provider took above another payment waits for a decision of its own.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn keeping_one_payment_as_credit_leaves_another_one_apart(pool: PgPool) {
    let (w, first) = came_twice(&app(pool), "apart").await;
    let locker = bill(&w, LOCKER).await;
    let second = w.done("POST", "/v1/payments", for_bill(&w, locker, "stored")).await["id"].as_str().unwrap().parse::<Uuid>().unwrap();
    assert_eq!(w.notice(paid(second, LOCKER + 700), "more").await, StatusCode::OK);
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, PRICE + 700));
    bill(&w, PRICE + 600).await;
    w.done("POST", &format!("/v1/payments/{first}/keep-credit"), json!({ "reason": "They said so" })).await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (600, 700));
    assert_eq!(w.get(&format!("/v1/payments/{second}")).await["twice_minor"], 700);
    w.done("POST", &format!("/v1/payments/{second}/keep-credit"), json!({ "reason": "They said so" })).await;
    assert_eq!((w.owes(0).await, w.credit(0).await), (0, 100));
    w.sound().await;
}
