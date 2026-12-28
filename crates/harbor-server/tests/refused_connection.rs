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
use harbor::billing::provider::{About, Ask, Notice, Outcome, What};
use harbor::billing::{debts, failures, payments, runs};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const REFUSED: &str = "The payment provider does not accept this club's key. Nobody was charged.";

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
    books.lock().unwrap().says.insert("tok_good_a1".into(), (400, json!({ "code": "from_next_year", "message": "Something new." })));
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
    assert_eq!((it["kind"].as_str(), it["said"].as_str().is_some_and(|s| s.contains("Something new"))), (Some("refused"), true), "{listed}");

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

/// The answer about a stored card that is not there.
fn gone() -> (u16, Value) {
    (400, json!({ "code": "resource_missing", "param": "payment_method", "message": "No such PaymentMethod." }))
}

async fn night(w: &World) {
    debts::daily(&common::program(&w.app).await, w.club).await.unwrap();
}

/// Debts, and refusals that wait for a person.
async fn debts_and_waits(w: &World) -> (i64, usize) {
    (w.number("SELECT count(*) FROM billing.debt_case WHERE club_id = $1").await, w.text(TO_LOOK_AT).await.len())
}

/// Staff charge a member for something small.
async fn charged(w: &World, n: usize) {
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": 500 }] })).await;
    let asked = w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": 500, "how": "stored" })).await;
    assert_eq!(asked["state"], "paid", "{asked}");
}

async fn again(w: &World, n: usize) {
    w.done("POST", &format!("/v1/billing/failures/{}", w.last(n).await.0), json!({ "action": "again", "reason": "The account is right now" })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_card_that_is_gone_among_many_is_asked_for_again_without_a_person(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 40).await;
    books.lock().unwrap().says.insert("tok_good_a0".into(), gone());
    let run = w.started().await;
    bill(&w, run).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), paid_by(&books).len(), debts_and_waits(&w).await), ("done", 39, (0, 1)));
    let listed = w.get(&format!("/v1/billing/failures?club_id={}&held=true", w.club)).await;
    assert_eq!(listed[0]["code"], "card_unknown", "{listed}");

    let asked = books.lock().unwrap().asked.len();
    night(&w).await;
    assert_eq!(debts_and_waits(&w).await, (1, 0));
    let whose = "SELECT account_id::text FROM billing.debt_case WHERE club_id = $1 AND state = 'open' AND opened_on = platform.today(club_id)";
    assert_eq!((w.text(whose).await, w.owes(0).await), (vec![w.accounts[0].to_string()], PRICE));
    let written = "SELECT a.actor ->> 'kind' FROM platform.audit_log a JOIN billing.payment p ON p.id = a.subject_id WHERE p.club_id = $1 AND a.action = 'payment_failure.card_gone'";
    assert_eq!(w.text(written).await, ["harbor"]);

    nights(&w, 9).await;
    let told = "SELECT DISTINCT e.data ->> 'cause' FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND e.type = 'debt.message_due'";
    assert_eq!(w.text(told).await, ["wrong_details"], "the message asks for another card");
    let paid = paid_by(&books).len();
    assert_eq!((books.lock().unwrap().asked.len(), paid), (asked, 39), "the card that is gone is never asked again");
    assert_eq!(w.text(written).await.len(), 1);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cards_that_are_all_gone_lie_with_the_club_and_wait_for_a_person(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 12).await;
    books.lock().unwrap().says.insert(String::new(), gone());
    let run = w.started().await;
    bill(&w, run).await;
    nights(&w, 3).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), held_against_them(&w).await), ("paused", 0));
    for _ in 0..4 {
        if run_is(&w, run).await.0 == "paused" {
            goes_on(&w, run).await;
        }
    }
    assert_eq!((run_is(&w, run).await.0.as_str(), debts_and_waits(&w).await), ("done", (0, 12)));

    // One of them is taken after that, as a card would be that was never asked for in the run. The others still wait.
    {
        let mut b = books.lock().unwrap();
        b.says.clear();
        (1..12).for_each(|n| drop(b.says.insert(format!("tok_good_a{n}"), gone())));
    }
    sqlx::query("DELETE FROM billing.payment_failure WHERE account_id = $1").bind(w.accounts[0]).execute(&pool).await.unwrap();
    charged(&w, 0).await;
    nights(&w, 3).await;
    assert_eq!(debts_and_waits(&w).await.1, 11);
    let theirs = "SELECT count(*) FROM billing.debt_case d JOIN billing.payment_failure f ON f.account_id = d.account_id WHERE d.club_id = $1";
    assert_eq!(w.number(theirs).await, 0, "nobody owes for what may lie with the club");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cards_that_are_gone_are_one_entry_and_a_person_asks_for_all_of_them(pool: PgPool) {
    let (books, host) = stripe().await;
    // More than one step takes.
    let (w, other) = (at_stripe(&pool, &host, "a", "one", 104).await, at_stripe(&pool, &host, "b", "two", 2).await);
    books.lock().unwrap().says.insert(String::new(), gone());
    other.billed().await;
    let run = w.started().await;
    bill(&w, run).await;
    let entry = async || w.get(&format!("/v1/billing/gone-cards?club_id={}", w.club)).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), entry().await), ("paused", json!([])), "nobody can say it before the run is over");
    for _ in 0..30 {
        if run_is(&w, run).await.0 == "paused" {
            goes_on(&w, run).await;
        }
    }
    let one = entry().await;
    assert_eq!((run_is(&w, run).await.0.as_str(), one.as_array().unwrap().len(), &one[0]["cards"]), ("done", 1, &json!(104)), "{one}");
    assert_eq!(one[0]["sums"], json!([{ "currency": "USD", "amount_minor": 104 * PRICE }]));
    let listed = async |which: bool| w.get(&format!("/v1/billing/failures?club_id={}&held=true&gone_cards={which}", w.club)).await.as_array().unwrap().len();
    assert_eq!((listed(true).await, listed(false).await), (104, 0));

    let path = format!("/v1/clubs/{}/billing/gone-cards", w.club);
    let body = |until: &Value| json!({ "reason": "The provider lost them", "until": until });
    let key = common::with_key(&w.app, billing_help::EVERYTHING).await;
    assert_eq!(send(&key, "POST", &path, body(&one[0]["until"]), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(send(&key, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN, "also with nothing in its request");
    let reads = common::with_person(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&reads, "POST", &path, body(&one[0]["until"]), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(debts_and_waits(&w).await, (0, 104));

    let charged = books.lock().unwrap().asked.len();
    // Whoever came after the list was read is not part of it.
    sqlx::query("UPDATE billing.payment_failure SET created_at = created_at + interval '1 day' WHERE account_id = $1")
        .bind(w.accounts[103])
        .execute(&pool)
        .await
        .unwrap();
    let first = w.done("POST", &path, body(&one[0]["until"])).await;
    assert_eq!((&first["asked"], &first["left"]), (&json!(100), &json!(3)), "{first}");
    let (a, b) = tokio::join!(w.ask("POST", &path, body(&one[0]["until"])), w.ask("POST", &path, body(&one[0]["until"])));
    let mut both = [a.status.as_u16(), b.status.as_u16()];
    both.sort();
    assert!(both == [200, 409] || both == [200, 200], "{both:?}");
    assert_eq!(debts_and_waits(&w).await, (103, 1));
    assert_eq!(debts_and_waits(&other).await, (0, 2), "another club is not touched");
    let written = "SELECT count(*) FROM platform.audit_log a JOIN billing.payment p ON p.id = a.subject_id WHERE p.club_id = $1 AND a.action = 'payment_failure.decided' AND a.after ->> 'part_of' IS NOT NULL";
    assert_eq!(w.number(written).await, 103, "each of them once");
    assert_eq!(books.lock().unwrap().asked.len(), charged, "nobody is charged for it");
    w.sound().await;
}

/// The one press: a person says of the run that the cards are gone, and it goes on.
async fn are_gone(w: &World, run: Uuid) -> common::Reply {
    let r = seen(w, run).await;
    let body =
        json!({ "action": "resume", "gone_cards": { "provider_account_id": r["gone_cards"][0]["provider_account_id"], "reason": "The provider lost them" } });
    send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), body, r["version"].as_i64()).await
}

/// Everybody's card is gone but those of the first so many.
fn all_gone_but(books: &Books, name: &str, first: usize, members: usize) {
    let mut b = books.lock().unwrap();
    (first..members).for_each(|n| drop(b.says.insert(format!("tok_good_{name}{n}"), gone())));
}

/// A run that was paused by cards that are gone, after the one card that is good was taken.
async fn paused_at_gone(w: &World, books: &Books, name: &str, members: usize) -> Uuid {
    all_gone_but(books, name, 0, members);
    let run = w.started().await;
    let first = "SELECT m.token_ref FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id JOIN billing.payment_method m ON m.account_id = i.account_id WHERE r.club_id = $1 ORDER BY i.group_no LIMIT 1";
    let back = w.text(first).await;
    books.lock().unwrap().says.remove(&back[0]);
    bill(w, run).await;
    assert_eq!((run_is(w, run).await.0.as_str(), paid_by(books).len()), ("paused", 1));
    run
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_goes_past_a_thousand_cards_that_a_person_said_are_gone(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 1_001).await;
    let run = paused_at_gone(&w, &books, "a", 1_001).await;
    let before = seen(&w, run).await["gone_cards"].clone();
    assert_eq!(
        (before.as_array().unwrap().len(), &before[0]["takes_others"], &before[0]["passes"], &before[0]["said_by"]),
        (1, &json!(true), &json!(false), &Value::Null)
    );

    let version = seen(&w, run).await["version"].as_i64();
    let body = json!({ "action": "resume", "gone_cards": { "provider_account_id": before[0]["provider_account_id"], "reason": "The provider lost them" } });
    let path = format!("/v1/billing/runs/{run}");
    let key = common::with_key(&w.app, billing_help::EVERYTHING).await;
    assert_eq!(send(&key, "POST", &path, body.clone(), version).await.status, StatusCode::FORBIDDEN);
    let bills = common::with_person(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&bills, "POST", &path, body.clone(), version).await.status, StatusCode::FORBIDDEN, "it needs the right to give money back too");
    let mut empty = body.clone();
    empty["gone_cards"]["reason"] = json!("  ");
    assert_eq!(send(&w.desk, "POST", &path, empty, version).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(w.number("SELECT count(*) FROM billing.run_gone g JOIN billing.run r ON r.id = g.run_id WHERE r.club_id = $1").await, 0);

    let r = are_gone(&w, run).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    bill(&w, run).await;
    assert_eq!((run_is(&w, run).await.0.as_str(), paid_by(&books).len(), debts_and_waits(&w).await), ("done", 1, (0, 1_000)), "one press");
    assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND (e.type LIKE 'debt.%' OR e.type = 'payment.declined')").await, 0);
    let written = "SELECT a.after ->> 'reason' FROM platform.audit_log a JOIN billing.run r ON r.id = a.subject_id WHERE r.club_id = $1 AND a.action = 'billing_run.cards_gone' AND a.actor ->> 'name' IS NOT NULL";
    assert_eq!(w.text(written).await, ["The provider lost them"]);
    let after = seen(&w, run).await["gone_cards"][0].clone();
    assert!(after["said_by"].is_string() && after["cards"] == 1_000, "{after}");
    nights(&w, 3).await;
    assert_eq!(debts_and_waits(&w).await, (0, 1_000), "each of them still waits for a decision");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_account_that_takes_no_old_card_pauses_the_run_whatever_was_said(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 14).await;
    all_gone_but(&books, "a", 0, 14);
    let run = w.started().await;
    bill(&w, run).await;
    let asked = books.lock().unwrap().asked.len();
    assert_eq!(are_gone(&w, run).await.status, StatusCode::OK);
    bill(&w, run).await;
    let now = seen(&w, run).await;
    assert_eq!(
        (&now["state"], &now["gone_cards"][0]["takes_others"], &now["gone_cards"][0]["passes"]),
        (&json!("paused"), &json!(false), &json!(false)),
        "{now}"
    );
    let again = books.lock().unwrap().asked.len() - asked;
    assert!(again < 14, "{again} were asked for before it paused");
    assert_eq!(debts_and_waits(&w).await.0, 0);

    // A card that was stored since may be the first in another account.
    let spare = w.accounts[13];
    let sql = "INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, method_id, how, amount_minor, taken_minor, currency, state, cause, actor)
       SELECT gen_random_uuid(), a.club_id, a.id, o.id, m.id, 'card', 100, 100, 'USD', 'paid', 'staff', '{}' FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id
         JOIN billing.provider_account o ON o.club_id = a.club_id AND o.state = 'on' WHERE a.id = $1";
    sqlx::query("UPDATE billing.payment_method SET created_at = now() WHERE account_id = $1").bind(spare).execute(&pool).await.unwrap();
    sqlx::query(sql).bind(spare).execute(&pool).await.unwrap();
    assert_eq!(seen(&w, run).await["gone_cards"][0]["passes"], json!(false));
    sqlx::query("UPDATE billing.payment_method SET created_at = now() - interval '1 year' WHERE account_id = $1").bind(spare).execute(&pool).await.unwrap();
    assert_eq!(seen(&w, run).await["gone_cards"][0]["passes"], json!(true), "one from before the run shows that the account is the right one");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_said_ends_when_the_account_is_changed_and_covers_no_other_trouble(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 60).await;
    let run = paused_at_gone(&w, &books, "a", 60).await;
    let passes = async || seen(&w, run).await["gone_cards"][0]["passes"].clone();
    // Everybody after it meets something else, which is no card that is gone.
    let other = (400, json!({ "code": "parameter_invalid", "message": "Something else." }));
    let left = "SELECT m.token_ref FROM billing.run_item i JOIN billing.payment_method m ON m.account_id = i.account_id JOIN billing.account a ON a.id = i.account_id WHERE a.club_id = $1 AND i.state IN ('new', 'invoiced')";
    let left = w.text(left).await;
    assert!(left.len() > 10, "{} are left", left.len());
    left.iter().for_each(|card| drop(books.lock().unwrap().says.insert(card.clone(), other.clone())));
    assert_eq!(are_gone(&w, run).await.status, StatusCode::OK);
    assert_eq!(passes().await, json!(true));
    bill(&w, run).await;
    assert_eq!(run_is(&w, run).await.0, "paused", "other trouble pauses it as before");
    assert_eq!(passes().await, json!(true));

    left.iter().for_each(|card| drop(books.lock().unwrap().says.insert(card.clone(), gone())));
    sqlx::query("UPDATE billing.provider_account SET version = version + 1, updated_at = now() WHERE club_id = $1 AND state = 'on'")
        .bind(w.club)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(passes().await, json!(false));
    goes_on(&w, run).await;
    assert_eq!(run_is(&w, run).await.0, "paused", "it was said about the account as it was");
    assert_eq!(debts_and_waits(&w).await.0, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_that_is_gone_waits_until_an_older_card_was_taken_after_it(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 2).await;
    books.lock().unwrap().says.insert("tok_good_a1".into(), gone());
    w.billed().await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '1 minute' WHERE state = 'paid'").execute(&pool).await.unwrap();
    nights(&w, 9).await;
    assert_eq!(debts_and_waits(&w).await, (0, 1), "nothing was taken since");

    let stored = "UPDATE billing.payment_method SET created_at = now() - make_interval(hours => $2) WHERE account_id = $1";
    sqlx::query(stored).bind(w.accounts[0]).bind(0).execute(&pool).await.unwrap();
    charged(&w, 0).await;
    night(&w).await;
    assert_eq!(debts_and_waits(&w).await, (0, 1), "a card that was stored after it may be the first in another account");

    sqlx::query(stored).bind(w.accounts[0]).bind(1).execute(&pool).await.unwrap();
    let asked = books.lock().unwrap().asked.len();
    night(&w).await;
    assert_eq!((debts_and_waits(&w).await, books.lock().unwrap().asked.len()), ((1, 0), asked));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cards_that_were_gone_while_the_account_was_wrong_are_not_given_up(pool: PgPool) {
    let (books, host) = stripe().await;
    // Too few to pause the run.
    let w = at_stripe(&pool, &host, "a", "one", 3).await;
    books.lock().unwrap().says.insert(String::new(), gone());
    w.billed().await;
    nights(&w, 1).await;
    assert_eq!(debts_and_waits(&w).await, (0, 3));
    books.lock().unwrap().says.clear();
    again(&w, 0).await;
    nights(&w, 3).await;
    assert_eq!((debts_and_waits(&w).await, paid_by(&books).len()), ((0, 2), 1));
    assert_eq!(
        w.number("SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.finished IS NOT NULL")
            .await,
        0
    );
    again(&w, 1).await;
    again(&w, 2).await;
    nights(&w, 3).await;
    assert_eq!((debts_and_waits(&w).await, paid_by(&books).iter().map(|p| p.1).collect::<Vec<_>>()), ((0, 0), vec![PRICE; 3]), "each of them once");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_is_not_given_up_when_the_account_was_changed_since(pool: PgPool) {
    let (books, host) = stripe().await;
    let w = at_stripe(&pool, &host, "a", "one", 2).await;
    books.lock().unwrap().says.insert("tok_good_a1".into(), gone());
    w.billed().await;
    let was: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT updated_at FROM billing.provider_account WHERE club_id = $1 AND state = 'on'").bind(w.club).fetch_one(&pool).await.unwrap();
    let saved = "UPDATE billing.provider_account SET updated_at = coalesce($2, now()) WHERE club_id = $1 AND state = 'on'";
    sqlx::query(saved).bind(w.club).bind(None::<chrono::DateTime<chrono::Utc>>).execute(&pool).await.unwrap();
    charged(&w, 0).await;
    night(&w).await;
    assert_eq!(debts_and_waits(&w).await, (0, 1));
    sqlx::query(saved).bind(w.club).bind(Some(was)).execute(&pool).await.unwrap();
    night(&w).await;
    assert_eq!(debts_and_waits(&w).await, (1, 0));
}

/// Two payers, the second of whom the provider refused without asking the bank. Gives the refused charge and its bill.
async fn one_refused(pool: &PgPool) -> (Books, World, Uuid, Uuid) {
    let (books, host) = stripe().await;
    let w = at_stripe(pool, &host, "a", "one", 2).await;
    books.lock().unwrap().says.insert("tok_good_a1".into(), (400, json!({ "code": "from_next_year", "message": "Something new." })));
    w.billed().await;
    books.lock().unwrap().says.clear();
    let refused = w.last(1).await.0;
    let bill = sqlx::query_scalar("SELECT invoice_id FROM billing.payment WHERE id = $1").bind(refused).fetch_one(pool).await.unwrap();
    assert_eq!(debts_and_waits(&w).await, (0, 1));
    (books, w, refused, bill)
}

async fn pays(w: &World, amount: i64, more: Value) -> Value {
    let mut body = json!({ "account_id": w.accounts[1], "amount_minor": amount, "how": "stored" });
    more.as_object().unwrap().iter().for_each(|(k, v)| body[k] = v.clone());
    w.done("POST", "/v1/payments", body).await
}

async fn asks_for_another(w: &World, refused: Uuid) -> common::Reply {
    w.ask("POST", &format!("/v1/billing/failures/{refused}"), json!({ "action": "ask_for_card", "reason": "Asked for" })).await
}

/// How a question ended, and whether Harbor ended it.
async fn ended(pool: &PgPool, refused: Uuid) -> Option<(String, bool)> {
    sqlx::query_as("SELECT lifted_why, lifted_by ->> 'kind' = 'harbor' FROM billing.payment_failure WHERE payment_id = $1 AND lifted_at IS NOT NULL")
        .bind(refused)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_same_card_that_pays_afterwards_ends_the_question(pool: PgPool) {
    let (books, w, refused, invoice) = one_refused(&pool).await;
    assert_eq!(pays(&w, 500, json!({ "invoice_id": invoice })).await["state"], "paid");
    assert_eq!((ended(&pool, refused).await, debts_and_waits(&w).await), (None, (0, 1)), "it paid only a part");
    let no = asks_for_another(&w, refused).await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    let said = no.body["detail"].as_str().unwrap();
    assert!(said.starts_with("Paid with the same card on ") && said.contains("5.00 USD. The card works"), "{said}");

    let by = pays(&w, PRICE - 500, json!({ "invoice_id": invoice })).await;
    let (why, harbor) = ended(&pool, refused).await.unwrap();
    assert!(harbor && why.starts_with("Paid with the same card on ") && why.ends_with("124.00 USD."), "{why}");
    let written = "SELECT a.after ->> 'with_id' FROM platform.audit_log a JOIN billing.payment p ON p.id = a.subject_id WHERE p.club_id = $1 AND a.action = 'payment_failure.paid_since' AND a.actor ->> 'kind' = 'harbor'";
    assert_eq!(w.text(written).await, [by["id"].as_str().unwrap()]);
    assert_eq!(asks_for_another(&w, refused).await.status, StatusCode::CONFLICT);
    let held = "SELECT billing.cannot_charge(id, NULL, 'run') FROM billing.account WHERE club_id = $1 AND billing.cannot_charge(id, NULL, 'run') IS NOT NULL";
    assert_eq!((w.text(held).await, w.owes(1).await), (vec![], 0), "Harbor charges the card by itself again");

    // Without a bill, as much is enough.
    books.lock().unwrap().says.insert("tok_good_a1".into(), (400, json!({ "code": "from_next_year", "message": "Something new." })));
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[1], "lines": [{ "description": "Locker", "amount_minor": 2_500 }] })).await;
    assert_eq!(pays(&w, 2_500, json!({})).await["state"], "missed");
    let second = w.last(1).await.0;
    books.lock().unwrap().says.clear();
    pays(&w, 2_500, json!({})).await;
    assert!(ended(&pool, second).await.is_some_and(|(why, _)| why.ends_with("25.00 USD.")));
    assert_eq!(debts_and_waits(&w).await, (0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_paid_another_way_holds_up_nothing_but_the_card(pool: PgPool) {
    let (books, w, refused, invoice) = one_refused(&pool).await;
    // Something else is owed for long before the first is paid.
    let locker = json!({ "account_id": w.accounts[1], "lines": [{ "description": "Locker", "amount_minor": 500 }] });
    w.done("POST", "/v1/invoices", locker).await;
    nights(&w, 9).await;
    assert_eq!(debts_and_waits(&w).await, (0, 1), "nobody knows yet what the refusal means");
    let asked = books.lock().unwrap().asked.len();
    pays(&w, PRICE, json!({ "how": "cash", "invoice_id": invoice })).await;
    let entry = async || w.get(&format!("/v1/billing/failures?payment_id={refused}")).await[0].clone();
    let e = entry().await;
    assert_eq!((&e["held"], &e["covered"], &e["paid_how"], &e["paid_minor"]), (&json!(true), &json!(true), &json!("cash"), &json!(PRICE)), "{e}");
    nights(&w, 9).await;
    assert_eq!((debts_and_waits(&w).await, books.lock().unwrap().asked.len()), ((1, 1), asked), "the other bill is a debt, and the card is left alone");

    // Only the card is left to decide about.
    let path = format!("/v1/billing/failures/{refused}");
    w.done("POST", &path, json!({ "action": "again", "reason": "The provider has it" })).await;
    let owes = w.owes(1).await;
    assert_eq!((books.lock().unwrap().asked.len(), owes), (asked, 500), "nothing is charged for it");
    let held = "SELECT billing.cannot_charge(id, NULL, 'run') FROM billing.account WHERE club_id = $1 AND billing.cannot_charge(id, NULL, 'run') IS NOT NULL";
    assert_eq!(w.text(held).await, Vec::<String>::new());
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_that_paid_only_a_part_of_it_is_left_to_a_person(pool: PgPool) {
    let (_books, w, refused, invoice) = one_refused(&pool).await;
    assert_eq!(pays(&w, 500, json!({ "invoice_id": invoice })).await["state"], "paid");
    pays(&w, PRICE - 500, json!({ "how": "cash", "invoice_id": invoice })).await;
    assert_eq!((ended(&pool, refused).await, w.owes(1).await), (None, 0), "cash paid the rest");
    failures::daily(&common::program(&w.app).await, w.club).await.unwrap();
    assert_eq!((ended(&pool, refused).await, debts_and_waits(&w).await), (None, (0, 1)));
    let e = w.get(&format!("/v1/billing/failures?payment_id={refused}")).await[0].clone();
    assert_eq!((&e["held"], &e["covered"], &e["paid_how"]), (&json!(true), &json!(true), &json!("cash")), "{e}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_card_that_pays_leaves_the_refused_one_to_a_person(pool: PgPool) {
    let (_books, w, refused, invoice) = one_refused(&pool).await;
    let other: Uuid = sqlx::query_scalar("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind) VALUES (gen_random_uuid(), $1, 'stripe', 'tok_other', 'card') RETURNING id")
        .bind(w.accounts[1])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pays(&w, PRICE, json!({ "method_id": other, "invoice_id": invoice })).await["state"], "paid");
    assert_eq!((ended(&pool, refused).await, debts_and_waits(&w).await), (None, (0, 1)));
    // The bill comes due after it was settled, and the refusal has no say in it.
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[1], "lines": [{ "description": "Locker", "amount_minor": 500 }] })).await;
    let gone = asks_for_another(&w, refused).await;
    assert_eq!(gone.status, StatusCode::OK, "{}", gone.body);
    assert_eq!(debts_and_waits(&w).await, (0, 0), "what it was for is paid, so no debt begins");
    nights(&w, 9).await;
    assert_eq!(debts_and_waits(&w).await, (1, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_that_does_not_stand_ends_nothing(pool: PgPool) {
    let (books, w, refused, invoice) = one_refused(&pool).await;
    books.lock().unwrap().silent = true;
    let open = w.ask("POST", "/v1/payments", json!({ "account_id": w.accounts[1], "amount_minor": PRICE, "how": "stored", "invoice_id": invoice })).await;
    assert_eq!((open.body["state"].as_str(), ended(&pool, refused).await), (Some("unknown"), None), "nobody knows yet whether it was taken");
    let (account, by): (Uuid, Uuid) = (
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND state = 'on'").bind(w.club).fetch_one(&pool).await.unwrap(),
        w.last(1).await.0,
    );
    let hears = async |id: &str, about: About| {
        let what = What::Notice { headers: HashMap::new(), body: String::new() };
        let ask = Ask { id: Uuid::now_v7(), provider_account: account, provider: "stripe".into(), key_name: "one".into(), settings: json!({}), what };
        let notice = Notice { id: id.into(), kind: "news".into(), about, seen: Default::default() };
        payments::heard(&common::program(&w.app).await, &payments::Heard { ask, said: harbor::billing::provider::Answer::Notices(vec![notice]) })
            .await
            .unwrap();
    };
    let paid = Outcome::Paid { provider_ref: "pi_1".into(), amount_minor: PRICE, currency: "USD".into() };
    hears("evt_1", About::Charge { reference: Some(by), provider_ref: "pi_1".into(), outcome: paid }).await;
    assert!(ended(&pool, refused).await.is_some());

    // It is taken back after that. Its own news counts, and the old question stays over.
    let dispute = |state: &str| About::Dispute {
        payment_ref: "pi_1".into(),
        provider_ref: "dp_1".into(),
        amount_minor: PRICE,
        state: state.into(),
        reason: None,
        code: Some("fraudulent".into()),
        answer_by: None,
    };
    hears("evt_2", dispute("open")).await;
    let waits = "SELECT f.kind FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1 AND f.next = 'person' AND f.lifted_at IS NULL ORDER BY 1";
    assert_eq!((w.text(waits).await, w.owes(1).await), (vec!["dispute".to_string()], 0), "nothing is owed again before the dispute is lost");

    // The other way round: a question that is open while the payment is disputed stays, until the club has won.
    sqlx::query("UPDATE billing.payment_failure SET lifted_at = NULL, lifted_by = NULL, lifted_why = NULL WHERE payment_id = $1")
        .bind(refused)
        .execute(&pool)
        .await
        .unwrap();
    failures::daily(&common::program(&w.app).await, w.club).await.unwrap();
    assert_eq!(ended(&pool, refused).await, None);
    assert_eq!(stood_since(&pool, refused).await, 0, "a payment in dispute is no proof for the card");
    hears("evt_3", dispute("won")).await;
    failures::daily(&common::program(&w.app).await, w.club).await.unwrap();
    assert!(ended(&pool, refused).await.is_some());
    w.sound().await;
}

/// How many standing payments the same card made since.
async fn stood_since(pool: &PgPool, refused: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM billing.payment p JOIN billing.payment n ON n.method_id = p.method_id AND n.created_at > p.created_at WHERE p.id = $1 AND billing.stands(n.id)")
        .bind(refused)
        .fetch_one(pool)
        .await
        .unwrap()
}
