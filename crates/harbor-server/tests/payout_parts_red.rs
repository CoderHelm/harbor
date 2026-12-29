#![allow(dead_code, unused_imports)]
// A payout that comes in parts is in the books once and whole, wherever reading it stops: docs/spec/10-billing.md.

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
async fn counted_over_all_clubs(pool: PgPool) {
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
                assert_eq!(count(&w, "SELECT count(*) FROM billing.provider_account WHERE payouts_to IS NOT NULL").await, 0, "hour {hour}, stop {}: not everything was read, and the club is told so", stop - 1);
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn told_too_early(pool: PgPool) {
    let app = app(pool);
    let (w, at_once) = (world(app.clone(), &["good"; 5]).await, club(app, "b", &["good"; 5]).await);
    let whole = three(&at_once).await;
    assert_eq!(at_once.notice(About::Payouts(whole), "all").await, 200);
    let right = books(&at_once).await;

    let sent = three(&w).await;
    let mut bank = Bank::new(&w, sent.clone()).await;
    let (mut stopped, mut known) = (0, HashSet::new());
    sqlx::raw_sql("CREATE FUNCTION public.ahead() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.payouts_to := NEW.payouts_listed_to; RETURN NEW; END $$;
                   CREATE TRIGGER ahead BEFORE UPDATE OF payouts_listed_to ON billing.provider_account FOR EACH ROW EXECUTE FUNCTION public.ahead()").execute(&w.pool).await.unwrap();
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

