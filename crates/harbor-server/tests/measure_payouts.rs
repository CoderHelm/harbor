//! Throwaway measuring: what one large payout takes, in time, memory and questions to the database.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use billing_help::{World, month, world};
use common::{app, program};
use harbor::billing::payments::{Heard, heard_file};
use harbor::billing::provider::{About, Answer, Ask, Gate, Notice, Payout, PayoutLine, What, answer};
use serde_json::json;
use sqlx::PgPool;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use uuid::Uuid;

const PRICE: i64 = 12_900;

fn asked(name: &str) -> String {
    std::env::var(name).unwrap()
}

/// The most this program held since the last look, in MiB.
fn memory(again: bool) -> u64 {
    let of = |what: &str| -> u64 {
        let all = std::fs::read_to_string("/proc/self/status").unwrap();
        all.lines().find(|l| l.starts_with(what)).unwrap().split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024
    };
    if again {
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        return of("VmRSS");
    }
    of("VmHWM")
}

type Spent = Arc<Mutex<HashMap<String, (u32, f64)>>>;
struct Spends(Spent);
#[derive(Default)]
struct One(String, f64);
impl Visit for One {
    fn record_f64(&mut self, f: &Field, v: f64) {
        if f.name() == "elapsed_secs" {
            self.1 = v;
        }
    }
    fn record_str(&mut self, f: &Field, v: &str) {
        if f.name() == "db.statement" && !v.trim().is_empty() || f.name() == "summary" && self.0.is_empty() {
            self.0 = v.split_whitespace().take(24).collect::<Vec<_>>().join(" ");
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}
impl<S: tracing::Subscriber> Layer<S> for Spends {
    fn on_event(&self, e: &tracing::Event<'_>, _: Context<'_, S>) {
        if e.metadata().target() != "sqlx::query" {
            return;
        }
        let mut one = One::default();
        e.record(&mut one);
        let mut all = self.0.lock().unwrap();
        let sum = all.entry(one.0).or_default();
        sum.0 += 1;
        sum.1 += one.1;
    }
}

/// Straight into the tables, without what would follow.
async fn put(w: &World, sql: String) {
    let mut db = w.pool.acquire().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("SET session_replication_role = replica; {sql}; RESET session_replication_role"))).execute(&mut *db).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn booked(pool: PgPool) {
    let (size, clubs, kind) = (asked("LINES").parse::<i64>().unwrap(), asked("CLUBS").parse::<i64>().unwrap(), asked("KIND"));
    let w = world(app(pool), &["good"]).await;
    // Clubs that use one key, each with as many payers, and a year of a million payments that are in the bank.
    put(&w, format!(
        "INSERT INTO platform.club (id, name, time_zone, currency, country, zone_moments, zone_offsets)
           SELECT md5('club' || n)::uuid, 'Tidewater ' || n, time_zone, currency, country, zone_moments, zone_offsets FROM platform.club, generate_series(1, {clubs}) n WHERE id = '{club}';
         INSERT INTO billing.provider_account (id, club_id, provider, key_name, settings, state) SELECT md5('at' || n)::uuid, md5('club' || n)::uuid, 'stripe', 'shared', '{{}}', 'on' FROM generate_series(1, {clubs}) n;
         INSERT INTO people.person (id, first_name, last_name) SELECT md5('person' || n)::uuid, 'Ada' || n, 'Moss' FROM generate_series(1, 50000) n;
         INSERT INTO billing.account (id, person_id, club_id, currency) SELECT md5('payer' || n)::uuid, md5('person' || n)::uuid, md5('club' || n % {clubs} + 1)::uuid, 'USD' FROM generate_series(1, 50000) n;
         INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, created_at, settled_at)
           SELECT md5('old' || n)::uuid, md5('club' || p % {clubs} + 1)::uuid, md5('payer' || p)::uuid, md5('at' || p % {clubs} + 1)::uuid, 'card', {PRICE}, {PRICE}, 'USD', 'paid', 'run', 'stripe', 'pi_' || md5('old' || n), '{{}}',
             now() - (n % 365 + 5) * interval '1 day', now() - (n % 365 + 5) * interval '1 day' FROM (SELECT n, n % 50000 + 1 AS p FROM generate_series(1, 1000000) n) x;
         INSERT INTO billing.payout (id, provider_account_id, provider_ref, arrived_on, net_minor, currency)
           SELECT md5('out' || c || ' ' || d)::uuid, md5('at' || c)::uuid, 'old_' || d, current_date - d, 0, 'USD' FROM generate_series(1, {clubs}) c, generate_series(0, 364) d;
         INSERT INTO billing.payout_line (id, payout_id, line_ref, kind, provider_ref, gross_minor, fee_minor, payment_id)
           SELECT md5('line' || n)::uuid, md5('out' || p % {clubs} + 1 || ' ' || n % 365)::uuid, n::text, 'payment', 'pi_' || md5('old' || n), {PRICE}, 345, md5('old' || n)::uuid FROM (SELECT n, n % 50000 + 1 AS p FROM generate_series(1, 1000000) n) x;
         INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, created_at, settled_at)
           SELECT md5('new' || n)::uuid, md5('club' || n % {clubs} + 1)::uuid, md5('payer' || n)::uuid, md5('at' || n % {clubs} + 1)::uuid, 'card', {PRICE}, {PRICE}, 'USD', 'paid', 'run', 'stripe', 'pi_' || md5('new' || n), '{{}}',
             now() - interval '2 days', now() - interval '2 days' FROM generate_series(1, {size}) n;
         INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor, provider_ref)
           SELECT md5('back' || n)::uuid, md5('old' || n)::uuid, md5('payer' || n % 50000 + 1)::uuid, 1000, 'USD', 'Moved away', false, 'done', '{{}}', 're_' || n FROM generate_series(1, {size} / 50) n",
        club = w.club)).await;
    sqlx::raw_sql("INSERT INTO billing.not_banked SELECT * FROM billing.not_banked_now ON CONFLICT DO NOTHING").execute(&w.pool).await.unwrap();
    sqlx::raw_sql("ANALYZE").execute(&w.pool).await.unwrap();

    let refs: Vec<(String, String)> = sqlx::query_as("SELECT 'pi_' || md5('new' || n), 'pi_' || md5('old' || n) FROM generate_series(1, $1) n").bind(size).fetch_all(&w.pool).await.unwrap();
    let line = |n: usize, kind: &str, provider_ref: Option<String>, payment_ref: Option<String>, gross_minor: i64| PayoutLine {
        line_ref: format!("txn_{n}"),
        kind: kind.into(),
        what: (kind == "fee").then(|| "stripe_fee".into()),
        provider_ref,
        payment_ref,
        gross_minor,
        fee_minor: if kind == "payment" { 345 } else { 0 },
    };
    let (known, refunds, disputes) = (kind != "unknown", kind == "mixed", kind == "mixed");
    let lines: Vec<PayoutLine> = refs
        .iter()
        .enumerate()
        .map(|(n, (new, old))| match n + 1 {
            // Of a hundred lines two are refunds. Of a thousand five are new disputes, ten are of payments nobody knows, and five are fees.
            m if refunds && m % 50 == 0 => line(m, "refund", Some(format!("re_{}", m / 50)), None, -1_000),
            m if disputes && m % 200 == 1 => line(m, "dispute", Some(format!("du_{m}")), Some(old.clone()), -PRICE),
            m if refunds && m % 200 == 3 => line(m, "fee", None, None, -200),
            m if refunds && m % 100 == 7 => line(m, "payment", Some(format!("pi_nobody_{m}")), None, PRICE),
            m if known => line(m, "payment", Some(new.clone()), Some(new.clone()), PRICE),
            m => line(m, "payment", Some(format!("pi_nobody_{m}")), Some(format!("pi_nobody_{m}")), PRICE),
        })
        .collect();
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum::<i64>();
    let at: Uuid = sqlx::query_scalar("SELECT md5('at1')::uuid").fetch_one(&w.pool).await.unwrap();
    let report = Payout { provider_ref: "po_large".into(), arrived_on: month().0, net_minor, currency: "USD".into(), lines };
    let ask = Ask { id: Uuid::now_v7(), provider_account: at, provider: "stripe".into(), key_name: "shared".into(), settings: json!({}), what: What::Notice { headers: Default::default(), body: Default::default() } };
    let said = Answer::Notices(vec![Notice { id: "report".into(), kind: "report".into(), about: About::Payouts(vec![report]), seen: Default::default() }]);
    let file = Uuid::now_v7();
    let bytes = serde_json::to_vec(&Heard { ask, said }).unwrap();
    let weighs = bytes.len() / 1024;
    w.app.files.put(&format!("payments/answers/{file}.json"), bytes).await.unwrap();
    drop(refs);

    let program = program(&w.app).await;
    sqlx::query("SELECT 1").execute(&program.pool).await.unwrap();
    let spent = Spent::default();
    let before = memory(true);
    let from = Instant::now();
    {
        let _here = tracing::subscriber::set_default(tracing_subscriber::registry().with(Spends(spent.clone())));
        assert!(heard_file(&program, file, None).await.unwrap());
    }
    let took = from.elapsed();
    let most = memory(false);
    let mut all: Vec<_> = spent.lock().unwrap().clone().into_iter().collect();
    let questions: u32 = all.iter().map(|q| q.1.0).sum();
    let what = format!("{size} lines, {clubs} clubs, {kind}, {} ms away", asked("AWAY"));
    println!("MEASURED {what}: {:.1} s, {questions} questions, memory {before} MiB before and {most} MiB at most, the file {weighs} KiB", took.as_secs_f64());
    all.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    for (sql, (times, secs)) in all.iter().take(6) {
        println!("MEASURED   by time {times} times, {secs:.1} s: {sql}");
    }
    all.sort_by_key(|q| std::cmp::Reverse(q.1.0));
    for (sql, (times, secs)) in all.iter().take(6) {
        println!("MEASURED   by number {times} times, {secs:.1} s: {sql}");
    }

    // All of it is in, and right to the cent.
    let (whole, waits): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT coalesce(sum(net_minor), 0)::bigint FROM billing.payout WHERE provider_ref = 'po_large') + (SELECT coalesce(sum(gross_minor - fee_minor), 0)::bigint FROM billing.shared_line WHERE provider_account_id IS NULL),
           (SELECT count(*) FROM billing.shared_line WHERE provider_account_id IS NULL)",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(whole, net_minor);
    let (there, wrong, bank): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_ref = 'po_large'),
           (SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_ref = 'po_large' AND l.problem IS NOT NULL),
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = 'bank' AND kind = 'payout')",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();
    println!("MEASURED   {there} lines in the books, {wrong} of them open, {waits} in nobody's books, {bank} of {net_minor} in the bank");
    assert_eq!(there + waits, size);
}

/// Asking for the report, as the function outside the network does. Needs a build with the stand-in for a provider.
#[tokio::test]
async fn read() {
    let files = harbor::files::Files::Folder(tempfile::tempdir().unwrap().keep());
    let ask = Ask {
        id: Uuid::now_v7(),
        provider_account: Uuid::now_v7(),
        provider: "stripe".into(),
        key_name: "pretend".into(),
        settings: json!({ "test_host": "http://127.0.0.1:9100", "test_keys": { "api_key": "sk_test_1" } }),
        what: What::Payouts { since: month().0, until: month().1 },
    };
    let before = memory(true);
    let from = Instant::now();
    let said = answer(&files, &HashMap::new(), &ask, &Gate::open()).await.unwrap();
    let Answer::Payouts(payouts) = &said else { panic!("no payouts") };
    let lines = payouts[0].lines.len();
    serde_json::to_vec(&Heard { ask, said }).unwrap();
    println!("MEASURED asked for {lines} lines, {} pages one after the other: {:.1} s with no way to go, memory {before} MiB before and {} MiB at most", lines.div_ceil(100), from.elapsed().as_secs_f64(), memory(false));
}

/// The one file Adyen sends, from the notice that names it. Needs the same build as `read`.
#[tokio::test]
async fn file() {
    use base64::Engine;
    let url = format!("http://127.0.0.1:9100/reports/download/MerchantAccount/{}/settlement_detail_report_batch_7.csv", adyen_help::ACCOUNT);
    let ready = adyen_help::item("REPORT_AVAILABLE", "settlement_detail_report_batch_7.csv", "", "", 0, true, json!({ "reason": url }));
    let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": ready }] }).to_string();
    let files = harbor::files::Files::Folder(tempfile::tempdir().unwrap().keep());
    let settings = json!({ "merchant_account": adyen_help::ACCOUNT, "environment": "test", "test_host": "http://127.0.0.1:9100", "test_keys": { "api_key": "test-key", "notice_secret": adyen_help::NOTICE_KEY } });
    let what = What::Notice { headers: Default::default(), body: base64::prelude::BASE64_STANDARD.encode(body) };
    let ask = Ask { id: Uuid::now_v7(), provider_account: Uuid::now_v7(), provider: "adyen".into(), key_name: "pretend".into(), settings, what };
    let before = memory(true);
    let from = Instant::now();
    let said = answer(&files, &HashMap::new(), &ask, &Gate::open()).await.unwrap();
    let lines = match &said {
        Answer::Notices(all) => match &all[0].about {
            About::Payouts(payouts) => payouts[0].lines.len(),
            _ => panic!("no payouts"),
        },
        other => panic!("{other:?}"),
    };
    serde_json::to_vec(&Heard { ask, said }).unwrap();
    println!("MEASURED a file of {lines} lines: {:.1} s, memory {before} MiB before and {} MiB at most", from.elapsed().as_secs_f64(), memory(false));
}
