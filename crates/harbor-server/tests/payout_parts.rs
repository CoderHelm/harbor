//! A payout that comes in parts is in the books once and whole, wherever reading it stops: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use billing_help::{World, club, month, world};
use common::{app, program};
use harbor::app::{App, Work};
use harbor::billing::matching;
use harbor::billing::payments::{Heard, heard, heard_file, tell};
use harbor::billing::provider::{About, Answer, Ask, Notice, Paid, Payout, PayoutLine, What};
use harbor::billing::stops;
use harbor::watch::overdue;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
/// How many lines, and how many payouts, are told at once.
const LINES: usize = 3;
const PAYOUTS: usize = 2;

fn line(n: usize, kind: &str, provider_ref: Option<String>, gross_minor: i64) -> PayoutLine {
    let fee_minor = if kind == "payment" { 345 } else { 0 };
    PayoutLine { what: None, line_ref: format!("txn_{n}"), kind: kind.into(), provider_ref, payment_ref: None, gross_minor, fee_minor }
}

fn payout(name: &str, lines: Vec<PayoutLine>) -> Payout {
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
    Payout { provider_ref: name.into(), arrived_on: month().0, net_minor, currency: "USD".into(), lines }
}

/// What the members of a club paid, some lines nobody knows, and a fee.
async fn lines(w: &World, from: usize) -> Vec<PayoutLine> {
    let mut all = Vec::new();
    for n in 0..w.accounts.len() {
        all.push(line(from + n, "payment", w.last(n).await.2, PRICE));
    }
    all.push(line(from + 50, "payment", Some(format!("nobody_{from}")), 700));
    all.push(line(from + 51, "fee", None, -1_000));
    all
}

/// Every account of the ledger with what is in it, and every line of a payout.
async fn books(w: &World) -> (BTreeMap<String, i64>, Vec<(String, String, i64, Option<String>, i64)>) {
    let ledger: Vec<(String, i64)> = sqlx::query_as("SELECT ledger_code, sum(amount_minor)::bigint FROM billing.ledger_line WHERE club_id = $1 GROUP BY 1")
        .bind(w.club)
        .fetch_all(&w.pool)
        .await
        .unwrap();
    let lines = sqlx::query_as(
        "SELECT o.provider_ref, l.line_ref, l.gross_minor, l.problem, l.unmatched_minor FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id
         JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1 ORDER BY 1, 2",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    w.sound().await;
    (ledger.into_iter().collect(), lines)
}

async fn seen(w: &World) -> Value {
    w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await
}

async fn count(w: &World, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&w.pool).await.unwrap()
}

/// The provider outside the network, and what it paid out.
struct Bank {
    app: App,
    payouts: Vec<Payout>,
    asked: Vec<What>,
}

impl Bank {
    async fn new(w: &World, payouts: Vec<Payout>) -> Self {
        Self { app: App { work: Work::Queue, ..program(&w.app).await }, payouts, asked: Vec::new() }
    }

    async fn asks(&self, w: &World) {
        matching::ask_payouts(&self.app, w.club).await.unwrap();
    }

    fn says(&self, what: &What) -> Answer {
        fn some<T: Clone>(all: &[T], name: impl Fn(&T) -> &String, after: Option<&str>, most: usize) -> (Vec<T>, Option<String>) {
            let from = after.filter(|a| !a.is_empty()).map_or(0, |a| 1 + all.iter().position(|x| name(x) == a).unwrap());
            let part: Vec<T> = all[from..].iter().take(most).cloned().collect();
            let next = (from + part.len() < all.len()).then(|| name(part.last().unwrap()).clone());
            (part, next)
        }
        match what {
            What::Payouts { after, .. } => {
                let (part, next) = some(&self.payouts, |p| &p.provider_ref, after.as_deref(), PAYOUTS);
                let paid = |p: Payout| Paid { provider_ref: p.provider_ref, arrived_on: p.arrived_on, net_minor: p.net_minor, currency: p.currency };
                Answer::PayoutList { payouts: part.into_iter().map(paid).collect(), next }
            }
            What::PayoutLines(of) => {
                let p = self.payouts.iter().find(|p| p.provider_ref == of.payout).unwrap();
                let (lines, next) = some(&p.lines, |l| &l.line_ref, Some(&of.after), LINES);
                Answer::PayoutLines { lines, next }
            }
            _ => panic!("nobody asks for anything else"),
        }
    }

    /// The questions that wait, taken away.
    async fn questions(&self) -> Vec<Ask> {
        let mut all = Vec::new();
        for key in self.app.files.list("payments/asks").await.unwrap() {
            all.push(serde_json::from_slice(&self.app.files.get(&key).await.unwrap().unwrap()).unwrap());
            self.app.files.remove(&key).await.unwrap();
        }
        all
    }

    async fn leave(&self, ask: &Ask, said: Answer) -> Uuid {
        let answer = Uuid::now_v7();
        let h = Heard { ask: ask.clone(), said };
        self.app.files.put(&format!("payments/answers/{answer}.json"), serde_json::to_vec(&h).unwrap()).await.unwrap();
        answer
    }

    /// Answers one round of questions. False when there were none.
    async fn round(&mut self) -> bool {
        let asks = self.questions().await;
        for ask in &asks {
            self.asked.push(ask.what.clone());
            let answer = self.leave(ask, self.says(&ask.what)).await;
            assert!(heard_file(&self.app, answer, None).await.unwrap());
        }
        !asks.is_empty()
    }

    async fn all(&mut self) {
        while self.round().await {}
    }

    fn lists(&self) -> usize {
        self.asked.iter().filter(|w| matches!(w, What::Payouts { .. })).count()
    }
}

/// Three payouts of what five members paid. The last has a single line, and one has as many as fit in two parts.
async fn three(w: &World) -> Vec<Payout> {
    w.billed().await;
    let mut all = lines(w, 100).await;
    all.push(line(190, "other", None, 40));
    let last = all.split_off(7);
    let second = all.split_off(6);
    vec![payout("po_a", all), payout("po_b", second), payout("po_c", last)]
}

const PARTS: &str = "SELECT count(*) FROM billing.payout_part";
const READ_TO: &str = "SELECT count(*) FROM billing.provider_account WHERE club_id = $1 AND payouts_to IS NOT NULL";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn parts_come_to_the_same_as_the_whole_wherever_reading_stops(pool: PgPool) {
    let app = app(pool);
    let (w, at_once) = (world(app.clone(), &["good"; 5]).await, club(app, "b", &["good"; 5]).await);
    let whole = three(&at_once).await;
    assert_eq!(at_once.notice(About::Payouts(whole), "all").await, 200);
    let right = books(&at_once).await;

    let sent = three(&w).await;
    let mut bank = Bank::new(&w, sent.clone()).await;
    let (mut stopped, mut known) = (0, HashSet::new());
    bank.asks(&w).await;
    for hour in 0.. {
        assert!(hour < 200, "it never ends");
        let asks = bank.questions().await;
        if asks.is_empty() {
            if w.number(READ_TO).await == 1 {
                break;
            }
            // The question was lost with the program, and the regular work asks again.
            sqlx::query("UPDATE billing.payout_report SET asked_at = asked_at - interval '1 hour'").execute(&w.pool).await.unwrap();
            bank.asks(&w).await;
            continue;
        }
        assert_eq!(asks.len(), 1, "one question at a time");
        let answer = bank.leave(&asks[0], bank.says(&asks[0].what)).await;
        // Each time it gets one step further than the time before, and begins again. When the next question was lost that way, this
        // one comes once more, and then nothing stops it.
        let mut stop = if known.insert(serde_json::to_string(&asks[0].what).unwrap()) { 1 } else { usize::MAX };
        while stops::run(stop, heard_file(&bank.app, answer, None)).await.is_none() {
            w.nobody_at_a_run().await;
            stop += 1;
            stopped += 1;
            for (name, lines, net) in in_books(&w).await {
                let p = sent.iter().find(|p| p.provider_ref == name).unwrap();
                assert_eq!((lines as usize, net), (p.lines.len(), p.net_minor), "{name} is in the books, and not whole");
            }
            if !in_books(&w).await.len().eq(&3) {
                assert_eq!(w.number(READ_TO).await, 0, "hour {hour}, stop {}: not everything was read, and the club is told so", stop - 1);
            }
        }
    }
    assert!(stopped > 15, "{stopped}");
    assert_eq!(books(&w).await, right);
    let (parts, open) = (count(&w, PARTS).await, seen(&w).await["reading"].as_array().unwrap().len());
    assert_eq!((parts, open), (0, 0), "what was kept meanwhile is gone");
    assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'payout.arrived' AND subject_id IN (SELECT o.id FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1)").await, 3);

    // The next day only the list is asked for.
    bank.asked.clear();
    bank.asks(&w).await;
    bank.all().await;
    assert_eq!((bank.asked.len(), bank.lists()), (2, 2));
}

async fn in_books(w: &World) -> Vec<(String, i64, i64)> {
    sqlx::query_as(
        "SELECT o.provider_ref, (SELECT count(*) FROM billing.payout_line WHERE payout_id = o.id), o.net_minor FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_counts_once_and_never_for_another_reading(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let sent = three(&w).await;
    let mut bank = Bank::new(&w, sent[..1].to_vec()).await;
    bank.asks(&w).await;
    assert!(bank.round().await);
    let first = bank.questions().await.remove(0);
    let said = bank.says(&first.what);

    // The same part twice at once.
    let (one, two) = (bank.leave(&first, said.clone()).await, bank.leave(&first, said.clone()).await);
    let (a, b) = tokio::join!(heard_file(&bank.app, one, None), heard_file(&bank.app, two, None));
    assert!(a.unwrap() && b.unwrap());
    assert_eq!(count(&w, PARTS).await, 1);
    let kept: Value = sqlx::query_scalar("SELECT lines -> 0 FROM billing.payout_part").fetch_one(&w.pool).await.unwrap();
    let mut fields: Vec<&str> = kept.as_object().unwrap().keys().map(String::as_str).collect();
    fields.sort_unstable();
    assert_eq!(fields, ["fee_minor", "gross_minor", "kind", "line_ref", "payment_ref", "provider_ref", "what"], "nothing is kept but what is booked");

    // The provider does not know the last line any more, so it is read from the beginning.
    let second = bank.questions().await;
    assert_eq!(second.len(), 1, "one question follows, however often the part came");
    let no = Answer::refused("No such balance transaction.");
    let answer = bank.leave(&second[0], no).await;
    heard_file(&bank.app, answer, None).await.unwrap();
    assert_eq!((count(&w, PARTS).await, bank.questions().await.len()), (0, 0));
    assert_eq!(seen(&w).await["reading"][0]["why"], "No such balance transaction.");
    bank.asks(&w).await;
    assert!(bank.round().await);
    let anew = bank.questions().await.remove(0);
    let (What::PayoutLines(old), What::PayoutLines(new)) = (&first.what, &anew.what) else { panic!() };
    assert_eq!((old.report == new.report, old.reading == new.reading, new.after.as_str()), (true, false, ""));

    // Parts of the earlier reading come late, with other lines in them.
    let other = Answer::PayoutLines { lines: vec![line(7, "payment", None, 5)], next: None };
    for late in [&first, &second[0]] {
        let answer = bank.leave(late, other.clone()).await;
        heard_file(&bank.app, answer, None).await.unwrap();
    }
    assert_eq!((count(&w, PARTS).await, in_books(&w).await.len()), (0, 0));

    let answer = bank.leave(&anew, bank.says(&anew.what)).await;
    heard_file(&bank.app, answer, None).await.unwrap();
    bank.all().await;
    assert_eq!(in_books(&w).await, [("po_a".to_string(), sent[0].lines.len() as i64, sent[0].net_minor)]);
    assert_eq!((count(&w, PARTS).await, books(&w).await.0["bank"]), (0, sent[0].net_minor));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn clubs_with_one_key_are_read_once(pool: PgPool) {
    let app = app(pool);
    let (a, b) = (world(app.clone(), &["good"; 3]).await, club(app, "b", &["good"; 3]).await);
    for w in [&a, &b] {
        w.billed().await;
    }
    sqlx::query("UPDATE billing.provider_account SET provider = 'stripe', key_name = 'shared'").execute(&a.pool).await.unwrap();
    let (mut all, of_b) = (lines(&a, 100).await, lines(&b, 200).await);
    let own = |lines: &[PayoutLine]| lines.iter().take(3).map(|l| l.gross_minor - l.fee_minor).sum::<i64>();
    let parts = (own(&all), own(&of_b));
    all.extend(of_b);
    let sent = payout("po_shared", all);
    let mut bank = Bank::new(&a, vec![sent.clone()]).await;
    tokio::join!(bank.asks(&a), bank.asks(&b));
    assert!(bank.round().await && bank.round().await);
    assert_eq!(bank.lists(), 1);
    // Both see that something is still being read, and neither what it comes to.
    for w in [&a, &b] {
        let reading = seen(w).await["reading"].clone();
        assert_eq!((reading.as_array().unwrap().len(), reading[0].get("net_minor")), (1, None));
    }
    tokio::join!(bank.asks(&a), bank.asks(&b));
    bank.all().await;
    let lines = bank.asked.iter().filter(|w| matches!(w, What::PayoutLines(_))).count();
    assert_eq!(lines, sent.lines.len().div_ceil(LINES), "nothing is asked twice");
    assert_eq!((books(&a).await.0["bank"], books(&b).await.0["bank"]), parts);
    let waits: Vec<(String, Option<String>, i64)> =
        sqlx::query_as("SELECT line_ref, provider_ref, gross_minor FROM billing.shared_line WHERE provider_account_id IS NULL ORDER BY line_ref")
            .fetch_all(&a.pool)
            .await
            .unwrap();
    assert_eq!(waits.iter().map(|l| (l.0.as_str(), l.2)).collect::<Vec<_>>(), [("txn_150", 700), ("txn_151", -1_000), ("txn_250", 700), ("txn_251", -1_000)]);
    assert_eq!(parts.0 + parts.1 + 2 * (700 - 345 - 1_000), sent.net_minor);
    assert_eq!((a.number(READ_TO).await, b.number(READ_TO).await), (1, 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payouts_nobody_could_read_are_said_after_two_days(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let sent = three(&w).await;
    sqlx::query("UPDATE billing.provider_account SET provider = 'stripe', key_name = 'one'").execute(&w.pool).await.unwrap();
    let mut bank = Bank::new(&w, sent).await;
    let old = "UPDATE billing.provider_account SET payouts_to = date_trunc('day', now()) - interval '3 days 1 hour'";
    let refused = Answer::refused("This key may not read payouts.");
    bank.asks(&w).await;
    for ask in bank.questions().await {
        let answer = bank.leave(&ask, refused.clone()).await;
        heard_file(&bank.app, answer, None).await.unwrap();
    }
    assert_eq!((overdue(&bank.app).await.unwrap(), &seen(&w).await["not_read"]), (vec![], &json!([])));
    sqlx::query(old).execute(&w.pool).await.unwrap();
    assert_eq!(overdue(&bank.app).await.unwrap(), [("payouts_missing", 1)]);
    let said = seen(&w).await["not_read"].clone();
    assert_eq!((&said[0]["provider"], &said[0]["why"], said[0]["read_to"].is_string()), (&json!("Stripe"), &json!("This key may not read payouts."), true));

    // The list can be read, and the lines cannot. That is no better.
    bank.asks(&w).await;
    assert!(bank.round().await && bank.round().await);
    let ask = bank.questions().await.remove(0);
    let answer = bank.leave(&ask, Answer::Unknown { why: "Stripe has trouble.".into() }).await;
    heard_file(&bank.app, answer, None).await.unwrap();
    assert_eq!(overdue(&bank.app).await.unwrap(), [("payouts_missing", 1)]);
    let reading = seen(&w).await["reading"].clone();
    assert_eq!(reading.as_array().unwrap().iter().filter(|r| r["why"] == "Stripe has trouble." && r["late"] == false).count(), 1);
    // One that has trouble holds none of the others up.
    bank.asks(&w).await;
    assert!(bank.round().await && bank.round().await);
    let next = bank.questions().await.remove(0);
    let (What::PayoutLines(was), What::PayoutLines(now)) = (&ask.what, &next.what) else { panic!() };
    assert_ne!(was.payout, now.payout);
    let answer = bank.leave(&next, bank.says(&next.what)).await;
    heard_file(&bank.app, answer, None).await.unwrap();
    bank.all().await;
    assert_eq!((in_books(&w).await.len(), overdue(&bank.app).await.unwrap(), &seen(&w).await["not_read"]), (3, vec![], &json!([])));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_report_that_could_not_be_read_stays_listed_until_it_was(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let sent = three(&w).await;
    let app = program(&w.app).await;
    let account = w.provider().await.0;
    let name = "REPORT_AVAILABLE:settlement_detail_report_batch_7.csv:true";
    let hears = |said: Answer| {
        let what = What::Notice { headers: HashMap::new(), body: String::new() };
        let ask = Ask { id: Uuid::now_v7(), provider_account: account, provider: "demo".into(), key_name: String::new(), settings: json!({}), what };
        let app = &app;
        async move { heard(app, &Heard { ask, said }).await.unwrap() }
    };
    for _ in 0..2 {
        hears(Answer::NoReport { notice: name.into(), why: "The provider would not give the report. It answered 403.".into() }).await;
    }
    let reading = seen(&w).await["reading"].clone();
    assert_eq!((reading.as_array().unwrap().len(), &reading[0]["why"]), (1, &json!("The provider would not give the report. It answered 403.")));
    sqlx::query("UPDATE billing.payout_report SET arrived_at = now() - interval '3 hours'").execute(&w.pool).await.unwrap();
    assert_eq!(overdue(&app).await.unwrap(), [("payouts_missing", 1)]);

    let notice = |id: &str| {
        Answer::Notices(vec![Notice { id: id.into(), kind: "REPORT_AVAILABLE".into(), about: About::Payouts(sent.clone()), seen: Default::default() }])
    };
    hears(notice("REPORT_AVAILABLE:settlement_detail_report_batch_8.csv:true")).await;
    assert_eq!(overdue(&app).await.unwrap(), [("payouts_missing", 1)], "another report says nothing about this one");
    hears(notice(name)).await;
    assert_eq!((overdue(&app).await.unwrap(), in_books(&w).await.len()), (vec![], 3));
}

type Pages = Arc<Mutex<Vec<String>>>;

/// Stripe with one payout of `LONG` lines, a hundred at a time.
const LONG: usize = 12_050;

async fn transactions(State(pages): State<Pages>, Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let from = q.get("starting_after").map_or(0, |a| 1 + a.trim_start_matches("txn_").parse::<usize>().unwrap());
    pages.lock().unwrap().push(q.get("starting_after").cloned().unwrap_or_default());
    let one = |n: usize| json!({ "id": format!("txn_{n}"), "type": if n == 0 { "payout" } else { "charge" }, "amount": 100, "fee": 3, "source": { "id": format!("ch_{n}"), "object": "charge", "payment_intent": format!("pi_{n}") } });
    let to = (from + 100).min(LONG + 1);
    Json(json!({ "data": (from..to).map(one).collect::<Vec<_>>(), "has_more": to <= LONG }))
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_long_payout_is_read_from_stripe_page_after_page(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let pages = Pages::default();
    let paid = json!({ "data": [{ "id": "po_long", "amount": LONG as i64 * 97, "currency": "usd", "arrival_date": chrono::Utc::now().timestamp() - 86_400 }], "has_more": false });
    let routes = Router::new().route("/payouts", get(|| async { Json(paid) })).route("/balance_transactions", get(transactions)).with_state(pages.clone());
    let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", at.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(at, routes).await.unwrap() });
    sqlx::query("UPDATE billing.provider_account SET provider = 'stripe', key_name = 'one', settings = $1")
        .bind(json!({ "test_host": host, "test_keys": { "api_key": "sk_test_1" } }))
        .execute(&w.pool)
        .await
        .unwrap();
    let app = App { work: Work::Queue, ..program(&w.app).await };
    matching::ask_payouts(&app, w.club).await.unwrap();
    let mut told = 0;
    loop {
        let asks = app.files.list("payments/asks").await.unwrap();
        let Some(key) = asks.first() else { break };
        tell(&app.files, &HashMap::new(), key).await.unwrap();
        for key in app.files.list("payments/answers").await.unwrap() {
            let id = key.trim_start_matches("payments/answers/").trim_end_matches(".json");
            heard_file(&app, id.parse().unwrap(), None).await.unwrap();
        }
        told += 1;
    }
    let pages = pages.lock().unwrap().clone();
    assert_eq!((told, pages.len()), (4, 121), "a list, and three parts of the lines");
    assert_eq!((pages[0].as_str(), pages[1].as_str(), pages[50].as_str()), ("", "txn_99", "txn_4999"));
    assert_eq!(in_books(&w).await, [("po_long".to_string(), LONG as i64, LONG as i64 * 97)]);
    assert_eq!(books(&w).await.0["bank"], LONG as i64 * 97);
}
