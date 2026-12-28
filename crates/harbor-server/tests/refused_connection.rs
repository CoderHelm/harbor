//! What a provider's refusal of the club leaves of its payers: docs/payments/when-a-payment-fails.md
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use billing_help::{World, club, send};
use common::app;
use harbor::billing::{debts, failures, payments, runs};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const REFUSED: &str = "The payment provider does not accept this club's key. Nobody was charged.";
const SHORT: &str = "The payment provider does not accept this club's key.";

/// A pretend Stripe. What it is asked for is kept by the key of the request, as the real one does.
#[derive(Default)]
struct Shared {
    /// By key of the request: which payer, and how much.
    taken: HashMap<String, (String, i64)>,
    /// Every charge it was asked for, in order.
    asked: Vec<String>,
    wrong_key: bool,
    /// The answer that a payer's stored card gets instead of being charged. An empty name is everybody.
    says: HashMap<String, (u16, Value)>,
    /// How many had paid each time it refused a card by `says`.
    paid_by_then: Vec<usize>,
    /// It takes its time with everybody who can pay.
    slow: bool,
    /// It takes the money, and no answer arrives.
    silent: bool,
}
type Books = Arc<Mutex<Shared>>;

async fn take(State(books): State<Books>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> (StatusCode, Json<Value>) {
    let (card, amount) = (form["payment_method"].clone(), form["amount"].parse::<i64>().unwrap());
    let waits = {
        let b = books.lock().unwrap();
        b.slow && !b.says.contains_key(&card)
    };
    if waits {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    let mut b = books.lock().unwrap();
    b.asked.push(card.clone());
    if b.wrong_key {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": { "type": "invalid_request_error", "message": "Invalid API Key provided." } })));
    }
    if let Some((status, error)) = b.says.get(&card).or(b.says.get("")).cloned() {
        let paid = b.taken.len();
        b.paid_by_then.push(paid);
        return (StatusCode::from_u16(status).unwrap(), Json(json!({ "error": error })));
    }
    let key = headers["idempotency-key"].to_str().unwrap().to_string();
    b.taken.entry(key.clone()).or_insert((card, amount));
    if b.silent {
        return (StatusCode::BAD_GATEWAY, Json(Value::Null));
    }
    (
        StatusCode::OK,
        Json(
            json!({ "id": format!("pi_{key}"), "status": "succeeded", "amount_received": amount, "currency": "usd", "metadata": { "harbor_payment": form.get("metadata[harbor_payment]") } }),
        ),
    )
}

async fn stripe() -> (Books, String) {
    let books = Books::default();
    let whose = |State(books): State<Books>| async move {
        if books.lock().unwrap().wrong_key {
            (StatusCode::UNAUTHORIZED, Json(json!({ "error": {} })))
        } else {
            (StatusCode::OK, Json(json!({ "id": "acct_1" })))
        }
    };
    let routes = Router::new().route("/account", get(whose)).route("/payment_intents", post(take)).with_state(books.clone());
    let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", at.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(at, routes).await.unwrap() });
    (books, host)
}

/// A club with this many members, charged at the pretend Stripe under a key with this name.
async fn at_stripe(pool: &PgPool, host: &str, name: &str, key: &str, members: usize) -> World {
    let w = club(app(pool.clone()), name, &vec!["good"; members]).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1").bind(w.club).execute(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'stripe', '{card,bank}', $3, $4, 'on')",
    )
    .bind(Uuid::now_v7())
    .bind(w.club)
    .bind(key)
    .bind(json!({ "test_host": host, "test_keys": { "api_key": format!("sk_test_{key}_1") } }))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE billing.payment_method m SET provider = 'stripe' FROM billing.account a WHERE a.id = m.account_id AND a.club_id = $1")
        .bind(w.club)
        .execute(pool)
        .await
        .unwrap();
    w
}

async fn bill(w: &World, run: Uuid) {
    assert!(runs::bill(&common::program(&w.app).await, run, None).await.unwrap());
}

async fn seen(w: &World, run: Uuid) -> Value {
    w.get(&format!("/v1/billing/runs/{run}")).await
}

async fn act(w: &World, run: Uuid, action: &str) -> common::Reply {
    let version = seen(w, run).await["version"].as_i64();
    send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": action }), version).await
}

/// A person lets the run go on, and it does.
async fn goes_on(w: &World, run: Uuid) {
    let r = act(w, run, "resume").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    bill(w, run).await;
}

async fn run_is(w: &World, run: Uuid) -> (String, Option<String>) {
    let r = seen(w, run).await;
    (r["state"].as_str().unwrap().into(), r["failure"].as_str().map(Into::into))
}

/// The payers of refusals that a person has to decide on.
const TO_LOOK_AT: &str = "SELECT f.account_id::text FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1 AND f.kind = 'refused' AND f.next = 'person' AND f.lifted_at IS NULL";

/// Everything that is ever done to somebody who does not pay, and every note of it.
async fn held_against_them(w: &World) -> i64 {
    w.number(
        "SELECT (SELECT count(*) FROM billing.debt_case WHERE club_id = $1) + (SELECT count(*) FROM billing.account WHERE club_id = $1 AND blocked_since IS NOT NULL)
           + (SELECT count(*) FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1 AND f.lifted_at IS NULL)
           + (SELECT count(*) FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND (e.type LIKE 'debt.%' OR e.type LIKE 'account.%' OR e.type = 'payment.declined'))
           + (SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state <> 'paid' AND tried_on IS NOT NULL)",
    )
    .await
}

/// What the list of declined payments says of each, the newest first.
async fn listed(w: &World) -> Vec<(String, String)> {
    let page = w.get("/v1/payments/page?where=status:any:declined").await;
    let says = |p: &Value, what: &str| p[what].as_str().unwrap_or_default().to_string();
    page["rows"].as_array().unwrap().iter().map(|p| (says(p, "standing"), says(p, "in_short"))).collect()
}

/// So many days go by at the club, with the regular work of each.
async fn nights(w: &World, days: usize) {
    // A program from before this has no such table, and is judged by what it does to the payers.
    let known: bool = sqlx::query_scalar("SELECT to_regclass('billing.provider_refusal') IS NOT NULL").fetch_one(&w.pool).await.unwrap();
    for _ in 0..days {
        common::age_bills(&w.pool, w.club, 1).await;
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 1, promised_on = promised_on - 1").execute(&w.pool).await.unwrap();
        sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 1").execute(&w.pool).await.unwrap();
        if known {
            let day = "UPDATE billing.provider_refusal SET began_at = began_at - interval '1 day', ended_at = ended_at - interval '1 day'";
            sqlx::query(day).execute(&w.pool).await.unwrap();
        }
        debts::daily(&common::program(&w.app).await, w.club).await.unwrap();
    }
}

fn paid_by(books: &Books) -> Vec<(String, i64)> {
    let mut all: Vec<(String, i64)> = books.lock().unwrap().taken.values().cloned().collect();
    all.sort();
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_whose_key_is_refused_takes_it_out_on_nobody(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 3).await;
    books.lock().unwrap().wrong_key = true;
    let run = w.started().await;
    bill(&w, run).await;
    nights(&w, 9).await;
    assert_eq!(held_against_them(&w).await, 0);
    assert_eq!(run_is(&w, run).await, ("paused".into(), Some(REFUSED.into())));
    assert_eq!(w.text("SELECT DISTINCT i.state FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1").await, ["invoiced"]);
    let asked = books.lock().unwrap().asked.len();
    assert!(asked <= 3, "nobody was asked for twice: {asked}");

    // Staff cannot charge meanwhile, and are told why.
    let charge = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored" });
    let no = w.ask("POST", "/v1/payments", charge).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(REFUSED)));
    let shown = w.get(&format!("/v1/clubs/{}/billing", w.club)).await;
    let refused = shown["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "stripe").unwrap()["refused"].clone();
    assert_eq!((refused["text"].as_str(), refused["said"].as_str(), &refused["other_clubs"]), (Some(REFUSED), Some("Invalid API Key provided."), &json!([])));
    assert_eq!(seen(&w, run).await["cannot_charge"], REFUSED);
    let alarms = harbor::watch::overdue(&w.app).await.unwrap();
    assert!(alarms.contains(&("charging_refused", 1)), "{alarms:?}");
    assert_eq!(books.lock().unwrap().asked.len(), asked);

    books.lock().unwrap().wrong_key = false;
    goes_on(&w, run).await;
    assert_eq!(run_is(&w, run).await, ("done".into(), None));
    assert_eq!(paid_by(&books).iter().map(|p| p.1).collect::<Vec<_>>(), [PRICE; 3]);
    assert_eq!(paid_by(&books).iter().map(|p| &p.0).collect::<std::collections::HashSet<_>>().len(), 3, "each of them once");
    nights(&w, 9).await;
    assert_eq!((held_against_them(&w).await, w.owes(0).await, paid_by(&books).len()), (0, 0, 3));
    assert!(harbor::watch::overdue(&w.app).await.unwrap().iter().all(|a| a.0 != "charging_refused"));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_the_bank_turns_down_after_the_key_works_is_a_debt_like_any_other(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 1).await;
    books.lock().unwrap().wrong_key = true;
    let run = w.started().await;
    bill(&w, run).await;
    nights(&w, 9).await;
    {
        let mut b = books.lock().unwrap();
        b.wrong_key = false;
        b.says.insert(
            String::new(),
            (402, json!({ "code": "card_declined", "decline_code": "insufficient_funds", "message": "Your card has insufficient funds." })),
        );
    }
    goes_on(&w, run).await;
    let opened: Vec<i64> =
        sqlx::query_scalar("SELECT (platform.today(club_id) - opened_on)::bigint FROM billing.debt_case WHERE club_id = $1 AND state = 'open'")
            .bind(w.club)
            .fetch_all(&w.pool)
            .await
            .unwrap();
    assert_eq!(opened, [0], "it begins on the day the bank said no");
    let said = |standing: &str, why: &str| (standing.to_string(), why.to_string());
    assert_eq!(listed(&w).await, [said("declined", "Not enough money"), said("missed", "Provider refused the club")]);
    assert_eq!(w.owes(0).await, PRICE);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_got_lost_stays_open_when_the_key_is_refused_after_it(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 1).await;
    books.lock().unwrap().silent = true;
    let run = w.started().await;
    bill(&w, run).await;
    assert_eq!((w.last(0).await.1.as_str(), paid_by(&books).len()), ("unknown", 1));
    {
        let mut b = books.lock().unwrap();
        (b.silent, b.wrong_key) = (false, true);
    }
    for _ in 0..3 {
        sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '1 hour'").execute(&w.pool).await.unwrap();
        payments::loose_ends(&common::program(&w.app).await, w.club, None).await.unwrap();
    }
    assert_eq!(w.last(0).await.1, "unknown", "it was taken, whatever is said about the key now");
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 1);
    books.lock().unwrap().wrong_key = false;
    payments::loose_ends(&common::program(&w.app).await, w.club, None).await.unwrap();
    assert_eq!(paid_by(&books).len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_odd_answer_stays_with_its_payer(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 4).await;
    let gone = json!({ "code": "resource_missing", "param": "payment_method", "message": "No such PaymentMethod." });
    books.lock().unwrap().says.insert("tok_good_a1".into(), (400, gone));
    let run = w.started().await;
    bill(&w, run).await;
    assert_eq!(run_is(&w, run).await.0, "done");
    assert_eq!((paid_by(&books).len(), w.last(1).await.1.as_str(), w.owes(1).await), (3, "missed", PRICE));
    assert_eq!(w.text(TO_LOOK_AT).await, [w.accounts[1].to_string()]);
    let checked = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(checked["listed"].as_array().unwrap().len(), 1, "{checked}");

    // It is open and owed, and nothing follows from it until somebody has looked.
    let aside = "SELECT (SELECT count(*) FROM billing.debt_case WHERE club_id = $1) + (SELECT count(*) FROM billing.account WHERE club_id = $1 AND blocked_since IS NOT NULL)
        + (SELECT count(*) FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND e.type LIKE 'debt.%')";
    let told = "SELECT count(*) FROM platform.outbox_event e JOIN billing.payment p ON p.id = e.subject_id WHERE p.club_id = $1 AND e.type = 'payment.still_needs_a_person'";
    nights(&w, 9).await;
    let asked = books.lock().unwrap().asked.len();
    for (days, times) in [(6, 0), (1, 1), (0, 1), (7, 2)] {
        sqlx::query(
            "UPDATE billing.payment_failure SET created_at = created_at - make_interval(days => $1), reminded_at = reminded_at - make_interval(days => $1)",
        )
        .bind(days)
        .execute(&w.pool)
        .await
        .unwrap();
        failures::daily(&common::program(&w.app).await, w.club).await.unwrap();
        assert_eq!(w.number(told).await, times);
        let waits = w.get(&format!("/v1/billing?club_id={}", w.club)).await["waits_long"].as_i64();
        let listed = w.get(&format!("/v1/billing/failures?club_id={}&waits_long=true", w.club)).await;
        assert_eq!((waits, listed.as_array().map(Vec::len)), (Some(i64::from(times > 0)), Some(usize::from(times > 0))));
    }
    assert_eq!((w.number(aside).await, books.lock().unwrap().asked.len()), (0, asked));
    let listed = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
    let it = &listed.as_array().unwrap()[0];
    assert_eq!((it["kind"].as_str(), it["said"].as_str().is_some_and(|s| s.contains("No such PaymentMethod"))), (Some("refused"), true), "{listed}");

    // Tried again by a person, it is charged once.
    books.lock().unwrap().says.clear();
    let decide = format!("/v1/billing/failures/{}", w.last(1).await.0);
    w.done("POST", &decide, json!({ "action": "again", "reason": "The card is there again" })).await;
    assert_eq!((w.owes(1).await, paid_by(&books).len(), w.number(aside).await), (0, 4, 0));
    assert_eq!(w.get(&format!("/v1/billing?club_id={}", w.club)).await["waits_long"], 0);
    let twice = w.ask("POST", &decide, json!({ "action": "again", "reason": "Pressed twice" })).await;
    assert_eq!((twice.status, paid_by(&books).len()), (StatusCode::CONFLICT, 4));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_who_is_asked_for_a_card_owes_like_any_other_from_that_day(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 2).await;
    books.lock().unwrap().says.insert("tok_good_a1".into(), (400, json!({ "code": "from_next_year", "message": "Something new." })));
    w.billed().await;
    nights(&w, 9).await;
    let debts = "SELECT count(*) FROM billing.debt_case WHERE club_id = $1 AND state = 'open' AND opened_on = platform.today(club_id)";
    assert_eq!(w.number(debts).await, 0);
    let asked = books.lock().unwrap().asked.len();
    let decide = format!("/v1/billing/failures/{}", w.last(1).await.0);
    w.done("POST", &decide, json!({ "action": "ask_for_card", "reason": "The card is gone" })).await;
    assert_eq!((w.number(debts).await, w.owes(1).await, w.text(TO_LOOK_AT).await.len()), (1, PRICE, 0));
    nights(&w, 9).await;
    assert_eq!(books.lock().unwrap().asked.len(), asked, "the card that is gone is not asked again");
    let steps = "SELECT count(*) FROM billing.debt_step_done d JOIN billing.debt_case c ON c.id = d.case_id WHERE c.club_id = $1";
    assert!(w.number(steps).await > 0);
    w.sound().await;
}

/// Eight are charged at once. The fifth answer alike pauses the run, so after the first eight at most four more are asked.
const BEFORE_IT_PAUSES: std::ops::RangeInclusive<usize> = 5..=12;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn several_odd_answers_alike_lie_with_the_club(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 40).await;
    books.lock().unwrap().says.insert(String::new(), (400, json!({ "code": "from_next_year", "message": "Something new." })));
    let run = w.started().await;
    bill(&w, run).await;
    let first = books.lock().unwrap().asked.len();
    assert!(BEFORE_IT_PAUSES.contains(&first), "it stopped after a few: {first}");
    let said = listed(&w).await;
    assert!(!said.is_empty() && said.iter().all(|(_, why)| why == "Provider refused the club"), "{said:?}");
    nights(&w, 9).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), held_against_them(&w).await), ("paused", 0));
    assert_eq!(
        w.number("SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.state = 'declined'").await,
        0
    );
    books.lock().unwrap().says.clear();
    goes_on(&w, run).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), paid_by(&books).len(), held_against_them(&w).await), ("done", 40, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_ends_when_the_same_payers_are_turned_down_alike_again(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 6).await;
    books.lock().unwrap().says.insert(String::new(), (400, json!({ "code": "from_next_year" })));
    let run = w.started().await;
    bill(&w, run).await;
    assert_eq!(run_is(&w, run).await.0, "paused");
    for _ in 0..3 {
        if run_is(&w, run).await.0 == "paused" {
            goes_on(&w, run).await;
        }
    }
    assert_eq!(run_is(&w, run).await.0, "done");
    assert_eq!((w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1").await, w.text(TO_LOOK_AT).await.len()), (0, 6));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_that_clubs_share_stops_them_all_and_nobody_else(pool: PgPool) {
    let (books, host) = stripe().await;
    let (other_books, other_host) = stripe().await;
    let a = at_stripe(&pool, &host, "a", "shared", 1).await;
    let b = at_stripe(&pool, &host, "b", "shared", 1).await;
    let c = at_stripe(&pool, &other_host, "c", "another", 1).await;
    books.lock().unwrap().wrong_key = true;
    let (of_a, of_b, of_c) = (a.started().await, b.started().await, c.started().await);
    bill(&a, of_a).await;
    assert_eq!((run_is(&a, of_a).await.0.as_str(), run_is(&b, of_b).await), ("paused", ("paused".into(), Some(REFUSED.into()))));
    bill(&b, of_b).await;
    bill(&c, of_c).await;
    let asked = books.lock().unwrap().asked.len();
    assert_eq!((asked, run_is(&c, of_c).await.0.as_str(), paid_by(&other_books).len()), (1, "done", 1));

    // Whoever sees one club is not told of the other.
    let only_a = common::Browser::staff(&a.app, "grace@example.com", &[("Finance", Some(vec![a.club]))]).await;
    let shown = format!("/v1/clubs/{}/billing", a.club);
    let others = |all: Value| all["providers"].as_array().unwrap().iter().find_map(|p| p["refused"].get("other_clubs").cloned()).unwrap();
    assert_eq!((others(only_a.get(&shown).await.body), others(a.get(&shown).await)), (json!([]), json!(["Tidewater b"])));
    books.lock().unwrap().wrong_key = false;
    let again = format!("/v1/clubs/{}/billing/works-again", a.club);
    assert_eq!(only_a.post(&again, json!({})).await.status, StatusCode::OK);
    assert_eq!(only_a.post(&again, json!({})).await.status, StatusCode::CONFLICT, "there is nothing left to say");
    let waits = "SELECT o.club_id::text FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id WHERE r.ended_at IS NULL AND $1::uuid IS NOT NULL";
    assert_eq!(a.text(waits).await, [b.club.to_string()], "the other club decides for itself");
    goes_on(&a, of_a).await;
    goes_on(&b, of_b).await;
    assert_eq!(paid_by(&books).len(), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn all_runs_of_a_key_go_on_in_one_step_except_one_that_waits_for_something_else(pool: PgPool) {
    let (books, host) = stripe().await;
    let a = at_stripe(&pool, &host, "a", "shared", 2).await;
    let b = at_stripe(&pool, &host, "b", "shared", 3).await;
    let c = at_stripe(&pool, &host, "c", "shared", 1).await;
    let (of_a, of_b, of_c) = (a.started().await, b.started().await, c.started().await);
    assert_eq!(act(&c, of_c, "pause").await.status, StatusCode::OK);
    books.lock().unwrap().wrong_key = true;
    bill(&a, of_a).await;
    let again = format!("/v1/clubs/{}/billing/works-again", a.club);
    let only_a = common::Browser::staff(&a.app, "grace@example.com", &[("Finance", Some(vec![a.club]))]).await;
    let few = only_a.get(&again).await.body;
    assert_eq!((few["runs"].as_array().unwrap().len(), &few["clubs"], &few["payers"]), (1, &json!(1), &json!(2)), "{few}");
    let no = only_a.post(&again, json!({ "runs": [of_a, of_b] })).await;
    assert_eq!((no.status, run_is(&a, of_a).await.0.as_str()), (StatusCode::CONFLICT, "paused"), "nothing of it was done");

    let all = a.get(&again).await;
    let ids: Vec<&str> = all["runs"].as_array().unwrap().iter().map(|r| r["run_id"].as_str().unwrap()).collect();
    assert_eq!(ids, [of_a.to_string(), of_b.to_string()]);
    assert_eq!((&all["clubs"], &all["payers"], &all["sums"]), (&json!(2), &json!(5), &json!([{ "currency": "USD", "amount_minor": 5 * PRICE }])), "{all}");
    let no = a.ask("POST", &again, json!({ "runs": [of_a, of_c] })).await;
    assert_eq!((no.status, run_is(&a, of_a).await.0.as_str()), (StatusCode::CONFLICT, "paused"));

    books.lock().unwrap().wrong_key = false;
    a.done("POST", &again, json!({ "runs": ids })).await;
    for (w, run) in [(&a, of_a), (&b, of_b)] {
        bill(w, run).await;
        assert_eq!(run_is(w, run).await, ("done".into(), None));
    }
    assert_eq!((run_is(&c, of_c).await.0.as_str(), paid_by(&books).len()), ("paused", 5));
    let written: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT subject_id, count(*) OVER (PARTITION BY after ->> 'part_of') FROM platform.audit_log WHERE action = 'billing_run.resumed' ORDER BY subject_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut runs = vec![(of_a, 2), (of_b, 2)];
    runs.sort();
    assert_eq!(written, runs, "each run by itself, and as parts of one step");
    goes_on(&c, of_c).await;
    assert_eq!((run_is(&c, of_c).await.0.as_str(), paid_by(&books).len()), ("done", 6));
    for w in [&a, &b, &c] {
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_try_that_the_provider_never_looked_at_uses_up_no_step(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 1).await;
    books.lock().unwrap().says.insert(String::new(), (402, json!({ "code": "card_declined", "decline_code": "insufficient_funds" })));
    w.billed().await;
    nights(&w, 2).await;
    let steps = "SELECT count(*) FROM billing.debt_step_done d JOIN billing.debt_case c ON c.id = d.case_id WHERE c.club_id = $1";
    let messages =
        "SELECT count(*) FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND e.type = 'debt.message_due'";
    let before = (w.number(steps).await, w.number(messages).await);
    {
        let mut b = books.lock().unwrap();
        b.says.clear();
        b.wrong_key = true;
    }
    // Two tries, a message and the block would have been due in this time.
    nights(&w, 20).await;
    assert_eq!((w.number(steps).await, w.number(messages).await), before);
    assert_eq!(w.number("SELECT count(*) FROM billing.account WHERE club_id = $1 AND blocked_since IS NOT NULL").await, 0);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'missed' AND tried_on IS NOT NULL").await, 0);
    books.lock().unwrap().wrong_key = false;
    w.done("POST", &format!("/v1/clubs/{}/billing/works-again", w.club), json!({})).await;
    debts::daily(&common::program(&w.app).await, w.club).await.unwrap();
    assert_eq!((paid_by(&books).len(), w.owes(0).await, w.number(messages).await), (1, 0, before.1), "the step that was due comes first");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_way_to_pay_that_is_not_switched_on_holds_up_nobody_else(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 40).await;
    let off = json!({ "code": "payment_method_unactivated", "message": "This is not switched on." });
    books.lock().unwrap().says.insert("tok_good_a0".into(), (400, off));
    let run = w.started().await;
    bill(&w, run).await;
    assert_eq!((run_is(&w, run).await, paid_by(&books).len()), (("done".into(), None), 39), "nobody had to press anything");
    assert_eq!((w.text(TO_LOOK_AT).await, w.owes(0).await), (vec![w.accounts[0].to_string()], PRICE));
    let listed = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
    assert_eq!((listed[0]["kind"].as_str(), listed[0]["code"].as_str()), (Some("refused"), Some("kind_off")), "{listed}");
    assert_eq!(w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1").await, 0);
    assert_eq!(
        w.number("SELECT count(*) FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id WHERE o.club_id = $1").await,
        0
    );
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_pauses_when_its_first_payers_all_have_a_way_to_pay_that_is_not_switched_on(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 40).await;
    books.lock().unwrap().says.insert(String::new(), (400, json!({ "code": "payment_method_unactivated", "message": "This is not switched on." })));
    let run = w.started().await;
    bill(&w, run).await;
    let asked = books.lock().unwrap().asked.len();
    assert!(BEFORE_IT_PAUSES.contains(&asked), "it stopped after a few: {asked}");
    assert_eq!((run_is(&w, run).await.0.as_str(), held_against_them(&w).await, w.text(TO_LOOK_AT).await.len()), ("paused", 0, 0));
    books.lock().unwrap().says.clear();
    goes_on(&w, run).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), paid_by(&books).len(), held_against_them(&w).await), ("done", 40, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn saying_that_it_works_again_waits_for_an_answer_that_comes_in(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 1).await;
    books.lock().unwrap().says.insert(String::new(), (402, json!({ "code": "card_declined", "decline_code": "insufficient_funds" })));
    w.billed().await;
    nights(&w, 2).await;
    books.lock().unwrap().wrong_key = true;
    nights(&w, 9).await;
    let opened = "SELECT platform.today(club_id) - opened_on FROM billing.debt_case WHERE club_id = $1 AND state = 'open'";
    let before: i32 = sqlx::query_scalar(opened).bind(w.club).fetch_one(&pool).await.unwrap();

    // An answer of the provider holds the payer first, and then writes down the debt.
    let mut answer = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *answer).await.unwrap();
    let again = format!("/v1/clubs/{}/billing/works-again", w.club);
    let (said, free) = tokio::join!(w.ask("POST", &again, json!({})), async {
        let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')";
        while !sqlx::query_scalar::<_, bool>(waits).fetch_one(&pool).await.unwrap() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let free =
            sqlx::query("SELECT 1 FROM billing.debt_case WHERE account_id = $1 FOR UPDATE NOWAIT").bind(w.accounts[0]).execute(&mut *answer).await.is_ok();
        answer.rollback().await.unwrap();
        free
    });
    assert!(free, "whoever waits for the payer does not hold the debt yet");
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    let after: i32 = sqlx::query_scalar(opened).bind(w.club).fetch_one(&pool).await.unwrap();
    assert!(after < before, "the days it was refused are taken off: {before}, {after}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_whose_charge_the_club_is_refused_for_is_asked_last(pool: PgPool) {
    let (books, host) = stripe().await;
    // Many more than are asked at once, so that whoever is asked first would stop most of them.
    let w = at_stripe(&pool, &host, "a", "one", 40).await;
    let held = json!({ "code": "action_blocked", "message": "This waits for a review of the account." });
    books.lock().unwrap().says.insert("tok_good_a0".into(), (400, held));
    let run = w.started().await;
    bill(&w, run).await;
    assert_eq!(run_is(&w, run).await.0, "paused");
    books.lock().unwrap().slow = true;
    goes_on(&w, run).await;
    let (state, why) = run_is(&w, run).await;
    assert_eq!((state.as_str(), paid_by(&books).len(), held_against_them(&w).await), ("paused", 39, 0), "everybody else was charged");
    assert_eq!(books.lock().unwrap().paid_by_then.last(), Some(&39), "the one it refuses is asked for when the last of the others has paid");
    assert!(why.unwrap().contains("Nobody else was charged"));
    assert_eq!(seen(&w, run).await["cannot_charge"], SHORT);
    // While somebody may still turn out to be charged, nobody is told that nobody was.
    let were: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT p.id, p.state FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = $1 ORDER BY p.id")
            .bind(run)
            .fetch_all(&pool)
            .await
            .unwrap();
    let are = async |all: Vec<(Uuid, String)>| {
        let mut tx = pool.begin().await.unwrap();
        sqlx::raw_sql("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
        for (id, state) in all {
            sqlx::query("UPDATE billing.payment SET state = $2, taken_minor = CASE WHEN $2 = 'paid' THEN amount_minor END WHERE id = $1")
                .bind(id)
                .bind(state)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
    };
    for (state, says) in [("unknown", SHORT), ("pending", SHORT), ("declined", REFUSED), ("missed", REFUSED)] {
        let first = |n: usize| if n == 0 { state } else { "missed" };
        are(were.iter().enumerate().map(|(n, p)| (p.0, first(n).to_owned())).collect()).await;
        assert_eq!(seen(&w, run).await["cannot_charge"], says, "{state}");
    }
    are(were).await;
    books.lock().unwrap().says.clear();
    goes_on(&w, run).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), paid_by(&books).len()), ("done", 40));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_does_not_begin_without_a_provider_that_works(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 2).await;
    let run = w.looked(false).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    let no = act(&w, run, "start").await;
    assert_eq!(
        (no.status, no.body["detail"].as_str()),
        (StatusCode::CONFLICT, Some("This club has no payment provider that is switched on. Nobody was charged."))
    );
    sqlx::query("UPDATE billing.provider_account SET state = 'on' WHERE provider = 'stripe'").execute(&w.pool).await.unwrap();

    // The refusal is known from a payment that staff asked for.
    books.lock().unwrap().wrong_key = true;
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 500 }] })).await;
    let asked = w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 500, "how": "stored" })).await;
    assert_eq!(asked["state"], "missed");
    assert_eq!(held_against_them(&w).await, 0);
    let no = act(&w, run, "start").await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(REFUSED)));
    // A key never says that it works again.
    let key = common::with_key(&w.app, billing_help::EVERYTHING).await;
    assert_eq!(send(&key, "POST", &format!("/v1/clubs/{}/billing/works-again", w.club), json!({}), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(seen(&w, run).await["state"], "ready");
}
