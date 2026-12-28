//! What a membership costs on a day is one number, wherever it is read, also while another price is on its way.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{EVERYTHING, World, membership, month, send, world};
use chrono::{Days, Months, NaiveDate};
use common::{Client, app, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const NOW: i64 = 12_900;
const NEXT: i64 = 14_900;

/// A price from a day on, the way the desk sets one.
async fn costs_from(desk: &Client, id: Uuid, amount: i64, on: NaiveDate) {
    let path = format!("/v1/memberships/{id}/changes");
    let ask = json!({ "kind": "price", "price_minor": amount, "price_reason": "staff_override", "on": on, "reason": "Told in a letter" });
    let seen = send(desk, "POST", &format!("{path}/preview"), ask.clone(), None).await;
    let made = send(desk, "POST", &path, ask, seen.body["version"].as_i64()).await;
    assert_eq!(made.status, 201, "{} {}", seen.body, made.body);
}

/// A price written into the rows before its day.
async fn written_ahead(pool: &PgPool, id: Uuid, amount: i64, on: NaiveDate) {
    for sql in [
        "UPDATE memberships.membership_price_line SET ends_on = $2::date - 1 WHERE membership_id = $1 AND $3 > 0",
        "INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) VALUES (gen_random_uuid(), $1, $3, 'USD', 'list_price', $2)",
    ] {
        sqlx::query(sql).bind(id).bind(on).bind(amount).execute(pool).await.unwrap();
    }
}

/// The answers for one membership and for all in one pass are the same on every one of these days, and with today left out.
async fn one_by_one_is_as_all_at_once(pool: &PgPool) {
    for (clubs, of) in
        [("NULL", "true"), ("(SELECT array_agg(club_id) FROM (SELECT club_id FROM memberships.membership LIMIT 1) x)", "m.club_id = ANY(d.clubs)")]
    {
        let sql = format!(
            "WITH d AS MATERIALIZED (SELECT on_day, {clubs}::uuid[] AS clubs FROM (SELECT NULL::date AS on_day UNION ALL SELECT current_date + 37 * n FROM generate_series(-60, 60) n
                 UNION ALL SELECT unnest('{{2029-12-31,2030-01-31,2030-02-01,2030-02-15,2030-02-21,2030-03-31,2030-04-01,2030-05-10,2030-05-11}}'::date[])) x),
             one AS (SELECT d.on_day, m.id, p.amount_minor, p.usual_minor, p.currency, memberships.pays_from(m.id, coalesce(d.on_day, platform.today(m.club_id))) AS pays
               FROM d JOIN memberships.membership m ON {of} CROSS JOIN LATERAL memberships.price_on(m.id, coalesce(d.on_day, platform.today(m.club_id))) p),
             every AS (SELECT d.on_day, p.membership_id, p.amount_minor, p.usual_minor, p.currency, w.membership_id IS NOT NULL AS pays
               FROM d CROSS JOIN LATERAL memberships.prices_on(d.clubs, d.on_day) p
                 LEFT JOIN LATERAL (SELECT DISTINCT membership_id FROM memberships.paying_from(d.clubs, d.on_day)) w ON w.membership_id = p.membership_id)
             SELECT (SELECT count(*) FROM one), (SELECT count(*) FROM every),
               (SELECT string_agg(x::text, '; ') FROM (SELECT * FROM ((TABLE one EXCEPT ALL TABLE every) UNION ALL (TABLE every EXCEPT ALL TABLE one)) y LIMIT 5) x)"
        );
        let (one, all, differ): (i64, i64, Option<String>) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap();
        assert!(one > 0);
        assert_eq!((one, differ), (all, None));
    }
    // What a plan brings in a month is counted ahead, by the same rule.
    let sql = "WITH d AS MATERIALIZED (SELECT current_date + 37 * n AS on_day FROM generate_series(-60, 60) n UNION SELECT unnest('{2030-01-31,2030-02-01,2030-02-15,2030-02-21,2030-05-11}'::date[])),
             counted AS (SELECT d.on_day, x.* FROM d CROSS JOIN LATERAL catalog.count_plans(ARRAY(SELECT id FROM catalog.plan), d.on_day) x),
             every AS (SELECT d.on_day, m.plan_id, m.club_id, p.currency::char(3), count(*),
                 round(coalesce(sum(p.amount_minor) FILTER (WHERE m.state = 'active'), 0) / CASE l.billing_cadence WHEN 'yearly' THEN 12 ELSE 1 END * (l.billing_cadence <> 'once')::int)::bigint
               FROM d CROSS JOIN LATERAL memberships.prices_on(NULL, d.on_day) p JOIN memberships.membership m ON m.id = p.membership_id AND m.state IN ('active', 'frozen')
                 JOIN catalog.plan l ON l.id = m.plan_id GROUP BY d.on_day, m.plan_id, m.club_id, p.currency, l.billing_cadence)
           SELECT (SELECT count(*) FROM counted), (SELECT string_agg(x::text, '; ') FROM (SELECT * FROM ((TABLE counted EXCEPT ALL TABLE every) UNION ALL (TABLE every EXCEPT ALL TABLE counted)) y LIMIT 5) x)";
    let (counted, differ): (i64, Option<String>) = sqlx::query_as(sql).fetch_one(pool).await.unwrap();
    assert!(counted > 0);
    assert_eq!(differ, None);
}

async fn exported(w: &World, id: Uuid) -> String {
    let (files, _) = harbor::export::folder(&w.pool).await.unwrap();
    let mut csv = csv::Reader::from_reader(files["memberships.csv"].as_slice());
    let at = csv.headers().unwrap().iter().position(|h| h == "amount").unwrap();
    csv.records().map(Result::unwrap).find(|r| r[0] == id.to_string()).unwrap()[at].to_string()
}

async fn on_the_member_page(w: &World, desk: &Client, n: usize) -> i64 {
    let person: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
    desk.get(&format!("/v1/people/{person}")).await.body["memberships"][0]["amount_minor"].as_i64().unwrap()
}

async fn on_the_plan_page(w: &World) -> Value {
    w.get("/v1/plans").await[0]["usual_minor"].clone()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coming_price_counts_from_its_day_on_every_page_in_the_export_and_on_the_bill(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let desk = with_person(&w.app, &[EVERYTHING, &["memberships.read", "memberships.write"]].concat()).await;
    let after_next = month().0 + Months::new(2);
    let (planned, ahead) = (membership(&w, 0).await, membership(&w, 1).await);
    costs_from(&desk, planned, NEXT, after_next).await;
    written_ahead(&w.pool, ahead, NEXT, after_next).await;

    for (n, id) in [planned, ahead].into_iter().enumerate() {
        assert_eq!(on_the_member_page(&w, &desk, n).await, NOW, "the member page");
        assert_eq!(exported(&w, id).await, "129.00", "the export");
        let held = desk.get(&format!("/v1/memberships/{id}")).await.body;
        assert_eq!((&held["price_minor"], &held["outlook"]["next_payment"]["amount_minor"]), (&json!(NOW), &json!(NOW)), "{held}");
    }
    assert_eq!(on_the_plan_page(&w).await, json!(NOW));
    assert_eq!(w.get("/v1/overview").await["clubs"][0]["monthly_minor"], json!(NOW * 2));

    w.billed().await;
    w.sound().await;
    let billed: Vec<i64> = sqlx::query_scalar("SELECT net_minor FROM billing.invoice_line ORDER BY id").fetch_all(&w.pool).await.unwrap();
    assert_eq!((billed, w.provider_took().await), (vec![NOW, NOW], NOW * 2), "each is billed the price of the month and no other");

    // The month before its day still costs the old price, and the month of its day the new one.
    for (from, costs) in [(month().0 + Months::new(1), NOW), (after_next, NEXT)] {
        let last = from + Months::new(1) - Days::new(1);
        let due = harbor::memberships::due(&mut w.pool.acquire().await.unwrap(), from, last, 1, None, 100).await.unwrap();
        let of_month: i64 = due
            .iter()
            .filter(|d| d.membership_id == planned)
            .flat_map(|d| &d.periods)
            .flat_map(|p| &p.lines)
            .filter(|l| l.from >= from)
            .map(|l| l.amount_minor)
            .sum();
        assert_eq!(of_month, costs, "from {from}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_whose_day_has_come_is_said_everywhere(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = with_person(&w.app, &[EVERYTHING, &["memberships.read", "memberships.write"]].concat()).await;
    let id = membership(&w, 0).await;
    w.billed().await;
    let today = harbor::billing::settings::today("America/New_York");
    costs_from(&desk, id, NEXT, today).await;
    assert_eq!((on_the_member_page(&w, &desk, 0).await, exported(&w, id).await), (NEXT, "149.00".to_string()));
    assert_eq!(on_the_plan_page(&w).await, json!(NEXT));
    let held = desk.get(&format!("/v1/memberships/{id}")).await.body;
    let next: i64 = held["outlook"]["next_payment"]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["from"].as_str().is_some_and(|d| d > month().1.to_string().as_str()))
        .map(|p| p["amount_minor"].as_i64().unwrap())
        .sum();
    assert_eq!((&held["price_minor"], next), (&json!(NEXT), NEXT), "{held}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_rule_before_the_first_day_after_the_last_and_for_what_was_moved_in(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good", "good", "good"]).await;
    let day = |text: &str| text.parse::<NaiveDate>().unwrap();
    let price = async |id: Uuid, on: &str| -> (i64, i64) {
        sqlx::query_as("SELECT amount_minor, usual_minor FROM memberships.price_on($1, $2)").bind(id).bind(day(on)).fetch_one(&w.pool).await.unwrap()
    };
    let pays = async |id: Uuid, on: &str| -> bool {
        sqlx::query_scalar("SELECT memberships.pays_from($1, $2)").bind(id).bind(day(on)).fetch_one(&w.pool).await.unwrap()
    };
    let run = async |sql: &'static str, id: Uuid| {
        sqlx::query(sql).bind(id).execute(&w.pool).await.unwrap();
    };

    let ended = membership(&w, 0).await;
    run("UPDATE memberships.membership SET starts_on = '2030-03-01', ends_on = '2030-05-10' WHERE id = $1", ended).await;
    run("UPDATE memberships.membership_price_line SET starts_on = '2030-03-01', ends_on = '2030-05-10' WHERE membership_id = $1", ended).await;
    assert_eq!((price(ended, "2030-01-01").await, price(ended, "2031-01-01").await), ((NOW, NOW), (NOW, NOW)));

    // Moved in with prices of other days, one of them only for some weeks.
    let moved = membership(&w, 1).await;
    run(
        "INSERT INTO memberships.brought_price (id, membership_id, amount_minor, starts_on, ends_on) VALUES
           (gen_random_uuid(), $1, 13900, '2030-02-01', NULL), (gen_random_uuid(), $1, 5000, '2030-02-10', '2030-02-20'), (gen_random_uuid(), $1, 14900, '2030-04-01', NULL)",
        moved,
    )
    .await;
    for (on, costs) in [
        ("2030-01-31", (NOW, NOW)),
        ("2030-02-01", (13900, 13900)),
        ("2030-02-15", (5000, 13900)),
        ("2030-02-21", (13900, 13900)),
        ("2030-04-01", (NEXT, NEXT)),
    ] {
        assert_eq!(price(moved, on).await, costs, "{on}");
    }

    // Free now and paid for later is somebody who needs a way to pay. Free for good is not.
    let free = membership(&w, 2).await;
    run("UPDATE memberships.membership_price_line SET amount_minor = 0 WHERE membership_id = $1", free).await;
    assert!(!pays(free, "2030-01-01").await);
    run("INSERT INTO memberships.brought_price (id, membership_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, 8900, '2030-04-01')", free).await;
    assert!(pays(free, "2030-01-01").await);
    assert_eq!(price(free, "2030-01-01").await, (0, 0));

    // A price with a last day is still a price.
    let ends = membership(&w, 3).await;
    written_ahead(&w.pool, ends, NEXT, day("2030-04-01")).await;
    assert!(pays(ends, "2030-01-01").await);

    // One changed here, for a while. Another ended before a price that came with it began.
    let desk = with_person(&w.app, &[EVERYTHING, &["memberships.read", "memberships.write"]].concat()).await;
    let changed = membership(&w, 4).await;
    let today = harbor::billing::settings::today("America/New_York");
    let path = format!("/v1/memberships/{changed}/changes");
    let ask = json!({ "kind": "price", "price_minor": 9_900, "price_reason": "promotion", "on": today, "until": today + Days::new(30), "reason": "Asked" });
    let seen = send(&desk, "POST", &format!("{path}/preview"), ask.clone(), None).await;
    let made = send(&desk, "POST", &path, ask, seen.body["version"].as_i64()).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let on = |days: u64| (today + Days::new(days)).to_string();
    assert_eq!((price(changed, &on(0)).await, price(changed, &on(31)).await), ((9_900, NOW), (NOW, NOW)));
    let gone = membership(&w, 5).await;
    run("UPDATE memberships.membership SET starts_on = '2030-01-01', ends_on = '2030-03-31', state = 'ended' WHERE id = $1", gone).await;
    run("UPDATE memberships.membership_price_line SET starts_on = '2030-01-01' WHERE membership_id = $1", gone).await;
    run("INSERT INTO memberships.brought_price (id, membership_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, 14900, '2030-04-01')", gone).await;
    assert_eq!(price(gone, "2030-06-01").await, (NOW, NOW));
    one_by_one_is_as_all_at_once(&w.pool).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_membership_of_the_demo_costs_the_same_alone_and_among_all(pool: PgPool) {
    harbor::demo::fill(&app(pool.clone()), 260, false).await.unwrap();
    for what in [
        "SELECT count(*) FROM memberships.membership_start",
        "SELECT count(*) FROM memberships.membership_price_line WHERE for_a_while",
        "SELECT count(*) FROM memberships.membership m WHERE NOT EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id)",
        "SELECT count(*) FROM memberships.membership WHERE state = 'ended'",
        "SELECT count(*) FROM memberships.membership_change WHERE state = 'scheduled'",
    ] {
        assert!(sqlx::query_scalar::<_, i64>(what).fetch_one(&pool).await.unwrap() > 0, "{what}");
    }
    one_by_one_is_as_all_at_once(&pool).await;
}
