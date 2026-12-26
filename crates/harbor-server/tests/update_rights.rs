//! On AWS the program works in the database as a user of its own, and the one from before the update goes on while the
//! database changes. What a step brings has to be open to it at the moment the step is there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use billing_help::world;
use common::{app, shape};
use harbor::db::{self, MIGRATIONS};
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool, SqlSafeStr};
use uuid::Uuid;

/// The step that makes `billing.not_banked`, which every payment is written to from then on.
const NOT_BANKED: i64 = 77;

/// A database beside the one of the test, and the user of the program.
async fn beside(main: &PgPool) -> PgPool {
    let role = "DO $$ BEGIN CREATE ROLE harbor_app NOLOGIN; EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$";
    sqlx::raw_sql(role).execute(main).await.unwrap();
    let name = format!("harbor_rights_{}", Uuid::now_v7().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(main).await.unwrap();
    PgPoolOptions::new().max_connections(5).connect_with(main.connect_options().as_ref().clone().database(&name)).await.unwrap()
}

async fn end(main: &PgPool, beside: PgPool) {
    let name = beside.connect_options().get_database().unwrap().to_string();
    beside.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"))).execute(main).await.unwrap();
}

/// The steps up to and with this one.
fn up_to(last: i64) -> Vec<Migration> {
    MIGRATIONS.iter().filter(|m| m.version <= last).cloned().collect()
}

/// A step that comes after all others.
fn then(sql: &str) -> Migration {
    Migration::new(1_000_000, "then".into(), MigrationType::Simple, AssertSqlSafe(sql.to_string()).into_sql_str(), false)
}

/// An install as it was before that step, with a payment that is on its way.
async fn before_not_banked(main: &PgPool, old: &PgPool) -> Uuid {
    let w = world(app(main.clone()), &["pending"]).await;
    w.billed().await;
    Migrator::with_migrations(up_to(NOT_BANKED - 1)).run(old).await.unwrap();
    shape::grant(old, "harbor_app").await;
    shape::pour(main, old).await;
    w.last(0).await.0
}

/// What the program does when the provider says that it has the money.
async fn save_paid(old: &PgPool, payment: Uuid) -> Result<(), String> {
    let mut tx = old.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE harbor_app").execute(&mut *tx).await.unwrap();
    let done = sqlx::query("UPDATE billing.payment SET state = 'paid', taken_minor = amount_minor, settled_at = now() WHERE id = $1")
        .bind(payment)
        .execute(&mut *tx)
        .await;
    assert_eq!(done.map_err(|e| e.to_string())?.rows_affected(), 1);
    tx.commit().await.map_err(|e| e.to_string())
}

async fn not_banked(pool: &PgPool) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT payment_id FROM billing.not_banked").fetch_all(pool).await.unwrap()
}

/// An update whose last step waits for the test.
struct Standing {
    held: sqlx::pool::PoolConnection<sqlx::Postgres>,
    update: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Standing {
    /// All of these steps are there when it returns.
    async fn after(old: &PgPool, steps: Vec<Migration>) -> Self {
        let mut held = old.acquire().await.unwrap();
        sqlx::query("SELECT pg_advisory_lock(4711)").execute(&mut *held).await.unwrap();
        let last = steps.iter().map(|s| s.version).max().unwrap();
        let steps = Migrator::with_migrations(steps.into_iter().chain([then("SELECT pg_advisory_xact_lock(4711)")]).collect());
        let update = tokio::spawn({
            let old = old.clone();
            async move { db::update(&steps, &old).await }
        });
        let there = "SELECT to_regclass('public._sqlx_migrations') IS NOT NULL AND EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = $1)";
        while !sqlx::query_scalar::<_, bool>(there).bind(last).fetch_one(old).await.unwrap() {
            assert!(!update.is_finished(), "the update ended early");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Self { held, update }
    }

    async fn end(mut self) {
        assert!(!self.update.is_finished(), "the update was still at it");
        sqlx::query("SELECT pg_advisory_unlock(4711)").execute(&mut *self.held).await.unwrap();
        // Where these are not all steps there are, it may say that something is missing.
        let _ = self.update.await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_saved_while_an_update_is_halfway(pool: PgPool) {
    let old = beside(&pool).await;
    let payment = before_not_banked(&pool, &old).await;
    let standing = Standing::after(&old, up_to(NOT_BANKED)).await;
    let saved = save_paid(&old, payment).await;
    standing.end().await;
    let waiting = not_banked(&old).await;
    end(&pool, old).await;
    assert_eq!((saved, waiting), (Ok(()), vec![payment]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_saved_after_an_update_that_failed(pool: PgPool) {
    let old = beside(&pool).await;
    let payment = before_not_banked(&pool, &old).await;
    // The program from before may do this, and the new one may not.
    let may = "SELECT has_table_privilege('harbor_app', 'catalog.version', 'UPDATE')";
    sqlx::query("GRANT UPDATE ON catalog.version TO harbor_app").execute(&old).await.unwrap();
    let failing = Migrator::with_migrations(up_to(NOT_BANKED).into_iter().chain([then("SELECT 1 / 0")]).collect());
    let said = format!("{:#}", db::update(&failing, &old).await.unwrap_err());
    let saved = save_paid(&old, payment).await;
    let waiting = not_banked(&old).await;
    let kept: bool = sqlx::query_scalar(may).fetch_one(&old).await.unwrap();
    // Nothing of the one that failed holds up the next.
    tokio::time::timeout(Duration::from_secs(120), db::update(&MIGRATIONS, &old)).await.unwrap().unwrap();
    let after: bool = sqlx::query_scalar(may).fetch_one(&old).await.unwrap();
    end(&pool, old).await;
    assert!(said.contains("division by zero"), "{said}");
    assert_eq!((saved, waiting), (Ok(()), vec![payment]));
    assert_eq!((kept, after), (true, false), "a right is taken away when all steps are there, and not before");
}

/// What the program is refused, of what the steps since the release before have made, and a step that comes after them.
async fn refused(old: &PgPool) -> Vec<String> {
    let mut db = old.acquire().await.unwrap();
    let mut out = vec![];
    // A new table and new views that the functions of the database read for the program, and then those of the step below.
    for name in [
        "billing.old_invoice",
        "billing.unread_failure",
        "billing.not_banked_now",
        "people.made",
        "people.made_now",
        "platform.administrator",
        "memberships.endless_freeze",
    ] {
        let mut tx = sqlx::Connection::begin(&mut *db).await.unwrap();
        sqlx::query("SET LOCAL ROLE harbor_app").execute(&mut *tx).await.unwrap();
        if let Err(e) = sqlx::query(AssertSqlSafe(format!("SELECT 1 FROM {name} LIMIT 1"))).execute(&mut *tx).await {
            out.push(format!("{name}: {e}"));
        }
    }
    out
}

/// All steps, and one that makes a table and a view, and makes a view again that was there.
fn all_and_one() -> Vec<Migration> {
    let sql = "CREATE TABLE people.made (id int); CREATE VIEW people.made_now AS SELECT * FROM people.made;
        DO $$ DECLARE as_it_was text := pg_get_viewdef('platform.administrator'::regclass); BEGIN
          DROP VIEW platform.administrator; EXECUTE 'CREATE VIEW platform.administrator AS ' || as_it_was; END $$;";
    let one = Migration { version: 999_999, ..then(sql) };
    MIGRATIONS.iter().cloned().chain([one]).collect()
}

#[sqlx::test(migrations = false)]
async fn new_tables_and_views_are_open_while_an_update_is_halfway_and_after_it_failed(pool: PgPool) {
    let (stands, failed) = (beside(&pool).await, beside(&pool).await);
    for old in [&stands, &failed] {
        shape::begin_before(old).await;
        shape::grant(old, "harbor_app").await;
    }
    let standing = Standing::after(&stands, all_and_one()).await;
    let while_it_stands = refused(&stands).await;
    standing.end().await;
    let steps = all_and_one().into_iter().chain([then("SELECT 1 / 0")]).collect();
    let said = format!("{:#}", db::update(&Migrator::with_migrations(steps), &failed).await.unwrap_err());
    let after_it_failed = refused(&failed).await;
    end(&pool, stands).await;
    end(&pool, failed).await;
    assert!(said.contains("division by zero"), "{said}");
    assert_eq!((while_it_stands, after_it_failed), (vec![], vec![]));
}

/// The rules of the clocks come into the database after the last step. The program from before goes on with its clubs meanwhile.
#[sqlx::test(migrations = false)]
async fn clubs_keep_their_clock_while_an_update_is_halfway(pool: PgPool) {
    let old = beside(&pool).await;
    shape::begin_before(&old).await;
    shape::grant(&old, "harbor_app").await;
    let add = "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), $1, $2, 'USD', 'US') RETURNING id";
    let north: Uuid = sqlx::query_scalar(add).bind("Tidewater North").bind("America/New_York").fetch_one(&old).await.unwrap();
    let standing = Standing::after(&old, MIGRATIONS.iter().cloned().collect()).await;
    let mut tx = old.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE harbor_app").execute(&mut *tx).await.unwrap();
    let south: Uuid = sqlx::query_scalar(add).bind("Tidewater South").bind("Pacific/Auckland").fetch_one(&mut *tx).await.unwrap();
    sqlx::query("UPDATE platform.club SET time_zone = 'Europe/Amsterdam' WHERE id = $1").bind(north).execute(&mut *tx).await.unwrap();
    let days = "SELECT array_agg(billing.today(id) = (now() AT TIME ZONE time_zone)::date AND platform.today(id) = billing.today(id)) FROM platform.club";
    let right: Vec<bool> = sqlx::query_scalar(days).fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = old.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE harbor_app").execute(&mut *tx).await.unwrap();
    let written = sqlx::query("UPDATE platform.zone SET release = 'x'").execute(&mut *tx).await.map_err(|e| e.to_string());
    tx.rollback().await.unwrap();
    standing.end().await;
    // When the update has ended, both have the rules that came with it.
    let same = "SELECT count(*) FROM platform.club c JOIN platform.zone z ON z.name = c.time_zone AND z.moments = c.zone_moments AND z.offsets = c.zone_offsets AND z.release <> '' WHERE c.id = ANY($1)";
    let same: i64 = sqlx::query_scalar(same).bind([north, south]).fetch_one(&old).await.unwrap();
    end(&pool, old).await;
    assert_eq!((right, same), (vec![true, true], 2));
    assert!(written.unwrap_err().contains("permission denied"), "only an update changes the rules");
}

/// An update that was made before steps brought their rights, and that has failed since.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_that_goes_on_gives_the_rights_that_are_missing(pool: PgPool) {
    let old = beside(&pool).await;
    let payment = before_not_banked(&pool, &old).await;
    Migrator::with_migrations(up_to(NOT_BANKED)).run(&old).await.unwrap();
    let refused = save_paid(&old, payment).await.unwrap_err();
    let failing = Migrator::with_migrations(up_to(NOT_BANKED).into_iter().chain([then("SELECT 1 / 0")]).collect());
    let failed = db::update(&failing, &old).await.is_err();
    let saved = save_paid(&old, payment).await;
    end(&pool, old).await;
    assert!(refused.contains("permission denied"), "{refused}");
    assert_eq!((failed, saved), (true, Ok(())));
}

#[sqlx::test(migrations = false)]
async fn a_new_and_an_updated_install_have_the_same_rights(pool: PgPool) {
    let (new, updated) = (beside(&pool).await, beside(&pool).await);
    db::update(&MIGRATIONS, &new).await.unwrap();
    shape::begin_before(&updated).await;
    shape::grant(&updated, "harbor_app").await;
    db::update(&MIGRATIONS, &updated).await.unwrap();
    let shapes = [shape::shape(&new).await, shape::shape(&updated).await];
    end(&pool, new).await;
    end(&pool, updated).await;
    let of_the_program = shapes[0].keys().filter(|k| k.starts_with("rights to ") && k.ends_with(" of harbor_app")).count();
    assert!(of_the_program > 100, "{of_the_program}");
    let found = shape::differ(&shapes[0], &shapes[1]);
    assert!(found.is_empty(), "{} things are not the same:\n{}", found.len(), found.join("\n"));
}

/// What the program may do with everything there is, by name.
const MAY: &str = "SELECT 'table ' || c.oid::regclass AS called, ARRAY(SELECT r FROM unnest(ARRAY['SELECT', 'INSERT', 'UPDATE', 'DELETE']) r WHERE has_table_privilege('harbor_app', c.oid, r)) AS may
     FROM pg_class c JOIN ours ON ours.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'v', 'm')
   UNION ALL SELECT 'sequence ' || c.oid::regclass, ARRAY(SELECT 'USAGE' WHERE has_sequence_privilege('harbor_app', c.oid, 'USAGE')) FROM pg_class c JOIN ours ON ours.oid = c.relnamespace WHERE c.relkind = 'S'
   UNION ALL SELECT 'schema ' || nspname, ARRAY(SELECT 'USAGE' WHERE has_schema_privilege('harbor_app', oid, 'USAGE')) FROM ours
   UNION ALL SELECT 'function ' || p.oid::regprocedure, ARRAY(SELECT 'EXECUTE' WHERE has_function_privilege('harbor_app', p.oid, 'EXECUTE')) FROM pg_proc p JOIN ours ON ours.oid = p.pronamespace";
const OURS: &str = "WITH ours AS (SELECT oid, nspname FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_%' AND nspname NOT IN ('information_schema', 'public'))";

/// Every step begins with a look at what the one before it has left. No list has to be kept for this.
#[sqlx::test(migrations = false)]
async fn every_step_brings_its_rights(pool: PgPool) {
    let new = beside(&pool).await;
    sqlx::raw_sql("CREATE TABLE public.looked (step bigint, called text, may text[])").execute(&new).await.unwrap();
    let mut steps: Vec<Migration> = MIGRATIONS.iter().cloned().collect();
    let last = steps.iter().map(|s| s.version).max().unwrap();
    let mut before = 0;
    for step in &mut steps {
        step.sql = AssertSqlSafe(format!("INSERT INTO public.looked SELECT {before}, x.* FROM ({OURS} {MAY}) x;\n{}", step.sql.as_str())).into_sql_str();
        before = step.version;
    }
    let look = then(&format!("INSERT INTO public.looked SELECT {last}, x.* FROM ({OURS} {MAY}) x"));
    steps.push(look);
    db::update(&Migrator::with_migrations(steps), &new).await.unwrap();

    let at_the_end: BTreeMap<String, Vec<String>> = sqlx::query_as(AssertSqlSafe(format!("{OURS} {MAY}"))).fetch_all(&new).await.unwrap().into_iter().collect();
    let looked: Vec<(i64, String, Vec<String>)> =
        sqlx::query_as("SELECT step, called, may FROM public.looked WHERE step > 0 ORDER BY step, called").fetch_all(&new).await.unwrap();
    end(&pool, new).await;
    assert!(at_the_end.len() > 200 && looked.iter().any(|l| l.0 == last), "{}", at_the_end.len());
    let mut wrong = vec![];
    for (step, called, may) in &looked {
        // What a later step has removed was open to the program while it was there.
        let Some(wanted) = at_the_end.get(called) else {
            if called.starts_with("table ") && !["SELECT", "INSERT", "UPDATE"].iter().all(|r| may.iter().any(|m| m == r)) {
                wrong.push(format!("after step {step}: {called}, which is gone now, lets the program {may:?}"));
            }
            continue;
        };
        let too_much = !called.starts_with("function ") && may.iter().any(|r| !wanted.contains(r));
        if too_much || wanted.iter().any(|r| !may.contains(r)) {
            wrong.push(format!("after step {step}: {called} lets the program {may:?}, and at the end {wanted:?}"));
        }
    }
    assert!(wrong.is_empty(), "{} times:\n{}", wrong.len(), wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}
