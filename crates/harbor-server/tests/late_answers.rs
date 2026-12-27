//! A provider that takes its time: whoever pressed hears within ten seconds, and the question is asked to its end without them.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use adyen_help::{ACCOUNT, Fake};
use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, world};
use common::{Client, app, with_person};
use harbor::app::{App, Job, Work};
use harbor::asking::Asking;
use harbor::billing::payments::{Heard, heard};
use harbor::billing::provider::{About, Answer, Ask, Notice, What};
use harbor::files::Files;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Notify;
use uuid::Uuid;

const OWED: i64 = 5_000;
const TEN_SECONDS: Duration = Duration::from_secs(10);

/// A server that asks Adyen itself, and one member who owes something and has a card there.
struct Late {
    w: World,
    fake: Fake,
}

/// `card` is the name of the card at the stand-in, and `at_most` how long a request waits.
async fn late(pool: PgPool, card: &str, at_most: Option<Duration>) -> Late {
    let w = world(app(pool), &["good"]).await;
    let fake = Fake::start().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'adyen', token_ref = $1, payer_ref = 'SHOP1'").bind(card).execute(&w.pool).await.unwrap();
    fake.holds(ACCOUNT, "SHOP1", card, "1001");
    fake.switch_on(&w.pool, w.club, ACCOUNT, &["card", "bank"]).await;
    let asking = at_most.map(Asking::answers_within).unwrap_or_default();
    let app = App { work: Work::Here, asking, ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    let w = World { app, desk, ..w };
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": OWED }] })).await;
    Late { w, fake }
}

const SOON: Option<Duration> = Some(Duration::from_millis(500));

impl Late {
    /// The next thing asked for is done at the provider, and its answer waits until it is let go.
    fn holds_the_answer(&self) -> Arc<(Notify, Notify)> {
        let late = Arc::new((Notify::new(), Notify::new()));
        self.fake.books.lock().unwrap().late = Some(late.clone());
        late
    }

    fn pay(&self) -> Value {
        json!({ "account_id": self.w.accounts[0], "amount_minor": OWED, "how": "stored", "again": true, "more_than_owed": true })
    }

    /// Presses, and has an answer in time while the provider has given none.
    async fn press(&self, path: &str, body: Value) -> (Value, Arc<(Notify, Notify)>) {
        let late = self.holds_the_answer();
        let said = in_time(self.w.ask("POST", path, body)).await;
        assert!(said.status.is_success(), "{} {}", said.status, said.body);
        is_held(&late).await;
        assert_eq!(self.w.app.asking.open(), 1, "it is still being asked");
        (said.body, late)
    }

    async fn state(&self, payment: Uuid) -> String {
        sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&self.w.pool).await.unwrap()
    }

    /// Waits until a payment has this state.
    async fn becomes(&self, payment: Uuid, state: &str) {
        until(async || self.state(payment).await == state).await;
    }

    fn asks(&self) -> usize {
        self.fake.books.lock().unwrap().asks
    }
}

/// The provider has done it, and holds its answer.
async fn is_held(late: &(Notify, Notify)) {
    tokio::time::timeout(TEN_SECONDS, late.0.notified()).await.expect("the provider was not asked");
}

async fn in_time<T>(press: impl Future<Output = T>) -> T {
    tokio::time::timeout(TEN_SECONDS, press).await.expect("no answer within ten seconds")
}

async fn until(mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..600 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it did not come to that in half a minute");
}

fn id(of: &Value) -> Uuid {
    of["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_is_answered_in_time_and_taken_once(pool: PgPool) {
    let l = late(pool, "TOK1", None).await;
    let (said, late) = l.press("/v1/payments", l.pay()).await;
    assert_eq!((said["state"].as_str(), l.fake.taken().len()), (Some("sent"), 1), "on its way, and no error");
    // Whoever presses again, with the first question still open.
    for _ in 0..2 {
        assert_eq!(in_time(l.w.ask("POST", "/v1/payments", l.pay())).await.status, StatusCode::CONFLICT);
    }
    assert_eq!((l.fake.taken().len(), l.asks()), (1, 1));
    late.1.notify_one();
    l.becomes(id(&said), "paid").await;
    assert_eq!((l.fake.taken().len(), l.asks(), l.w.owes(0).await), (1, 1, 0));
    until(async || l.w.app.asking.open() == 0).await;
    l.w.sound().await;
}

/// The same when nothing is late: the answer is the real one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_is_there_is_given(pool: PgPool) {
    let l = late(pool, "TOK1", None).await;
    let said = l.w.done("POST", "/v1/payments", l.pay()).await;
    assert_eq!((said["state"].as_str(), l.w.app.asking.open()), (Some("paid"), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_is_answered_in_time_and_given_once(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let paid = l.w.done("POST", "/v1/payments", l.pay()).await;
    l.becomes(id(&paid), "paid").await;
    until(async || l.w.app.asking.open() == 0).await;
    let (path, back) = (format!("/v1/payments/{}/refunds", id(&paid)), json!({ "amount_minor": OWED, "reason": "Locker was full", "owes_less": true }));
    let (_, late) = l.press(&path, back.clone()).await;
    let number = "SELECT provider_ref IS NOT NULL FROM billing.refund";
    let known = async || sqlx::query_scalar::<_, bool>(number).fetch_all(&l.w.pool).await.unwrap();
    assert_eq!(known().await, [false], "one refund, and no answer about it yet");
    assert!(!in_time(l.w.ask("POST", &path, back)).await.status.is_success());
    late.1.notify_one();
    until(async || known().await == [true]).await;
    let given = l.fake.books.lock().unwrap().refunds.len();
    assert_eq!((given, l.asks()), (1, 2), "the charge and one refund");
    l.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn storing_a_card_is_answered_in_time(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let (said, late) = l.press(&format!("/v1/billing/accounts/{}/methods", l.w.accounts[0]), json!({ "kind": "card" })).await;
    assert_eq!((said["state"].as_str(), said["url"].as_str()), (Some("asked"), None));
    late.1.notify_one();
    let path = format!("/v1/billing/setups/{}", id(&said));
    until(async || l.w.get(&path).await["state"] == "ready").await;
    assert_eq!(l.fake.books.lock().unwrap().sessions.len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_to_pay_on_is_answered_in_time(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let made = l.w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", l.w.accounts[0]), json!({ "kind": "card" })).await;
    let secret = json!({ "secret": made["url"].as_str().unwrap().split_once('#').unwrap().1 });
    let (payer, late) = (Client::new(&l.w.app), l.holds_the_answer());
    let open = in_time(payer.send("POST", "/v1/method-links/open", Some(secret.clone()))).await;
    is_held(&late).await;
    assert_eq!((open.status, open.body["state"].as_str(), l.w.app.asking.open()), (StatusCode::OK, Some("asked"), 1));
    // Whoever opens it twice gets the same page.
    in_time(payer.send("POST", "/v1/method-links/open", Some(secret.clone()))).await;
    late.1.notify_one();
    until(async || payer.send("POST", "/v1/method-links/read", Some(secret.clone())).await.body["state"] == "ready").await;
    assert_eq!(l.fake.books.lock().unwrap().pages.len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_reader_is_answered_in_time(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let provider: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE state = 'on'").fetch_one(&l.w.pool).await.unwrap();
    let reader = json!({ "provider_account_id": provider, "device": "V400m-324688179", "name": "Front desk" });
    let reader = id(&l.w.done("POST", &format!("/v1/clubs/{}/terminals", l.w.club), reader).await);
    let (path, pay) = (format!("/v1/terminals/{reader}/payments"), json!({ "account_id": l.w.accounts[0], "amount_minor": OWED }));
    let (said, late) = l.press(&path, pay.clone()).await;
    assert_eq!(said["state"], "sent");
    assert_eq!(in_time(l.w.ask("POST", &path, pay)).await.status, StatusCode::CONFLICT);
    let cash = json!({ "account_id": l.w.accounts[0], "amount_minor": OWED, "how": "cash", "even_if_open": true });
    let no = in_time(l.w.ask("POST", "/v1/payments", cash)).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("being_asked")));
    assert!(no.body["detail"].as_str().unwrap().starts_with("The card reader is waiting"));
    late.1.notify_one();
    l.becomes(id(&said), "paid").await;
    let at_reader = l.fake.books.lock().unwrap().terminal.len();
    assert_eq!((at_reader, l.w.owes(0).await), (1, 0));
    l.w.sound().await;
}

/// The provider says that the card is gone while the first question is open, and that question ends without an answer. It is
/// not asked again.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_is_stopped_meanwhile_is_not_repeated(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    l.fake.books.lock().unwrap().lose.insert("SHOP1".into());
    let (said, late) = l.press("/v1/payments", l.pay()).await;
    let told = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE provider = 'adyen'").fetch_one(&l.w.pool).await.unwrap();
    let gone = About::Gone { token: "TOK1".into(), payer: Some("SHOP1".into()) };
    let news = Notice { id: "GONE1".into(), kind: "news".into(), about: gone, seen: Default::default() };
    let what = What::Notice { headers: HashMap::new(), body: String::new() };
    let ask = Ask { id: Uuid::now_v7(), provider_account: told, provider: "adyen".into(), key_name: "pretend".into(), settings: json!({}), what };
    heard(&crate::common::program(&l.w.app).await, &Heard { ask, said: Answer::Notices(vec![news]) }).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.payment_method WHERE ended_at IS NULL").fetch_one(&l.w.pool).await.unwrap();
    assert_eq!((left, l.state(id(&said)).await.as_str()), (0, "sent"), "the card is gone before the answer is");
    late.1.notify_one();
    l.becomes(id(&said), "unknown").await;
    until(async || l.w.app.asking.open() == 0).await;
    assert_eq!((l.asks(), l.fake.taken().len()), (1, 1));
    // The payer is still held, since nobody knows how it ended.
    let cash = json!({ "account_id": l.w.accounts[0], "amount_minor": OWED, "how": "cash", "again": true });
    assert_eq!(l.w.ask("POST", "/v1/payments", cash).await.status, StatusCode::CONFLICT);
}

/// What is owed is read again before a question is repeated, also when nobody has written a mark.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_repeat_reads_again_what_is_owed(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    l.fake.books.lock().unwrap().lose.insert("SHOP1".into());
    let (said, late) = l.press("/v1/payments", l.pay()).await;
    sqlx::query("UPDATE billing.payment_method SET is_default = false, ended_at = now()").execute(&l.w.pool).await.unwrap();
    late.1.notify_one();
    l.becomes(id(&said), "unknown").await;
    until(async || l.w.app.asking.open() == 0).await;
    assert_eq!((l.asks(), l.fake.taken().len()), (1, 1));
    assert!(l.w.app.files.get(&format!("payments/stopped/{}", id(&said))).await.unwrap().is_some());
}

/// The first answer is lost, and the second question is out. Cash waits for it, and nothing is taken twice.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_waits_for_the_round_that_is_running(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    l.fake.books.lock().unwrap().lose.insert("SHOP1".into());
    let (said, first) = l.press("/v1/payments", l.pay()).await;
    let cash = json!({ "account_id": l.w.accounts[0], "amount_minor": OWED, "how": "cash", "again": true, "even_if_open": true });
    let refused = async || {
        let no = in_time(l.w.ask("POST", "/v1/payments", cash.clone())).await;
        assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("being_asked")));
    };
    refused().await;
    let second = l.holds_the_answer();
    first.1.notify_one();
    // Between two tries too.
    refused().await;
    is_held(&second).await;
    refused().await;
    second.1.notify_one();
    l.becomes(id(&said), "paid").await;
    let after = l.w.ask("POST", "/v1/payments", cash).await;
    assert!(!after.status.is_success(), "nothing is owed any more");
    assert_eq!((l.fake.taken().len(), l.w.owes(0).await, l.w.credit(0).await), (1, 0, 0));
    l.w.sound().await;
}

/// While the card is there the same question is repeated, under the same key.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_is_lost_is_asked_for_again_behind(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    l.fake.books.lock().unwrap().lose.insert("SHOP1".into());
    let (said, late) = l.press("/v1/payments", l.pay()).await;
    late.1.notify_one();
    l.becomes(id(&said), "paid").await;
    assert_eq!((l.asks(), l.fake.taken().len(), l.w.owes(0).await), (2, 1, 0));
    l.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_no_that_comes_after_everybody_has_left_is_listed(pool: PgPool) {
    let l = late(pool, "poor", SOON).await;
    let (said, late) = l.press("/v1/payments", l.pay()).await;
    let list = format!("/v1/billing/failures?payment_id={}", id(&said));
    assert_eq!((said["state"].as_str(), l.w.get(&list).await), (Some("sent"), json!([])));
    late.1.notify_one();
    l.becomes(id(&said), "declined").await;
    let listed = l.w.get(&list).await;
    assert_eq!((listed.as_array().unwrap().len(), listed[0]["payment_id"].as_str()), (1, said["id"].as_str()));
    assert_eq!((l.fake.taken().len(), l.w.owes(0).await), (0, OWED));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn stopping_waits_for_what_is_being_asked_and_not_for_ever(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let (said, late) = l.press("/v1/payments", l.pay()).await;
    let begun = Instant::now();
    assert_eq!(l.w.app.asking.end(Duration::from_millis(300)).await, 1, "one had no answer");
    assert!(begun.elapsed() < Duration::from_secs(5));
    // Nothing new is asked from here on.
    let card = in_time(l.w.ask("POST", &format!("/v1/billing/accounts/{}/methods", l.w.accounts[0]), json!({ "kind": "card" }))).await;
    assert_eq!((card.status, l.fake.books.lock().unwrap().sessions.len()), (StatusCode::SERVICE_UNAVAILABLE, 0));
    late.1.notify_one();
    assert_eq!(l.w.app.asking.end(TEN_SECONDS).await, 0);
    assert_eq!(l.state(id(&said)).await, "paid", "it is written down before the wait is over");
}

/// Harbor as a program of its own, on the database and files of a test.
struct Program {
    child: Child,
    at: String,
}

impl Drop for Program {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

impl Program {
    async fn start(l: &Late) -> Self {
        let Files::Folder(files) = &l.w.app.files else { unreachable!() };
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let database = sqlx::ConnectOptions::to_url_lossy(l.w.pool.connect_options().as_ref());
        let child = Command::new(env!("CARGO_BIN_EXE_harbor"))
            .args(["serve", "--listen", &free.to_string()])
            .env("DATABASE_URL", database.as_str())
            .env("HARBOR_FILES", files)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let it = Self { child, at: format!("http://{free}") };
        until(async || reqwest::get(format!("{}/v1/health", it.at)).await.is_ok_and(|r| r.status().is_success())).await;
        it
    }

    async fn charge(&self, l: &Late) -> Value {
        let mut ask = reqwest::Client::new().post(format!("{}/v1/payments", self.at)).header("idempotency-key", Uuid::now_v7().to_string());
        for (name, value) in &l.w.desk.headers {
            ask = ask.header(name, value);
        }
        let said = tokio::time::timeout(TEN_SECONDS, ask.json(&l.pay()).send()).await.expect("no answer within ten seconds").unwrap();
        assert_eq!(said.status().as_u16(), 201);
        said.json().await.unwrap()
    }

    /// What whoever looks after a server does to end it.
    fn is_told_to_stop(&self) {
        assert!(Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status().unwrap().success());
    }

    fn has_ended(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_server_that_is_told_to_stop_writes_the_answer_down_first(pool: PgPool) {
    let l = late(pool, "TOK1", None).await;
    let mut harbor = Program::start(&l).await;
    let late = l.holds_the_answer();
    let said = harbor.charge(&l).await;
    assert_eq!(said["state"], "sent");
    harbor.is_told_to_stop();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!harbor.has_ended(), "it waits for the answer");
    late.1.notify_one();
    until(async || harbor.has_ended()).await;
    assert_eq!((l.state(id(&said)).await.as_str(), l.fake.taken().len(), l.w.owes(0).await), ("paid", 1, 0));
}

/// The server is gone from one moment to the next. The hourly work finds the payment, and the money is taken once.
async fn cut_off(pool: PgPool, money_moved: bool) {
    let l = late(pool, "TOK1", None).await;
    let harbor = Program::start(&l).await;
    let held = l.holds_the_answer();
    if !money_moved {
        let mut books = l.fake.books.lock().unwrap();
        books.late = None;
        books.wait = Some(held);
    }
    let said = harbor.charge(&l).await;
    assert_eq!((said["state"].as_str(), l.fake.taken().len()), (Some("sent"), usize::from(money_moved)));
    drop(harbor);
    assert_eq!(l.state(id(&said)).await, "sent");
    assert_eq!(l.w.ask("POST", "/v1/payments", l.pay()).await.status, StatusCode::CONFLICT, "nobody charges it once more");
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '1 hour'").execute(&l.w.pool).await.unwrap();
    common::marks_are_old(&l.w.app.files);
    for _ in 0..2 {
        harbor::billing::daily(&common::program(&l.w.app).await).await;
        l.becomes(id(&said), "paid").await;
        assert_eq!((l.fake.taken().len(), l.w.owes(0).await), (1, 0));
    }
    l.w.sound().await;
}

/// A payment that was cut off an hour ago, and that nobody has asked about since.
async fn left_open(l: &Late) -> Uuid {
    l.fake.books.lock().unwrap().mute = true;
    let said = l.w.ask("POST", "/v1/payments", l.pay()).await;
    until(async || l.w.app.asking.open() == 0).await;
    l.fake.books.lock().unwrap().mute = false;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '1 hour'").execute(&l.w.pool).await.unwrap();
    common::marks_are_old(&l.w.app.files);
    id(&said.body)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_server_does_the_hourly_work_and_the_other_leaves_it_out(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let payment = left_open(&l).await;
    let asks = l.asks();
    let mut other = l.w.pool.acquire().await.unwrap();
    let key = harbor::db::lock_key(harbor::app::HOURLY);
    assert!(sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut *other).await.unwrap());
    let app = common::program(&l.w.app).await;
    in_time(app.run(Job::Tidy, None)).await.unwrap();
    assert_eq!((l.state(payment).await == "paid", l.asks()), (false, asks), "another server is at it");
    sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut *other).await.unwrap();
    for _ in 0..2 {
        // It is free again after each time.
        app.run(Job::Tidy, None).await.unwrap();
        l.becomes(payment, "paid").await;
    }
    assert_eq!((l.fake.taken().len(), l.w.owes(0).await), (1, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fault_in_one_part_of_the_hourly_work_does_not_hold_up_the_payments(pool: PgPool) {
    let l = late(pool, "TOK1", SOON).await;
    let payment = left_open(&l).await;
    sqlx::query("ALTER TABLE platform.sign_in_link RENAME TO out_of_the_way").execute(&l.w.pool).await.unwrap();
    assert!(common::program(&l.w.app).await.run(Job::Tidy, None).await.is_err(), "it is said that not all was done");
    l.becomes(payment, "paid").await;
    assert_eq!((l.fake.taken().len(), l.w.owes(0).await), (1, 0));
}

/// Two servers are up again on the same database, and nobody does anything there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn servers_ask_by_themselves_what_became_of_a_payment(pool: PgPool) {
    let l = late(pool, "TOK1", None).await;
    let harbor = Program::start(&l).await;
    l.holds_the_answer();
    let said = harbor.charge(&l).await;
    drop(harbor);
    assert_eq!(l.state(id(&said)).await, "sent");
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '1 hour'").execute(&l.w.pool).await.unwrap();
    common::marks_are_old(&l.w.app.files);
    let _up = (Program::start(&l).await, Program::start(&l).await);
    let begun = Instant::now();
    while l.state(id(&said)).await != "paid" {
        assert!(begun.elapsed() < Duration::from_secs(120), "it is still open");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!((l.fake.taken().len(), l.w.owes(0).await), (1, 0));
    l.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_server_that_is_cut_off_after_the_money_moved_takes_it_once(pool: PgPool) {
    cut_off(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_server_that_is_cut_off_before_the_money_moved_takes_it_once(pool: PgPool) {
    cut_off(pool, false).await;
}
