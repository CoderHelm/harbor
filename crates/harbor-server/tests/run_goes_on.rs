//! What becomes of a billing run when something goes wrong in the middle of it. The promises are in
//! docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use adyen_help::{ACCOUNT, Fake};
use axum::http::StatusCode;
use billing_help::{World, club, send, world};
use chrono::{Days, Months, NaiveDate, Utc};
use common::app;
use harbor::app::{App, Job, Later, Work};
use harbor::billing::{payments, runs, stops};
use harbor_core::membership::What;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Waits until somebody waits for a lock of this kind.
async fn until_one_waits(w: &World, kind: &str) {
    for _ in 0..1_200 {
        let waits = "SELECT EXISTS (SELECT 1 FROM pg_locks l JOIN pg_stat_activity a USING (pid) WHERE a.datname = current_database() AND NOT l.granted AND ($1 = 'any' OR l.locktype = $1))";
        if sqlx::query_scalar(waits).bind(kind).fetch_one(&w.pool).await.unwrap() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("nobody waited");
}

/// The club goes back to its other system while the work waits for exactly that.
async fn goes_back_during<T>(w: &World, work: impl Future<Output = T>) -> T {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&mut *tx)
        .await
        .unwrap();
    let back = async {
        until_one_waits(w, "advisory").await;
        tx.commit().await.unwrap();
    };
    tokio::join!(work, back).0
}

/// One try. It says that the run is through only when nobody is left.
async fn bill(w: &World, run: Uuid) {
    let through = runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    let left = "SELECT EXISTS (SELECT 1 FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id WHERE r.id = $1 AND r.state = 'running' AND i.state IN ('new', 'invoiced'))";
    assert_eq!(through, !sqlx::query_scalar::<_, bool>(left).bind(run).fetch_one(&w.pool).await.unwrap());
}

async fn seen(w: &World, run: Uuid) -> Value {
    w.get(&format!("/v1/billing/runs/{run}")).await
}

/// The state and the note of each payer, in order.
async fn items(w: &World, run: Uuid) -> Vec<(String, Option<String>)> {
    let sql = "SELECT i.state, i.note FROM billing.run_item i JOIN unnest($2::uuid[]) WITH ORDINALITY o(id, n) ON o.id = i.account_id WHERE i.run_id = $1 ORDER BY o.n";
    sqlx::query_as(sql).bind(run).bind(&w.accounts).fetch_all(&w.pool).await.unwrap()
}

async fn states(w: &World, run: Uuid) -> Vec<String> {
    items(w, run).await.into_iter().map(|i| i.0).collect()
}

async fn troubles(w: &World, run: Uuid) -> i64 {
    let sql = "SELECT count(*) FROM platform.outbox_event WHERE type = 'billing_run.trouble' AND subject_id = $1";
    sqlx::query_scalar(sql).bind(run).fetch_one(&w.pool).await.unwrap()
}

/// Everybody was billed and charged once.
async fn all_once(w: &World, run: Uuid) {
    let n = w.accounts.len() as i64;
    let r = seen(w, run).await;
    assert_eq!((r["state"].as_str(), r["failure"].as_str()), (Some("done"), None), "{:?}", items(w, run).await);
    assert_eq!(w.provider_took().await, PRICE * n);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, n);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, n);
    w.sound().await;
}

/// Makes the database refuse, or end the connection, whenever this payer gets a row in a table.
async fn breaks(w: &World, table: &str, payer: usize, what: &str) {
    let sql = format!(
        "CREATE SEQUENCE IF NOT EXISTS public.met;
         CREATE OR REPLACE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$ BEGIN IF NEW.account_id = '{}' THEN {what} END IF; RETURN NEW; END $$;
         CREATE OR REPLACE TRIGGER breaks BEFORE INSERT ON {table} FOR EACH ROW EXECUTE FUNCTION public.breaks();",
        w.accounts[payer]
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&w.pool).await.unwrap();
}

async fn mended(w: &World, table: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP TRIGGER breaks ON {table}"))).execute(&w.pool).await.unwrap();
}

async fn go_on(w: &World, run: Uuid) {
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": "resume" }), version).await;
    assert_eq!((r.status, r.body["failure"].as_str()), (StatusCode::OK, None), "{}", r.body);
}

/// A run that was cut off when one payer was billed and not charged yet.
async fn billed_and_not_charged(app: &App, name: &str) -> (World, Uuid) {
    for n in 1..40 {
        let w = club(app.clone(), &format!("{name}{n}x"), &["good"]).await;
        let run = w.started().await;
        assert!(stops::run(n, runs::bill(&crate::common::program(app).await, run, None)).await.is_none(), "the run ended before anybody was only billed");
        w.nobody_at_a_run().await;
        if states(&w, run).await == ["invoiced"] {
            return (w, run);
        }
    }
    panic!("nobody was only billed");
}

/// How many jobs wait for this run.
async fn jobs_for(app: &App, run: Uuid) -> usize {
    let mut found = 0;
    for name in app.files.list("jobs").await.unwrap() {
        let bytes = app.files.get(&name).await.unwrap().unwrap_or_default();
        found += usize::from(String::from_utf8_lossy(&bytes).contains(&run.to_string()));
    }
    found
}

/// The try that waits for its time, and in how many minutes it comes.
async fn waits(app: &App, run: Uuid) -> Option<(Job, i64)> {
    let mut found: Vec<String> = app.files.list("outgoing").await.unwrap().into_iter().filter(|name| name.contains(&format!("later-{run}"))).collect();
    let name = found.pop()?;
    assert!(found.is_empty(), "{found:?} and {name}");
    let later: Later = serde_json::from_slice(&app.files.get(&name).await.unwrap().unwrap()).unwrap();
    app.files.remove(&name).await.unwrap();
    Some((later.job, ((later.at - Utc::now()).as_seconds_f64() / 60.0).ceil() as i64))
}

/// The time of the next try has come.
async fn time_goes_by(w: &World, run: Uuid) {
    sqlx::query("UPDATE billing.run_work SET next_at = now() WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
}

async fn queue(app: &App) -> App {
    App { work: Work::Queue, ..crate::common::program(app).await }
}

const TIME: Option<Duration> = Some(Duration::from_secs(60));

/// The worker does a job. What it asks the provider leaves as files, which the function outside answers, and the answers are heard.
async fn works(app: &App, job: Job) {
    app.run(job, TIME).await.unwrap();
    for question in app.files.list("payments/asks").await.unwrap() {
        payments::tell(&app.files, &HashMap::new(), &question).await.unwrap();
    }
    for name in app.files.list("jobs").await.unwrap() {
        let next: Job = serde_json::from_slice(&app.files.get(&name).await.unwrap().unwrap()).unwrap();
        if matches!(next, Job::Heard(_)) {
            app.run(next, TIME).await.unwrap();
            app.files.remove(&name).await.unwrap();
        }
    }
}

/// Two payers, and a run that was cut off when the first was charged.
async fn one_charged(app: &App, name: &str) -> (World, Uuid) {
    for n in 1..80 {
        let w = club(app.clone(), &format!("{name}{n}x"), &["good", "good"]).await;
        let run = w.started().await;
        assert!(stops::run(n, runs::bill(&crate::common::program(app).await, run, None)).await.is_none(), "nobody was charged at any place");
        w.nobody_at_a_run().await;
        if w.provider_took().await > 0 {
            // A charge without an answer is asked about once more after ten minutes.
            sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 minutes' WHERE club_id = $1")
                .bind(w.club)
                .execute(&w.pool)
                .await
                .unwrap();
            return (w, run);
        }
    }
    panic!("nobody was charged");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_try_without_a_database_is_not_the_end_of_the_run(pool: PgPool) {
    let app = app(pool);
    let (w, run) = one_charged(&app, "d").await;
    let queue = queue(&app).await;
    let closed = App { pool: queue.pool.options().clone().connect_lazy_with((*queue.pool.connect_options()).clone()), ..queue.clone() };
    closed.pool.close().await;
    assert!(!runs::bill(&closed, run, None).await.unwrap());
    closed.run(Job::Bill(run), TIME).await.unwrap();
    assert_eq!(jobs_for(&queue, run).await, 0, "not at once");
    let (job, minutes) = waits(&queue, run).await.unwrap();
    assert_eq!(minutes, 1);
    works(&queue, job).await;
    all_once(&w, run).await;
    assert!(waits(&queue, run).await.is_none());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_error_that_always_comes_back_ends_with_a_person_and_not_in_a_circle(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    breaks(&w, "billing.invoice", 0, "RAISE EXCEPTION 'broken';").await;
    let run = w.started().await;
    let queue = queue(&app).await;
    let tries = || w.number("SELECT max(i.tries)::bigint FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1");
    let job = Job::Bill(run);
    works(&queue, job).await;
    let next = "SELECT round(extract(epoch FROM w.next_at - w.updated_at) / 60)::bigint FROM billing.run_work w JOIN billing.run r ON r.id = w.run_id WHERE r.club_id = $1";
    for (n, minutes, step) in [(1, 1, 1), (2, 5, 5), (3, 15, 10), (4, 60, 10)] {
        assert_eq!(w.number(next).await, minutes);
        assert_eq!((waits(&queue, run).await, tries().await), (Some((job, step)), n));
        let page = seen(&w, run).await;
        assert_eq!(page["state"], "running");
        assert!(page["tries_again_at"].is_string() && page["failure"].as_str().unwrap().starts_with("1 payer is not done yet."), "{page}");
        // Whoever comes too early leaves it alone, and so does the regular work.
        works(&queue, job).await;
        assert_eq!((waits(&queue, run).await, tries().await), (Some((job, step)), n));
        runs::carry_on(&queue).await.unwrap();
        assert_eq!(jobs_for(&queue, run).await, 0, "try {n}");
        time_goes_by(&w, run).await;
        works(&queue, job).await;
    }
    let page = seen(&w, run).await;
    assert_eq!((tries().await, page["state"].as_str(), &page["tries_again_at"], troubles(&w, run).await), (5, Some("paused"), &Value::Null, 1), "{page}");
    assert!(page["failure"].as_str().unwrap().starts_with("Harbor tried 5 times, and 1 payer is not done yet."), "{page}");
    assert_eq!((waits(&queue, run).await, w.provider_took().await), (None, PRICE));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn small_troubles_in_a_large_run_do_not_add_up(pool: PgPool) {
    // What goes wrong at a payer is only logged.
    let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::ERROR).try_init();
    let app = app(pool);
    let w = world(app.clone(), &["good"; 8]).await;
    let run = w.started().await;
    let queue = queue(&app).await;
    for done in 1..=7 {
        // One more gets through each time, and the others fail for the first time.
        let left = w.accounts[done..].iter().map(|a| format!("'{a}'")).collect::<Vec<_>>().join(", ");
        breaks(&w, "billing.invoice", 0, &format!("END IF; IF NEW.account_id IN ({left}) THEN RAISE EXCEPTION 'broken';")).await;
        works(&queue, Job::Bill(run)).await;
        assert_eq!(waits(&queue, run).await, Some((Job::Bill(run), 1)), "after {done}");
        let page = seen(&w, run).await;
        assert_eq!(
            (page["state"].as_str(), w.provider_took().await),
            (Some("running"), PRICE * done as i64),
            "after {done}: {:?} {page}",
            items(&w, run).await
        );
        sqlx::query("UPDATE billing.run_item SET tries = 0 WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
        time_goes_by(&w, run).await;
    }
    mended(&w, "billing.invoice").await;
    works(&queue, Job::Bill(run)).await;
    all_once(&w, run).await;
    assert_eq!(troubles(&w, run).await, 0);
}

/// A worker has fewer connections than payers it works on at once, so whoever goes on has to give theirs back while others are noted.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_it_goes_wrong_with_holds_up_nobody_else(pool: PgPool) {
    let few = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(10))
        .connect_lazy_with(pool.connect_options().as_ref().clone());
    let mut w = world(app(pool), &["good"; 24]).await;
    let wrong = w.accounts[..4].iter().map(|a| format!("'{a}'")).collect::<Vec<_>>().join(", ");
    breaks(&w, "billing.invoice", 0, &format!("END IF; IF NEW.account_id IN ({wrong}) THEN RAISE EXCEPTION 'broken';")).await;
    let run = w.started().await;
    w.app.pool = few;
    bill(&w, run).await;
    let all: Vec<(String, i32)> =
        sqlx::query_as("SELECT state, tries FROM billing.run_item WHERE run_id = $1 ORDER BY state, tries").bind(run).fetch_all(&w.pool).await.unwrap();
    let one = |state: &str, tries| (state.to_string(), tries);
    assert_eq!(all, [vec![one("new", 1); 4], vec![one("paid", 0); 20]].concat(), "{:?}", items(&w, run).await);
    assert_eq!(w.provider_took().await, PRICE * 20);
    w.app.pool.close().await;
}

async fn payments_that_are(w: &World, state: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = $2").bind(w.club).bind(state).fetch_one(&w.pool).await.unwrap()
}

/// The provider has taken the money of eight payers and holds its answers. When they come, no connection is free to write them down.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_nobody_can_write_down_leaves_the_payment_open(pool: PgPool) {
    let few = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy_with(pool.connect_options().as_ref().clone());
    let mut w = world(app(pool), &["good"; 24]).await;
    let fake = Fake::start().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    for (n, account) in w.accounts.iter().enumerate() {
        let (payer, token) = (format!("SHOP{n}"), format!("TOK{n}"));
        fake.holds(ACCOUNT, &payer, &token, "1001");
        let sql = "UPDATE billing.payment_method SET provider = 'adyen', token_ref = $2, payer_ref = $3 WHERE account_id = $1";
        sqlx::query(sql).bind(account).bind(&token).bind(&payer).execute(&w.pool).await.unwrap();
    }
    fake.switch_on(&w.pool, w.club, ACCOUNT, &["card", "bank"]).await;
    let wrong = w.accounts[..4].iter().map(|a| format!("'{a}'")).collect::<Vec<_>>().join(", ");
    breaks(&w, "billing.invoice", 0, &format!("END IF; IF NEW.account_id IN ({wrong}) THEN RAISE EXCEPTION 'broken';")).await;
    let run = w.started().await;
    w.app.pool = few;
    let answers = Arc::new(Semaphore::new(0));
    fake.books.lock().unwrap().all_late = Some(answers.clone());

    let program = crate::common::program(&w.app).await;
    let no_connection = async {
        for n in 0.. {
            if fake.taken().len() == 8 {
                break;
            }
            assert!(n < 600, "{} at the provider, and {:?}", fake.taken().len(), items(&w, run).await);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut all = Vec::new();
        for _ in 0..4 {
            all.push(program.pool.acquire().await.unwrap());
        }
        answers.close();
        tokio::time::sleep(Duration::from_secs(5)).await;
        let charging = states(&w, run).await.iter().filter(|s| *s == "charging").count();
        assert_eq!((payments_that_are(&w, "sent").await, charging, fake.taken().len()), (8, 8, 8), "taken, open, and nothing else is said of them");
    };
    tokio::join!(bill(&w, run), no_connection);
    assert!(payments_that_are(&w, "sent").await > 0, "nobody has asked again so far");
    assert_eq!((payments_that_are(&w, "declined").await, states(&w, run).await.iter().filter(|s| *s == "declined").count()), (0, 0));

    mended(&w, "billing.invoice").await;
    for _ in 0..4 {
        if seen(&w, run).await["state"] == "running" {
            bill(&w, run).await;
        }
    }
    let page = seen(&w, run).await;
    assert_eq!((page["state"].as_str(), &page["failure"]), (Some("done"), &Value::Null), "{:?}", items(&w, run).await);
    let taken = fake.taken();
    let payers: std::collections::HashSet<_> = taken.iter().map(|t| &t.payer).collect();
    assert_eq!((taken.len(), payers.len(), taken.iter().map(|t| t.amount).sum::<i64>()), (24, 24, PRICE * 24), "each is charged once");
    let made = "SELECT count(*) FROM billing.payment WHERE club_id = $1";
    assert_eq!((w.number(made).await, payments_that_are(&w, "paid").await), (24, 24), "and nobody has a second payment");
    w.sound().await;
    w.app.pool.close().await;
}

/// On AWS an answer is a file. It stays until it is written down, and the provider is not asked again.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_in_the_bucket_waits_for_a_connection(pool: PgPool) {
    let few = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(2))
        .connect_lazy_with(pool.connect_options().as_ref().clone());
    let mut w = world(app(pool), &["good"; 8]).await;
    let run = w.started().await;
    w.app.pool = few;
    let queue = queue(&w.app).await;
    queue.run(Job::Bill(run), TIME).await.unwrap();
    for question in queue.files.list("payments/asks").await.unwrap() {
        payments::tell(&queue.files, &HashMap::new(), &question).await.unwrap();
    }
    let answers = queue.files.list("payments/answers").await.unwrap();
    assert_eq!((answers.len(), w.provider_took().await), (8, PRICE * 8));
    let mut heard = Vec::new();
    for name in queue.files.list("jobs").await.unwrap() {
        let job: Job = serde_json::from_slice(&queue.files.get(&name).await.unwrap().unwrap()).unwrap();
        heard.extend(matches!(job, Job::Heard(_)).then_some(job));
    }
    assert_eq!(heard.len(), 8);

    let mut all = Vec::new();
    for _ in 0..4 {
        all.push(queue.pool.acquire().await.unwrap());
    }
    for job in &heard[..2] {
        assert!(queue.run(*job, TIME).await.is_err(), "so the queue brings it again");
    }
    assert_eq!((queue.files.list("payments/answers").await.unwrap(), payments_that_are(&w, "sent").await), (answers, 8));
    drop(all);
    for job in heard {
        queue.run(job, TIME).await.unwrap();
    }
    all_once(&w, run).await;
    let asked = "SELECT count(*) FROM billing.provider_ask k JOIN billing.payment p ON p.id = k.subject_id WHERE p.club_id = $1";
    assert_eq!((w.number(asked).await, queue.files.list("payments/answers").await.unwrap().len()), (8, 0));
    w.app.pool.close().await;
}

/// Two payers, of whom one was billed, and a run that waits for its next try.
async fn waits_for_its_next_try(app: &App, queue: &App) -> (World, Uuid) {
    let w = world(app.clone(), &["good", "good"]).await;
    breaks(&w, "billing.invoice", 0, "RAISE EXCEPTION 'broken';").await;
    let run = w.started().await;
    works(queue, Job::Bill(run)).await;
    mended(&w, "billing.invoice").await;
    assert!(seen(&w, run).await["tries_again_at"].is_string());
    (w, run)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_in_the_middle_of_the_wait_changes_nothing(pool: PgPool) {
    let app = app(pool);
    let (w, run) = waits_for_its_next_try(&app, &queue(&app).await).await;
    // The new program knows nothing but the database and the bucket. Here what lay in the bucket is lost as well.
    let new = queue(&app).await;
    waits(&new, run).await.unwrap();
    runs::carry_on(&new).await.unwrap();
    assert_eq!((jobs_for(&new, run).await, w.provider_took().await), (0, PRICE), "it is not time yet");
    time_goes_by(&w, run).await;
    runs::carry_on(&new).await.unwrap();
    assert_eq!(jobs_for(&new, run).await, 1);
    works(&new, Job::Bill(run)).await;
    all_once(&w, run).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_can_try_at_once(pool: PgPool) {
    let app = app(pool);
    let (w, run) = waits_for_its_next_try(&app, &queue(&app).await).await;
    go_on(&w, run).await;
    let page = seen(&w, run).await;
    assert_eq!((page["state"].as_str(), &page["tries_again_at"]), (Some("running"), &Value::Null));
    let again = send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": "resume" }), page["version"].as_i64()).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "nothing waits any more: {}", again.body);
    works(&queue(&app).await, Job::Bill(run)).await;
    all_once(&w, run).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_in_which_nothing_happens_for_an_hour_is_told(pool: PgPool) {
    let app = app(pool);
    let (w, run) = one_charged(&app, "o").await;
    let told = async || harbor::watch::overdue(&crate::common::program(&app).await).await.unwrap().iter().any(|(what, _)| *what == "billing_waits");
    let back = async |minutes: i32| {
        for table in [
            "UPDATE billing.run SET updated_at = now() - make_interval(mins => $2) WHERE id = $1",
            "UPDATE billing.run_item SET updated_at = now() - make_interval(mins => $2) WHERE run_id = $1",
        ] {
            sqlx::query(table).bind(run).bind(minutes).execute(&w.pool).await.unwrap();
        }
    };
    let mut other = w.pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock($1)").bind(harbor::db::lock_key(&format!("billing run {run}"))).execute(&mut *other).await.unwrap();
    back(55).await;
    assert!(!told().await);
    back(65).await;
    assert!(told().await);
    sqlx::query("UPDATE billing.run_work SET next_at = now() + interval '20 minutes' WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
    assert!(!told().await, "it waits because it was told to");
    sqlx::query("UPDATE billing.run_work SET next_at = NULL WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
    back(125).await;
    assert!(!told().await, "by now it counts as stopped");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_server_that_was_off_for_hours_takes_up_a_run_before_anybody_is_told(pool: PgPool) {
    let app = app(pool);
    // One was cut off in the middle, and one while the month was worked out.
    let (w, run) = one_charged(&app, "o").await;
    let other = club(app.clone(), "worked out", &["good"]).await;
    let early = other.looked(false).await;
    sqlx::query("UPDATE billing.run SET state = 'previewing' WHERE id = $1").bind(early).execute(&w.pool).await.unwrap();
    let hours_ago = async |hours: i32| {
        for table in [
            "UPDATE billing.run SET updated_at = now() - make_interval(hours => $2) WHERE id = ANY($1)",
            "UPDATE billing.run_item SET updated_at = now() - make_interval(hours => $2) WHERE run_id = ANY($1)",
        ] {
            sqlx::query(table).bind([run, early]).bind(hours).execute(&w.pool).await.unwrap();
        }
    };
    let told = async || {
        let all = harbor::watch::overdue(&crate::common::program(&app).await).await.unwrap();
        all.into_iter().filter(|(what, _)| what.starts_with("billing_")).collect::<Vec<_>>()
    };
    let hourly = async || crate::common::program(&app).await.run(Job::Tidy, None).await.unwrap();
    for hours in [1, 5] {
        hours_ago(hours).await;
        hourly().await;
        assert_eq!(told().await, [], "off for {hours} hours, and Harbor is about to take them up");
    }
    // Harbor has been back for two hours, and still nothing happens.
    sqlx::query("UPDATE billing.run_work SET still_since = now() - interval '2 hours'").execute(&w.pool).await.unwrap();
    hourly().await;
    assert_eq!(told().await, [("billing_stopped", 2)]);
    // They came further since, and then the server was off once more.
    sqlx::query("UPDATE billing.run_work SET still_since = now() - interval '9 hours'").execute(&w.pool).await.unwrap();
    hourly().await;
    assert_eq!(told().await, []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_try_that_finds_somebody_at_the_run_leaves_it_and_comes_back(pool: PgPool) {
    let app = app(pool);
    let (w, run) = one_charged(&app, "h").await;
    let tries = "SELECT tries::bigint FROM billing.run_work JOIN billing.run r ON r.id = run_id WHERE r.club_id = $1";
    let before = (w.provider_took().await, items(&w, run).await, w.number(tries).await);
    let mut other = w.pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock($1)").bind(harbor::db::lock_key(&format!("billing run {run}"))).execute(&mut *other).await.unwrap();

    let queue = queue(&app).await;
    assert!(!runs::bill(&queue, run, None).await.unwrap(), "the run is not through");
    let mut job = Job::Bill(run);
    for _ in 0..7 {
        works(&queue, job).await;
        assert_eq!(jobs_for(&queue, run).await, 0, "not at once");
        let minutes;
        (job, minutes) = waits(&queue, run).await.unwrap();
        assert_eq!(minutes, 1);
    }
    assert_eq!((w.provider_took().await, items(&w, run).await, w.number(tries).await), before, "it did nothing, and it counts as no try");
    let page = seen(&w, run).await;
    assert_eq!((page["state"].as_str(), &page["failure"], &page["finished_at"]), (Some("running"), &Value::Null, &Value::Null), "{page}");
    runs::carry_on(&queue).await.unwrap();
    assert_eq!(jobs_for(&queue, run).await, 0, "somebody is at it");

    sqlx::query("SELECT pg_advisory_unlock_all()").execute(&mut *other).await.unwrap();
    runs::carry_on(&queue).await.unwrap();
    assert_eq!(jobs_for(&queue, run).await, 1, "nobody is at it any more");
    works(&queue, job).await;
    all_once(&w, run).await;
    assert!(waits(&queue, run).await.is_none());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn going_back_at_the_moment_of_a_bill_or_a_charge_is_a_no_and_no_error(pool: PgPool) {
    let app = app(pool);
    let w = club(app.clone(), "b", &["good"]).await;
    let run = w.started().await;
    goes_back_during(&w, bill(&w, run)).await;
    assert_eq!(states(&w, run).await, ["held"]);
    assert_eq!(seen(&w, run).await["state"], "done");
    assert_eq!((w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, w.provider_took().await), (0, 0));

    let (w, run) = billed_and_not_charged(&app, "c").await;
    goes_back_during(&w, bill(&w, run)).await;
    let all = items(&w, run).await;
    assert_eq!(all[0].0, "declined", "{all:?}");
    assert!(all[0].1.as_ref().is_some_and(|n| !n.is_empty()));
    assert_eq!(seen(&w, run).await["state"], "done");
    assert_eq!((w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, w.provider_took().await), (0, 0));
    // The bill stays, and whoever looks at the run sees it.
    assert_eq!(w.owes(0).await, PRICE);
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(check["listed"].as_array().unwrap().len(), 1, "{check}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_somebody_else_holds_does_not_stop_the_others(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    bill(&w, run).await;
    assert_eq!(states(&w, run).await, ["new", "paid", "paid"]);
    let r = seen(&w, run).await;
    assert_eq!(r["state"], "running");
    assert!(r["failure"].as_str().unwrap().starts_with("1 payer is not done yet."), "{}", r["failure"]);
    assert!(items(&w, run).await[0].1.is_some());
    tx.rollback().await.unwrap();
    bill(&w, run).await;
    all_once(&w, run).await;
    assert_eq!(troubles(&w, run).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_connection_in_the_middle_of_a_payer_charges_nobody_twice(pool: PgPool) {
    let app = app(pool);
    let cut = "IF nextval('public.met') = 1 THEN PERFORM pg_terminate_backend(pg_backend_pid()); PERFORM pg_sleep(1); END IF;";
    for table in ["billing.invoice", "billing.payment"] {
        let w = club(app.clone(), if table.ends_with("invoice") { "i" } else { "p" }, &["good", "good", "good"]).await;
        sqlx::raw_sql("DROP SEQUENCE IF EXISTS public.met").execute(&w.pool).await.unwrap();
        breaks(&w, table, 1, cut).await;
        let run = w.started().await;
        bill(&w, run).await;
        let all = items(&w, run).await;
        assert_eq!((all[0].0.as_str(), all[2].0.as_str()), ("paid", "paid"), "{all:?}");
        assert!(["new", "invoiced"].contains(&all[1].0.as_str()) && all[1].1.as_ref().is_some_and(|n| n.contains("connection")), "{all:?}");
        assert_eq!(seen(&w, run).await["state"], "running");
        bill(&w, run).await;
        mended(&w, table).await;
        all_once(&w, run).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_few_tries_a_person_is_told_and_one_payer_does_not_hold_up_the_month(pool: PgPool) {
    let app = app(pool);
    for (table, waits, left_out) in [("billing.invoice", "new", "held"), ("billing.payment", "invoiced", "declined")] {
        let w = club(app.clone(), if waits == "new" { "i" } else { "p" }, &["good", "good"]).await;
        breaks(&w, table, 0, "RAISE EXCEPTION 'broken';").await;
        let run = w.started().await;
        for n in 1..=5 {
            assert_eq!(seen(&w, run).await["state"], "running", "before try {n}");
            bill(&w, run).await;
            assert_eq!(states(&w, run).await, [waits, "paid"], "try {n}");
        }
        let r = seen(&w, run).await;
        assert_eq!(r["state"], "paused");
        assert!(r["failure"].as_str().unwrap().contains("tried 5 times, and 1 payer is not done yet"), "{}", r["failure"]);
        assert_eq!(troubles(&w, run).await, 1);
        bill(&w, run).await;
        assert_eq!(states(&w, run).await, [waits, "paid"], "nobody is billed while it is paused");
        let who = w.get(&format!("/v1/billing/runs/{run}/items?state=left")).await;
        assert_eq!((who["count"].as_i64(), &who["items"][0]["account_id"]), (Some(1), &json!(w.accounts[0])), "the list has whom the page speaks of: {who}");

        // Somebody looked and went on, and it is the same again.
        go_on(&w, run).await;
        bill(&w, run).await;
        assert_eq!(states(&w, run).await, [left_out, "paid"]);
        let r = seen(&w, run).await;
        assert_eq!((r["state"].as_str(), r["failure"].as_str(), r["left_over"].as_i64()), (Some("done"), None, Some(1)), "{r}");
        assert_eq!(w.provider_took().await, PRICE);
        mended(&w, table).await;
        let billing = format!("/v1/billing?club_id={}", w.club);
        if left_out == "held" {
            // Their month stands where somebody sees it, with the reason, and is billed once from there.
            let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
            assert_eq!((&check["listed"][0]["reason"], check["listed"][0]["note"].is_string()), (&json!("not_billed"), true), "{check}");
            assert_eq!(w.get(&billing).await["left_out"], json!([{ "run_id": run, "month": billing_help::month().0, "payers": 1 }]));
            let rest = w.billed().await;
            assert_eq!(states(&w, rest).await[0], "paid");
            assert_eq!(w.get(&format!("/v1/billing/runs/{run}/check")).await["listed"], json!([]));
            assert_eq!(w.get(&billing).await["left_out"], json!([]));
            all_once(&w, rest).await;
            assert_eq!(seen(&w, w.billed().await).await["total_minor"], 0, "there is nothing left for a third run");
            all_once(&w, run).await;
        } else {
            // The bill is there, and it is charged once by the regular work.
            let club = harbor::billing::settings::club(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap();
            for _ in 0..2 {
                runs::held_back(&crate::common::program(&app).await, &club).await.unwrap();
            }
            all_once(&w, run).await;
        }
    }
}

/// A run of this month that leaves this payer out, and nobody else.
async fn leaves_out(w: &World, payer: usize) -> Uuid {
    breaks(w, "billing.invoice", payer, "RAISE EXCEPTION 'broken';").await;
    let run = w.started().await;
    for _ in 1..=5 {
        bill(w, run).await;
    }
    go_on(w, run).await;
    bill(w, run).await;
    mended(w, "billing.invoice").await;
    run
}

/// Lets months go by in which nobody looks at the run, nor at this payer. The first day of the month it is for then.
async fn months_ago(w: &World, run: Uuid, payer: usize, months: u32) -> NaiveDate {
    let then = billing_help::month().0 - Months::new(months);
    sqlx::query("UPDATE billing.run SET period_start = $2, period_end = $3, created_at = created_at - make_interval(months => $4) WHERE id = $1")
        .bind(run)
        .bind(then)
        .bind(then + Months::new(1) - Days::new(1))
        .bind(months as i32)
        .execute(&w.pool)
        .await
        .unwrap();
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1")
        .bind(w.accounts[payer])
        .bind(then - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    then
}

/// The last day of a membership was at the end of this month.
async fn left_after(w: &World, payer: usize, month: NaiveDate) {
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = 'ended' WHERE account_id = $1")
        .bind(w.accounts[payer])
        .bind(month + Months::new(1) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
}

/// What the page over all clubs says about this one: how much waits there, for how many payers in each month, and whether it is
/// among the clubs where something waits for somebody. A line, the page, the filter and the places spread over it say the same.
async fn waits_on_the_pages(w: &World) -> (i64, Vec<(NaiveDate, i64)>, bool) {
    let page = w.get("/v1/billing/clubs/page").await;
    let row = page["rows"].as_array().unwrap().iter().find(|r| r["id"] == json!(w.club)).unwrap();
    let found = w.get("/v1/billing/clubs/page?where=waits:empty:no").await;
    let there = found["rows"].as_array().unwrap().iter().any(|r| r["id"] == json!(w.club));
    let count = found["rows"].as_array().unwrap().len();
    assert_eq!(found["total"]["count"].as_u64(), Some(count as u64));
    assert_eq!(w.get("/v1/billing/clubs/marks?where=waits:empty:no").await["marks"].as_array().map(|m| m.is_empty()), Some(count == 0));
    let most = w.get("/v1/billing/clubs/page?sort=-waits").await["rows"][0]["waits"].as_i64();
    assert_eq!(most, page["rows"].as_array().unwrap().iter().map(|r| r["waits"].as_i64()).max().unwrap());
    for other in [
        w.get(&format!("/v1/billing?club_id={}", w.club)).await,
        w.get("/v1/billing/clubs").await.as_array().unwrap().iter().find(|c| c["club_id"] == json!(w.club)).unwrap().clone(),
    ] {
        assert_eq!(other["left_out"], row["left_out"]);
    }
    let months = row["left_out"].as_array().unwrap().iter().map(|l| (l["month"].as_str().unwrap().parse().unwrap(), l["payers"].as_i64().unwrap())).collect();
    (row["waits"].as_i64().unwrap(), months, there)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_an_older_run_left_out_waits_for_somebody_until_they_are_billed(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    club(app, "b", &["good"]).await;
    let run = leaves_out(&w, 0).await;
    let then = months_ago(&w, run, 0, 2).await;
    left_after(&w, 0, then).await;
    let newest = w.billed().await;
    assert_eq!(seen(&w, newest).await["left_over"], 0);
    assert_eq!(waits_on_the_pages(&w).await, (1, vec![(then, 1)], true));

    let rest = w.looked_at(then, false).await;
    // A run that has not ended says nothing about anybody yet.
    assert_eq!(waits_on_the_pages(&w).await, (1, vec![(then, 1)], true));
    w.say_start(rest).await;
    bill(&w, rest).await;
    assert_eq!(waits_on_the_pages(&w).await, (0, vec![], false));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_an_older_run_left_out_waits_no_more_when_somebody_decides(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let run = leaves_out(&w, 0).await;
    let then = months_ago(&w, run, 0, 2).await;
    let last = then + Months::new(1) - Days::new(1);
    left_after(&w, 0, then).await;
    w.billed().await;
    assert_eq!(waits_on_the_pages(&w).await, (1, vec![(then, 1)], true));
    billing_help::change(&w, 0, then, What::FreeDays { until: last }).await;
    assert_eq!(waits_on_the_pages(&w).await, (0, vec![], false));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_whom_two_runs_left_out_is_one_payer(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let older = leaves_out(&w, 0).await;
    months_ago(&w, older, 0, 1).await;
    let newest = leaves_out(&w, 0).await;
    let this = billing_help::month().0;
    assert_eq!((states(&w, older).await[0].as_str(), states(&w, newest).await[0].as_str()), ("held", "held"));
    assert_eq!(seen(&w, newest).await["left_over"], 1);
    assert_eq!(waits_on_the_pages(&w).await, (1, vec![(this, 1)], true));

    // Somebody else whom only an older run left out comes on top.
    let long_ago = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.run SELECT (jsonb_populate_record(r, jsonb_build_object('id', $2::uuid))).* FROM billing.run r WHERE r.id = $1")
        .bind(newest)
        .bind(long_ago)
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO billing.run_item SELECT (jsonb_populate_record(i, jsonb_build_object('id', gen_random_uuid(), 'run_id', $2::uuid, 'account_id', $4::uuid, 'memberships', jsonb_build_array($5::uuid)))).*
         FROM billing.run_item i WHERE i.run_id = $1 AND i.account_id = $3",
    )
    .bind(newest)
    .bind(long_ago)
    .bind(w.accounts[0])
    .bind(w.accounts[1])
    .bind(billing_help::membership(&w, 1).await)
    .execute(&w.pool)
    .await
    .unwrap();
    let then = months_ago(&w, long_ago, 1, 3).await;
    assert_eq!(waits_on_the_pages(&w).await, (2, vec![(this, 1), (then, 1)], true));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_left_out_months_ago_can_still_be_billed_for_that_month(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let run = leaves_out(&w, 0).await;
    assert_eq!(states(&w, run).await, ["held"]);
    let then = months_ago(&w, run, 0, 2).await;

    let billing = format!("/v1/billing?club_id={}", w.club);
    let preview = |month| json!({ "club_id": w.club, "month": month, "compare": false });
    assert_eq!(w.get(&billing).await["left_out"], json!([{ "run_id": run, "month": then, "payers": 1 }]));
    assert_eq!(w.ask("POST", "/v1/billing/runs", preview(then - Months::new(1))).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let rest = w.looked_at(then, false).await;
    w.say_start(rest).await;
    bill(&w, rest).await;
    all_once(&w, rest).await;
    assert_eq!(w.get(&billing).await["left_out"], json!([]));
    assert_eq!(w.ask("POST", "/v1/billing/runs", preview(then)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// A server that does its own work.
fn server(app: &App) -> App {
    App { work: Work::Here, ..app.clone() }
}

/// The regular work, round after round. One round leaves a run that somebody is still at.
async fn ends(w: &World, run: Uuid) {
    for _ in 0..60 {
        crate::common::program(&server(&w.app)).await.run(Job::Follow, None).await.unwrap();
        for _ in 0..20 {
            if seen(w, run).await["state"] != "running" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    panic!("nobody went on with the run: {:?}", items(w, run).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_regular_work_goes_on_where_a_server_died(pool: PgPool) {
    let app = app(pool);
    for n in [1, 4, 6] {
        let w = club(app.clone(), &format!("d{n}x"), &["good", "good", "good"]).await;
        let run = w.started().await;
        assert!(stops::run(n, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none(), "stop {n}");
        w.nobody_at_a_run().await;
        // Two servers look at the same moment.
        let (a, b) = (server(&app), server(&app));
        let (a, b) = tokio::join!(async { crate::common::program(&a).await.run(Job::Follow, None).await }, async {
            crate::common::program(&b).await.run(Job::Follow, None).await
        });
        a.unwrap();
        b.unwrap();
        ends_or_asks(&w, run).await;
        all_once(&w, run).await;
    }
}

/// A charge that was saved and not asked for is asked about only after ten minutes.
async fn ends_or_asks(w: &World, run: Uuid) {
    tokio::time::sleep(Duration::from_secs(1)).await;
    for _ in 0..600 {
        let open = states(w, run).await;
        if !open.iter().any(|s| s == "new" || s == "invoiced") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 minutes' WHERE club_id = $1 AND state = 'sent'")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    ends(w, run).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_worker_is_at_a_run(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let others = async {
        until_one_waits(&w, "any").await;
        // Neither a second worker nor the regular work of another server begins a try of its own.
        bill(&w, run).await;
        runs::carry_on(&server(&w.app)).await.unwrap();
        let tries: i32 = sqlx::query_scalar("SELECT tries FROM billing.run_work WHERE run_id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
        tx.rollback().await.unwrap();
        tries
    };
    let ((), tries) = tokio::join!(bill(&w, run), others);
    assert_eq!(tries, 1);
    // The first may have given up on the payer just before they were free.
    bill(&w, run).await;
    all_once(&w, run).await;
}

/// The connections that hold the lock of this run. Whoever is billed takes short locks of their own beside it.
async fn holders(w: &World, run: Uuid) -> Vec<i32> {
    let sql = "SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND granted AND objsubid = 1 AND (classid::bigint << 32 | objid::bigint) = $1
        AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    sqlx::query_scalar(sql).bind(harbor::db::lock_key(&format!("billing run {run}"))).fetch_all(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_is_free_as_soon_as_its_worker_is_done(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let run = w.started().await;
    let mut held = 0;
    for _ in 0..40 {
        bill(&w, run).await;
        held += holders(&w, run).await.len();
    }
    assert_eq!(held, 0);
    all_once(&w, run).await;
}

/// Nothing is said on the connection that holds the lock while a payer is waited for. The database closes quiet
/// connections of a team, here after a second.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_is_quiet_for_long_keeps_its_lock(pool: PgPool) {
    let short = pool.connect_options().as_ref().clone().options([("idle_session_timeout", "1s")]);
    let mut w = world(app(pool), &["good", "good", "good"]).await;
    let run = w.started().await;
    // Only the run works with the short time. Another number of connections keeps its pool apart from the one of the test.
    let short = sqlx::postgres::PgPoolOptions::new().max_connections(8).connect_with(short).await.unwrap();
    assert_ne!(w.pool.options().get_max_connections(), 8);
    w.app.pool = short;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let others = async {
        until_one_waits(&w, "any").await;
        let before = holders(&w, run).await;
        assert_eq!(before.len(), 1);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(holders(&w, run).await, before, "the lock was lost");
        assert!(seen(&w, run).await["failure"].is_null());
        tx.rollback().await.unwrap();
    };
    tokio::join!(bill(&w, run), others);
    all_once(&w, run).await;
    let tries: i32 = sqlx::query_scalar("SELECT tries FROM billing.run_work WHERE run_id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    assert_eq!((tries, troubles(&w, run).await), (1, 0));
    w.app.pool.close().await;
}

/// Then two workers are at the run for a moment, and each payer is still held by one of them at a time.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_worker_takes_over_when_the_lock_is_lost_and_nobody_is_charged_twice(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let run = w.started().await;
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    let others = async {
        until_one_waits(&w, "any").await;
        let first = holders(&w, run).await;
        assert_eq!(first.len(), 1);
        sqlx::query("SELECT pg_terminate_backend($1)").bind(first[0]).execute(&w.pool).await.unwrap();
        let free = async {
            for _ in 0..400 {
                if holders(&w, run).await.iter().any(|pid| *pid != first[0]) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let second = holders(&w, run).await;
            assert!(second.len() == 1 && second != first, "nobody took the run over: {second:?}");
            tokio::time::sleep(Duration::from_millis(500)).await;
            tx.rollback().await.unwrap();
        };
        tokio::join!(bill(&w, run), free);
    };
    tokio::join!(bill(&w, run), others);
    bill(&w, run).await;
    all_once(&w, run).await;
    assert_eq!(troubles(&w, run).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_stops_the_server_each_time_waits_for_a_person(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let run = w.started().await;
    for _ in 0..5 {
        assert!(stops::run(1, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none());
        w.nobody_at_a_run().await;
    }
    assert_eq!(seen(&w, run).await["state"], "running");
    bill(&w, run).await;
    let r = seen(&w, run).await;
    assert_eq!(r["state"], "paused");
    assert!(r["failure"].as_str().unwrap().contains("Harbor itself stopped"), "{}", r["failure"]);
    assert_eq!((troubles(&w, run).await, w.provider_took().await), (1, 0));
    go_on(&w, run).await;
    bill(&w, run).await;
    all_once(&w, run).await;
}
