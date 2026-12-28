//! A payout report is in the books once and whole, however often it comes and wherever reading it stops: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use billing_help::{World, club, dispute, month, world};
use common::{app, program};
use harbor::app::{App, Job, Work};
use harbor::billing::matching;
use harbor::billing::payments::{Heard, heard_file};
use harbor::billing::provider::{About, Answer, Ask, Notice, Payout, PayoutLine, What};
use harbor::billing::stops;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn line(n: usize, kind: &str, provider_ref: Option<String>, gross_minor: i64) -> PayoutLine {
    let fee_minor = if kind == "payment" { 345 } else { 0 };
    PayoutLine { what: None, line_ref: n.to_string(), kind: kind.into(), provider_ref, payment_ref: None, gross_minor, fee_minor }
}

fn payout(name: &str, lines: Vec<PayoutLine>) -> Payout {
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
    Payout { provider_ref: name.into(), arrived_on: month().0, net_minor, currency: "USD".into(), lines }
}

/// Five members who paid. The third has the money back, and the bank of the fourth took it back.
async fn paid(w: &World) -> Vec<PayoutLine> {
    w.billed().await;
    let mut paid = Vec::new();
    for n in 0..5 {
        paid.push(w.last(n).await);
    }
    w.done("POST", &format!("/v1/payments/{}/refunds", paid[2].0), json!({ "reason": "Moved away" })).await;
    assert_eq!(w.notice(dispute(paid[3].0, PRICE, "open"), "dispute").await, 200);
    let refund: Option<String> = sqlx::query_scalar("SELECT r.provider_ref FROM billing.refund r WHERE r.payment_id = $1 AND r.state = 'done'")
        .bind(paid[2].0)
        .fetch_one(&w.pool)
        .await
        .unwrap();
    let of = |n: usize| paid[n].2.clone();
    let taken_back = Some(format!("dp_{}", paid[3].0.simple()));
    [
        ("payment", of(0), PRICE),
        ("payment", of(1), PRICE - 200),
        ("payment", of(0), PRICE),
        ("refund", refund.clone(), -PRICE),
        ("dispute", taken_back.clone(), -PRICE),
        ("refund", refund, PRICE),
        ("dispute", taken_back, -PRICE),
        ("payment", Some("demo_nobody".into()), 700),
        ("fee", None, -1_000),
        ("adjustment", Some("adj_1".into()), 333),
        ("payment", None, 50),
        ("payment", of(2), PRICE),
        ("payment", of(3), PRICE),
        ("payment", of(4), PRICE),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (kind, provider_ref, gross))| line(n, kind, provider_ref, gross))
    .collect()
}

/// Every account of the ledger with what is in it, and every line with why it does not match and what is held for it.
type Books = (BTreeMap<String, i64>, Vec<(String, i64, Option<String>, i64)>);

async fn books(w: &World) -> Books {
    let ledger: Vec<(String, i64)> = sqlx::query_as("SELECT ledger_code, sum(amount_minor)::bigint FROM billing.ledger_line WHERE club_id = $1 GROUP BY 1")
        .bind(w.club)
        .fetch_all(&w.pool)
        .await
        .unwrap();
    let lines = sqlx::query_as(
        "SELECT l.kind, l.gross_minor, l.problem, l.unmatched_minor FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
         WHERE v.club_id = $1 ORDER BY length(l.line_ref), l.line_ref, l.id",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    (ledger.into_iter().collect(), lines)
}

/// The payouts that are in, each with how many lines it has. Whatever is in has to be whole.
async fn whole(w: &World, sent: &[Payout]) -> usize {
    let there: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT o.provider_ref, (SELECT count(*) FROM billing.payout_line WHERE payout_id = o.id), (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE kind = 'payout' AND source_id = o.id AND ledger_code = 'bank')
         FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    for (name, lines, bank) in &there {
        let p = sent.iter().find(|p| p.provider_ref == *name).unwrap();
        assert_eq!((*lines as usize, *bank), (p.lines.len(), p.net_minor), "{name}");
    }
    w.sound().await;
    there.len()
}

/// Two ways a report comes: as the answer to a question, and as a notice of the provider.
#[derive(Clone, Copy, Debug)]
enum Comes {
    Asked,
    Sent,
}

/// Leaves the report where the function that speaks to the provider leaves it.
async fn leave(w: &World, comes: Comes, payouts: Vec<Payout>) -> Uuid {
    let provider = w.provider().await.0;
    let (ask, said) = match comes {
        Comes::Asked => {
            let app = App { work: Work::Queue, ..program(&w.app).await };
            matching::ask_payouts(&app, w.club).await.unwrap();
            let key = app.files.list("payments/asks").await.unwrap().remove(0);
            let ask: Ask = serde_json::from_slice(&app.files.get(&key).await.unwrap().unwrap()).unwrap();
            app.files.remove(&key).await.unwrap();
            (ask, Answer::Payouts(payouts))
        }
        Comes::Sent => {
            let what = What::Notice { headers: Default::default(), body: Default::default() };
            let ask = Ask { id: Uuid::now_v7(), provider_account: provider, provider: "demo".into(), key_name: String::new(), settings: json!({}), what };
            let notice = Notice { id: format!("report {}", ask.id), kind: "report".into(), about: About::Payouts(payouts), seen: Default::default() };
            (ask, Answer::Notices(vec![notice]))
        }
    };
    let answer = Uuid::now_v7();
    w.app.files.put(&format!("payments/answers/{answer}.json"), serde_json::to_vec(&Heard { ask, said }).unwrap()).await.unwrap();
    answer
}

async fn there(w: &World, answer: Uuid) -> bool {
    w.app.files.get(&format!("payments/answers/{answer}.json")).await.unwrap().is_some()
}

async fn reading(w: &World) -> Vec<serde_json::Value> {
    w.get(&format!("/v1/billing/matching?club_id={}", w.club)).await["reading"].as_array().unwrap().clone()
}

/// The lines in four payouts, some of which name what an earlier one had.
fn in_four(lines: Vec<PayoutLine>) -> Vec<Payout> {
    lines.chunks(4).enumerate().map(|(n, some)| payout(&format!("po_{n}"), some.to_vec())).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn lines_in_one_payout_are_placed_as_each_would_be_by_itself(pool: PgPool) {
    let app = app(pool);
    let (together, alone) = (world(app.clone(), &["good"; 5]).await, club(app, "b", &["good"; 5]).await);
    let lines = paid(&together).await;
    assert_eq!(together.notice(About::Payouts(vec![payout("po", lines)]), "all").await, 200);
    let lines = paid(&alone).await;
    let each = lines.into_iter().map(|l| payout(&format!("po_{}", l.line_ref), vec![l])).collect();
    assert_eq!(alone.notice(About::Payouts(each), "each").await, 200);

    let (all, each) = (books(&together).await, books(&alone).await);
    assert_eq!(all, each);
    let why = |problem: &str| Some(problem.to_string());
    let expected: [(Option<String>, i64); 14] = [
        (None, 0),
        (why("amount"), -200),
        (why("again"), PRICE),
        (None, 0),
        (None, 0),
        (None, 0),
        (why("again"), -PRICE),
        (why("unknown"), 700),
        (None, 0),
        (why("unknown"), 333),
        (why("unknown"), 50),
        (None, 0),
        (None, 0),
        (None, 0),
    ];
    assert_eq!(all.1.iter().map(|l| (l.2.clone(), l.3)).collect::<Vec<_>>(), expected);
    assert_eq!(all.0["unmatched"], -(-200 + 700 + 333 + 50));
    together.sound().await;
    alone.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_line_that_a_payout_tells_twice_counts_once(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let mut lines = paid(&w).await;
    lines.truncate(1);
    let mut sent = payout("po", lines.clone());
    sent.lines.extend(lines);
    assert_eq!(w.notice(About::Payouts(vec![sent.clone()]), "twice").await, 200);
    let (ledger, lines) = books(&w).await;
    assert_eq!(lines, [("payment".to_string(), PRICE, None, 0)]);
    assert_eq!((ledger["bank"], ledger["fees"], ledger.get("unmatched").copied().unwrap_or_default()), (sent.net_minor, PRICE - sent.net_minor, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_report_that_was_stopped_goes_on_with_the_next_payout(pool: PgPool) {
    let app = app(pool);
    let mut right = None;
    for (n, comes) in [Comes::Asked, Comes::Sent].into_iter().enumerate() {
        let w = club(app.clone(), &format!("q{n}"), &["good"; 5]).await;
        let sent = in_four(paid(&w).await);
        let answer = leave(&w, comes, sent.clone()).await;
        let (mut stop, mut in_books, mut seen) = (1, 0, Vec::new());
        // Each time it gets one step further than the time before, and begins again.
        while stops::run(stop, heard_file(&program(&app).await, answer, None)).await.is_none() {
            assert!(there(&w, answer).await, "{comes:?} {stop}: the report is thrown away before all of it is in");
            let now = whole(&w, &sent).await;
            assert!(now >= in_books, "{comes:?} {stop}");
            if now < sent.len() {
                assert_eq!(reading(&w).await.len(), 1, "{comes:?} {stop}: the club sees that it is still being read");
            }
            in_books = now;
            seen.push(now);
            stop += 1;
        }
        // Stopped after the first payout, the first is in and stays.
        assert!((1..sent.len()).all(|n| seen.contains(&n)), "{comes:?}: {seen:?}");
        assert!(!there(&w, answer).await);
        assert_eq!((whole(&w, &sent).await, reading(&w).await.len()), (sent.len(), 0));
        assert_eq!(w.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'payout.arrived' AND subject_id IN (SELECT o.id FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1)").await, sent.len() as i64);
        let is = books(&w).await;
        assert_eq!(right.get_or_insert_with(|| is.clone()), &is);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_report_without_time_left_is_handed_to_the_next_run(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let sent = in_four(paid(&w).await);
    let answer = leave(&w, Comes::Sent, sent.clone()).await;
    let app = program(&w.app).await;
    // Less than a payout may need. It is no failed try: the rest is a new job.
    app.run(Job::Heard(answer), Some(Duration::from_secs(29))).await.unwrap();
    assert_eq!((whole(&w, &sent).await, there(&w, answer).await), (0, true));
    let jobs = w.app.files.list("jobs").await.unwrap();
    assert_eq!(jobs.len(), 1);
    let next: Job = serde_json::from_slice(&w.app.files.get(&jobs[0]).await.unwrap().unwrap()).unwrap();
    assert!(matches!(next, Job::Heard(id) if id == answer));

    let waits = reading(&w).await;
    assert_eq!((waits.len(), &waits[0]["payouts"], &waits[0]["late"]), (1, &json!(4), &json!(false)));
    assert_eq!(harbor::watch::overdue(&app).await.unwrap(), []);
    sqlx::query("UPDATE billing.payout_report SET arrived_at = now() - interval '3 hours'").execute(&w.pool).await.unwrap();
    assert_eq!(reading(&w).await[0]["late"], true);
    assert_eq!(harbor::watch::overdue(&app).await.unwrap(), [("payouts_missing", 1)]);

    w.app.files.remove(&jobs[0]).await.unwrap();
    app.run(next, Some(Duration::from_secs(600))).await.unwrap();
    assert_eq!((whole(&w, &sent).await, there(&w, answer).await, reading(&w).await.len()), (4, false, 0));
    assert_eq!(harbor::watch::overdue(&app).await.unwrap(), []);
    assert!(w.app.files.list("jobs").await.unwrap().is_empty());
    // A second notice of the same job finds nothing to do.
    assert!(heard_file(&app, answer, Some(Instant::now())).await.unwrap());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_tries_of_a_report_at_once_book_it_once(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let sent = in_four(paid(&w).await);
    // The same payouts in two reports, and one of the reports delivered twice.
    let (one, other) = (leave(&w, Comes::Sent, sent.clone()).await, leave(&w, Comes::Asked, sent.clone()).await);
    let app = program(&w.app).await;
    let (a, b, c) = tokio::join!(heard_file(&app, one, None), heard_file(&app, one, None), heard_file(&app, other, None));
    assert!(a.unwrap() && b.unwrap() && c.unwrap());
    assert_eq!((whole(&w, &sent).await, reading(&w).await.len()), (4, 0));
    let net: i64 = sent.iter().map(|p| p.net_minor).sum();
    assert_eq!(books(&w).await.0["bank"], net);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_is_booked_without_reading_all_that_came_before(pool: PgPool) {
    let w = world(app(pool), &["good"; 5]).await;
    let sent = payout("po_new", paid(&w).await);
    // 20,000 lines of the same club, from before.
    sqlx::query("INSERT INTO billing.payout (id, provider_account_id, provider_ref, arrived_on, net_minor, currency) SELECT md5('old' || n)::uuid, $1, 'old_' || n, $2, 0, 'USD' FROM generate_series(1, 100) n")
        .bind(w.provider().await.0)
        .bind(month().0)
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO billing.payout_line (id, payout_id, line_ref, kind, provider_ref, gross_minor, fee_minor)
           SELECT gen_random_uuid(), md5('old' || (n % 100 + 1))::uuid, 'l' || n, 'payment', 'old_' || n, 100, 0 FROM generate_series(1, 20000) n;
         ANALYZE billing.payout_line; ANALYZE billing.payout",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    // Counted for this connection alone, before it is over.
    let read = "SELECT (pg_stat_get_xact_tuples_returned('billing.payout_line'::regclass) + pg_stat_get_xact_tuples_fetched('billing.payout_line'::regclass)
      + (SELECT coalesce(sum(pg_stat_get_xact_tuples_returned(indexrelid)), 0) FROM pg_index WHERE indrelid = 'billing.payout_line'::regclass))::bigint";
    let mut tx = w.pool.begin().await.unwrap();
    matching::arrived(&mut tx, w.provider().await.0, &[sent], None).await.unwrap();
    let rows: i64 = sqlx::query_scalar(read).fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert!(rows < 2_000, "{rows} rows were read for 14 lines");
}
