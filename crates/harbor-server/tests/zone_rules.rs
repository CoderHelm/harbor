//! The program and the database go by the same rules of the time zones, and nothing is billed while they do not.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::BTreeMap;
use std::fs::{read_dir, read_to_string};
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use billing_help::{membership, month, world};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Utc};
use common::{app, with_person};
use harbor::db::{MIGRATIONS, migrate};
use harbor::{billing::runs, schedule::time, watch, zones};
use harbor_core::zone;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use uuid::Uuid;

async fn sql(pool: &PgPool, text: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text.to_owned())).execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn both_show_the_same_time_in_every_zone(pool: PgPool) {
    migrate(&pool).await.unwrap();
    let brought: BTreeMap<String, String> = sqlx::query_as("SELECT name, release FROM platform.zone").fetch_all(&pool).await.unwrap().into_iter().collect();
    let ours = zone::rules();
    assert_eq!(brought, ours.zones().map(|z| (z.name().to_owned(), ours.release().to_owned())).collect());

    let now = Utc::now().timestamp();
    let (from, to) = (now - 5 * 366 * 86_400, now + 3 * 366 * 86_400);
    let mut wrong = Vec::new();
    for z in ours.zones() {
        // Around each change, and through all the hours of the day in between.
        let around = z
            .moments()
            .iter()
            .filter(|m| (from..to).contains(*m))
            .flat_map(|m| [-86_401, -7_200, -3_601, -3_600, -1, 0, 1, 3_599, 3_600, 7_200].map(|by| m + by));
        let moments: Vec<DateTime<Utc>> = around.chain((from..to).step_by(6 * 86_400 + 19 * 3_600)).map(|m| DateTime::from_timestamp(m, 0).unwrap()).collect();
        // The same numbers are read as times on the wall too, so those the clock skips and shows twice are among them.
        let walls: Vec<NaiveDateTime> =
            moments.iter().flat_map(|m| [m.with_timezone(&z).naive_local(), m.with_timezone(&z).naive_local() + Duration::hours(1)]).collect();
        let shown: Vec<NaiveDateTime> =
            sqlx::query_scalar("SELECT platform.local(at, z.moments, z.offsets) FROM platform.zone z, unnest($2::timestamptz[]) WITH ORDINALITY x(at, n) WHERE z.name = $1 ORDER BY n")
                .bind(z.name())
                .bind(&moments)
                .fetch_all(&pool)
                .await
                .unwrap();
        let meant: Vec<DateTime<Utc>> =
            sqlx::query_scalar("SELECT platform.moment(at, z.moments, z.offsets) FROM platform.zone z, unnest($2::timestamp[]) WITH ORDINALITY x(at, n) WHERE z.name = $1 ORDER BY n")
                .bind(z.name())
                .bind(&walls)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!((shown.len(), meant.len()), (moments.len(), walls.len()));
        wrong.extend(moments.iter().zip(&shown).filter(|(m, s)| time::local(z, **m) != **s).map(|(m, s)| format!("{z:?}: {m} is {s}")));
        wrong.extend(walls.iter().zip(&meant).filter(|(w, m)| time::moment(z, **w) != **m).map(|(w, m)| format!("{z:?}: {w} is at {m}")));
    }
    assert!(wrong.is_empty(), "{} are not the same, such as {:?}", wrong.len(), &wrong[..wrong.len().min(5)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_club_has_the_clock_of_its_zone(pool: PgPool) {
    // As the release before adds one, which knows nothing of the lists. The program has not brought its rules yet.
    let add = "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater', 'America/Winnipeg', 'CAD', 'CA')";
    sql(&pool, add).await;
    migrate(&pool).await.unwrap();
    assert_eq!(zones::unsure(&mut pool.acquire().await.unwrap()).await.unwrap(), Vec::<String>::new());
    let shown = async || {
        sqlx::query_scalar::<_, NaiveDateTime>("SELECT platform.local('2027-01-15T18:00:00Z', zone_moments, zone_offsets) FROM platform.club")
            .fetch_one(&pool)
            .await
            .unwrap()
            .to_string()
    };
    assert_eq!(shown().await, "2027-01-15 13:00:00", "whatever PostgreSQL knows");
    sql(&pool, "UPDATE platform.club SET time_zone = 'Asia/Kathmandu'").await;
    assert_eq!(shown().await, "2027-01-15 23:45:00");
    for name in ["Nowhere", "", "asia/kathmandu", "UTC+1"] {
        let e = sqlx::query("UPDATE platform.club SET time_zone = $1").bind(name).execute(&pool).await.unwrap_err();
        assert!(e.to_string().contains("is not a time zone Harbor knows"), "{name}: {e}");
    }
    let program = common::program(&app(pool.clone())).await;
    assert!(sqlx::query("UPDATE platform.zone SET release = 'x'").execute(&program.pool).await.is_err(), "the program cannot change them");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_billed_while_the_clock_is_not_certain(pool: PgPool) {
    let app = app(pool.clone());
    let w = world(app.clone(), &["good", "good"]).await;
    let settings = with_person(&app, &["settings.manage"]).await;
    migrate(&pool).await.unwrap();
    let program = common::program(&app).await;
    let told = async || watch::overdue(&program).await.unwrap().into_iter().any(|o| o == ("zone_rules", 1));
    let page = async || settings.get("/v1/updates").await.body["time_zones"].clone();
    assert!(!told().await);
    assert_eq!(page().await, json!({ "release": zone::rules().release(), "unsure": [] }));
    let run = w.started().await;

    sql(
        &pool,
        "UPDATE platform.zone SET offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) WHERE name = 'America/New_York'",
    )
    .await;
    assert!(told().await);
    assert_eq!(page().await["unsure"].as_array().unwrap().len(), 1);
    // However often it looks, the run waits with the reason and does not pause.
    for _ in 0..7 {
        assert!(!runs::bill(&program, run, None).await.unwrap(), "both are left, and it says so");
    }
    let waits = w.get(&format!("/v1/billing/runs/{run}")).await;
    let why = "2 payers are not done yet. Harbor and its database do not agree on the clock of this club, so nothing is billed until they do.";
    assert_eq!((waits["state"].as_str(), waits["failure"].as_str()), (Some("running"), Some(why)));
    let again = waits["tries_again_at"].as_str().unwrap().parse::<DateTime<Utc>>().unwrap() - Utc::now();
    assert!(again <= Duration::minutes(1), "{again}");
    assert_eq!((w.provider_took().await, w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await), (0, 0));
    let r = w.ask("POST", "/v1/billing/runs", json!({ "club_id": w.club, "month": month().0 })).await;
    assert_eq!((r.status, r.body["type"].as_str()), (StatusCode::CONFLICT, Some("zone_rules")), "{}", r.body);

    // An update brings its rules again, and the run goes on where it was.
    migrate(&pool).await.unwrap();
    assert!(!told().await);
    assert!(runs::bill(&program, run, None).await.unwrap());
    let done = w.get(&format!("/v1/billing/runs/{run}")).await;
    assert_eq!((done["state"].as_str(), &done["failure"]), (Some("done"), &Value::Null));
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 2);
}

/// The first day Harbor bills a membership, and the day written down for the club.
async fn first_day(pool: &PgPool, membership: Uuid) -> (NaiveDate, Option<NaiveDate>) {
    let day = sqlx::query_scalar("SELECT charge_day FROM platform.run_by WHERE area = 'payments'").fetch_one(pool).await.unwrap();
    (sqlx::query_scalar("SELECT billing.harbor_from($1)").bind(membership).fetch_one(pool).await.unwrap(), day)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_day_harbor_bills_never_moves(pool: PgPool) {
    let w = world(app(pool.clone()), &["good"]).await;
    let m = membership(&w, 0).await;
    sql(&pool, "DELETE FROM platform.run_by; INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), id, 'payments', 'here' FROM platform.club").await;
    let never: NaiveDate = "9999-12-31".parse().unwrap();
    assert_eq!(first_day(&pool, m).await, (never, None));

    // Half past eleven in the evening in New York.
    sql(&pool, "UPDATE platform.run_by SET charge_from = '2026-03-02T04:30:00Z'").await;
    let first: NaiveDate = "2026-03-01".parse().unwrap();
    assert_eq!(first_day(&pool, m).await, (first, Some(first)));

    // By these rules it was half past midnight, and in another zone it is the next day too.
    sql(&pool, "UPDATE platform.zone SET offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) WHERE name = 'America/New_York'; UPDATE platform.club SET zone_offsets = '{}'").await;
    let by_new: NaiveDate = sqlx::query_scalar("SELECT platform.local('2026-03-02T04:30:00Z', zone_moments, zone_offsets)::date FROM platform.club")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(by_new, first + Duration::days(1));
    sql(&pool, "UPDATE platform.run_by SET charge_from = charge_from, charge_day = '2020-01-01', version = version + 1").await;
    assert_eq!(first_day(&pool, m).await, (first, Some(first)));
    sql(&pool, "UPDATE platform.club SET time_zone = 'Asia/Tokyo'; UPDATE platform.run_by SET version = version + 1").await;
    assert_eq!(first_day(&pool, m).await, (first, Some(first)));

    // Back to the other system nothing is billed here, and a second switch has a day of its own.
    sql(&pool, "UPDATE platform.run_by SET runner = 'there', charge_from = NULL").await;
    assert_eq!(first_day(&pool, m).await, (never, None));
    sql(&pool, "UPDATE platform.run_by SET runner = 'here', charge_from = '2026-05-10T16:00:00Z'").await;
    let second: NaiveDate = "2026-05-11".parse().unwrap();
    assert_eq!(first_day(&pool, m).await, (second, Some(second)));
}

#[sqlx::test(migrations = false)]
async fn a_first_day_from_before_the_update_stays(pool: PgPool) {
    let before = MIGRATIONS.iter().filter(|m| m.version < 91).cloned().collect();
    Migrator::with_migrations(before).run(&pool).await.unwrap();
    sql(
        &pool,
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater', 'America/New_York', 'USD', 'US');
         DELETE FROM platform.run_by; INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) SELECT gen_random_uuid(), id, 'payments', 'here', '2026-03-02T04:30:00Z' FROM platform.club",
    )
    .await;
    migrate(&pool).await.unwrap();
    let day: NaiveDate = sqlx::query_scalar("SELECT charge_day FROM platform.run_by").fetch_one(&pool).await.unwrap();
    assert_eq!(day.to_string(), "2026-03-01");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_in_the_database_asks_postgresql_for_a_zone(pool: PgPool) {
    let asks: Vec<String> = sqlx::query_scalar(
        "SELECT x.name FROM (
           SELECT p.oid::regprocedure::text AS name, p.prosrc AS text FROM pg_proc p WHERE p.pronamespace::regnamespace::text NOT IN ('pg_catalog', 'information_schema')
           UNION ALL SELECT format('%I.%I', schemaname, viewname), definition FROM pg_views WHERE schemaname NOT IN ('pg_catalog', 'information_schema')) x
         WHERE regexp_replace(x.text, 'AT TIME ZONE ''UTC''', '', 'gi') ~* 'AT TIME ZONE|pg_timezone' ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    // Before Harbor has brought its rules, there is nobody else to ask.
    assert_eq!(
        asks,
        ["platform.zone_named(text)"],
        "a step brought these. Write them again in a new step with platform.local(at, c.zone_moments, c.zone_offsets)"
    );
}

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { files(&path, out) } else { out.push(path) }
    }
}

#[test]
fn nothing_asks_postgresql_for_a_zone() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    for folder in ["src", "migrations", "../harbor-core/src"] {
        files(&here.join(folder), &mut all);
    }
    let mut asks = Vec::new();
    for path in all {
        let name = path.strip_prefix(here).unwrap().display().to_string();
        // A step that was applied is never changed. The step that brings the rules asks for the last time.
        if name.strip_prefix("migrations/").is_some_and(|n| n <= "0091_zone_rules.sql") {
            continue;
        }
        let text = read_to_string(&path).unwrap_or_default().to_uppercase();
        for (n, line) in text.lines().enumerate() {
            let line = line.replace("AT TIME ZONE 'UTC'", "");
            if ["AT TIME ZONE", "CHRONO_TZ", "PG_TIMEZONE"].iter().any(|word| line.contains(word)) {
                asks.push(format!("{name}:{}", n + 1));
            }
        }
    }
    assert!(
        asks.is_empty(),
        "What PostgreSQL knows of a time zone may be older than what Harbor knows. Write platform.local(at, c.zone_moments, c.zone_offsets) or platform.moment(at, ...):\n{}",
        asks.join("\n")
    );
}
