//! What a provider said and Harbor never heard is found in the provider's own list, and counts once.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use billing_help::{World, club};
use common::app;
use harbor::billing::news::look;
use harbor::billing::payments::{Heard, heard};
use harbor::billing::provider::{About, Answer, Ask, Notice, What};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const DISPUTES: &str = "SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1";

/// What is at Stripe. Every list is given two at a time, the newest first.
#[derive(Default)]
struct Books {
    /// By list and id.
    has: HashMap<String, Vec<Value>>,
    /// Paths that answer with trouble.
    broken: Vec<String>,
    asked: Vec<String>,
}

type Shared = Arc<Mutex<Books>>;
type Said = (StatusCode, Json<Value>);

fn trouble() -> Said {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": { "message": "Stripe has trouble." } })))
}

fn listed(books: &Shared, of: &str, query: Option<String>) -> Said {
    let mut b = books.lock().unwrap();
    b.asked.push(of.into());
    if b.broken.iter().any(|p| p == of) {
        return trouble();
    }
    let query = query.unwrap_or_default();
    let value = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).filter(|p| p.0 == name).map(|p| p.1.to_string()).collect::<Vec<_>>();
    let since: i64 = value("created[gte]").first().map_or(0, |s| s.parse().unwrap());
    let types = value("types[]");
    assert!(types.len() <= 20, "Stripe takes no more at once");
    let all: Vec<Value> = b.has.get(of).into_iter().flatten().rev().cloned().collect();
    let all: Vec<Value> = all.into_iter().filter(|v| v["created"].as_i64().unwrap() >= since).collect();
    let all: Vec<Value> = all.into_iter().filter(|v| types.is_empty() || types.iter().any(|t| v["type"] == t.as_str())).collect();
    let from = value("starting_after").first().map_or(0, |last| 1 + all.iter().position(|v| v["id"] == last.as_str()).unwrap());
    let page: Vec<&Value> = all.iter().skip(from).take(2).collect();
    (StatusCode::OK, Json(json!({ "data": page, "has_more": all.len() > from + 2 })))
}

fn one(books: &Shared, of: &str, id: &str) -> Said {
    let b = books.lock().unwrap();
    if b.broken.iter().any(|p| *p == format!("{of}/{id}")) {
        return trouble();
    }
    match b.has.get(of).into_iter().flatten().find(|v| v["id"] == id) {
        Some(v) => (StatusCode::OK, Json(v.clone())),
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": { "message": "No such thing." } }))),
    }
}

async fn take(State(books): State<Shared>, Path(of): Path<String>, Form(form): Form<HashMap<String, String>>) -> Json<Value> {
    let mut b = books.lock().unwrap();
    let list = b.has.entry(of.clone()).or_default();
    let made = json!({ "id": format!("{of}_{}", list.len()), "created": now(), "status": "succeeded", "amount_received": PRICE, "currency": "usd",
        "metadata": { "harbor_payment": form.get("metadata[harbor_payment]"), "harbor_refund": form.get("metadata[harbor_refund]") } });
    list.push(made.clone());
    Json(made)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Two clubs with one key at Stripe, each with a member who paid.
struct Two {
    near: World,
    far: World,
    books: Shared,
}

impl Two {
    async fn new(pool: PgPool) -> Self {
        let books = Shared::default();
        let routes = Router::new()
            .route("/account", get(|| async { Json(json!({ "id": "acct_shared" })) }))
            .route("/radar/{of}", get(|State(b): State<Shared>, Path(of): Path<String>, RawQuery(q): RawQuery| async move { listed(&b, &of, q) }))
            .route("/radar/{of}/{id}", get(|State(b): State<Shared>, Path((of, id)): Path<(String, String)>| async move { one(&b, &of, &id) }))
            .route("/checkout/sessions/{id}", get(|State(b): State<Shared>, Path(id): Path<String>| async move { one(&b, "sessions", &id) }))
            .route("/{of}", post(take).get(|State(b): State<Shared>, Path(of): Path<String>, RawQuery(q): RawQuery| async move { listed(&b, &of, q) }))
            .route("/{of}/{id}", get(|State(b): State<Shared>, Path((of, id)): Path<(String, String)>| async move { one(&b, &of, &id) }))
            .with_state(books.clone());
        let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", at.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(at, routes).await.unwrap() });
        let near = club(app(pool.clone()), "a", &["good"]).await;
        let far = club(near.app.clone(), "b", &["good"]).await;
        for w in [&near, &far] {
            sqlx::query("UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1").bind(w.club).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'stripe', '{card}', 'shared', $3, 'on')")
                .bind(Uuid::now_v7())
                .bind(w.club)
                .bind(json!({ "test_host": host, "test_keys": { "api_key": "sk_test_shared_1" } }))
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("UPDATE billing.payment_method SET provider = 'stripe' WHERE account_id = $1").bind(w.accounts[0]).execute(&pool).await.unwrap();
            w.billed().await;
            assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'paid'").await, 1);
        }
        Self { near, far, books }
    }

    async fn paid(&self, w: &World) -> String {
        w.last(0).await.2.unwrap()
    }

    /// Something happens at Stripe, and Harbor is not told. Gives the id of the news.
    fn happens(&self, kind: &str, of: &str, thing: Value) -> String {
        let mut b = self.books.lock().unwrap();
        let mut thing = thing;
        thing["created"] = json!(now());
        let list = b.has.entry(of.into()).or_default();
        list.retain(|v| v["id"] != thing["id"]);
        list.push(thing.clone());
        let news = b.has.entry("events".into()).or_default();
        let id = format!("evt_{}", news.len());
        // The list shows an older form of the thing, so only its id can be used.
        news.push(json!({ "id": id, "type": kind, "created": now(), "data": { "object": { "id": thing["id"], "mode": thing["mode"] } } }));
        id
    }

    fn disputed(&self, id: &str, payment: &str) -> String {
        self.happens(
            "charge.dispute.created",
            "disputes",
            json!({ "id": id, "payment_intent": payment, "amount": PRICE, "status": "needs_response", "reason": "fraudulent" }),
        )
    }

    async fn look(&self) -> harbor::error::Result<()> {
        look(&common::program(&self.near.app).await).await
    }

    fn times(&self, of: &str) -> usize {
        self.books.lock().unwrap().asked.iter().filter(|a| *a == of).count()
    }

    async fn provider(&self, w: &World) -> Value {
        let all = w.get(&format!("/v1/clubs/{}/billing", w.club)).await;
        all["providers"].as_array().unwrap().iter().find(|p| p["provider"] == "stripe").unwrap().clone()
    }

    /// A notice that arrives at the address of the first club.
    async fn told(&self, id: &str, about: About) {
        let account: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND state = 'on'")
            .bind(self.near.club)
            .fetch_one(&self.near.pool)
            .await
            .unwrap();
        let what = What::Notice { headers: HashMap::new(), body: String::new() };
        let ask = Ask { id: Uuid::now_v7(), provider_account: account, provider: "stripe".into(), key_name: "shared".into(), settings: json!({}), what };
        let notice = Notice { id: id.into(), kind: "charge.dispute.created".into(), about, seen: Default::default() };
        heard(&common::program(&self.near.app).await, &Heard { ask, said: Answer::Notices(vec![notice]) }).await.unwrap();
    }
}

fn a_dispute(id: &str, payment_ref: String) -> About {
    About::Dispute {
        payment_ref,
        provider_ref: id.into(),
        amount_minor: PRICE,
        state: "open".into(),
        reason: Some("fraudulent".into()),
        code: Some("fraudulent".into()),
        answer_by: None,
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_that_never_came_is_found_once_for_every_club(pool: PgPool) {
    let s = Two::new(pool).await;
    s.disputed("du_1", &s.paid(&s.near).await);
    let reported = json!({ "id": "issfr_1", "payment_intent": s.paid(&s.far).await, "fraud_type": "made_with_stolen_card" });
    s.happens("radar.early_fraud_warning.created", "early_fraud_warnings", reported);
    for _ in 0..3 {
        s.look().await.unwrap();
    }
    assert_eq!((s.times("events") > 0, s.near.number(DISPUTES).await, s.far.number(DISPUTES).await), (true, 1, 0));
    let failures = "SELECT f.kind FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1";
    assert_eq!((s.near.text(failures).await, s.far.text(failures).await), (vec!["dispute".to_string()], vec!["fraud_report".to_string()]));

    // Neither card is charged by itself any more.
    let by_itself =
        "SELECT billing.why_not(m.account_id, m.id, 'run') FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1";
    assert_eq!((s.near.text(by_itself).await, s.far.text(by_itself).await), (vec!["person".to_string()], vec!["person".to_string()]));
    let shown = s.provider(&s.near).await;
    assert!(shown["looked_at"].is_string() && shown["look_failed"].is_null(), "{shown}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_and_cards_nobody_told_of_are_found(pool: PgPool) {
    let s = Two::new(pool).await;
    let payment = s.near.last(0).await.0;
    let back = json!({ "amount_minor": PRICE, "reason": "Moved away" });
    assert_eq!(s.near.ask("POST", &format!("/v1/payments/{payment}/refunds"), back).await.status, StatusCode::CREATED);
    let refund = s.books.lock().unwrap().has["refunds"][0].clone();
    let mut failed = refund.clone();
    failed["status"] = json!("failed");
    failed["failure_reason"] = json!("lost_or_stolen_card");
    s.happens("refund.failed", "refunds", failed);
    let token = "SELECT token_ref FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1";
    let (near, far) = (s.near.text(token).await[0].clone(), s.far.text(token).await[0].clone());
    s.happens(
        "payment_method.automatically_updated",
        "payment_methods",
        json!({ "id": near, "type": "card", "card": { "brand": "visa", "last4": "7777", "exp_month": 12, "exp_year": 2039 } }),
    );
    s.happens("payment_method.detached", "payment_methods", json!({ "id": far, "type": "card" }));
    s.look().await.unwrap();
    s.look().await.unwrap();
    assert_eq!(s.near.text("SELECT r.state FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1").await, ["failed"]);
    assert_eq!(
        s.near.text("SELECT m.last_four FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1").await,
        ["7777"]
    );
    let gone = "SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NOT NULL";
    assert_eq!((s.near.number(gone).await, s.far.number(gone).await), (0, 1));
    s.near.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_told_and_found_at_the_same_moment_counts_once(pool: PgPool) {
    let s = Two::new(pool).await;
    // It arrives at the first club and is about the second, and the look can ask for either.
    let payment = s.paid(&s.far).await;
    for n in 0..8 {
        let id = format!("du_{n}");
        let news = s.disputed(&id, &payment);
        let (_, looked) = tokio::join!(s.told(&news, a_dispute(&id, payment.clone())), s.look());
        looked.unwrap();
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM billing.provider_notice WHERE notice_id = $1").bind(&news).fetch_one(&s.near.pool).await.unwrap();
        assert_eq!(rows, 1, "it is written down once");
    }
    assert_eq!(s.far.number(DISPUTES).await, 8);
    s.far.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_look_that_fails_halfway_begins_there_again(pool: PgPool) {
    let s = Two::new(pool).await;
    s.look().await.unwrap();
    let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT read_to FROM billing.provider_look").fetch_one(&s.near.pool).await.unwrap();
    s.disputed("du_1", &s.paid(&s.near).await);
    s.disputed("du_2", &s.paid(&s.far).await);
    s.books.lock().unwrap().broken = vec!["disputes/du_1".into()];
    s.look().await.unwrap();
    assert_eq!((s.near.number(DISPUTES).await, s.far.number(DISPUTES).await), (0, 1), "one that cannot be read keeps no other waiting");
    let shown = s.provider(&s.near).await;
    assert_eq!(shown["look_failed"], "Stripe has trouble.");
    let after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT read_to FROM billing.provider_look").fetch_one(&s.near.pool).await.unwrap();
    assert_eq!(before, after);
    s.books.lock().unwrap().broken.clear();
    s.look().await.unwrap();
    assert_eq!((s.near.number(DISPUTES).await, s.far.number(DISPUTES).await), (1, 1));
    assert!(s.provider(&s.near).await["look_failed"].is_null());

    // Nothing can be read for hours, which raises the alarm.
    s.books.lock().unwrap().broken = vec!["events".into()];
    s.look().await.unwrap();
    sqlx::query("UPDATE billing.provider_look SET worked_at = now() - interval '4 hours'").execute(&s.near.pool).await.unwrap();
    s.look().await.unwrap_err();
}

/// Another system collects at the same account.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payments_harbor_did_not_take_are_only_counted(pool: PgPool) {
    let s = Two::new(pool).await;
    for n in 0..3 {
        s.disputed(&format!("du_{n}"), &format!("pi_elsewhere_{n}"));
    }
    s.disputed("du_ours", &s.paid(&s.near).await);
    s.look().await.unwrap();
    s.look().await.unwrap();
    assert_eq!(s.near.number(DISPUTES).await, 1);
    // They stay counted, however long ago they came.
    sqlx::query("UPDATE billing.provider_notice SET received_at = received_at - interval '1 year'").execute(&s.near.pool).await.unwrap();
    let mut counted = 0;
    for w in [&s.near, &s.far] {
        assert_eq!(w.get("/v1/billing/notices").await, json!([]));
        counted += s.provider(w).await["left_out"].as_i64().unwrap();
    }
    assert_eq!(counted, 6, "three disputes, by the news and by the list");
}

/// The news of it is gone from Stripe's list, and the dispute is still there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_is_found_without_any_news_of_it(pool: PgPool) {
    let s = Two::new(pool).await;
    s.disputed("du_1", &s.paid(&s.near).await);
    s.books.lock().unwrap().has.remove("events");
    s.look().await.unwrap();
    assert_eq!((s.near.number(DISPUTES).await, s.times("disputes")), (1, 1));
    s.look().await.unwrap();
    assert_eq!(s.times("disputes"), 1, "once a day is enough");

    // It ended without a word, long after it was made.
    {
        let mut b = s.books.lock().unwrap();
        let d = &mut b.has.get_mut("disputes").unwrap()[0];
        d["status"] = json!("lost");
        d["created"] = json!(now() - 90 * 86_400);
    }
    sqlx::query("UPDATE billing.provider_look SET listed_to = now() - interval '1 day'").execute(&s.near.pool).await.unwrap();
    s.look().await.unwrap();
    assert_eq!(s.near.text("SELECT d.state FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, ["lost"]);
    s.near.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_account_that_says_nothing_for_three_days_is_shown(pool: PgPool) {
    let s = Two::new(pool).await;
    assert_eq!(s.provider(&s.near).await["silent"], false);
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '4 days'").execute(&s.near.pool).await.unwrap();
    s.disputed("du_1", &s.paid(&s.near).await);
    s.look().await.unwrap_err();
    assert_eq!(s.near.number(DISPUTES).await, 1, "what is found does not count as a word");
    assert_eq!((&s.provider(&s.near).await["silent"], &s.provider(&s.far).await["silent"]), (&json!(true), &json!(true)));
    s.told("evt_other", About::Other).await;
    assert_eq!((&s.provider(&s.near).await["silent"], &s.provider(&s.far).await["silent"]), (&json!(false), &json!(false)));
    s.look().await.unwrap();
}

/// Whether the settings say that nothing arrives, at the two clubs with one key.
async fn silent(s: &Two) -> [bool; 2] {
    [s.provider(&s.near).await["silent"] == true, s.provider(&s.far).await["silent"] == true]
}

/// Puts back when something happened, as if so many hours had gone by since.
async fn hours_go_by(s: &Two, hours: i32) {
    for sql in [
        "UPDATE billing.payment SET created_at = created_at - $1 * interval '1 hour'",
        "UPDATE billing.provider_notice SET received_at = received_at - $1 * interval '1 hour'",
    ] {
        sqlx::query(sql).bind(hours).execute(&s.near.pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_bills_once_a_month_is_quiet_and_not_silent(pool: PgPool) {
    let s = Two::new(pool.clone()).await;
    // It has the same provider, a key of its own and no payment.
    let new = club(s.near.app.clone(), "c", &["good"]).await;
    sqlx::query("UPDATE billing.provider_account SET provider = 'stripe', key_name = 'own', settings = (SELECT settings FROM billing.provider_account WHERE key_name = 'shared' LIMIT 1) WHERE club_id = $1")
        .bind(new.club)
        .execute(&pool)
        .await
        .unwrap();
    s.told("evt_month", About::Other).await;
    for day in 1..=30 {
        hours_go_by(&s, 24).await;
        assert_eq!(silent(&s).await, [false, false], "day {day}");
        if day % 10 == 4 {
            s.look().await.unwrap();
        }
    }
    // The next month is billed, and no word of it comes any more.
    sqlx::query("UPDATE billing.payment SET created_at = now()").execute(&pool).await.unwrap();
    for (day, says) in [(2, false), (4, true), (12, true), (28, true)] {
        let gone: i32 =
            sqlx::query_scalar("SELECT (extract(epoch FROM now() - max(created_at)) / 3600)::int FROM billing.payment").fetch_one(&pool).await.unwrap();
        hours_go_by(&s, day * 24 - gone).await;
        assert_eq!(silent(&s).await, [says, says], "day {day}");
        assert_eq!(s.look().await.is_err(), says, "day {day}");
        assert_eq!(s.provider(&new).await["silent"], false, "it never took a payment, day {day}");
    }
    s.told("evt_again", About::Other).await;
    assert_eq!(silent(&s).await, [false, false]);
    s.look().await.unwrap();
}

/// Adyen says nothing while a bank debit is under way. Everything else is heard of within three days.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_debit_under_way_at_adyen_has_two_weeks(pool: PgPool) {
    let w = club(app(pool), "a", &["good"]).await;
    w.billed().await;
    let paid = "SELECT count(*) FROM billing.payment WHERE club_id = $1 AND provider_ref IS NOT NULL";
    assert_eq!(w.number(paid).await, 1);
    for (provider, how, state, days, says) in [
        ("adyen", "bank", "pending", 4, false),
        ("adyen", "bank", "pending", 13, false),
        ("adyen", "bank", "pending", 15, true),
        ("adyen", "bank", "paid", 4, true),
        ("adyen", "card", "pending", 4, true),
        ("adyen", "card", "paid", 4, true),
        ("stripe", "bank", "pending", 2, false),
        ("stripe", "bank", "pending", 4, true),
    ] {
        sqlx::query("UPDATE billing.provider_account SET provider = $2 WHERE club_id = $1").bind(w.club).bind(provider).execute(&w.pool).await.unwrap();
        sqlx::query("UPDATE billing.payment SET how = $2, state = $3, taken_minor = CASE WHEN $3 = 'paid' THEN amount_minor END, created_at = now() - $4 * interval '1 day' WHERE club_id = $1")
            .bind(w.club)
            .bind(how)
            .bind(state)
            .bind(days)
            .execute(&w.pool)
            .await
            .unwrap();
        let silent: bool =
            sqlx::query_scalar("SELECT billing.silent(id) FROM billing.provider_account WHERE club_id = $1").bind(w.club).fetch_one(&w.pool).await.unwrap();
        assert_eq!(silent, says, "{how} at {provider}, {state} for {days} days");
    }
}
