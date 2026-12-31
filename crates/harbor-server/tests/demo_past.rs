//! The demo has half a year behind it, and nothing else ever has its days moved.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use chrono::{NaiveDate, TimeDelta, Utc};
use common::app;
use harbor::app::App;
use harbor::billing::demo::past::{self, MOVES, STAYS};
use harbor::hosted::Limits;
use harbor::hosted::keeper::keep;
use harbor::{billing, demo};
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// Every row that has to do with money, and every rule of a table, as one number.
async fn all_of_it(pool: &PgPool) -> Vec<(String, String)> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.oid::regclass::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'r' AND (n.nspname = 'billing' OR c.oid::regclass::text IN ('platform.audit_log', 'platform.outbox_event')) ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut out = Vec::new();
    for table in tables {
        let sql = format!("SELECT md5(coalesce(string_agg(t::text, chr(10) ORDER BY t::text), '')) FROM {table} t");
        out.push((table, sqlx::query_scalar(AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()));
    }
    let rules: String =
        sqlx::query_scalar("SELECT string_agg(tgrelid::regclass || ' ' || tgname || ' ' || tgenabled::text, ',' ORDER BY tgrelid, tgname) FROM pg_trigger")
            .fetch_one(pool)
            .await
            .unwrap();
    out.push(("rules".into(), rules));
    out
}

async fn is_refused(pool: &PgPool) {
    let before = all_of_it(pool).await;
    let went = past::move_all(pool, "America/New_York", (TimeDelta::days(-3), -3), &[]).await;
    assert!(went.unwrap_err().to_string().contains("Nothing was changed"));
    assert!(all_of_it(pool).await == before, "a refusal changes nothing");
    let off: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_trigger WHERE tgenabled <> 'O'").fetch_one(pool).await.unwrap();
    assert_eq!(off, 0, "every rule is at work");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_other_database_has_its_days_moved(pool: PgPool) {
    // An install that somebody tries out with invented people is not the demo either.
    demo::fill(&app(pool.clone()), 60, false).await.unwrap();
    let days: i64 = sqlx::query_scalar("SELECT count(DISTINCT issued_on) FROM billing.invoice").fetch_one(&pool).await.unwrap();
    assert_eq!(days, 1, "it has no past");
    is_refused(&pool).await;
    // One that an earlier run began and never finished has the mark of that run.
    let name: String = sqlx::query_scalar("SELECT quote_ident(current_database())").fetch_one(&pool).await.unwrap();
    sqlx::query(AssertSqlSafe(format!("COMMENT ON DATABASE {name} IS 'being made for the demo by {:032x}'", 7))).execute(&pool).await.unwrap();
    is_refused(&pool).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_day_about_money_moves_or_stays(pool: PgPool) {
    let there: BTreeSet<(String, String)> = sqlx::query_as(
        "SELECT a.attrelid::regclass::text, a.attname::text FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = 'billing' AND c.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped AND a.atttypid IN ('date'::regtype, 'timestamptz'::regtype, 'timestamp'::regtype)",
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .into_iter()
    .collect();
    let listed: Vec<(String, String)> =
        MOVES.iter().chain(STAYS).flat_map(|(table, columns)| columns.split(' ').map(|c| (table.to_string(), c.to_string()))).collect();
    let once: BTreeSet<_> = listed.iter().cloned().collect();
    assert_eq!(once.len(), listed.len(), "each is on one of the two lists");
    assert_eq!(there.difference(&once).collect::<Vec<_>>(), Vec::<&(String, String)>::new(), "say in billing/demo/past.rs whether these move with the demo");
    assert_eq!(once.difference(&there).collect::<Vec<_>>(), Vec::<&(String, String)>::new(), "these are gone");
}

/// One copy as a visitor gets it, and the name of what it was made from.
async fn a_copy(main: &App, people: usize) -> PgPool {
    let limits = Limits { copies: 1, ready: 1, people, ..Limits::public() };
    keep(main, &limits, true).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT name FROM platform.place WHERE state = 'spare'").fetch_one(&main.pool).await.unwrap();
    PgPool::connect_with(main.pool.connect_options().as_ref().clone().database(&name)).await.unwrap()
}

async fn end(main: &App) {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.place").fetch_all(&main.pool).await.unwrap();
    for name in names {
        sqlx::query(AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).execute(&main.pool).await.unwrap();
    }
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(sql.to_string())).fetch_one(pool).await.unwrap()
}

/// What the demo tells about money, with every day in it and no id.
async fn told(pool: &PgPool) -> Vec<String> {
    let who = "coalesce((SELECT p.last_name || ', ' || p.first_name || ' ' || (SELECT min(r.source_key) FROM platform.import_record r WHERE r.file = 'people' AND r.target_id = p.id) FROM people.person p WHERE p.id = a.person_id), (SELECT k.name FROM people.company k WHERE k.id = a.company_id))";
    let mut out = Vec::new();
    for sql in [
        "'bill', b.issued_on, b.due_on, b.total_minor) FROM billing.invoice b JOIN billing.account a ON a.id = b.account_id",
        "'payment', p.how, p.state, p.amount_minor, p.reference, (p.created_at AT TIME ZONE 'America/New_York')::date) FROM billing.payment p JOIN billing.account a ON a.id = p.account_id",
        "'reminder', x.action, x.done_on) FROM billing.debt_step_done x JOIN billing.debt_case d ON d.id = x.case_id JOIN billing.account a ON a.id = d.account_id",
        "'late', u.late_since, u.why, u.tries) FROM billing.unpaid u JOIN billing.account a ON a.id = u.account_id",
    ] {
        let sql = format!("SELECT concat_ws(' ', {who}, {sql} ORDER BY 1");
        out.extend(sqlx::query_scalar::<_, String>(AssertSqlSafe(sql)).fetch_all(pool).await.unwrap());
    }
    out
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
#[ignore = "makes the demo twice, which takes minutes. The part of CI for the demo's past runs it"]
async fn a_copy_looks_like_half_a_year_of_work(pool: PgPool) {
    let main = app(pool);
    let (day, days) = (demo::day_at(Utc::now()), demo::days_at(Utc::now()));
    let copy = a_copy(&main, 1_200).await;
    if demo::day_at(Utc::now()) != day {
        // A new day began meanwhile, and what follows is about one day.
        copy.close().await;
        return end(&main).await;
    }
    past::sound(&copy).await.unwrap();
    is_refused(&copy).await;

    // Everybody in every run is billed, excused or listed.
    let runs: Vec<(Uuid, String, NaiveDate)> = sqlx::query_as(
        "SELECT r.id, c.name, r.period_start FROM billing.run r JOIN platform.club c ON c.id = r.club_id WHERE r.state = 'done' ORDER BY r.period_start, c.name",
    )
    .fetch_all(&copy)
    .await
    .unwrap();
    assert_eq!(runs.len(), 18, "three clubs, six months: {runs:?}");
    for (run, club, month) in &runs {
        let c = billing::check::check(&mut copy.acquire().await.unwrap(), *run).await.unwrap();
        let named = c.billed.iter().chain(&c.excused).map(|t| t.count).sum::<i64>() + c.listed.len() as i64;
        assert_eq!(c.memberships, named, "{club} {month}");
    }
    assert_eq!(count(&copy, "SELECT count(*) FROM billing.run r JOIN platform.club c ON c.id = r.club_id WHERE r.state = 'done' AND (r.started_at AT TIME ZONE c.time_zone)::date <> r.period_start").await, 0, "a month is billed on its first day");
    // A person starts the first month, and from the second one on nobody has to. The next one has its hour on the club's own clock.
    let itself = "SELECT count(*) FROM billing.run WHERE by_itself AND started_by ->> 'kind' = 'harbor' AND state = 'done'";
    assert_eq!(count(&copy, itself).await, 15, "three clubs, all months but the first");
    let next = "SELECT count(*) FROM billing.by_itself b JOIN platform.club c ON c.id = b.club_id JOIN billing.run r ON r.club_id = b.club_id AND r.period_start = b.month AND r.state = 'ready' AND r.by_itself
      WHERE b.bills AND b.decided_at < now() - interval '4 months' AND r.due_at AT TIME ZONE c.time_zone = r.period_start + time '06:00'";
    assert_eq!(count(&copy, next).await, 3, "the next month is worked out at each of them");
    let unbilled = "SELECT count(*) FROM billing.by_itself_time t JOIN billing.by_itself b USING (club_id) CROSS JOIN LATERAL generate_series(t.from_month::timestamp, b.month - interval '1 month', interval '1 month') m
      WHERE NOT EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = t.club_id AND r.period_start = m::date AND r.state = 'done')";
    assert_eq!(count(&copy, unbilled).await, 0, "no month is late");
    let late = "SELECT count(*) FROM billing.invoice i JOIN billing.run r ON r.id = i.run_id WHERE i.issued_on <> r.period_start";
    assert_eq!(count(&copy, late).await, 0, "so is every bill of it");

    // Most is paid, some only after a second try.
    let (all, open): (i64, i64) =
        sqlx::query_as("SELECT count(*), count(*) FILTER (WHERE open_minor > 0) FROM billing.invoice_standing WHERE kind = 'invoice'")
            .fetch_one(&copy)
            .await
            .unwrap();
    assert!(all > 900 && open * 12 < all, "{open} of {all} are open");
    let again = count(&copy, "SELECT count(DISTINCT p.account_id) FROM billing.payment p JOIN billing.payment d ON d.account_id = p.account_id AND d.state = 'declined' AND d.created_at < p.created_at WHERE p.cause = 'retry' AND p.state = 'paid'").await;
    assert!(again > 20, "{again} paid after a declined try");

    // Every month has bills at each of the three clubs, and nobody waits since the summer.
    let fewest = "SELECT min(n) FROM (SELECT count(*) AS n FROM billing.invoice WHERE run_id IS NOT NULL GROUP BY run_id) x";
    assert!(count(&copy, fewest).await >= 10, "{}", count(&copy, fewest).await);
    assert_eq!(count(&copy, &format!("SELECT count(*) FROM billing.unpaid WHERE late_since < '{day}'::date - 62")).await, 0);

    // Bills that are 5, 20 and 45 days late, with a reminder after each of them was due.
    for late in [5, 20, 45] {
        let found = count(
            &copy,
            &format!(
                "SELECT count(*) FROM billing.unpaid u JOIN billing.account a ON a.id = u.account_id JOIN platform.club c ON c.id = a.club_id
                 WHERE '{day}'::date - u.late_since = {late} AND u.why = 'invoice' AND u.told_on > u.late_since AND u.told_on <= '{day}'"
            ),
        )
        .await;
        assert!(found >= 2, "{late} days late: {found}");
    }
    assert_eq!(
        count(&copy, "SELECT count(*) FROM billing.debt_step_done x JOIN billing.debt_case d ON d.id = x.case_id WHERE x.done_on < d.opened_on + x.after_days")
            .await,
        0,
        "no reminder is early"
    );
    assert_eq!(count(&copy, "SELECT count(*) FROM billing.account a WHERE a.blocked_since IS NOT NULL AND NOT EXISTS (SELECT 1 FROM billing.debt_case d WHERE d.account_id = a.id AND d.state = 'open' AND d.opened_on + 14 <= a.blocked_since)").await, 0, "nobody is blocked before the day it is due");

    let slow = count(
        &copy,
        "SELECT count(*) FROM billing.debt_step_done x JOIN billing.debt_case d ON d.id = x.case_id WHERE x.done_on > d.opened_on + x.after_days + 4",
    )
    .await;
    assert_eq!(slow, 0, "reminders come on their days, or soon after");
    let months = "SELECT count(*) FROM (SELECT 1 FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id WHERE a.company_id IS NOT NULL AND i.open_minor > 0 GROUP BY a.id HAVING count(*) > 2) x";
    assert_eq!(count(&copy, months).await, 0, "companies pay what is due");
    // What Harbor does next about a debt lies ahead.
    assert_eq!(
        count(
            &copy,
            "SELECT count(*) FROM billing.debt_case d JOIN platform.club c ON c.id = d.club_id CROSS JOIN LATERAL billing.steps_left(d) s
             WHERE d.state = 'open' AND d.promised_on IS NULL AND d.opened_on + s.after_days < (now() AT TIME ZONE c.time_zone)::date AND platform.may_charge(d.club_id, (SELECT person_id FROM billing.account WHERE id = d.account_id))
               AND (s.action <> 'retry' OR billing.cannot_charge(d.account_id, NULL, 'retry') IS NULL)
               AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = d.account_id AND p.state IN ('sent', 'unknown', 'pending'))"
        )
        .await,
        0,
        "a step that is due was taken"
    );

    for (what, sql) in [
        ("a dispute that is open", "SELECT count(*) FROM billing.dispute WHERE state = 'open'"),
        ("a dispute that was won", "SELECT count(*) FROM billing.dispute WHERE state = 'won'"),
        ("a refund by card", "SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.how = 'card' AND r.state = 'done'"),
        ("a check that came back", "SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.how = 'check'"),
        ("an agreed later day", "SELECT count(*) FROM billing.debt_case WHERE state = 'open' AND promised_on IS NOT NULL"),
        ("a debt to give up", "SELECT count(*) FROM billing.write_off WHERE state = 'asked'"),
        ("a payout that does not match", "SELECT count(DISTINCT payout_id) FROM billing.payout_line WHERE problem IS NOT NULL"),
        ("a charge nobody heard about", "SELECT count(*) FROM billing.payment WHERE state = 'unknown'"),
        ("a debit on its way", "SELECT count(*) FROM billing.payment WHERE state = 'pending' AND how = 'bank'"),
    ] {
        assert!(count(&copy, sql).await >= 1, "{what}");
    }
    assert_eq!(count(&copy, "SELECT count(DISTINCT payout_id) FROM billing.payout_line WHERE problem IS NOT NULL").await, 1, "one payout does not match");
    assert!(count(&copy, "SELECT count(*) FROM billing.payout").await > 30, "and the others do");

    // The second club is still billed by its old system, and what it brought is from today. What its desk sold in the last hours
    // may be from the evening before.
    let second = "(SELECT club_id FROM billing.run GROUP BY club_id HAVING bool_and(state <> 'done'))";
    assert_eq!(count(&copy, &format!("SELECT count(*) FROM billing.invoice WHERE club_id = {second}")).await, 0);
    assert_eq!(count(&copy, &format!("SELECT count(*) FROM billing.ledger_line l WHERE club_id = {second} AND entry_date < '{day}' AND NOT EXISTS (SELECT 1 FROM billing.ledger_txn t WHERE t.id = l.txn_id AND t.kind = 'desk_sale')")).await, 0);

    // The days of grace of such a balance begin today as well, by the clock of its own club, where it may be a day later already.
    let owed = format!(
        "SELECT count(*) FROM billing.unpaid u JOIN billing.account a ON a.id = u.account_id WHERE a.club_id = {second} AND NOT EXISTS (SELECT 1 FROM billing.old_invoice o WHERE o.account_id = a.id AND o.open_minor > 0)"
    );
    assert!(count(&copy, &owed).await > 0, "somebody owes a balance without a bill");
    let its_day = format!("(SELECT platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE id = {second})");
    assert_eq!(count(&copy, &format!("{owed} AND (u.late_since IS NULL OR u.late_since NOT BETWEEN '{day}' AND {its_day})")).await, 0);

    // It says so: a move is planned, and until then the other system runs all of the club.
    assert_eq!(
        count(&copy, &format!("SELECT count(*) FROM platform.move WHERE club_id = {second} AND state = 'preparing' AND switch_on > '{day}'::date + 14")).await,
        1
    );
    assert_eq!(count(&copy, &format!("SELECT count(*) FROM platform.run_by WHERE club_id = {second} AND runner <> 'there'")).await, 0);
    let nobody = harbor::moving_payments::nobody::found(&mut copy.acquire().await.unwrap(), None).await.unwrap();
    assert!(nobody.is_empty(), "somebody charges at every club");
    // Nobody works only there, and no page that shows one club begins with it.
    assert_eq!(count(&copy, &format!("SELECT count(*) FROM platform.role_grant WHERE clubs <@ ARRAY[{second}]")).await, 0);
    let busiest =
        "SELECT DISTINCT ON (on_date) club_id FROM bookings.session WHERE state <> 'cancelled' GROUP BY on_date, club_id ORDER BY on_date, count(*) DESC";
    assert_eq!(count(&copy, &format!("SELECT count(*) FROM ({busiest}) x WHERE club_id = {second}")).await, 0);

    // Numbers rise with the days, and nothing lies ahead.
    assert_eq!(count(&copy, "SELECT count(*) FROM (SELECT reference::int < lag(reference::int) OVER (PARTITION BY club_id ORDER BY created_at, id) AS falls FROM billing.payment WHERE how = 'check') x WHERE falls").await, 0);
    assert_eq!(
        count(
            &copy,
            "SELECT count(*) FROM (SELECT created_at < lag(created_at) OVER (ORDER BY id) - interval '1 minute' AS falls FROM billing.payment) x WHERE falls"
        )
        .await,
        0
    );
    for (table, columns) in MOVES.iter().chain(&[("platform.audit_log", "occurred_at"), ("platform.outbox_event", "occurred_at")]) {
        for column in columns.split(' ').filter(|c| !["due_on", "promised_on", "answer_by", "sure_until", "expires_at", "until", "late_since"].contains(c)) {
            let ahead = count(&copy, &format!("SELECT count(*) FROM {table} WHERE {column} > now() + interval '1 minute' AND {column} < 'infinity'")).await;
            assert_eq!(ahead, 0, "{table} has a {column} after today");
        }
    }

    // What is told beside a day in the past does not name today.
    let mut named = Vec::new();
    for (table, texts, at) in [
        ("platform.audit_log", "concat(t.before, t.after)", "t.occurred_at"),
        ("platform.outbox_event", "t.data::text", "t.occurred_at"),
        ("billing.provider_ask", "t.body::text", "t.created_at"),
        ("billing.provider_notice", "concat(t.about, t.seen)", "t.received_at"),
        ("billing.payment", "concat(t.look, t.reference, t.provider_ref)", "t.created_at"),
        ("billing.payout", "concat(t.provider_ref)", "t.created_at"),
        ("billing.invoice_line", "concat(t.description, t.detail)", "(SELECT i.created_at FROM billing.invoice i WHERE i.id = t.invoice_id)"),
    ] {
        let today = Utc::now().date_naive();
        let sql = format!("SELECT {texts} FROM {table} t WHERE {at} < now() - interval '3 days' AND {texts} ~ '({day}|{today})' LIMIT 3");
        named.extend(sqlx::query_scalar::<_, String>(AssertSqlSafe(sql)).fetch_all(&copy).await.unwrap().into_iter().map(|t| format!("{table}: {t}")));
    }
    assert_eq!(named, Vec::<String>::new());

    // Another one from the same day tells the same. At midnight one club after the other begins its next day.
    let first = told(&copy).await;
    copy.close().await;
    let copy = a_copy(&main, 1_200).await;
    if demo::days_at(Utc::now()) == days {
        let second = told(&copy).await;
        let only = |a: &[String], b: &[String]| a.iter().filter(|l| !b.contains(l)).take(10).cloned().collect::<Vec<_>>();
        assert_eq!((only(&first, &second), only(&second, &first), first.len()), (vec![], vec![], second.len()));
    }
    copy.close().await;
    end(&main).await;
}
