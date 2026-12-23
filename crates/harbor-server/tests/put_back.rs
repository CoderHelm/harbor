//! A database that was put back to an earlier time charges nobody again: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use adyen_help::{Mover, files, item, moved};
use axum::http::StatusCode;
use common::{Client, app};
use harbor::app::App;
use harbor::billing::{self, put_back, runs, stops};
use harbor::files::Files;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// Copies of the database as it was at some moment, in place of a snapshot.
struct Copies {
    main: PgPool,
    names: Vec<String>,
}

impl Copies {
    /// Takes one, and goes on with the first. A copy is only made of a database that nobody is in.
    async fn take(&mut self, m: Mover, how_many: usize) -> (Mover, Vec<PgPool>) {
        let at = m.pool.connect_options().as_ref().clone();
        let name = at.get_database().unwrap().to_string();
        m.pool.close().await;
        let mut copies = vec![];
        for _ in 0..how_many {
            let copy = format!("put_back_{}", Uuid::now_v7().simple());
            sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {copy} TEMPLATE \"{name}\""))).execute(&self.main).await.unwrap();
            copies.push(PgPoolOptions::new().max_connections(5).connect_with(at.clone().database(&copy)).await.unwrap());
            self.names.push(copy);
        }
        let pool = PgPoolOptions::new().max_connections(5).connect_with(at).await.unwrap();
        let files = m.app.files.clone();
        (over(&m, pool, files), copies)
    }

    async fn end(self, pools: Vec<PgPool>) {
        for pool in pools {
            pool.close().await;
        }
        for name in self.names {
            sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"))).execute(&self.main).await.unwrap();
        }
    }
}

/// The same club, with the same provider and people, over another copy of its database.
fn over(m: &Mover, pool: PgPool, files: Files) -> Mover {
    let app = App { pool: pool.clone(), files, ..m.app.clone() };
    let same = |c: &Client| Client { app: app.clone(), headers: c.headers.clone() };
    Mover { desk: same(&m.desk), boss: same(&m.boss), lead: same(&m.lead), fake: m.fake.clone(), club: m.club, provider: m.provider, pool, app: app.clone() }
}

/// A club whose two members Harbor charges.
async fn club(pool: PgPool) -> (Mover, Copies) {
    let main = PgPoolOptions::new().max_connections(1).connect_with(pool.connect_options().as_ref().clone().database("postgres")).await.unwrap();
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    let r = m.take_over().await;
    assert!(r.status.is_success(), "{}", r.body);
    (m, Copies { main, names: vec![] })
}

async fn press(m: &Mover, n: usize, amount: i64) -> common::Reply {
    m.ask("POST", "/v1/payments", json!({ "account_id": m.account(n).await, "amount_minor": amount, "how": "stored", "more_than_owed": true })).await
}

async fn stopped(m: &Mover) -> Value {
    m.get("/v1/billing/put-back").await["put_back"].clone()
}

async fn go_on(m: &Mover, stop: &Value) -> StatusCode {
    m.ask("POST", &format!("/v1/billing/put-back/{}/go-on", stop["id"].as_str().unwrap()), json!({})).await.status
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_was_charged_is_not_charged_again_after_the_database_was_put_back(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    m.first_run().await;
    let taken = m.fake.taken();
    assert_eq!(taken.len(), 2);

    let back = over(&m, old[0].clone(), m.app.files.clone());
    // By itself, by a run and by hand.
    billing::daily(&back.app).await;
    let run = back.looked().await;
    back.act(&back.boss, run, json!({ "action": "approve" })).await;
    let start = back.act(&back.desk, run, json!({ "action": "start", "first": 1 })).await;
    assert_eq!((start.status, start.body["detail"].as_str()), (StatusCode::CONFLICT, Some(put_back::STOPPED)));
    let no = press(&back, 1, 12_900).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(put_back::STOPPED)));
    assert_eq!(m.fake.taken(), taken);

    // What it did not know is on the list, and nothing about it was sent again.
    let stop = stopped(&back).await;
    assert_eq!((&stop["why"], &stop["before_first"], &stop["waiting"]), (&json!("older"), &json!(true), &json!(0)));
    let mut listed: Vec<&str> = stop["asked"].as_array().unwrap().iter().map(|a| a["payment_id"].as_str().unwrap()).collect();
    listed.sort_unstable();
    let mut left: Vec<&str> = taken.iter().map(|t| t.reference.as_str()).collect();
    left.sort_unstable();
    assert_eq!(listed, left);
    assert!(stop["asked"].as_array().unwrap().iter().all(|a| a["stands"] == "unknown" && a["amount_minor"] == 12_900));

    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    assert_eq!(stopped(&back).await, Value::Null);
    billing::daily(&back.app).await;
    let run = back.first_run().await;
    // The bills wait for what was asked before. Adyen is asked about that once as much is owed again.
    let states = async || {
        let sql = "SELECT state || CASE WHEN held_back THEN ' and waits' ELSE '' END FROM billing.run_item WHERE run_id = $1";
        sqlx::query_scalar::<_, String>(sql).bind(run).fetch_all(&back.pool).await.unwrap()
    };
    assert_eq!(states().await, ["declined and waits", "declined and waits"]);
    assert_eq!(m.fake.taken(), taken);
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!(states().await, ["paid", "paid"]);
    assert_eq!(m.fake.taken(), taken, "taken once, whoever asked");
    assert_eq!(back.number("SELECT count(*) FROM billing.payment WHERE state = 'paid'").await, 2);

    // From then on it is the other one that takes nothing.
    assert_eq!(press(&m, 1, 500).await.body["state"], "missed");
    billing::daily(&m.app).await;
    let stop = stopped(&m).await;
    assert_eq!((&stop["why"], &stop["before_first"], &stop["all_known"]), (&json!("older"), &json!(false), &json!(true)));
    assert_eq!(press(&back, 1, 500).await.body["state"], "paid");
    assert_eq!(m.fake.taken().len(), 3);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_waits_until_its_payment_is_known(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    let paid = press(&m, 1, 3_000).await.body["id"].as_str().unwrap().to_string();
    let r = m.ask("POST", &format!("/v1/payments/{paid}/refunds"), json!({ "reason": "Moved away" })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);

    let back = over(&m, old[0].clone(), m.app.files.clone());
    assert!(put_back::look(&back.app).await.unwrap());
    let stop = stopped(&back).await;
    assert_eq!((stop["waiting"].as_i64(), stop["asked"].as_array().unwrap().len()), (Some(1), 2));
    assert_eq!(go_on(&back, &stop).await, StatusCode::CONFLICT);
    // The provider says itself that it took the payment.
    let psp = m.fake.taken()[0].psp.clone();
    assert_eq!(back.notice(&[item("AUTHORISATION", &psp, "", &paid, 3_000, true, json!({}))]).await, StatusCode::OK);
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    billing::daily(&back.app).await;
    assert_eq!((m.fake.taken().len(), m.fake.books.lock().unwrap().refunds.len()), (1, 1));
    assert_eq!(back.number("SELECT count(*) FROM billing.refund").await, 1);
    // Nothing is left to give back a second time.
    assert_eq!(back.ask("POST", &format!("/v1/payments/{paid}/refunds"), json!({ "reason": "Moved away" })).await.status, StatusCode::CONFLICT);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn of_two_copies_that_ask_at_once_one_is_the_one_that_goes_on(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    press(&m, 1, 1_000).await;
    let (m, old) = copies.take(m, 1).await;
    let other = over(&m, old[0].clone(), m.app.files.clone());
    let (a, b) = tokio::join!(press(&m, 2, 2_000), press(&other, 2, 2_000));
    let mut states = [a.body["state"].as_str().unwrap(), b.body["state"].as_str().unwrap()];
    states.sort_unstable();
    assert_eq!(states, ["missed", "paid"]);
    assert_eq!(m.fake.taken().len(), 2);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_install_made_from_a_snapshot_takes_nothing_until_a_person_looked(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    // A new install is stopped by nothing, and neither is one that has never charged.
    assert!(!put_back::look_as(&m.app, false).await.unwrap());
    let (m, before) = copies.take(m, 1).await;
    press(&m, 1, 1_000).await;
    let (m, after) = copies.take(m, 1).await;
    let elsewhere = || Files::Folder(tempfile::tempdir().unwrap().keep());

    // With files of its own it cannot tell what was asked for since, and says that.
    let fresh = over(&m, after[0].clone(), elsewhere());
    assert_eq!(press(&fresh, 2, 1_000).await.body["state"], "missed");
    let stop = stopped(&fresh).await;
    assert_eq!((&stop["why"], &stop["all_known"]), (&json!("elsewhere"), &json!(false)));
    assert_eq!(go_on(&fresh, &stop).await, StatusCode::OK);
    assert_eq!(press(&fresh, 2, 1_000).await.body["state"], "paid");

    // One from before the first payment of all says nothing itself. That it came from a snapshot does.
    let first = over(&m, before[0].clone(), elsewhere());
    assert!(put_back::look_as(&first.app, true).await.unwrap());
    assert_eq!(press(&first, 2, 1_000).await.status, StatusCode::CONFLICT);
    assert_eq!(go_on(&first, &stopped(&first).await).await, StatusCode::OK);
    assert!(!put_back::look_as(&first.app, true).await.unwrap());
    copies.end(before.into_iter().chain(after).collect()).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_does_not_leave_when_its_mark_cannot_be_kept(pool: PgPool) {
    let (m, copies) = club(pool).await;
    let Files::Folder(folder) = &m.app.files else { unreachable!() };
    // A file where the folder of the marks would be.
    std::fs::write(folder.join("asked"), "").unwrap();
    assert_eq!(press(&m, 1, 1_000).await.body["state"], "sent", "it is written down and has not left");
    assert!(m.fake.taken().is_empty());
    std::fs::remove_file(folder.join("asked")).unwrap();
    billing::daily(&m.app).await;
    assert_eq!(m.fake.taken().len(), 1);
    copies.end(vec![]).await;
}

/// The place of the last mark, on this machine.
fn last_mark(m: &Mover) -> std::path::PathBuf {
    let Files::Folder(folder) = &m.app.files else { unreachable!() };
    folder.join("asked/now.json")
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_charged_while_the_last_mark_cannot_be_read(pool: PgPool) {
    let (m, copies) = club(pool).await;
    press(&m, 1, 1_000).await;
    let good = std::fs::read(last_mark(&m)).unwrap();
    let nonsense: [&[u8]; 4] = [b"", b"what is this", b"{}", br#"{"mark":7}"#];
    std::fs::write(last_mark(&m), nonsense[0]).unwrap();
    assert_eq!(press(&m, 2, 2_000).await.body["state"], "sent", "it is written down and has not left");
    for bad in nonsense {
        std::fs::write(last_mark(&m), bad).unwrap();
        billing::daily(&m.app).await;
        assert_eq!(m.fake.taken().len(), 1, "after {:?}", String::from_utf8_lossy(bad));
    }
    // A folder where the file would be cannot be read at all.
    std::fs::remove_file(last_mark(&m)).unwrap();
    std::fs::create_dir(last_mark(&m)).unwrap();
    billing::daily(&m.app).await;
    assert_eq!(m.fake.taken().len(), 1);
    std::fs::remove_dir(last_mark(&m)).unwrap();

    std::fs::write(last_mark(&m), good).unwrap();
    billing::daily(&m.app).await;
    assert_eq!(m.fake.taken().len(), 2, "what waited is charged once it can be read again");
    assert_eq!(stopped(&m).await, Value::Null);
    copies.end(vec![]).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_power_cut_beside_the_mark_neither_loses_a_payment_nor_takes_it_twice(pool: PgPool) {
    let (m, copies) = club(pool).await;
    let mut cuts = 0;
    for n in 1..60 {
        let done = stops::run(n, press(&m, 1, 1_000 + n as i64)).await;
        let paid = "SELECT count(*) FROM billing.payment WHERE state = 'paid'";
        // What was saved is asked for again by the regular work, as after a restart. One that was never saved never was.
        billing::daily(&m.app).await;
        assert_eq!(stopped(&m).await, Value::Null, "cut {n} looks like another database");
        assert_eq!(m.number("SELECT count(*) FROM billing.payment WHERE state NOT IN ('paid', 'missed')").await, 0, "cut {n} left a payment open");
        let taken = m.fake.taken();
        let mut once: Vec<&str> = taken.iter().map(|t| t.reference.as_str()).collect();
        once.sort_unstable();
        once.dedup();
        assert_eq!((once.len() as i64, taken.len() as i64), (m.number(paid).await, m.number(paid).await), "cut {n}");
        if done.is_some() {
            break;
        }
        cuts += 1;
    }
    assert!((8..59).contains(&cuts), "{cuts} places to cut");
    copies.end(vec![]).await;
}

/// Places a mark the way another program with the same database does. Says how often it came too late.
async fn beside(m: &Mover) -> usize {
    let mark = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.mark (id) VALUES ($1)").bind(mark).execute(&m.pool).await.unwrap();
    for late in 0.. {
        let (last, tag) = m.app.files.tagged("asked/now.json").await.unwrap().unwrap();
        let before = serde_json::from_slice::<Value>(&last).unwrap()["mark"].clone();
        m.app.files.put(&format!("asked/{mark}.json"), json!({ "before": before, "asks": [] }).to_string().into_bytes()).await.unwrap();
        if m.app.files.swap("asked/now.json", json!({ "mark": mark }).to_string().into_bytes(), Some(&tag)).await.unwrap() {
            sqlx::query("UPDATE billing.mark SET placed_at = now() WHERE id = $1").bind(mark).execute(&m.pool).await.unwrap();
            return late;
        }
    }
    unreachable!()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_long_run_and_a_card_reader_at_once_all_get_their_mark(pool: PgPool) {
    const PAYERS: usize = 300;
    let m = moved(app(pool), files(PAYERS), PAYERS).await;
    m.proved().await;
    assert!(m.take_over().await.status.is_success());
    let reader = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": "V400m-324688179", "name": "Front desk" })).await;
    let run = m.looked().await;
    assert_eq!(m.act(&m.boss, run, json!({ "action": "approve" })).await.status, StatusCode::OK);
    assert_eq!(m.act(&m.desk, run, json!({ "action": "start", "first": 1 })).await.status, StatusCode::OK);
    m.bill(run).await;
    let first = m.fake.taken()[0].reference.clone();
    let payer: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE id::text = $1").bind(&first).fetch_one(&m.pool).await.unwrap();
    assert_eq!(m.act(&m.desk, run, json!({ "action": "resume" })).await.status, StatusCode::OK);

    let began = std::time::Instant::now();
    let done = std::sync::atomic::AtomicBool::new(false);
    let bill = async {
        assert!(runs::bill(&m.app, run, None).await.unwrap());
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        began.elapsed()
    };
    let reader = async {
        let path = format!("/v1/terminals/{}/payments", reader["id"].as_str().unwrap());
        for n in 0..20 {
            let r = m.ask("POST", &path, json!({ "account_id": payer, "amount_minor": 100 + n, "more_than_owed": true })).await;
            assert_eq!((r.status, r.body["state"].as_str()), (StatusCode::CREATED, Some("paid")), "{}", r.body);
        }
    };
    let other = async {
        let (mut placed, mut late) = (0, 0);
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            late += beside(&m).await;
            placed += 1;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        (placed, late)
    };
    let (took, (), (placed, late)) = tokio::join!(bill, reader, other);

    let taken = m.fake.taken();
    let mut payers: Vec<&str> = taken.iter().map(|t| t.payer.as_str()).collect();
    payers.sort_unstable();
    payers.dedup();
    assert_eq!((taken.len(), payers.len()), (PAYERS, PAYERS), "each payer once, and none left out");
    assert_eq!(m.number("SELECT count(*) FROM billing.run_item WHERE state = 'paid'").await, PAYERS as i64);
    assert_eq!(m.number("SELECT count(*) FROM billing.payment WHERE terminal_id IS NOT NULL AND state = 'paid'").await, 20);
    let none = "SELECT count(*) FROM billing.provider_ask k LEFT JOIN billing.mark m ON m.id = k.mark_id WHERE k.what IN ('charge', 'desk_charge') AND m.placed_at IS NULL";
    assert_eq!(m.number(none).await, 0, "no payment left before its mark was kept");
    assert_eq!(stopped(&m).await, Value::Null);
    let lost = m.number("SELECT count(*) FROM billing.mark WHERE placed_at IS NULL").await;
    assert!(lost > 0, "nothing was ever lost to another program, so this tries nothing");
    let kept = m.number("SELECT count(DISTINCT mark_id) FROM billing.provider_ask").await;
    println!(
        "{PAYERS} payers took {took:?}: {kept} marks for them, {lost} of them had to be tried again, {placed} marks of another program, which was late {late} times"
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_database_from_before_the_first_mark_says_that_its_list_is_not_all(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    press(&m, 1, 1_000).await;
    let back = over(&m, old[0].clone(), m.app.files.clone());
    assert_eq!(press(&back, 2, 1_000).await.body["state"], "missed");
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    assert_eq!((&stop["why"], &stop["before_first"], &stop["all_known"]), (&json!("older"), &json!(true), &json!(false)));
    assert_eq!(stop["asked"].as_array().unwrap().len(), 1);
    assert_eq!(m.fake.taken().len(), 1);
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    copies.end(old).await;
}
