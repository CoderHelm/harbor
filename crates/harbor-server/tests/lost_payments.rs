//! What was paid between the backup and the restore is found again, and only whoever it is about waits. docs/backups.md promises it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use billing_help::{World, backup, goes_on, gone, paid, put_back, send, taken, world};
use common::{app, program, with_key};
use harbor::billing::{self, debts, lost};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

async fn gather(w: &World) {
    lost::gather(&program(&w.app).await).await.unwrap();
}

/// The regular work of an hour.
async fn hour(w: &World) {
    billing::put_back::look(&program(&w.app).await).await.unwrap();
    gather(w).await;
    debts::installments(&program(&w.app).await, w.club).await.unwrap();
    debts::daily(&program(&w.app).await, w.club).await.unwrap();
}

/// A club where everybody owes a month, with a card that works by now.
async fn owing(pool: PgPool, members: usize) -> World {
    let w = world(app(pool), &vec!["declined"; members]).await;
    w.billed().await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&w.pool).await.unwrap();
    three_days(&w).await;
    w
}

async fn three_days(w: &World) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 3").execute(&w.pool).await.unwrap();
}

async fn now(w: &World) -> Value {
    w.get("/v1/billing/put-back").await
}

async fn waiting(w: &World) -> Vec<Value> {
    w.get("/v1/billing/put-back/payments").await["payments"].as_array().unwrap().clone()
}

async fn answer(w: &World, id: Uuid, body: Value) -> common::Reply {
    w.ask("POST", &format!("/v1/billing/put-back/payments/{id}"), body).await
}

/// Resumes, and says more with it.
async fn resume(w: &World, more: &str) -> common::Reply {
    let id = put_back(w).await["id"].as_str().unwrap().to_owned();
    w.ask("POST", &format!("/v1/billing/put-back/{id}/go-on{more}"), json!({})).await
}

async fn batches(w: &World) -> Vec<(String, Value)> {
    let mut all = Vec::new();
    for key in w.app.files.list("moves/batches").await.unwrap() {
        let read = serde_json::from_slice(&w.app.files.get(&key).await.unwrap().unwrap()).unwrap();
        all.push((key, read));
    }
    all
}

/// Nobody can write a batch any more, because something else stands where they go.
async fn no_batches(w: &World) {
    for key in w.app.files.list("moves/batches").await.unwrap() {
        w.app.files.remove(&key).await.unwrap();
    }
    let harbor::files::Files::Folder(folder) = &w.app.files else { panic!("tests keep their files in a folder") };
    let _ = std::fs::remove_dir_all(folder.join("moves/batches"));
    std::fs::create_dir_all(folder.join("moves")).unwrap();
    std::fs::write(folder.join("moves/batches"), b"").unwrap();
}

async fn take(w: &World, n: usize) -> common::Reply {
    let method: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
    send(&w.desk, "POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": PRICE, "how": "stored", "method_id": method }), None).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_asked_for_that_could_not_be_written_down_first(pool: PgPool) {
    let w = owing(pool, 2).await;
    no_batches(&w).await;
    assert!(!take(&w, 0).await.status.is_success());
    debts::daily(&program(&w.app).await, w.club).await.ok();
    let link = w.ask("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[1]), json!({ "kind": "card" })).await;
    assert!(!link.status.is_success(), "{}", link.body);
    assert_eq!(taken(&w).await, 0, "the desk, the next try and the page");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_asks_for_nothing_that_could_not_be_written_down_first(pool: PgPool) {
    let w = world(app(pool), &["good"; 3]).await;
    let run = w.looked(false).await;
    w.say_start(run).await;
    no_batches(&w).await;
    billing::runs::bill(&program(&w.app).await, run, None).await.ok();
    assert_eq!(taken(&w).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_payment_of_a_run_stands_in_a_batch_without_a_name(pool: PgPool) {
    let w = world(app(pool), &["good"; 60]).await;
    let begun = Instant::now();
    w.billed().await;
    let (took, files) = (begun.elapsed(), batches(&w).await);
    let mut ids: Vec<Uuid> = files.iter().flat_map(|(_, all)| all.as_array().unwrap()).map(|a| serde_json::from_value(a["id"].clone()).unwrap()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!((ids.len(), taken(&w).await), (60, 60 * PRICE));
    println!("60 payers in {took:?}, {} files", files.len());
    let names: Vec<String> = w.text("SELECT last_name FROM people.person WHERE $1 IS NOT NULL").await;
    for (key, all) in &files {
        assert!(key.contains(&w.club.to_string()));
        let text = all.to_string();
        assert!(!names.iter().any(|n| n.len() > 2 && text.contains(n.as_str())), "{text}");
        let fields: Vec<&String> = all[0].as_object().unwrap().keys().collect();
        assert!(!fields.iter().any(|f| f.contains("name") || f.contains("token") || f.contains("email")), "{fields:?}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn old_batches_go_and_the_others_stay(pool: PgPool) {
    let w = owing(pool, 1).await;
    let key = |days: i64| format!("moves/batches/{}/{}/{}.json", (chrono::Utc::now() - chrono::Duration::days(days)).date_naive(), w.club, Uuid::now_v7());
    let (old, kept) = (key(42), key(39));
    for key in [&old, &kept] {
        w.app.files.put(key, b"[]".to_vec()).await.unwrap();
    }
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    lost::tidy(&program(&w.app).await).await.unwrap();
    assert!(w.app.files.get(&old).await.unwrap().is_some(), "all of them stay while nobody has resumed");
    goes_on(&w).await;
    lost::tidy(&program(&w.app).await).await.unwrap();
    assert_eq!((w.app.files.get(&old).await.unwrap().is_some(), w.app.files.get(&kept).await.unwrap().is_some()), (false, true));
}

/// One of two payers paid after the backup, and the provider cannot be asked about it.
async fn one_not_known(pool: PgPool) -> (World, World, Uuid) {
    let mut w = owing(pool, 2).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_declined' WHERE account_id = $1").bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let copy = backup(&mut w).await;
    hour(&w).await;
    let payment = w.last(0).await.0;
    cannot_ask(&copy, payment).await;
    hour(&copy).await;
    (w, copy, payment)
}

/// The payment was made at a provider that has no list of its payments.
async fn cannot_ask(copy: &World, payment: Uuid) {
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'adyen', '{card}', 'harbour', '{\"merchant_account\": \"Tidewater\"}', 'off')")
        .bind(other)
        .bind(copy.club)
        .execute(&copy.pool)
        .await
        .unwrap();
    let keys = copy.app.files.list("moves/batches").await.unwrap();
    for key in keys.into_iter().chain([format!("moves/asked/{}.json", copy.club)]) {
        let mut all: Value = serde_json::from_slice(&copy.app.files.get(&key).await.unwrap().unwrap()).unwrap();
        for a in all.as_array_mut().unwrap().iter_mut().filter(|a| a["id"] == payment.to_string()) {
            a["provider_account_id"] = json!(other);
            a["provider"] = json!("adyen");
        }
        copy.app.files.put(&key, serde_json::to_vec(&all).unwrap()).await.unwrap();
    }
    copy.app.files.remove(&format!("payments/demo/charges/{payment}.json")).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_the_payer_nobody_knows_about_waits_after_resume(pool: PgPool) {
    let (_w, copy, payment) = one_not_known(pool).await;
    let all = waiting(&copy).await;
    assert_eq!(all.len(), 1, "what the provider's own list answers is not on ours: {all:?}");
    let one = &all[0];
    assert_eq!((one["id"].as_str(), one["payer"].as_str()), (Some(&*payment.to_string()), Some(&*copy.accounts[0].to_string())), "{one}");
    assert_eq!((one["amount_minor"].as_i64(), one["state"].as_str(), one["look_up"].as_bool()), (Some(PRICE), Some("not_known"), Some(true)));
    assert_eq!(now(&copy).await["put_back"]["asked"], json!(all));

    goes_on(&copy).await;
    assert_eq!(now(&copy).await["unanswered"], 1);
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good'").execute(&copy.pool).await.unwrap();
    three_days(&copy).await;
    hour(&copy).await;
    assert_eq!((copy.owes(0).await, copy.owes(1).await), (PRICE, 0), "the other one is charged as always");

    // Neither the member nor a page takes it in between, and staff are told what may have been paid.
    let link = copy.ask("POST", &format!("/v1/billing/accounts/{}/pay-link", copy.accounts[0]), json!({ "kind": "card" })).await;
    assert_eq!(link.status, StatusCode::CONFLICT, "{}", link.body);
    let no = take(&copy, 0).await;
    assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_restore")), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("129.00"), "{}", no.body);

    // Somebody has to say that they looked, and a key cannot say it at all.
    let body = json!({ "answer": "not_taken", "reason": "It is not in the provider's list" });
    let key = with_key(&copy.app, &["*"]).await;
    assert_eq!(send(&key, "POST", &format!("/v1/billing/put-back/payments/{payment}"), body.clone(), None).await.status, StatusCode::FORBIDDEN);
    let no = answer(&copy, payment, body.clone()).await;
    assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("looked_up")), "{}", no.body);
    let mut looked = body;
    looked["looked_up"] = json!(true);
    let yes = answer(&copy, payment, looked.clone()).await;
    assert_eq!((yes.status, yes.body["payments"].as_array().unwrap().len()), (StatusCode::OK, 0), "{}", yes.body);
    assert_eq!(answer(&copy, payment, looked).await.status, StatusCode::CONFLICT, "answered once");
    assert_eq!(copy.number("SELECT count(*) FROM platform.audit_log WHERE action = 'billing.lost_payment_answered' AND $1 IS NOT NULL").await, 1);
    hour(&copy).await;
    assert_eq!(copy.owes(0).await, 0);
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_says_it_was_paid_and_the_notice_after_that_books_nothing(pool: PgPool) {
    let (_w, copy, payment) = one_not_known(pool).await;
    let said = answer(&copy, payment, json!({ "answer": "paid", "reason": "Seen in the provider's list" })).await;
    assert_eq!((said.status, said.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("provider_ref")));
    let said =
        answer(&copy, payment, json!({ "answer": "paid", "provider_ref": format!("demo_{}", payment.simple()), "reason": "Seen in the provider's list" }))
            .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    assert_eq!((copy.last(0).await.0, copy.last(0).await.1.as_str(), copy.owes(0).await, copy.credit(0).await), (payment, "paid", 0, 0));
    let about = paid(payment, PRICE);
    copy.notice(about, "late").await;
    assert_eq!((copy.owes(0).await, copy.credit(0).await), (0, 0));
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_and_a_notice_book_a_payment_once(pool: PgPool) {
    let mut w = owing(pool, 3).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    billing::put_back::look(&program(&copy.app).await).await.unwrap();
    let first = w.last(0).await.0;
    // At the same moment, and for another payer afterwards.
    let (_, _, told) = tokio::join!(gather(&copy), gather(&copy), copy.notice(paid(first, PRICE), "n1"));
    gather(&copy).await;
    assert!(told.is_success() || told == StatusCode::SERVICE_UNAVAILABLE, "{told}");
    for n in 0..3 {
        let payment = w.last(n).await.0;
        copy.notice(paid(payment, PRICE), &format!("after{n}")).await;
        assert_eq!((copy.last(n).await.0, copy.owes(n).await, copy.credit(n).await), (payment, 0, 0), "payer {n}");
    }
    assert_eq!(copy.number("SELECT count(*) FROM billing.payment WHERE state = 'paid' AND club_id = $1").await, 3);
    assert_eq!(now(&copy).await["unanswered"], 0);
    goes_on(&copy).await;
    hour(&copy).await;
    assert_eq!(taken(&copy).await, 3 * PRICE);
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_who_is_not_in_this_copy_stands_on_the_list(pool: PgPool) {
    let (w, copy, payment) = one_not_known(pool).await;
    drop(w);
    let strange = Uuid::now_v7();
    // Written down by an install where somebody had joined since.
    let mut a = batches(&copy).await.into_iter().flat_map(|(_, all)| all.as_array().unwrap().clone()).find(|a| a["id"] == payment.to_string()).unwrap();
    a["id"] = json!(strange);
    a["account_id"] = json!(Uuid::now_v7());
    copy.app
        .files
        .put(&format!("moves/batches/{}/{}/{}.json", chrono::Utc::now().date_naive(), copy.club, Uuid::now_v7()), json!([a]).to_string().into_bytes())
        .await
        .unwrap();
    sqlx::query("UPDATE billing.put_back SET files_read_at = NULL").execute(&copy.pool).await.unwrap();
    let before = copy.number("SELECT count(*) FROM billing.account WHERE club_id = $1").await;
    gather(&copy).await;
    let one = waiting(&copy).await.into_iter().find(|p| p["id"] == strange.to_string()).unwrap();
    assert_eq!((&one["payer"], &one["name"], one["amount_minor"].as_i64()), (&Value::Null, &Value::Null, Some(PRICE)));
    let no = answer(&copy, strange, json!({ "answer": "paid", "provider_ref": "its_own", "reason": "Seen" })).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    let yes = answer(&copy, strange, json!({ "answer": "settled", "reason": "They joined again and were given credit" })).await;
    assert_eq!(yes.status, StatusCode::OK, "{}", yes.body);
    assert_eq!(copy.number("SELECT count(*) FROM billing.account WHERE club_id = $1").await, before, "nothing is made by itself");
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_resumes_while_a_file_cannot_be_read(pool: PgPool) {
    let w = owing(pool, 1).await;
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    let bad = format!("moves/batches/{}/{}/{}.json", chrono::Utc::now().date_naive(), w.club, Uuid::now_v7());
    w.app.files.put(&bad, b"[{".to_vec()).await.unwrap();
    assert!(lost::gather(&program(&w.app).await).await.is_err());
    let of = put_back(&w).await;
    assert_eq!((of["complete"].as_bool(), of["trouble"].is_string()), (Some(false), true), "{of}");
    assert!(!resume(&w, "").await.status.is_success());
    w.app.files.put(&bad, b"[]".to_vec()).await.unwrap();
    gather(&w).await;
    assert_eq!(put_back(&w).await["complete"], true);
    assert_eq!(resume(&w, "").await.status, StatusCode::OK);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_before_the_list_needs_a_person_who_compared(pool: PgPool) {
    let w = owing(pool, 1).await;
    sqlx::query("UPDATE billing.provider_account SET provider = 'adyen' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.home SET lists_since = now()").execute(&w.pool).await.unwrap();
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    gather(&w).await;
    let of = put_back(&w).await;
    assert_eq!((of["compare"].as_bool(), of["complete_from"].is_string()), (Some(true), true), "{of}");
    let no = resume(&w, "").await;
    assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("compared")), "{}", no.body);
    assert_eq!(resume(&w, "?compared=true").await.status, StatusCode::OK);
}

/// A pretend Stripe that keeps what it took and lists it, the newest first.
#[derive(Default)]
struct Shared {
    taken: Vec<Value>,
    /// Lists it answers before it breaks off.
    answers: Option<usize>,
    asked: Vec<HashMap<String, String>>,
}
type Books = Arc<Mutex<Shared>>;

async fn charge(State(books): State<Books>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Json<Value> {
    let mut b = books.lock().unwrap();
    let id = format!("pi_{}", headers["idempotency-key"].to_str().unwrap());
    let now = chrono::Utc::now().timestamp();
    let amount: i64 = form["amount"].parse().unwrap();
    let it = json!({ "id": id, "status": "succeeded", "amount": amount, "amount_received": amount, "currency": "usd", "created": now, "customer": form.get("customer"),
        "payment_method": form.get("payment_method"), "payment_method_types": ["card"], "metadata": { "harbor_payment": form.get("metadata[harbor_payment]") } });
    if !b.taken.iter().any(|t| t["id"] == it["id"]) {
        b.taken.insert(0, it.clone());
    }
    Json(it)
}

/// Two at a time, whatever it is asked for.
async fn list(State(books): State<Books>, Query(q): Query<HashMap<String, String>>) -> (StatusCode, Json<Value>) {
    let mut b = books.lock().unwrap();
    b.asked.push(q.clone());
    if let Some(left) = &mut b.answers {
        if *left == 0 {
            return (StatusCode::BAD_GATEWAY, Json(Value::Null));
        }
        *left -= 1;
    }
    let since: i64 = q["created[gte]"].parse().unwrap();
    let all: Vec<&Value> = b.taken.iter().filter(|t| t["created"].as_i64().unwrap() >= since).collect();
    let from = q.get("starting_after").map_or(0, |id| all.iter().position(|t| t["id"] == *id.as_str()).unwrap() + 1);
    let some: Vec<&Value> = all.iter().skip(from).take(2).copied().collect();
    (StatusCode::OK, Json(json!({ "data": some, "has_more": from + 2 < all.len() })))
}

/// Everybody owes a month and has a card at the pretend Stripe, which took one payment before.
async fn at_stripe(pool: PgPool, members: usize) -> (World, Books) {
    let books = Books::default();
    let routes = Router::new()
        .route("/account", get(|| async { Json(json!({ "id": "acct_1" })) }))
        .route("/payment_intents", get(list).post(charge))
        .with_state(books.clone());
    let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", at.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(at, routes).await.unwrap() });
    let w = owing(pool, members).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'stripe', '{card,bank}', 'main', $3, 'on')")
        .bind(Uuid::now_v7())
        .bind(w.club)
        .bind(json!({ "test_host": host, "test_keys": { "api_key": "sk_test_main_1" } }))
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'stripe', token_ref = 'pm_' || id, payer_ref = 'cus_' || account_id")
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(take(&w, 0).await.status, StatusCode::CREATED);
    (w, books)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn stripes_whole_list_is_read_before_anybody_resumes(pool: PgPool) {
    let (mut w, books) = at_stripe(pool, 6).await;
    // It was paid a while ago, and a day before that is where the question begins.
    sqlx::query("UPDATE billing.payment SET created_at = now() - interval '3 hours' WHERE provider = 'stripe'").execute(&w.pool).await.unwrap();
    let copy = backup(&mut w).await;
    hour(&w).await;
    assert_eq!(books.lock().unwrap().taken.len(), 6);
    // The files came along with nothing of it: only the list knows.
    for key in copy.app.files.list("moves/batches").await.unwrap() {
        copy.app.files.remove(&key).await.unwrap();
    }
    billing::put_back::look(&program(&copy.app).await).await.unwrap();
    copy.app.files.put(&format!("moves/asked/{}.json", copy.club), b"[]".to_vec()).await.unwrap();

    books.lock().unwrap().answers = Some(1);
    gather(&copy).await;
    let of = put_back(&copy).await;
    assert_eq!((of["complete"].as_bool(), of["trouble"].is_string()), (Some(false), true), "{of}");
    let no = resume(&copy, "").await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    let since: i64 = books.lock().unwrap().asked[0]["created[gte]"].parse().unwrap();
    assert!(since <= (chrono::Utc::now() - chrono::Duration::hours(26)).timestamp(), "a day before the newest payment");

    books.lock().unwrap().answers = None;
    sqlx::query("UPDATE billing.put_back_list SET asked_at = now() - interval '2 minutes'").execute(&copy.pool).await.unwrap();
    gather(&copy).await;
    assert_eq!(put_back(&copy).await["complete"], true, "{}", now(&copy).await);
    for n in 0..6 {
        let whose = copy.credit(n).await - copy.owes(n).await;
        assert_eq!(whose, 0, "payer {n} paid once");
    }
    goes_on(&copy).await;
    hour(&copy).await;
    assert_eq!(books.lock().unwrap().taken.len(), 6, "nobody is charged a second time");
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_never_reached_stripe_is_charged_after_resume(pool: PgPool) {
    let (mut w, books) = at_stripe(pool, 2).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    let payment = w.last(1).await.0;
    books.lock().unwrap().taken.retain(|t| t["metadata"]["harbor_payment"] != payment.to_string());
    billing::put_back::look(&program(&copy.app).await).await.unwrap();
    gather(&copy).await;
    let of = waiting(&copy).await;
    assert_eq!((of.len(), of[0]["look_up"].as_bool()), (1, Some(false)), "it may still arrive: {of:?}");
    goes_on(&copy).await;
    hour(&copy).await;
    assert_eq!(copy.owes(1).await, PRICE);
    // Two hours later it is not there.
    sqlx::query("UPDATE billing.lost_payment SET asked_at = asked_at - interval '2 hours'").execute(&copy.pool).await.unwrap();
    sqlx::query("UPDATE billing.put_back_list SET read_at = read_at - interval '2 hours', asked_at = asked_at - interval '2 hours'")
        .execute(&copy.pool)
        .await
        .unwrap();
    gather(&copy).await;
    assert_eq!(now(&copy).await["unanswered"], 0);
    hour(&copy).await;
    assert_eq!(copy.owes(1).await, 0);
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_of_another_account_proves_nothing(pool: PgPool) {
    let (mut w, books) = at_stripe(pool, 2).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    books.lock().unwrap().taken.clear();
    billing::put_back::look(&program(&copy.app).await).await.unwrap();
    gather(&copy).await;
    let of = put_back(&copy).await;
    assert!(of["trouble"].as_str().unwrap().contains("another account"), "{of}");
    assert_eq!((resume(&copy, "").await.status, waiting(&copy).await.len()), (StatusCode::CONFLICT, 1));
    gone(copy).await;
}
