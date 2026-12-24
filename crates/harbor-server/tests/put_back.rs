//! A database that was put back to an earlier time charges nobody again: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use adyen_help::{Mover, Taken, files, item, moved};
use axum::http::StatusCode;
use billing_help::{World, change, on};
use common::{Client, app, with_person};
use harbor::app::{App, Work};
use harbor::billing::provider::{Answer, Ask, Outcome, Payout, PayoutLine, Refund, What};
use harbor::billing::{self, payments, put_back, runs, stops};
use harbor::files::Files;
use harbor_core::membership::What as Change;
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
    let (m, copies) = club_before_the_switch(pool).await;
    let r = m.take_over().await;
    assert!(r.status.is_success(), "{}", r.body);
    (m, copies)
}

async fn club_before_the_switch(pool: PgPool) -> (Mover, Copies) {
    let main = PgPoolOptions::new().max_connections(1).connect_with(pool.connect_options().as_ref().clone().database("postgres")).await.unwrap();
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    (m, Copies { main, names: vec![] })
}

async fn press(m: &Mover, n: usize, amount: i64) -> common::Reply {
    m.ask("POST", "/v1/payments", json!({ "account_id": m.account(n).await, "amount_minor": amount, "how": "stored", "more_than_owed": true })).await
}

async fn give_back(m: &Mover, payment: &str) -> common::Reply {
    m.ask("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "They asked" })).await
}

async fn found(m: &Mover, payment: &str, number: &str) -> common::Reply {
    m.ask("POST", &format!("/v1/payments/{payment}/found"), json!({ "provider_ref": number, "reason": "It is in the list there" })).await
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
    // The bills wait for what was asked before. Adyen cannot be asked for that without sending it again.
    let states = async || {
        let sql = "SELECT state || CASE WHEN held_back THEN ' and waits' ELSE '' END FROM billing.run_item WHERE run_id = $1";
        sqlx::query_scalar::<_, String>(sql).bind(run).fetch_all(&back.pool).await.unwrap()
    };
    assert_eq!(states().await, ["declined and waits", "declined and waits"]);
    assert_eq!(m.fake.taken(), taken);
    billing::daily(&back.app).await;
    assert_eq!(back.number("SELECT count(*) FROM billing.payment WHERE state = 'unknown'").await, 2);
    for t in &taken {
        assert_eq!(back.notice(&[item("AUTHORISATION", &t.psp, "", &t.reference, t.amount, true, json!({}))]).await, StatusCode::OK);
    }
    billing::daily(&back.app).await;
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
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK, "one payer keeps nobody else waiting");
    // The provider says itself that it took the payment.
    let psp = m.fake.taken()[0].psp.clone();
    assert_eq!(back.notice(&[item("AUTHORISATION", &psp, "", &paid, 3_000, true, json!({}))]).await, StatusCode::OK);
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

/// Two payments that are written down when the copy is made. The first is taken after it, and the second never reaches Adyen.
async fn open_in_the_copy(pool: PgPool) -> (Mover, Copies, Vec<PgPool>, String, String) {
    let (m, mut copies) = club(pool).await;
    press(&m, 1, 1_000).await;
    let good = std::fs::read(last_mark(&m)).unwrap();
    std::fs::write(last_mark(&m), "no mark").unwrap();
    let (one, two) = (press(&m, 1, 1_500).await.body, press(&m, 2, 2_500).await.body);
    assert_eq!((&one["state"], &two["state"]), (&json!("sent"), &json!("sent")));
    std::fs::write(last_mark(&m), good).unwrap();
    let (m, old) = copies.take(m, 1).await;
    let (one, two) = (one["id"].as_str().unwrap().to_string(), two["id"].as_str().unwrap().to_string());
    m.ask("POST", &format!("/v1/payments/{one}/ask"), json!({})).await;
    assert_eq!(m.fake.taken().iter().map(|t| t.amount).collect::<Vec<_>>(), [1_000, 1_500]);
    (m, copies, old, one, two)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_open_in_the_copy_is_named_and_what_was_taken_is_found_once(pool: PgPool) {
    let (m, copies, old, one, two) = open_in_the_copy(pool).await;
    let taken = m.fake.taken();
    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    let named: Vec<(&str, &Value, &Value)> =
        stop["asked"].as_array().unwrap().iter().map(|a| (a["payment_id"].as_str().unwrap(), &a["was_open"], &a["stands"])).collect();
    assert_eq!(named, [(one.as_str(), &json!(true), &json!("unknown")), (two.as_str(), &json!(true), &json!("unknown"))], "{stop}");
    assert_eq!(m.fake.taken(), taken, "nothing leaves before a person said so");

    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    // Whoever asks, and however late a question comes that was left behind.
    for id in [&one, &two] {
        back.ask("POST", &format!("/v1/payments/{id}/ask"), json!({})).await;
    }
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!(m.fake.taken(), taken, "neither is sent again, also not the one that never arrived");
    // A question that was made all the same stops at the place where every question leaves.
    let body: Value = sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1::uuid AND body -> 'what' ? 'charge' LIMIT 1")
        .bind(&two)
        .fetch_one(&back.pool)
        .await
        .unwrap();
    let ask = Ask { id: Uuid::now_v7(), ..serde_json::from_value(body).unwrap() };
    sqlx::query("INSERT INTO billing.provider_ask (id, provider_account_id, what, subject_id, body) VALUES ($1, $2, 'charge', $3::uuid, $4)")
        .bind(ask.id)
        .bind(ask.provider_account)
        .bind(&two)
        .bind(serde_json::to_value(&ask).unwrap())
        .execute(&back.pool)
        .await
        .unwrap();
    payments::send(&back.app, ask).await.unwrap();
    assert_eq!(m.fake.taken(), taken, "it is only looked for");
    assert_eq!(press(&back, 1, 700).await.status, StatusCode::CONFLICT, "the payer is held");
    let psp = &taken[1].psp;
    assert_eq!(back.notice(&[item("AUTHORISATION", psp, "", &one, 1_500, true, json!({}))]).await, StatusCode::OK);
    let states = "SELECT state FROM billing.payment WHERE amount_minor > 1000 ORDER BY amount_minor";
    assert_eq!(back.texts(states).await, ["paid", "unknown"]);
    assert_eq!(back.number("SELECT sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'").await, 2_500, "each counts once");
    copies.end(old).await;
}

/// On AWS a question lies in the bucket until a function without a database takes it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_left_in_the_bucket_is_not_sent_after_a_person_said_go_on(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (pool, files) = (m.pool.clone(), m.app.files.clone());
    let m = over(&Mover { app: App { work: Work::Queue, ..m.app.clone() }, ..m }, pool, files);
    let (m, old) = copies.take(m, 1).await;
    assert_eq!(press(&m, 1, 1_500).await.body["state"], "sent");
    let files = m.app.files.clone();
    let left = files.list("payments/asks").await.unwrap();
    assert_eq!((left.len(), m.fake.taken().len()), (1, 0));

    let back = over(&m, old[0].clone(), files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    assert_eq!(stop["asked"][0]["amount_minor"], 1_500, "{stop}");
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    payments::tell(&files, None, &left[0]).await.unwrap();
    assert!(m.fake.taken().is_empty(), "it belongs to the database that is gone");

    // What is asked from now on is sent.
    assert_eq!(press(&back, 2, 700).await.body["state"], "sent");
    for key in files.list("payments/asks").await.unwrap() {
        payments::tell(&files, None, &key).await.unwrap();
    }
    assert_eq!(m.fake.taken().iter().map(|t| t.amount).collect::<Vec<_>>(), [700]);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_person_let_go_of_is_not_taken_after_they_said_go_on(pool: PgPool) {
    let (m, copies, old, one, two) = open_in_the_copy(pool).await;
    let taken = m.fake.taken();
    let path = format!("/v1/payments/{two}/let-go");
    let looked = json!({ "looked_there": true, "reason": "It is not in the list there" });
    assert_eq!(m.ask("POST", &path, looked.clone()).await.status, StatusCode::CONFLICT, "Harbor still asks about it by itself");

    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    let gone = back.ask("POST", &path, looked).await;
    assert_eq!((gone.status, &gone.body["state"]), (StatusCode::OK, &json!("missed")), "{}", gone.body);
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!(m.fake.taken(), taken, "nothing new left");
    let held = "SELECT count(*) FROM billing.payment_failure WHERE next = 'person' AND code = 'let_go' AND lifted_at IS NULL";
    assert_eq!(back.number(held).await, 1, "a person allows the next charge");
    let first = sqlx::query_scalar::<_, String>("SELECT state FROM billing.payment WHERE id = $1::uuid").bind(&one).fetch_one(&back.pool).await.unwrap();
    assert_eq!(first, "unknown");
    copies.end(old).await;
}

/// A bill is paid on a page after the copy, so in the copy it is open.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_who_paid_on_a_page_after_the_copy_is_not_charged_and_is_found_by_a_person(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let account = m.account(1).await;
    m.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
    let made = m.done("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let (m, old) = copies.take(m, 1).await;
    let open = Client::new(&m.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!(open.status, StatusCode::OK, "{}", open.body);
    let page = m.fake.books.lock().unwrap().pages[0].asked["reference"].as_str().unwrap().to_string();
    let notice = item("AUTHORISATION", "PSPONPAGE", "", &page, 5_000, true, json!({}));
    assert_eq!(m.notice(std::slice::from_ref(&notice)).await, StatusCode::OK);
    assert_eq!(m.number("SELECT count(*) FROM billing.payment WHERE state = 'paid'").await, 1);

    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    let named = &stop["asked"][0];
    assert_eq!((&named["payment_id"], &named["amount_minor"], &named["state"]), (&json!(page), &json!(5_000), &json!("listed")), "{stop}");
    let name = "SELECT first_name || ' ' || last_name FROM people.person WHERE id = (SELECT person_id FROM billing.account WHERE id = $1)";
    assert_eq!(named["payer"].as_str().unwrap(), sqlx::query_scalar::<_, String>(name).bind(account).fetch_one(&back.pool).await.unwrap());
    assert!(stop["knows_until"].is_string());
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);

    // The month is billed. The other member pays, and nothing is asked of this one.
    back.first_run().await;
    billing::daily(&back.app).await;
    let shopper: String =
        sqlx::query_scalar("SELECT payer_ref FROM billing.payment_method WHERE account_id = $1").bind(account).fetch_one(&back.pool).await.unwrap();
    let mine = || m.fake.taken().iter().filter(|t| t.payer == shopper || t.reference == page).count();
    assert_eq!((mine(), m.fake.taken().len()), (0, 1));
    let again = Client::new(&back.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!((&again.body["state"], m.fake.books.lock().unwrap().pages.len()), (&json!("on_its_way"), 1), "and no second page is opened");

    let found = back.ask("POST", &format!("/v1/payments/{page}/found"), json!({ "provider_ref": "PSPONPAGE", "reason": "It is in the list there" })).await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    assert_eq!(found.body["state"], "paid", "its notice went to the database that is gone, so the person's word counts");
    // The same page under another number is for a person to look at, and no second payment in the books.
    let other = item("AUTHORISATION", "PSPOTHER", "", &page, 5_000, true, json!({}));
    assert_eq!(back.notice(&[other]).await, StatusCode::OK);
    let refunds = async || (give_back(&back, &page).await.status, m.fake.books.lock().unwrap().refunds.clone());
    assert_eq!(refunds().await, (StatusCode::CONFLICT, vec![]), "paid twice there, and neither is known to be the one that was typed");
    assert_eq!(back.number("SELECT count(*) FROM billing.payment WHERE cause = 'link' AND state = 'paid' AND strpos(look, 'PSPOTHER') > 0").await, 1);
    for _ in 0..2 {
        assert_eq!(back.notice(std::slice::from_ref(&notice)).await, StatusCode::OK);
    }
    let paid = "SELECT count(*) FROM billing.payment WHERE cause = 'link' AND state = 'paid' AND taken_minor = 5000";
    assert_eq!(back.number(paid).await, 1);
    let locker = "SELECT s.open_minor FROM billing.invoice_standing s JOIN billing.invoice_line l ON l.invoice_id = s.id WHERE l.description = 'Locker'";
    assert_eq!(back.number(locker).await, 0, "the bill is paid once");
    assert_eq!(refunds().await, (StatusCode::CREATED, vec![("PSPONPAGE".into(), 5_000)]));
    assert_eq!(refunds().await.0, StatusCode::CONFLICT);
    copies.end(old).await;
}

/// The reader itself came after the copy too, so the copy knows neither it nor the payment.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_who_paid_at_a_reader_after_the_copy_is_held(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    let reader = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": "V400m-324688179", "name": "Front desk" })).await;
    let ask = json!({ "account_id": m.account(1).await, "amount_minor": 600, "more_than_owed": true });
    let mut paid = vec![];
    for amount in [600, 700] {
        let mut ask = ask.clone();
        ask["amount_minor"] = json!(amount);
        let r = m.done("POST", &format!("/v1/terminals/{}/payments", reader["id"].as_str().unwrap()), ask).await;
        assert_eq!(r["state"], "paid", "{r}");
        paid.push(r["id"].as_str().unwrap().to_string());
    }
    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    let named: Vec<(&str, &str)> = stop["asked"].as_array().unwrap().iter().map(|a| (a["id"].as_str().unwrap(), a["state"].as_str().unwrap())).collect();
    assert_eq!(named, [(paid[0].as_str(), "listed"), (paid[1].as_str(), "waiting")], "{stop}");
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    let looked = json!({ "looked_there": true, "reason": "It is not in the list there" });
    for id in &paid {
        assert_eq!(press(&back, 1, 800).await.status, StatusCode::CONFLICT, "held until both have an end");
        billing::daily(&back.app).await;
        let r = back.ask("POST", &format!("/v1/payments/{id}/let-go"), looked.clone()).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    assert!(m.fake.taken().is_empty());
    copies.end(old).await;
}

/// One of the payers has a payment from the time after the copy that could not be put on the list yet.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_whose_payment_is_not_on_the_list_yet_is_charged_for_nothing_else(pool: PgPool) {
    let (m, copies) = club(pool).await;
    for n in [1, 2] {
        assert_eq!(press(&m, n, 1_000).await.body["state"], "paid");
    }
    let waits = "WITH b AS (INSERT INTO billing.put_back (id, why, went_on_at, went_on_by) VALUES (gen_random_uuid(), 'older', now(), '{}') RETURNING id)
         INSERT INTO billing.put_back_ask (id, put_back_id, asked, asked_at) SELECT x.id, b.id, jsonb_build_object('id', x.id, 'account_id', $1::uuid), now()
         FROM b, (SELECT gen_random_uuid() AS id) x";
    sqlx::query(waits).bind(m.account(1).await).execute(&m.pool).await.unwrap();
    let next = "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
         SELECT gen_random_uuid(), club_id, account_id, method_id, provider_account_id, how, 700, currency, 'sent', cause, provider, actor FROM billing.payment WHERE account_id = $1";
    for (n, rows) in [(1, 0), (2, 1)] {
        assert_eq!(sqlx::query(next).bind(m.account(n).await).execute(&m.pool).await.unwrap().rows_affected(), rows, "payer {n}");
    }
    copies.end(vec![]).await;
}

/// At the time of the copy the old system still charges the members, and Harbor charges them after it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_before_the_switch_does_not_charge_the_month_again_after_the_next_switch(pool: PgPool) {
    let (m, mut copies) = club_before_the_switch(pool).await;
    let (m, old) = copies.take(m, 1).await;
    let r = m.take_over().await;
    assert!(r.status.is_success(), "{}", r.body);
    m.first_run().await;
    let taken = m.fake.taken();
    assert_eq!(taken.len(), 2);

    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    assert!(back.chargeable().await.is_empty(), "at that time Harbor charges nobody");
    let stop = stopped(&back).await;
    let all: Vec<&Value> = stop["asked"].as_array().unwrap().iter().map(|a| &a["state"]).collect();
    assert_eq!(all, ["listed", "listed"], "{stop}");
    assert_eq!((&stop["total"], &stop["open"]), (&json!(2), &json!(2)));
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);

    let r = back.take_over().await;
    assert!(r.status.is_success(), "{}", r.body);
    back.first_run().await;
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!(press(&back, 1, 700).await.status, StatusCode::CONFLICT);
    assert_eq!(m.fake.taken(), taken, "the month is not charged a second time");

    // A person finds both at the provider. Should the notices come once more, nothing changes.
    for t in &taken {
        let found = json!({ "provider_ref": t.psp, "reason": "It is in the list there" });
        let r = back.ask("POST", &format!("/v1/payments/{}/found", t.reference), found).await;
        assert_eq!((r.status, &r.body["state"]), (StatusCode::OK, &json!("paid")), "{}", r.body);
        assert_eq!(back.notice(&[item("AUTHORISATION", &t.psp, "", &t.reference, t.amount, true, json!({}))]).await, StatusCode::OK);
    }
    billing::daily(&back.app).await;
    assert_eq!(back.number("SELECT count(*) FROM billing.invoice_standing WHERE open_minor <> 0").await, 0);
    assert_eq!(back.number("SELECT count(*) FROM billing.invoice WHERE run_id IS NOT NULL").await, 2, "billed once");
    let held: i64 = taken.iter().map(|t| t.amount).sum();
    assert_eq!(back.number("SELECT sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'").await, held);
    assert_eq!(back.number("SELECT count(*) FROM billing.payment WHERE look IS NOT NULL").await, 0);
    assert_eq!(m.fake.taken(), taken);
    copies.end(old).await;
}

/// When the copy is made a person has let go of a payment. The provider says after it that it was taken, and it is given back.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_whose_payment_the_copy_takes_for_missed_is_not_made_twice(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    press(&m, 1, 500).await;
    let good = std::fs::read(last_mark(&m)).unwrap();
    std::fs::write(last_mark(&m), "no mark").unwrap();
    let id = press(&m, 1, 1_000).await.body["id"].as_str().unwrap().to_string();
    std::fs::write(last_mark(&m), good).unwrap();
    sqlx::query("UPDATE billing.payment SET created_at = now() - interval '3 days' WHERE amount_minor = 1000").execute(&m.pool).await.unwrap();
    let looked = json!({ "looked_there": true, "reason": "It is not in the list there" });
    assert_eq!(m.done("POST", &format!("/v1/payments/{id}/let-go"), looked).await["state"], "missed");
    let (m, old) = copies.take(m, 1).await;
    let late = item("AUTHORISATION", "PSPLATE", "", &id, 1_000, true, json!({}));
    assert_eq!(m.notice(std::slice::from_ref(&late)).await, StatusCode::OK);
    let path = format!("/v1/payments/{id}/refunds");
    let give_back = json!({ "amount_minor": 1_000, "reason": "Moved away" });
    m.done("POST", &path, give_back.clone()).await;
    let refunds = || m.fake.books.lock().unwrap().refunds.len();
    assert_eq!(refunds(), 1);

    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    assert_eq!((&stop["asked"][0]["state"], &stop["asked"][0]["is_refund"]), (&json!("by_hand"), &json!(true)), "{stop}");
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    let listed = back.get("/v1/billing/put-back/asks").await;
    assert_eq!((&listed["total"], &listed["asks"][0]["state"]), (&json!(1), &json!("by_hand")), "it stays where a person finds it");

    // The notice comes once more, and then the refund belongs to a payment that was taken.
    assert_eq!(back.notice(&[late]).await, StatusCode::OK);
    assert_eq!(back.ask("POST", &path, give_back.clone()).await.status, StatusCode::CONFLICT);
    billing::daily(&back.app).await;
    assert_eq!(back.texts("SELECT state FROM billing.refund").await, ["unknown"]);
    let no = back.ask("POST", &path, give_back).await;
    assert!(no.status.is_client_error(), "{}", no.body);
    assert_eq!(refunds(), 1, "given back once");
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_of_somebody_who_is_not_in_the_copy_waits_until_a_person_has_looked(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    let paid = press(&m, 1, 1_500).await.body;
    // The one who paid came after the copy.
    let mark = last_mark(&m).with_file_name(format!("{}.json", {
        let last: Value = serde_json::from_slice(&std::fs::read(last_mark(&m)).unwrap()).unwrap();
        last["mark"].as_str().unwrap().to_string()
    }));
    let mut under: Value = serde_json::from_slice(&std::fs::read(&mark).unwrap()).unwrap();
    under["asks"][0]["account_id"] = json!(Uuid::now_v7());
    std::fs::write(&mark, under.to_string()).unwrap();

    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    billing::daily(&back.app).await;
    let page = format!("/v1/billing/put-back/asks?club_id={}", back.club);
    let ask = back.get(&page).await["asks"][0].clone();
    assert_eq!((&ask["id"], &ask["payer"], &ask["amount_minor"], &ask["state"]), (&paid["id"], &Value::Null, &json!(1_500), &json!("by_hand")));
    let overview = format!("/v1/billing?club_id={}", back.club);
    assert_eq!(back.get(&overview).await["asked_before"], 1);

    let path = format!("/v1/billing/put-back/asks/{}/looked-up", ask["id"].as_str().unwrap());
    let there = json!({ "there": true, "provider_ref": m.fake.taken()[0].psp, "reason": "They joined that morning" });
    for wrong in [json!({ "there": true, "reason": "It is there" }), json!({ "there": false, "reason": " " })] {
        assert_eq!(back.ask("POST", &path, wrong).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let r = back.ask("POST", &path, there.clone()).await;
    assert_eq!((r.status, &r.body["outcome"]), (StatusCode::OK, &json!("done")), "{}", r.body);
    assert_eq!(back.ask("POST", &path, there).await.status, StatusCode::CONFLICT);
    assert_eq!((back.get(&page).await["total"].clone(), back.get(&overview).await["asked_before"].clone()), (json!(0), json!(0)));
    assert_eq!(back.number("SELECT count(*) FROM platform.audit_log WHERE action = 'billing.asked_looked_up'").await, 1);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_long_list_says_how_long_it_is_and_can_be_read_to_its_end(pool: PgPool) {
    let (m, copies) = club(pool).await;
    let many = "WITH b AS (INSERT INTO billing.put_back (id, why) VALUES (gen_random_uuid(), 'older') RETURNING id)
         INSERT INTO billing.put_back_ask (id, put_back_id, asked, asked_at, state)
         SELECT x.id, b.id, jsonb_build_object('id', x.id, 'account_id', gen_random_uuid(), 'club_id', $1::uuid, 'amount_minor', x.n, 'currency', 'USD'), now() - x.n * interval '1 minute',
           CASE WHEN x.n % 50 = 0 THEN 'by_hand' ELSE 'waiting' END
         FROM b, (SELECT gen_random_uuid() AS id, n FROM generate_series(1, 250) n) x";
    sqlx::query(many).bind(m.club).execute(&m.pool).await.unwrap();
    let stop = stopped(&m).await;
    assert_eq!((&stop["total"], &stop["open"], stop["asked"].as_array().unwrap().len()), (&json!(250), &json!(250), 200));
    let (mut read, mut after) = (vec![], String::new());
    loop {
        let page = m.get(&format!("/v1/billing/put-back/asks?limit=100{after}")).await;
        assert_eq!(page["total"], 250);
        read.extend(page["asks"].as_array().unwrap().clone());
        let Some(next) = page["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    assert!(read.iter().take(5).all(|a| a["state"] == "by_hand"), "those for a person come first");
    let ids: std::collections::HashSet<&str> = read.iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!((read.len(), ids.len()), (250, 250));
    copies.end(vec![]).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_the_provider_contradicts_a_person_the_payment_counts_once_and_is_listed(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    for (n, amount) in [(1, 1_000), (2, 1_100), (1, 1_200), (2, 1_300)] {
        assert_eq!(press(&m, n, amount).await.body["state"], "paid");
    }
    let taken = m.fake.taken();
    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    assert_eq!(go_on(&back, &stopped(&back).await).await, StatusCode::OK);
    for t in &taken {
        billing::daily(&back.app).await;
        let found = json!({ "provider_ref": t.psp, "reason": "It is in the list there" });
        let r = back.ask("POST", &format!("/v1/payments/{}/found", t.reference), found).await;
        assert_eq!((r.status, &r.body["state"], &r.body["look"]), (StatusCode::OK, &json!("paid"), &Value::Null), "{}", r.body);
    }
    let clearing = "SELECT sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'";
    assert_eq!(back.number(clearing).await, 4_600);

    // Refused, another amount, another number, and not known there at all.
    let says =
        |n: usize, psp: &str, amount: i64, success: bool| item("AUTHORISATION", psp, "", &taken[n].reference, amount, success, json!({ "reason": "Refused" }));
    let notices = [says(0, &taken[0].psp, 1_000, false), says(1, &taken[1].psp, 1_150, true), says(2, "PSPOTHER", 1_200, true)];
    let body: Value = sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1::uuid ORDER BY id LIMIT 1")
        .bind(&taken[3].reference)
        .fetch_one(&back.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        for notice in &notices {
            assert_eq!(back.notice(std::slice::from_ref(notice)).await, StatusCode::OK);
        }
        let late = payments::Heard { ask: serde_json::from_value(body.clone()).unwrap(), said: Answer::Charge(Outcome::Never) };
        payments::heard(&back.app, &late).await.unwrap();
        billing::daily(&back.app).await;
    }
    let listed = async || -> Vec<(i64, String, String)> {
        let sql = "SELECT taken_minor, state, look FROM billing.payment WHERE look IS NOT NULL ORDER BY amount_minor";
        sqlx::query_as(sql).fetch_all(&back.pool).await.unwrap()
    };
    let all = listed().await;
    assert_eq!(
        all.iter().map(|(amount, state, _)| (*amount, state.as_str())).collect::<Vec<_>>(),
        [1_000, 1_100, 1_200, 1_300].map(|a| (a, "paid")),
        "{all:?}"
    );
    for ((.., look), word) in all.iter().zip(["was not taken", "11.50", "PSPOTHER", "does not have this"]) {
        assert_eq!(look.matches(word).count(), 1, "said once: {look}");
    }
    assert_eq!(back.number(clearing).await, 4_600, "each counts once");
    let decide = back.get(&format!("/v1/billing?club_id={}", back.club)).await;
    assert_eq!(decide["look"], 4, "{decide}");

    // The payout says it its own way: what differs is a line of its own, and nothing counts twice.
    let line = |n: &str, psp: &str, reference: Option<&str>, gross: i64| PayoutLine {
        line_ref: n.into(),
        kind: "payment".into(),
        provider_ref: Some(psp.into()),
        payment_ref: None,
        reference: reference.map(|r| r.parse().unwrap()),
        gross_minor: gross,
        fee_minor: 0,
    };
    let lines = vec![line("1", &taken[1].psp, None, 1_150), line("2", "PSPOTHER", None, 1_200), line("3", &taken[3].psp, Some(&taken[3].reference), 1_300)];
    let payout = Payout { provider_ref: "BATCH1".into(), arrived_on: chrono::Utc::now().date_naive(), net_minor: 3_650, currency: "USD".into(), lines };
    let mut tx = back.pool.begin().await.unwrap();
    billing::matching::arrived(&mut tx, back.provider, &[payout], None).await.unwrap();
    tx.commit().await.unwrap();
    let lines: Vec<(Option<String>, i64)> =
        sqlx::query_as("SELECT problem, unmatched_minor FROM billing.payout_line ORDER BY line_ref").fetch_all(&back.pool).await.unwrap();
    assert_eq!(lines, [(Some("amount".into()), 50), (Some("unknown".into()), 1_200), (None, 0)]);
    assert_eq!(back.number(clearing).await, 4_600 - 1_100 - 1_300);
    assert_eq!(back.number("SELECT sum(taken_minor)::bigint FROM billing.payment WHERE state = 'paid'").await, 4_600);
    assert_eq!(m.fake.taken(), taken);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_that_cannot_be_written_keeps_no_other_off_the_list(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    let first = press(&m, 1, 1_500).await.body;
    let mark = |m: &Mover| {
        let last: Value = serde_json::from_slice(&std::fs::read(last_mark(m)).unwrap()).unwrap();
        last_mark(m).with_file_name(format!("{}.json", last["mark"].as_str().unwrap()))
    };
    let bad = mark(&m);
    let mut under: Value = serde_json::from_slice(&std::fs::read(&bad).unwrap()).unwrap();
    under["asks"][0]["amount_minor"] = json!(0);
    std::fs::write(&bad, under.to_string()).unwrap();
    assert_eq!(press(&m, 2, 2_500).await.body["state"], "paid");
    let taken = m.fake.taken();

    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    let stop = stopped(&back).await;
    let states: Vec<(&Value, &Value)> = stop["asked"].as_array().unwrap().iter().map(|a| (&a["amount_minor"], &a["state"])).collect();
    assert_eq!(states, [(&json!(0), &json!("waiting")), (&json!(2_500), &json!("listed"))], "{stop}");
    assert_eq!(go_on(&back, &stop).await, StatusCode::OK);
    billing::daily(&back.app).await;
    assert_ne!(press(&back, 1, 700).await.body["state"], "paid", "its payer stays held");
    assert_eq!(m.fake.taken(), taken);

    // It is tried again each time.
    sqlx::query("UPDATE billing.put_back_ask SET asked = jsonb_set(asked, '{amount_minor}', '1500') WHERE id = $1::uuid")
        .bind(first["id"].as_str())
        .execute(&back.pool)
        .await
        .unwrap();
    billing::daily(&back.app).await;
    assert_eq!(back.number("SELECT count(*) FROM billing.payment WHERE state = 'unknown'").await, 2);
    assert_eq!(m.fake.taken(), taken);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_found_under_a_wrong_number_can_be_taken_back_and_is_charged_once(pool: PgPool) {
    let (m, mut copies) = club(pool).await;
    let account = m.account(1).await;
    m.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
    let (m, old) = copies.take(m, 1).await;
    for (n, amount) in [(1, 5_000), (2, 1_100)] {
        assert_eq!(press(&m, n, amount).await.body["state"], "paid");
    }
    let taken = m.fake.taken();
    let (one, two) = (&taken[0], &taken[1]);
    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    assert_eq!(go_on(&back, &stopped(&back).await).await, StatusCode::OK);

    // The number belongs to the payment of the other member.
    let found = json!({ "provider_ref": two.psp, "reason": "It is in the list there" });
    let r = back.ask("POST", &format!("/v1/payments/{}/found", one.reference), found).await;
    assert_eq!((&r.body["state"], &r.body["by_word"]), (&json!("paid"), &json!(true)), "{}", r.body);
    let locker = "SELECT s.open_minor FROM billing.invoice_standing s JOIN billing.invoice_line l ON l.invoice_id = s.id WHERE l.description = 'Locker'";
    assert_eq!(back.number(locker).await, 0);
    let says =
        |reference: &str, psp: &str, amount: i64, success: bool| item("AUTHORISATION", psp, "", reference, amount, success, json!({ "reason": "Refused" }));
    for _ in 0..2 {
        assert_eq!(back.notice(&[says(&one.reference, "PSPREFUSED", 5_000, false)]).await, StatusCode::OK);
        assert_eq!(back.notice(&[says(&two.reference, &two.psp, 1_100, true)]).await, StatusCode::OK);
    }
    let path = format!("/v1/payments/{}", one.reference);
    let listed = back.get(&path).await;
    let look = listed["look"].as_str().unwrap();
    assert!(look.contains("PSPREFUSED was not taken") && look.contains("is another payment"), "{look}");
    let other = back.get(&format!("/v1/payments/{}", two.reference)).await;
    assert_eq!((&other["state"], &other["by_word"], &other["look"]), (&json!("paid"), &json!(false), &Value::Null), "{other}");
    assert_eq!(back.ask("POST", &format!("{path}/refunds"), json!({ "reason": "They asked" })).await.status, StatusCode::CONFLICT);

    let decide = |id: &str| format!("/v1/billing/failures/{id}");
    let no = |reason: &str| json!({ "action": "not_collected", "reason": reason });
    assert_eq!(back.ask("POST", &decide(&one.reference), no(" ")).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(back.ask("POST", &decide(&two.reference), no("A mistake")).await.status, StatusCode::CONFLICT, "the provider has said it");
    assert_eq!(back.number(locker).await, 0);
    let r = back.ask("POST", &decide(&one.reference), no("The bank refused it")).await;
    assert_eq!((r.status, &r.body["look"], &r.body["by_word"]), (StatusCode::OK, &Value::Null, &json!(false)), "{}", r.body);
    assert_eq!(back.ask("POST", &decide(&one.reference), no("The bank refused it")).await.status, StatusCode::CONFLICT);
    // Every page says the same: it was not taken, for the reason that was written, and Harbor tries again.
    assert_eq!((&r.body["not_taken"], &r.body["in_bank_on"]), (&json!(true), &Value::Null), "{}", r.body);
    let listed = async |state: &str| {
        let found = back.get(&format!("/v1/payments?state={state}")).await;
        found["payments"].as_array().unwrap().iter().any(|p| p["id"] == json!(one.reference) && p["not_taken"] == json!(true))
    };
    assert_eq!((listed("paid").await, listed("declined").await, listed("").await), (false, true, true));
    let failure = async || back.get(&format!("/v1/billing/failures?payment_id={}", one.reference)).await[0].clone();
    let f = failure().await;
    assert_eq!((&f["code"], &f["decided_why"], &f["held"]), (&json!("not_taken"), &json!("The bank refused it"), &json!(false)), "{f}");
    let tries_again = |say: &Value| say.as_str().unwrap().contains("We will try to collect it again");
    assert!(tries_again(&f["to_say"]), "{f}");
    let debts = back.get("/v1/billing/debts").await;
    assert!(tries_again(&debts["debts"][0]["to_say"]), "{debts}");
    assert_eq!(back.number(locker).await, 5_000, "owed again, once");
    assert_eq!(m.fake.taken(), taken, "nothing went to the provider");
    let first = "SELECT count(*) FROM (SELECT l.ledger_code FROM billing.ledger_line l JOIN billing.ledger_txn t ON t.id = l.txn_id
         WHERE t.source_id IN (SELECT id FROM billing.payment WHERE amount_minor = 5000 UNION ALL SELECT d.id FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.amount_minor = 5000)
         GROUP BY l.ledger_code HAVING sum(l.amount_minor) <> 0) x";
    assert_eq!(back.number(first).await, 0, "the books hold nothing of it");

    // The daily work collects it, and the month is billed a day later.
    let mine = || m.fake.taken().iter().filter(|t| t.payer == one.payer).map(|t| t.amount).sum::<i64>();
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!((mine(), back.number(locker).await), (5_000 + 5_000, 0), "charged once more");
    assert_eq!(failure().await["to_say"], json!(""), "it has tried, so there is nothing left to say");
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 1").execute(&back.pool).await.unwrap();
    back.first_run().await;
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!(back.number("SELECT count(*) FROM billing.invoice_standing WHERE open_minor <> 0").await, 0);
    assert_eq!(mine(), 5_000 + 5_000 + 12_900, "the month and the locker, each once");

    // The money was there all along: it counts once, as credit, and a person sees that it came twice.
    let before = back.number("SELECT sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'").await;
    for _ in 0..2 {
        assert_eq!(back.notice(&[says(&one.reference, &one.psp, 5_000, true)]).await, StatusCode::OK);
    }
    assert_eq!(back.number("SELECT sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'").await, before + 5_000);
    assert_eq!(back.number("SELECT -sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code = 'credit'").await, 5_000);
    let late = back.get(&path).await;
    assert!(late["look"].as_str().unwrap().contains("another payment"), "{late}");
    assert_eq!((&late["provider_ref"], &late["not_taken"]), (&json!(one.psp), &json!(false)));
    copies.end(old).await;
}

const CLEARING: &str = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'";

/// Two members pay after the copy, the first of them the bill of the month, and the copy goes on without knowing how that ended.
async fn two_paid(pool: PgPool) -> (Mover, Mover, Copies, Vec<PgPool>, Vec<Taken>) {
    let (m, mut copies) = club(pool).await;
    let (m, old) = copies.take(m, 1).await;
    for (n, amount) in [(1, 12_900), (2, 1_100)] {
        assert_eq!(press(&m, n, amount).await.body["state"], "paid");
    }
    let taken = m.fake.taken();
    let back = over(&m, old[0].clone(), m.app.files.clone());
    billing::daily(&back.app).await;
    assert_eq!(go_on(&back, &stopped(&back).await).await, StatusCode::OK);
    (m, back, copies, old, taken)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_goes_back_for_a_number_that_only_a_person_typed(pool: PgPool) {
    let (m, back, copies, old, taken) = two_paid(pool).await;
    let (one, two) = (&taken[0], &taken[1]);
    let refunds = || m.fake.books.lock().unwrap().refunds.clone();
    // The number of the other member's payment.
    let r = found(&back, &one.reference, &two.psp).await;
    assert_eq!((&r.body["state"], &r.body["not_confirmed"]), (&json!("paid"), &json!(true)), "{}", r.body);

    // At the desk.
    let no = give_back(&back, &one.reference).await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.body["detail"].as_str().unwrap().contains("has not confirmed"), "{}", no.body);
    // By a run that corrects days that were billed, and by a membership that ends with money back.
    let accounts = vec![back.account(1).await, back.account(2).await];
    let w = World {
        app: back.app.clone(),
        pool: back.pool.clone(),
        desk: Client { app: back.app.clone(), headers: back.desk.headers.clone() },
        club: back.club,
        accounts,
    };
    back.first_run().await;
    let credit = async || back.number("SELECT -coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = 'credit'").await;
    let mut had = credit().await;
    for what in [Change::Freeze { until: Some(on(12)), code: "ordinary".into(), fee_minor: 0, extends: false, note: None }, Change::Cancel { asked_on: on(20) }]
    {
        change(&w, 0, if matches!(what, Change::Freeze { .. }) { on(11) } else { on(20) }, what).await;
        w.billed().await;
        billing::daily(&back.app).await;
        assert!(credit().await > had, "what they get back is credit");
        had = credit().await;
    }
    // A question that was made all the same stops at the place where every question leaves.
    let refund = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor)
         SELECT $1, id, account_id, 100, currency, 'They asked', false, 'sent', actor FROM billing.payment WHERE id = $2::uuid",
    )
    .bind(refund)
    .bind(&one.reference)
    .execute(&back.pool)
    .await
    .unwrap();
    let body: Value = sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1::uuid LIMIT 1")
        .bind(&one.reference)
        .fetch_one(&back.pool)
        .await
        .unwrap();
    let what = Refund { reference: refund, payment_ref: two.psp.clone(), amount_minor: 100, currency: "USD".into(), asked_at: chrono::Utc::now() };
    let ask = Ask { id: Uuid::now_v7(), what: What::Refund(what), ..serde_json::from_value(body).unwrap() };
    sqlx::query("INSERT INTO billing.provider_ask (id, provider_account_id, what, subject_id, body) VALUES ($1, $2, 'refund', $3, $4)")
        .bind(ask.id)
        .bind(ask.provider_account)
        .bind(refund)
        .bind(serde_json::to_value(&ask).unwrap())
        .execute(&back.pool)
        .await
        .unwrap();
    payments::send(&back.app, ask).await.unwrap();
    billing::daily(&back.app).await;
    let state: (String, String) = sqlx::query_as("SELECT state, failure FROM billing.refund WHERE id = $1").bind(refund).fetch_one(&back.pool).await.unwrap();
    assert!(state.0 == "failed" && state.1.contains("has not confirmed"), "{state:?}");
    assert_eq!(refunds(), [], "nobody else's money went back");
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn once_the_provider_has_said_it_the_money_goes_back_once(pool: PgPool) {
    let (m, back, copies, old, taken) = two_paid(pool).await;
    let refunds = || m.fake.books.lock().unwrap().refunds.clone();
    for t in &taken {
        assert_eq!(found(&back, &t.reference, &t.psp).await.body["state"], "paid");
    }
    // Nothing counts without this payment's own reference, neither a notice nor a report.
    let other = Uuid::now_v7().to_string();
    let said = |n: usize, reference: &str| item("AUTHORISATION", &taken[n].psp, "", reference, taken[n].amount, true, json!({}));
    let collected = |psp: &str, reference: &str| item("CAPTURE", psp, &taken[0].psp, reference, 12_900, true, json!({}));
    let reported = async |n: &str, reference: Option<&str>| {
        let line = PayoutLine {
            line_ref: "1".into(),
            kind: "payment".into(),
            provider_ref: Some(taken[1].psp.clone()),
            payment_ref: None,
            reference: reference.map(|r| r.parse().unwrap()),
            gross_minor: 1_100,
            fee_minor: 0,
        };
        let payout =
            Payout { provider_ref: n.into(), arrived_on: chrono::Utc::now().date_naive(), net_minor: 1_100, currency: "USD".into(), lines: vec![line] };
        let mut tx = back.pool.begin().await.unwrap();
        billing::matching::arrived(&mut tx, back.provider, &[payout], None).await.unwrap();
        tx.commit().await.unwrap();
    };
    assert_eq!(back.notice(&[said(0, ""), said(1, &other), collected("CAP1", &other)]).await, StatusCode::OK);
    reported("BATCH1", None).await;
    reported("BATCH2", Some(&taken[0].reference)).await;
    for t in &taken {
        assert_eq!(give_back(&back, &t.reference).await.status, StatusCode::CONFLICT);
        assert_eq!(back.get(&format!("/v1/payments/{}", t.reference)).await["not_confirmed"], true);
    }
    assert_eq!(back.get("/v1/billing/notices").await.as_array().unwrap().len(), 3, "all are listed for a person");
    assert_eq!(back.number(CLEARING).await, 14_000);

    assert_eq!(back.notice(&[collected("CAP2", &taken[0].reference)]).await, StatusCode::OK);
    reported("BATCH3", Some(&taken[1].reference)).await;
    assert_eq!(back.number(CLEARING).await, 12_900, "the payout that waited has its payment, and no other has");
    assert_eq!(back.get("/v1/billing/notices").await, json!([]));
    for t in &taken {
        let r = give_back(&back, &t.reference).await;
        assert_eq!((r.status, &r.body["not_confirmed"]), (StatusCode::CREATED, &json!(false)), "{}", r.body);
        assert_eq!(give_back(&back, &t.reference).await.status, StatusCode::CONFLICT);
    }
    for _ in 0..2 {
        billing::daily(&back.app).await;
    }
    assert_eq!(refunds(), taken.iter().map(|t| (t.psp.clone(), t.amount)).collect::<Vec<_>>());
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_of_a_number_that_a_person_typed_waits_for_whose_it_is(pool: PgPool) {
    let (m, back, copies, old, taken) = two_paid(pool).await;
    let (one, two) = (&taken[0], &taken[1]);
    assert_eq!(found(&back, &one.reference, &two.psp).await.body["state"], "paid");
    let lost = json!({ "additionalData": { "disputeStatus": "Lost" } });
    let debt = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code IN ('receivable', 'credit')";
    let before = (back.number(CLEARING).await, back.number(debt).await);
    let notices = [
        item("CHARGEBACK", "DIS1", &two.psp, &two.reference, 1_100, true, lost.clone()),
        item("CHARGEBACK", "DIS2", &two.psp, "", 1_100, true, lost),
        item("NOTIFICATION_OF_FRAUD", "FRAUD1", &two.psp, "", 1_100, true, json!({})),
        item("REFUND", "REF1", &two.psp, "", 1_100, true, json!({})),
    ];
    for notice in &notices {
        assert_eq!(back.notice(std::slice::from_ref(notice)).await, StatusCode::OK);
    }
    billing::daily(&back.app).await;
    assert_eq!((back.number(CLEARING).await, back.number(debt).await), before, "no money and no debt moved");
    assert_eq!(back.number("SELECT count(*) FROM billing.dispute").await, 0);
    let mine = back.get(&format!("/v1/payments/{}", one.reference)).await;
    assert!(mine["look"].as_str().unwrap().contains("Nothing was changed here"), "{mine}");
    assert_eq!(back.get("/v1/billing/notices").await.as_array().unwrap().len(), 3, "the two disputes and the refund are listed");
    // The daily work reads what waits once more, and does not list the payment again after somebody has looked at it.
    sqlx::query("UPDATE billing.payment SET look = NULL WHERE id = $1::uuid").bind(&one.reference).execute(&back.pool).await.unwrap();
    billing::daily(&back.app).await;
    assert_eq!(back.get(&format!("/v1/payments/{}", one.reference)).await["look"], Value::Null);
    assert_eq!((back.number(CLEARING).await, back.number(debt).await), before);

    // The provider says whose the number is, and what waited goes there.
    assert_eq!(back.notice(&[item("AUTHORISATION", &two.psp, "", &two.reference, 1_100, true, json!({}))]).await, StatusCode::OK);
    let disputed = "SELECT DISTINCT payment_id::text FROM billing.dispute";
    assert_eq!(back.texts(disputed).await, std::slice::from_ref(&two.reference));
    assert_eq!(back.number(CLEARING).await, before.0, "taken once and lost once");

    // One that names this payment by Harbor's own reference is about this payment.
    let r = back.ask("POST", &format!("/v1/billing/failures/{}", one.reference), json!({ "action": "not_collected", "reason": "It was another one" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(m.fake.books.lock().unwrap().refunds, []);
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_about_a_number_that_a_person_typed_is_listed_once_and_counts_when_it_is_confirmed(pool: PgPool) {
    let (_, back, copies, old, taken) = two_paid(pool).await;
    let one = &taken[0];
    assert_eq!(found(&back, &one.reference, &one.psp).await.body["state"], "paid");
    let line = PayoutLine {
        line_ref: "1".into(),
        kind: "dispute".into(),
        provider_ref: Some(format!("capture:{}", one.psp)),
        payment_ref: None,
        reference: None,
        gross_minor: -12_900,
        fee_minor: 0,
    };
    let payout =
        Payout { provider_ref: "BATCH1".into(), arrived_on: chrono::Utc::now().date_naive(), net_minor: -12_900, currency: "USD".into(), lines: vec![line] };
    let mut tx = back.pool.begin().await.unwrap();
    billing::matching::arrived(&mut tx, back.provider, &[payout], None).await.unwrap();
    tx.commit().await.unwrap();
    let look = async || back.get(&format!("/v1/payments/{}", one.reference)).await["look"].clone();
    let disputes = async || back.number("SELECT count(*) FROM billing.dispute").await;
    assert!(look().await.as_str().unwrap().contains("Nothing was changed here"));

    // Somebody has looked at it. The line is read again with the regular work, and does not list it once more.
    back.ask("POST", &format!("/v1/payments/{}/looked", one.reference), json!({})).await;
    for _ in 0..2 {
        billing::daily(&back.app).await;
        assert_eq!((look().await, disputes().await), (Value::Null, 0));
    }

    assert_eq!(back.notice(&[item("AUTHORISATION", &one.psp, "", &one.reference, 12_900, true, json!({}))]).await, StatusCode::OK);
    for _ in 0..2 {
        billing::daily(&back.app).await;
        assert_eq!(disputes().await, 1, "now it is certain that it is about this payment");
    }
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_with_the_right_reference_confirms_the_number_and_counts(pool: PgPool) {
    let (_, back, copies, old, taken) = two_paid(pool).await;
    let one = &taken[0];
    assert_eq!(found(&back, &one.reference, &one.psp).await.body["state"], "paid");
    let lost = json!({ "additionalData": { "disputeStatus": "Lost" } });
    assert_eq!(back.notice(&[item("CHARGEBACK", "DIS1", &one.psp, &one.reference, 12_900, true, lost)]).await, StatusCode::OK);
    assert_eq!(back.number(CLEARING).await, 0);
    assert_eq!(back.texts("SELECT payment_id::text FROM billing.dispute WHERE state = 'lost'").await, std::slice::from_ref(&one.reference));
    copies.end(old).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_number_that_another_payment_has_is_not_taken(pool: PgPool) {
    let (_, back, copies, old, taken) = two_paid(pool).await;
    let (one, two) = (&taken[0], &taken[1]);
    assert_eq!(found(&back, &two.reference, &two.psp).await.body["state"], "paid");
    for number in [two.psp.clone(), two.psp.to_lowercase(), "OLD2".into()] {
        let r = found(&back, &one.reference, &number).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        assert_eq!(r.body.to_string().contains("Moss"), number != "OLD2", "they may see that payment: {}", r.body);
    }
    // Somebody who may not see the payments does not hear whose it is.
    let blind = with_person(&back.app, &["billing.refund"]).await;
    let r = blind.send("POST", &format!("/v1/payments/{}/found", one.reference), Some(json!({ "provider_ref": two.psp, "reason": "x" }))).await;
    assert!(r.status == StatusCode::UNPROCESSABLE_ENTITY && !r.body.to_string().contains("Moss"), "{}", r.body);
    assert_eq!(back.texts("SELECT state FROM billing.payment WHERE amount_minor = 12900 AND cause <> 'history'").await, ["unknown"]);
    copies.end(old).await;
}
