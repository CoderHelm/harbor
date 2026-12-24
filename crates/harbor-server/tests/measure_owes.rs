//! Throwaway measuring.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::io::Write as _;
use std::time::{Duration, Instant};

use billing_help::world;
use common::{app, with_person};
use harbor::billing::runs;
use sqlx::{AssertSqlSafe, PgPool};

static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn say(text: &str) {
    writeln!(std::io::stderr(), "MEASURED {text}").unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_million_payers(pool: PgPool) {
    let _one = ONE.lock().await;
    let at = Instant::now();
    sqlx::raw_sql(AssertSqlSafe(include_str!("fill63.sql").replace("PAYERS", "1000000"))).execute(&pool).await.unwrap();
    say(&format!("filled in {:.0} s", at.elapsed().as_secs_f64()));
    let step = include_str!("../migrations/0063_who_owes.sql");
    let fill = &step[step.find("INSERT INTO billing.owing (account_id, club_id, currency, person_id").unwrap()..];
    for n in 0..2 {
        sqlx::query("TRUNCATE billing.owing").execute(&pool).await.unwrap();
        let at = Instant::now();
        sqlx::raw_sql(AssertSqlSafe(fill.to_string())).execute(&pool).await.unwrap();
        say(&format!("the step filled the rows, time {n}: {:.1} s", at.elapsed().as_secs_f64()));
    }
    sqlx::raw_sql("ANALYZE").execute(&pool).await.unwrap();
    let app = app(pool.clone());
    let at = Instant::now();
    let mut goes = 0;
    while sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.owing WHERE rules < 0").fetch_one(&pool).await.unwrap() > 0 {
        harbor::billing::debts::refresh(&app).await.unwrap();
        goes += 1;
    }
    say(&format!("who needs a person, for all after the step: {:.0} s in {goes} goes", at.elapsed().as_secs_f64()));
    sqlx::raw_sql("ANALYZE billing.owing").execute(&pool).await.unwrap();
    let client = with_person(&app, &["billing.read"]).await;
    for path in [
        "",
        "sort=amount",
        "sort=oldest",
        "sort=name",
        "filter=person",
        "filter=no_method",
        "filter=declined",
        "filter=blocked",
        "filter=promised",
        "filter=write_off",
        "search=number12", "search=number12345",
        "club_id=CLUB",
        "limit=200",
    ] {
        let club: String = sqlx::query_scalar("SELECT md5('c7')::uuid::text").fetch_one(&pool).await.unwrap();
        let path = format!("/v1/billing/debts?{}", path.replace("CLUB", &club));
        let mut took = Vec::new();
        let mut count = 0;
        for _ in 0..40 {
            let at = Instant::now();
            let r = client.get(&path).await;
            took.push(at.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(r.status, 200, "{}", r.body);
            count = r.body["count"].as_i64().unwrap();
        }
        took.sort_by(f64::total_cmp);
        say(&format!("{path}: {count} found, middle {:.0} ms, 95 of 100 {:.0} ms, most {:.0} ms", took[20], took[37], took[39]));
    }
    let at = Instant::now();
    let off: i64 =
        sqlx::query_scalar("SELECT count(*) FROM (SELECT id FROM platform.club LIMIT 25) c, billing.owing_off(c.id)").fetch_one(&pool).await.unwrap();
    say(&format!("the daily look at 25 clubs of 4,000 payers: {:.1} s, {off} off", at.elapsed().as_secs_f64()));
    sqlx::query("UPDATE platform.club SET time_zone = 'America/Chicago'").execute(&pool).await.unwrap();
    let at = Instant::now();
    client.get("/v1/billing/debts").await;
    say(&format!("the list right after new rules at every club: {:.0} ms", at.elapsed().as_secs_f64() * 1000.0));
    let at = Instant::now();
    harbor::billing::debts::refresh(&app).await.unwrap();
    say(&format!("working out all of them again: {:.1} s", at.elapsed().as_secs_f64()));
}

async fn a_run(pool: PgPool, kept: bool) {
    let _one = ONE.lock().await;
    let mut tokens = vec!["good"; 4500];
    tokens.extend(vec!["declined"; 500]);
    let w = world(app(pool.clone()), &tokens).await;
    if !kept {
        let off = "DO $$ DECLARE t record; BEGIN FOR t IN SELECT tgrelid::regclass AS name, tgname FROM pg_trigger WHERE tgname LIKE 'owing%' LOOP EXECUTE format('ALTER TABLE %s DISABLE TRIGGER %I', t.name, t.tgname); END LOOP; END $$";
        sqlx::raw_sql(off).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql("ANALYZE").execute(&pool).await.unwrap();
    let run = w.started().await;
    let at = Instant::now();
    let beside = tokio::spawn({
        let (pool, accounts) = (pool.clone(), w.accounts.clone());
        async move {
            let mut done = 0;
            for turn in 0..60 {
                let some: Vec<_> = accounts.iter().skip(turn * 40).take(400).copied().collect();
                let sql = "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label) SELECT gen_random_uuid(), a, 'demo', 'more_' || gen_random_uuid(), 'card', 'More' FROM unnest($1::uuid[]) a";
                sqlx::query(sql).bind(&some).execute(&pool).await.unwrap();
                let one = "UPDATE billing.payment SET tried_on = tried_on + 0, decline_code = decline_code WHERE account_id = ANY($1)";
                sqlx::query(one).bind(&some[..20]).execute(&pool).await.unwrap();
                done += 1;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            done
        }
    });
    while !runs::bill(&w.app, run, Some(Instant::now() + Duration::from_secs(810))).await.unwrap() {}
    let took = at.elapsed().as_secs_f64();
    let beside = beside.await;
    let locks: i64 = sqlx::query_scalar("SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()").fetch_one(&pool).await.unwrap();
    let states = w.text("SELECT state || ' ' || count(*) FROM billing.payment WHERE club_id = $1 GROUP BY state").await;
    say(&format!("a run of 5,000, rows kept: {kept}: {took:.1} s, {states:?}, beside it {beside:?}, deadlocks {locks}"));
    if kept {
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn b_run_without(pool: PgPool) {
    a_run(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn c_run_with(pool: PgPool) {
    a_run(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn d_run_without(pool: PgPool) {
    a_run(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn e_run_with(pool: PgPool) {
    a_run(pool, true).await;
}
