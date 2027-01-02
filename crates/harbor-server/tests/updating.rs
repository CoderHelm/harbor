//! An installation that is updated has to end with the database a new one gets, whatever order the changes came in.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{dispute, paid, world};
use common::shape::{self, BEFORE, differ, rows};
use common::{Browser, app};
use harbor::billing::debts;
use harbor::billing::provider::{About, Outcome};
use harbor::{db, demo};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// Empty databases beside the one of the test, and a user who may be let into them.
struct Beside {
    main: PgPool,
    user: String,
    pools: Vec<PgPool>,
}

impl Beside {
    async fn two(main: PgPool) -> Self {
        let user = format!("harbor_updating_{}", Uuid::now_v7().simple());
        sqlx::query(AssertSqlSafe(format!("CREATE ROLE {user}"))).execute(&main).await.unwrap();
        let mut pools = vec![];
        for n in 0..2 {
            let name = format!("{user}_{n}");
            sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(&main).await.unwrap();
            pools.push(PgPoolOptions::new().max_connections(5).connect_with(main.connect_options().as_ref().clone().database(&name)).await.unwrap());
        }
        Self { main, user, pools }
    }

    async fn end(self) {
        for (n, pool) in self.pools.iter().enumerate() {
            pool.close().await;
            sqlx::query(AssertSqlSafe(format!("DROP DATABASE {}_{n} WITH (FORCE)", self.user))).execute(&self.main).await.unwrap();
        }
        sqlx::query(AssertSqlSafe(format!("DROP ROLE {}", self.user))).execute(&self.main).await.unwrap();
    }
}

#[sqlx::test(migrations = false)]
async fn an_updated_database_is_the_same_as_a_new_one(pool: PgPool) {
    let beside = Beside::two(pool).await;
    let [new, updated] = &beside.pools[..] else { unreachable!() };
    db::migrate(new).await.unwrap();
    shape::grant(new, &beside.user).await;

    shape::begin_before(updated).await;
    shape::grant(updated, &beside.user).await;
    // Something is left to do, or there would be nothing to compare.
    assert!(db::MIGRATIONS.iter().count() > BEFORE.len());
    db::migrate(updated).await.unwrap();
    shape::grant(updated, &beside.user).await;

    let mut found = differ(&shape::shape(new).await, &shape::shape(updated).await);
    found.extend(differ(&rows(new).await, &rows(updated).await));
    beside.end().await;
    assert!(found.is_empty(), "{} things are not the same:\n{}", found.len(), found.join("\n"));
}

/// Every list the API gives, asked of one club where it needs one.
async fn answers(pool: &PgPool) -> Vec<(String, u16, Value)> {
    let app = app(pool.clone());
    let ada = Browser::staff(&app, "ada@example.com", &[("Administrator", None)]).await;
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club ORDER BY name LIMIT 1").fetch_one(pool).await.unwrap();
    let today = db::today(&mut pool.acquire().await.unwrap(), Some(club)).await.unwrap();
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut out = vec![];
    for (path, methods) in spec["paths"].as_object().unwrap() {
        if path.contains('{') || methods["get"].is_null() {
            continue;
        }
        let needs = methods["get"]["parameters"].as_array().into_iter().flatten().filter(|p| p["in"] == "query" && p["required"] == true);
        let asks: Vec<String> = needs
            .map(|p| match p["name"].as_str().unwrap() {
                "club_id" => format!("club_id={club}"),
                name @ ("from" | "to") => format!("{name}={today}"),
                name => format!("{name}={}", Uuid::nil()),
            })
            .collect();
        let path = if asks.is_empty() { path.clone() } else { format!("{path}?{}", asks.join("&")) };
        let r = ada.get(&path).await;
        assert!(!r.status.is_server_error(), "{path}: {} {}", r.status, r.body);
        out.push((path, r.status.as_u16(), r.body));
    }
    out
}

#[sqlx::test(migrations = false)]
async fn what_an_installation_held_is_there_after_an_update(pool: PgPool) {
    let beside = Beside::two(pool).await;
    let [new, updated] = &beside.pools[..] else { unreachable!() };
    db::migrate(new).await.unwrap();
    demo::fill(&app(new.clone()), 40, false).await.unwrap();

    shape::begin_before(updated).await;
    shape::pour(new, updated).await;
    let count = "SELECT (SELECT count(*) FROM people.person), (SELECT count(*) FROM memberships.membership), (SELECT count(*) FROM billing.invoice), (SELECT count(*) FROM bookings.booking), (SELECT count(*) FROM catalog.plan)";
    let held: (i64, i64, i64, i64, i64) = sqlx::query_as(count).fetch_one(updated).await.unwrap();
    assert!(held.0 >= 40 && held.1 > 0 && held.2 > 0 && held.3 > 0 && held.4 > 0, "{held:?}");
    db::migrate(updated).await.unwrap();
    assert_eq!(sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(count).fetch_one(updated).await.unwrap(), held);

    // Who needs a person is worked out by the regular work, on both of them.
    for pool in [new, updated] {
        debts::refresh(&app(pool.clone())).await.unwrap();
    }
    let (mut one, mut other) = (answers(new).await, answers(updated).await);
    assert!(one.len() > 30, "{}", one.len());
    // The release before did not know a school from a company, so after the update each of them is a company until somebody says otherwise.
    for (_, _, companies) in one.iter_mut().chain(&mut other).filter(|(path, ..)| path == "/v1/companies") {
        for c in companies.as_array_mut().unwrap() {
            assert!(c.as_object_mut().unwrap().remove("sort").is_some(), "{c}");
        }
    }
    for ((path, status, body), (_, now, after)) in one.iter().zip(&other) {
        assert_eq!(status, now, "{path}: {after}");
        // What members have and owe is the same to the letter.
        if ["/v1/people", "/v1/clubs", "/v1/companies", "/v1/invoices", "/v1/payments", "/v1/billing/debts"].contains(&path.as_str()) {
            assert_eq!((status, body), (&200, after), "{path}");
        }
    }
    // Every plan that was there can be edited now.
    let plans = "SELECT count(*) FROM catalog.plan p JOIN catalog.version v ON v.id = p.content_version_id AND v.item_id = p.id";
    assert_eq!(sqlx::query_scalar::<_, i64>(plans).fetch_one(updated).await.unwrap(), held.4);
    beside.end().await;
}

/// A club that Harbor charges already goes on being charged by Harbor after the update.
#[sqlx::test(migrations = false)]
async fn a_switch_that_was_confirmed_stays_confirmed(pool: PgPool) {
    shape::begin_before(&pool).await;
    let (club, moving, turn) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let who = json!({ "kind": "staff", "name": "Ada Moss" });
    sqlx::query(
        "WITH c AS (INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US')),
           m AS (INSERT INTO platform.move (id, name, club_id, size, switch_on, billing_day, state, switched_at) VALUES ($2, 'Tidewater North', $1, 'small', current_date, 1, 'switched', now())),
           r AS (INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES ($3, $1, 'payments', 'here', now()))
         INSERT INTO platform.move_turn (id, move_id, what, name, state, snapshot_key, started_by, switched_at, confirmed_by, confirmed_at)
         VALUES ($3, $2, 'club', 'The club', 'switched', 'x', $4, now(), $4, now())",
    )
    .bind(club)
    .bind(moving)
    .bind(turn)
    .bind(&who)
    .execute(&pool)
    .await
    .unwrap();
    db::migrate(&pool).await.unwrap();
    let same: (bool, bool, bool) =
        sqlx::query_as("SELECT off_at = confirmed_at, off_by = confirmed_by, platform.may_charge($2, $3) FROM platform.move_turn WHERE id = $1")
            .bind(turn)
            .bind(club)
            .bind(Uuid::now_v7())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(same, (true, true, true));
}

/// While an update runs, and after it was taken back, the release before works on the new database.
#[sqlx::test]
async fn the_release_before_still_confirms_a_switch_and_shares_a_bill(pool: PgPool) {
    let w = world(app(pool.clone()), &["good", "good"]).await;
    let who = json!({ "kind": "staff", "name": "Ada Moss" });
    let (moving, turn) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "WITH m AS (INSERT INTO platform.move (id, name, club_id, size, switch_on, billing_day, state, switched_at) VALUES ($1, 'Tidewater North', $2, 'small', current_date, 1, 'switched', now()))
         INSERT INTO platform.move_turn (id, move_id, what, name, state, snapshot_key, started_by, switched_at) VALUES ($3, $1, 'club', 'The club', 'switched', 'x', $4, now())",
    )
    .bind(moving)
    .bind(w.club)
    .bind(turn)
    .bind(&who)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE platform.move_turn SET confirmed_by = $2, confirmed_at = now() WHERE id = $1").bind(turn).bind(&who).execute(&pool).await.unwrap();
    let ada = Browser::staff(&w.app, "ada@example.com", &[("Administrator", None)]).await;
    let read = ada.get(&format!("/v1/moves/{moving}")).await;
    assert_eq!((read.status.as_u16(), &read.body["turns"][0]["off_by"]), (200, &json!("Ada Moss")), "{}", read.body);
    assert_eq!(read.body["turns"][0]["off_at"], read.body["turns"][0]["confirmed_at"]);

    let part = Uuid::now_v7();
    let rest = "SELECT rest FROM billing.split WHERE id = $1";
    sqlx::query(
        "INSERT INTO billing.split (id, membership_id, account_id, share_ppm, starts_on)
         SELECT $1, m.id, (SELECT a.id FROM billing.account a WHERE a.club_id = m.club_id AND a.id <> m.account_id AND a.person_id IS NOT NULL ORDER BY a.id LIMIT 1), 1000000, current_date
         FROM memberships.membership m ORDER BY m.id LIMIT 1",
    )
    .bind(part)
    .execute(&pool)
    .await
    .unwrap();
    assert!(sqlx::query_scalar::<_, bool>(rest).bind(part).fetch_one(&pool).await.unwrap());
    for (share, whole) in [(250_000, false), (1_000_000, true)] {
        sqlx::query("UPDATE billing.split SET share_ppm = $2 WHERE id = $1").bind(part).bind(share).execute(&pool).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_, bool>(rest).bind(part).fetch_one(&pool).await.unwrap(), whole);
    }
}

#[sqlx::test(migrations = false)]
async fn why_a_payment_failed_is_there_after_an_update(pool: PgPool) {
    let beside = Beside::two(pool).await;
    let [new, updated] = &beside.pools[..] else { unreachable!() };
    db::migrate(new).await.unwrap();
    let w = world(app(new.clone()), &["pending", "pending", "declined"]).await;
    w.billed().await;
    let payment = w.last(0).await.0;
    let outcome = Outcome::Declined { provider_ref: None, code: "5 raw:41".into(), text: "Stolen".into() };
    let stolen = About::Charge { reference: Some(payment), provider_ref: format!("demo_{}", payment.simple()), outcome };
    w.notice(stolen, "stolen").await;
    w.notice(paid(w.last(1).await.0, 12_900), "paid").await;
    w.notice(dispute(w.last(1).await.0, 12_900, "open"), "disputed").await;

    // This one was brought over and Harbor has never billed it.
    let other = billing_help::club(app(new.clone()), "b", &["good"]).await;

    shape::begin_before(updated).await;
    shape::pour(new, updated).await;
    db::migrate(updated).await.unwrap();
    for sql in [
        "SELECT concat_ws(' ', payment_id, method_id, kind, code, cause, next, created_at, lifted_at) FROM billing.payment_failure WHERE $1::uuid IS NOT NULL ORDER BY payment_id",
        "SELECT concat_ws(' ', id, finished, finished_cause) FROM billing.payment_method WHERE account_id IN (SELECT id FROM billing.account WHERE club_id = $1) ORDER BY id",
        "SELECT concat_ws(' ', id, state, tried_on, retry_of) FROM billing.payment WHERE club_id = $1 ORDER BY id",
    ] {
        let one: Vec<String> = sqlx::query_scalar(sql).bind(w.club).fetch_all(new).await.unwrap();
        let other: Vec<String> = sqlx::query_scalar(sql).bind(w.club).fetch_all(updated).await.unwrap();
        assert_eq!((one.len(), &one), (3, &other), "{sql}");
    }

    let there: Vec<(Uuid, String)> = sqlx::query_as("SELECT club_id, runner FROM platform.run_by WHERE area = 'payments'").fetch_all(updated).await.unwrap();
    assert_eq!(there, [(other.club, "there".to_string())], "its old system charges it until somebody confirms that it stopped");

    // The steps of the debts come due. Only what may be tried again is tried, and not twice on one day.
    let after = app(updated.clone());
    let charges = async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.payment").fetch_one(updated).await.unwrap();
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(updated).await.unwrap();
    harbor::billing::daily(&common::program(&after).await).await;
    assert_eq!(charges().await, 3, "each was tried today already, or may not be");
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 3").execute(updated).await.unwrap();
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 4").execute(updated).await.unwrap();
    harbor::billing::daily(&common::program(&after).await).await;
    let again: Vec<Uuid> = sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE cause = 'retry'").fetch_all(updated).await.unwrap();
    assert_eq!(again, [w.accounts[2]]);
    beside.end().await;
}
