//! Every rule about whom Harbor may charge, on a new database and on updated ones. Several changes replace the same two
//! functions, and each of them has to keep what was there. Whoever adds a rule adds its rows here.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use common::shape;
use harbor::db::{self, MIGRATIONS};
use sqlx::migrate::Migrator;
use sqlx::{AssertSqlSafe, PgPool};

const CLUB: &str = "'01a2a01f-0000-7000-8000-000000000001'";
const ADA: &str = "'01a2a01f-0000-7000-8000-000000000002'";
const NEW: &str = "'01a2a01f-0000-7000-8000-000000000003'";
const REPLACED: [&str; 2] = ["FUNCTION platform.guard_charge(", "FUNCTION platform.may_charge("];

/// The club's current system still charges.
const THERE: &str = "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), CLUB, 'payments', 'there')";
/// Harbor runs the payments, and nobody has said yet that the other system has stopped.
const NOT_SAID: &str = "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), CLUB, 'payments', 'here')";
const HERE: &str = "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES (gen_random_uuid(), CLUB, 'payments', 'here', now())";
/// The club stays with the other system, and Ada has come over before it.
const ONLY_ADA: &str = "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), CLUB, 'payments', 'there');
  SET LOCAL session_replication_role = replica;
  INSERT INTO platform.person_here (turn_id, person_id, club_id, since, charge_from) VALUES (gen_random_uuid(), ADA, CLUB, now(), now());
  SET LOCAL session_replication_role = origin";
/// The payment was asked for before the database was restored to an earlier time, at which the other system charged.
const RESTORED: &str = "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), CLUB, 'payments', 'there');
  INSERT INTO billing.put_back (id, why) VALUES (CLUB, 'older');
  INSERT INTO billing.put_back_ask (id, put_back_id, asked, asked_at) VALUES (NEW, CLUB, '{}', now())";

/// An import into the club stopped half way.
const HALF_AN_IMPORT: &str = "SET LOCAL session_replication_role = replica;
  INSERT INTO platform.import_batch (id, source, name, state, started_by, half_written) VALUES (NEW, 'old', 'Monday', 'loading', '{}', true);
  INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
  VALUES ('old', 'clubs', 'N', '', CLUB, 1, NEW), ('old', 'people', 'ada', '', ADA, 1, NEW), ('old', 'memberships', 'm1', '', ADA, 1, NEW);
  INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES (ADA, ADA, NEW, CLUB, 'active', current_date);
  SET LOCAL session_replication_role = origin";
/// Ada had credit in the other system that did not come in, and nobody has decided about it.
const CREDIT_WAITS: &str = "INSERT INTO platform.import_batch (id, source, name, state, started_by, half_written) VALUES (NEW, 'old', 'Monday', 'loading', '{}', false);
  INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
  VALUES ('old', 'clubs', 'N', '', CLUB, 1, NEW), ('old', 'people', 'ada', '', ADA, 1, NEW), ('old', 'memberships', 'm1', '', ADA, 1, NEW);
  INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
  VALUES (NEW, 'old', 'b1', NEW, 'b1', 'people', 'ada', 'N', 'USD', '-20.00', -2000, 'balances', 2, 'x', 'x')";
/// Both at once: credit waits, and the payment was asked for before the restore.
const RESTORED_WITH_CREDIT: &str = "INSERT INTO platform.import_batch (id, source, name, state, started_by, half_written) VALUES (NEW, 'old', 'Monday', 'loading', '{}', false);
  INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
  VALUES ('old', 'clubs', 'N', '', CLUB, 1, NEW), ('old', 'people', 'ada', '', ADA, 1, NEW), ('old', 'memberships', 'm1', '', ADA, 1, NEW);
  INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
  VALUES (NEW, 'old', 'b1', NEW, 'b1', 'people', 'ada', 'N', 'USD', '-20.00', -2000, 'balances', 2, 'x', 'x');
  INSERT INTO billing.put_back (id, why) VALUES (CLUB, 'older');
  INSERT INTO billing.put_back_ask (id, put_back_id, asked, asked_at) VALUES (NEW, CLUB, '{}', now())";

/// What is written down.
enum Write {
    /// The kind of bill, and whether it is for a period.
    Bill(&'static str, bool),
    /// How it is paid, its state, and where it came from.
    Payment(&'static str, &'static str, &'static str),
}
use Write::{Bill, Payment};

/// How things are, what is written down, and the code it is refused with. None when it has to be let through.
const RULES: &[(&str, Write, Option<&str>)] = &[
    (HERE, Bill("invoice", true), None),
    (HERE, Payment("card", "sent", "run"), None),
    (THERE, Bill("invoice", true), Some("HB014")),
    (THERE, Payment("card", "sent", "run"), Some("HB014")),
    (THERE, Payment("bank", "sent", "retry"), Some("HB014")),
    (THERE, Payment("card", "sent", "link"), Some("HB014")),
    (THERE, Payment("card", "unknown", "staff"), Some("HB014")),
    (NOT_SAID, Bill("invoice", true), Some("HB014")),
    (NOT_SAID, Payment("card", "sent", "run"), Some("HB014")),
    (ONLY_ADA, Bill("invoice", true), None),
    (ONLY_ADA, Payment("card", "sent", "run"), None),
    // A single sale, a correction, money in the hand and what has happened already.
    (THERE, Bill("invoice", false), None),
    (THERE, Bill("credit_note", true), None),
    (THERE, Payment("cash", "paid", "staff"), None),
    (THERE, Payment("check", "paid", "deposit"), None),
    (THERE, Payment("card", "paid", "desk"), None),
    (THERE, Payment("card", "paid", "history"), None),
    (THERE, Payment("card", "paid", "link"), None),
    // What was asked for before a restore is written down and looked for. It is not sent.
    (RESTORED, Payment("card", "unknown", "run"), None),
    (RESTORED, Payment("card", "sent", "run"), Some("HB014")),
    (RESTORED_WITH_CREDIT, Payment("card", "unknown", "run"), None),
    (RESTORED_WITH_CREDIT, Payment("card", "sent", "run"), Some("HB027")),
    (HALF_AN_IMPORT, Bill("invoice", true), Some("HB015")),
    (HALF_AN_IMPORT, Bill("invoice", false), None),
    (HALF_AN_IMPORT, Payment("card", "sent", "run"), None),
    (CREDIT_WAITS, Bill("invoice", true), Some("HB027")),
    (CREDIT_WAITS, Payment("card", "sent", "run"), Some("HB027")),
    (CREDIT_WAITS, Payment("card", "unknown", "staff"), Some("HB027")),
    (CREDIT_WAITS, Payment("cash", "paid", "staff"), None),
];

fn sql(text: &str) -> AssertSqlSafe<String> {
    AssertSqlSafe(text.replace("CLUB", CLUB).replace("ADA", ADA).replace("NEW", NEW))
}

/// The code something is refused with, and nothing stays.
async fn refused(pool: &PgPool, how_it_is: &str, write: &Write) -> Option<String> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql(sql(how_it_is)).execute(&mut *tx).await.unwrap();
    let text = match write {
        Bill(kind, period) => format!(
            "INSERT INTO billing.invoice (id, club_id, account_id, kind, reason, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, period_start, bill_to, bill_from, actor)
             VALUES (NEW, CLUB, ADA, '{kind}', 'Asked', 'T-', 'USD', 100, 0, 100, current_date, current_date, CASE WHEN {period} THEN current_date END, '{{}}', '{{}}', '{{}}')"
        ),
        Payment(how, state, cause) => format!(
            "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, actor)
             VALUES (NEW, CLUB, ADA, '{how}', 100, CASE WHEN '{state}' = 'paid' THEN 100 END, 'USD', '{state}', '{cause}', '{{}}')"
        ),
    };
    match sqlx::raw_sql(sql(&text)).execute(&mut *tx).await {
        Ok(done) => {
            assert_eq!(done.rows_affected(), 1, "{text}");
            None
        }
        Err(e) => Some(e.as_database_error().and_then(|d| d.code()).unwrap_or_else(|| panic!("{e}")).into()),
    }
}

async fn every_rule_holds(pool: &PgPool) {
    let people = "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (CLUB, 'Tidewater North', 'America/New_York', 'USD', 'US');
      INSERT INTO people.person (id, first_name, last_name) VALUES (ADA, 'Ada', 'Moss');
      INSERT INTO billing.account (id, person_id, club_id, currency) VALUES (ADA, ADA, CLUB, 'USD')";
    sqlx::raw_sql(sql(people)).execute(pool).await.unwrap();
    let mut wrong = vec![];
    for (n, (how_it_is, write, code)) in RULES.iter().enumerate() {
        let found = refused(pool, how_it_is, write).await;
        if found.as_deref() != *code {
            wrong.push(format!("rule {} says {code:?} and the database {found:?}", n + 1));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A reason to refuse without a row of its own would be missed when it is lost.
    let text: String = sqlx::query_scalar("SELECT pg_get_functiondef('platform.guard_charge'::regproc)").fetch_one(pool).await.unwrap();
    let there: BTreeSet<&str> = text.split("ERRCODE = '").skip(1).map(|t| t.split('\'').next().unwrap()).collect();
    assert_eq!(there, RULES.iter().filter_map(|r| r.2).collect(), "every code has a row, and every row a code");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_install_charges_whom_it_may(pool: PgPool) {
    every_rule_holds(&pool).await;
}

#[sqlx::test(migrations = false)]
async fn an_install_from_before_charges_whom_it_may(pool: PgPool) {
    shape::begin_before(&pool).await;
    db::migrate(&pool).await.unwrap();
    every_rule_holds(&pool).await;
}

/// One that had every other rule before Harbor paused payments after a restore.
#[sqlx::test(migrations = false)]
async fn an_install_that_had_the_other_rules_first_charges_whom_it_may(pool: PgPool) {
    let restore = [36, 37, 68];
    let others: Vec<_> = MIGRATIONS.iter().filter(|m| !restore.contains(&m.version)).cloned().collect();
    assert!(others.len() < MIGRATIONS.iter().count());
    Migrator::with_migrations(others).run(&pool).await.unwrap();
    db::migrate(&pool).await.unwrap();
    every_rule_holds(&pool).await;
}

/// One that had everything already but the newest change to these functions.
#[sqlx::test(migrations = false)]
async fn an_install_with_everything_but_the_newest_change_charges_whom_it_may(pool: PgPool) {
    let newest = MIGRATIONS.iter().filter(|m| REPLACED.iter().any(|f| m.sql.as_str().contains(f))).map(|m| m.version).max().unwrap();
    for other in MIGRATIONS.iter().filter(|m| m.version != newest) {
        // What builds on the newest one does not work yet, and comes after it.
        let _ = Migrator::with_migrations(vec![other.clone()]).set_ignore_missing(true).run(&pool).await;
    }
    let had: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success").fetch_all(&pool).await.unwrap();
    assert!(!had.contains(&newest) && shape::BEFORE.iter().all(|v| had.contains(v)), "{had:?}");
    db::migrate(&pool).await.unwrap();
    every_rule_holds(&pool).await;
}
