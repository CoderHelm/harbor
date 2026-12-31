#![allow(clippy::unwrap_used)]

mod common;

use std::time::Instant;

use common::desk::place;
use harbor::access::{Club, facts, facts_before};
use sqlx::PgPool;
use uuid::Uuid;

const FILL: &str = "
SET session_replication_role = replica;
CREATE TEMP TABLE payer AS SELECT n, md5('p' || n)::uuid AS person, md5('a' || n)::uuid AS account, md5('m' || n)::uuid AS membership FROM generate_series(1, 14000) n;
INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id) SELECT person, 'Ada', 'Moss' || n, '1985-01-01', $CLUB FROM payer;
INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id) SELECT md5('c' || n || ' ' || k)::uuid, 'Leo', 'Moss' || n, '2015-01-01', $CLUB FROM payer, generate_series(1, 3) k WHERE n <= 2000;
INSERT INTO billing.account (id, person_id, club_id, currency) SELECT account, person, $CLUB, 'USD' FROM payer;
INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) SELECT membership, account, $PLAN, $CLUB, 'active', '2020-01-01' FROM payer;
INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) SELECT gen_random_uuid(), membership, person, date '2020-01-01' FROM payer
  UNION ALL SELECT gen_random_uuid(), membership, md5('c' || n || ' ' || k)::uuid, date '2020-01-01' FROM payer, generate_series(1, 3) k WHERE n <= 2000;
CREATE TEMP TABLE bill AS SELECT p.*, b, md5('b' || n || ' ' || b)::uuid AS id, b > 1 OR n % 100 >= $LATE AS paid FROM payer p, generate_series(1, 12) b;
INSERT INTO billing.invoice (id, club_id, account_id, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, bill_to, bill_from, actor)
  SELECT id, $CLUB, account, row_number() OVER (), 'INV-', 'USD', 14000, 0, 14000, current_date - b * 30, current_date - b * 30, '{}', '{}', '{}' FROM bill;
INSERT INTO billing.invoice_line (id, invoice_id, position, description, net_minor, tax_minor, tax_category, ledger_code, membership_id)
  SELECT gen_random_uuid(), id, k, 'Line', CASE k WHEN 1 THEN 10000 ELSE 4000 END, 0, 'none', 'income', CASE k WHEN 1 THEN membership END FROM bill, generate_series(1, 2) k;
INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind) SELECT gen_random_uuid(), id, 14000, 'balance' FROM bill WHERE paid;
INSERT INTO billing.ledger_txn (id, club_id, kind, source_id) SELECT id, $CLUB, 'invoice', id FROM bill;
INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
  SELECT gen_random_uuid(), id, $CLUB, current_date - b * 30, 'receivable', account, 14000, 'USD', '{}'::jsonb FROM bill
  UNION ALL SELECT gen_random_uuid(), id, $CLUB, current_date - b * 30, 'receivable', account, -14000, 'USD', '{}'::jsonb FROM bill WHERE paid;
INSERT INTO access.club_rule (club_id, owes_limit_minor) VALUES ($CLUB, 0);
RESET session_replication_role;";

async fn measured(pool: PgPool, late: i32) {
    let p = place(pool.clone()).await;
    let sql = FILL.replace("$CLUB", &format!("'{}'::uuid", p.club)).replace("$PLAN", &format!("'{}'", p.plan)).replace("$LATE", &late.to_string());
    let mut db = pool.acquire().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut *db).await.unwrap();
    sqlx::raw_sql("ANALYZE").execute(&mut *db).await.unwrap();
    let club = Club::read(&mut db, p.club).await.unwrap();
    let people: Vec<Uuid> = sqlx::query_scalar("SELECT person_id FROM memberships.membership_person").fetch_all(&mut *db).await.unwrap();
    let now = chrono::Utc::now();
    let (mut before, mut after, mut stopped) = (vec![], vec![], [0, 0]);
    for _ in 0..7 {
        let t = Instant::now();
        let old = facts_before(&mut db, &club, &people, now).await.unwrap();
        before.push(t.elapsed().as_millis());
        let t = Instant::now();
        let new = facts(&mut db, &club, &people, now).await.unwrap();
        after.push(t.elapsed().as_millis());
        stopped = [&old, &new].map(|all| all.values().filter(|f| f.owes.is_some()).count());
    }
    // One scan at a time: payers and covered people, those of late payers among them.
    let one: Vec<Uuid> =
        sqlx::query_scalar("SELECT person_id FROM memberships.membership_person ORDER BY md5(person_id::text) LIMIT 200").fetch_all(&mut *db).await.unwrap();
    let covered: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM people.person WHERE birth_date > '2010-01-01' AND last_name LIKE 'Moss%' ORDER BY md5(id::text) LIMIT 200")
            .fetch_all(&mut *db)
            .await
            .unwrap();
    let mut scans = vec![];
    for who in [&one, &covered] {
        let (mut old, mut new) = (vec![], vec![]);
        for person in who {
            let t = Instant::now();
            facts_before(&mut db, &club, &[*person], now).await.unwrap();
            old.push(t.elapsed().as_micros());
            let t = Instant::now();
            facts(&mut db, &club, &[*person], now).await.unwrap();
            new.push(t.elapsed().as_micros());
        }
        for mut all in [old, new] {
            all.sort_unstable();
            scans.push((all[100], all[190], all[199]));
        }
    }

    // Once more, and the database says how it went about each question.
    let _ = tracing_subscriber::fmt().with_env_filter("sqlx::postgres::notice=trace").with_ansi(false).with_test_writer().try_init();
    let explain = "LOAD 'auto_explain'; SET auto_explain.log_min_duration = 20; SET auto_explain.log_analyze = on; SET auto_explain.log_buffers = on; SET client_min_messages = log";
    sqlx::raw_sql(explain).execute(&mut *db).await.unwrap();
    println!("PLANS BEFORE");
    facts_before(&mut db, &club, &people, now).await.unwrap();
    println!("PLANS AFTER");
    facts(&mut db, &club, &people, now).await.unwrap();
    println!("PLANS END");
    sqlx::raw_sql("SET client_min_messages = warning").execute(&mut *db).await.unwrap();
    panic!(
        "MEASURED {} people, {late} of 100 payers late: before {before:?} ms, after {after:?} ms, stopped {stopped:?}. One scan in microseconds, half, 95 of 100, all: anybody before, after, covered before, after {scans:?}",
        people.len()
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn usual(pool: PgPool) {
    measured(pool, 8).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_late(pool: PgPool) {
    measured(pool, 40).await;
}
