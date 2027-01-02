//! One decision about the monthly billing of many clubs.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};
use common::{Browser, Client, app, with_key};
use harbor::app::App;
use harbor::auth::PERMISSIONS;
use harbor_core::zone::Zone;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const SAVE: &str = "/v1/billing/by-itself";
const LOOK: &str = "/v1/billing/by-itself/look";

/// So many clubs, on five clocks, each with a payment account that works. Their names go up.
async fn clubs(app: &App, many: i32) -> Vec<Uuid> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "WITH made AS (INSERT INTO platform.club (id, name, time_zone, currency, country)
           SELECT gen_random_uuid(), 'Tidewater ' || lpad(n::text, 3, '0'), (ARRAY['America/New_York', 'America/Los_Angeles', 'Europe/Berlin', 'Asia/Tokyo', 'Australia/Sydney'])[1 + n % 5], 'USD', 'US'
           FROM generate_series(1, $1) n RETURNING id, name)
         SELECT id FROM made ORDER BY name",
    )
    .bind(many)
    .fetch_all(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing.provider_account (id, club_id, provider, key_name) SELECT gen_random_uuid(), id, 'demo', 'demo' FROM unnest($1::uuid[]) id",
    )
    .bind(&ids)
    .execute(&app.pool)
    .await
    .unwrap();
    ids
}

async fn asks(who: &Browser, path: &str, body: &Value) -> common::Reply {
    who.send("POST", path, None, Some(body.clone())).await
}

/// Looks, and saves exactly what was shown.
async fn saves(who: &Browser, body: &Value) -> Value {
    let mut body = body.clone();
    body["seen"] = asks(who, LOOK, &body).await.body["seen"].clone();
    let r = asks(who, SAVE, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

async fn number(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

const DECIDED: &str = "SELECT count(*) FROM billing.by_itself";
const LINES: &str = "SELECT count(*) FROM platform.audit_log WHERE action LIKE 'billing_by_itself.%'";

fn why(of: &Value) -> HashMap<Uuid, String> {
    let all = of["left_out"].as_array().unwrap().iter();
    all.map(|r| (r["club_id"].as_str().unwrap().parse().unwrap(), r["why"].as_str().unwrap().to_owned())).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_hundred_and_fifty_clubs_are_decided_about_at_once(pool: PgPool) {
    let app = app(pool.clone());
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let all = clubs(&app, 250).await;
    // The first few differ from the rest.
    let [there, without, refused, closed, by_hand, same, paused, tried] = all[..8] else { panic!() };
    let sql = async |sql: &'static str, club: Uuid| assert_eq!(sqlx::query(sql).bind(club).execute(&pool).await.unwrap().rows_affected(), 1, "{sql}");
    let first = json!({ "clubs": [by_hand], "bills": false });
    saves(&ada, &first).await;
    saves(&ada, &json!({ "clubs": [same], "bills": true, "day": 1, "hour": 0 })).await;
    saves(&ada, &json!({ "clubs": [paused], "bills": true, "day": 9, "hour": 4 })).await;
    sql("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')", there).await;
    // A rehearsal of the move, in which the system before goes on charging.
    sql(
        "INSERT INTO platform.move (id, name, club_id, size, switch_on, billing_day) VALUES (gen_random_uuid(), 'Tidewater', $1, 'small', current_date, 1)",
        tried,
    )
    .await;
    sqlx::query("INSERT INTO platform.move_turn (id, move_id, what, name, rehearsal, state, snapshot_key, started_by, switched_at) SELECT gen_random_uuid(), id, 'club', name, true, 'switched', 'x', '{}', now() FROM platform.move")
        .execute(&pool)
        .await
        .unwrap();
    sql("UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1", without).await;
    sql("INSERT INTO billing.provider_refusal (id, provider_account_id, said) SELECT gen_random_uuid(), id, 'Unknown key' FROM billing.provider_account WHERE club_id = $1", refused).await;
    sql("UPDATE platform.club SET state = 'closed' WHERE id = $1", closed).await;
    sql("UPDATE billing.by_itself SET paused_at = now(), paused_by = '{\"kind\": \"staff\", \"name\": \"Ada\"}' WHERE club_id = $1", paused).await;

    // At midnight on the 1st: this hour has passed everywhere, so every club begins with the next month.
    let mut body = json!({ "clubs": all, "bills": true, "day": 1, "hour": 0 });
    let look = asks(&ada, LOOK, &body).await;
    assert_eq!(look.status, 200, "{}", look.body);
    let left = why(&look.body);
    let expected = [
        (there, "other_system"),
        (without, "no_account"),
        (refused, "refused"),
        (closed, "closed"),
        (by_hand, "decided"),
        (same, "same"),
        (paused, "decided"),
        (tried, "other_system"),
    ];
    assert_eq!(left, expected.map(|(id, why)| (id, why.to_owned())).into());
    assert_eq!(look.body["changes"].as_array().unwrap().len(), 242);
    assert_eq!((number(&pool, DECIDED).await, number(&pool, LINES).await), (3, 3), "a look saves nothing");

    // With a tick for each reason they change too, but never where another system charges.
    body["also"] = json!(["decided", "no_account", "refused"]);
    let look = asks(&ada, LOOK, &body).await.body;
    assert_eq!(why(&look), [(there, "other_system"), (tried, "other_system"), (closed, "closed"), (same, "same")].map(|(id, why)| (id, why.to_owned())).into());
    let changes = look["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 246);
    let of = |id: Uuid| changes.iter().find(|c| c["club_id"] == json!(id)).unwrap();
    assert_eq!((&of(paused)["paused"], &of(paused)["before"]["day"], &of(paused)["after"]["day"]), (&json!(true), &json!(9), &json!(1)));
    assert_eq!((&of(by_hand)["before"]["bills"], &of(all[20])["before"]), (&json!(false), &Value::Null));

    // Without the look nothing is saved.
    assert_eq!(asks(&ada, SAVE, &body).await.body["type"], "look_first");
    assert_eq!((number(&pool, DECIDED).await, number(&pool, LINES).await), (3, 3));
    body["seen"] = look["seen"].clone();
    let began = std::time::Instant::now();
    let saved = asks(&ada, SAVE, &body).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let took = began.elapsed();
    eprintln!("saving {} clubs took {took:?}", changes.len());
    // Nobody else can save at any of these clubs meanwhile, and no run begins there.
    assert!(took < Duration::from_secs(3), "a save for all clubs took {took:?}");

    let now = Utc::now();
    for c in changes {
        let club = c["club_id"].as_str().unwrap();
        let its = ada.get(&format!("/v1/clubs/{club}/billing/by-itself")).await.body;
        assert_eq!((&its["bills"], &its["day"], &its["hour"], &its["limit_percent"]), (&json!(true), &json!(1), &json!(0), &json!(25)), "{its}");
        assert_eq!(its["next_at"], c["first_at"], "what the look said is what holds");
        let first: DateTime<Utc> = c["first_at"].as_str().unwrap().parse().unwrap();
        assert!(first > now, "nothing starts at once: {c}");
        assert_eq!(its["paused_at"].is_null(), club != paused.to_string());
    }
    // A line for each club, and all of one save belong together.
    let lines: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(DISTINCT subject_id), count(DISTINCT after ->> 'part_of') FROM platform.audit_log WHERE action LIKE 'billing_by_itself.%' AND after ->> 'part_of' = (
           SELECT after ->> 'part_of' FROM platform.audit_log WHERE action LIKE 'billing_by_itself.%' AND subject_id = $1)",
    )
    .bind(all[20])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(lines, (246, 246, 1));
    assert_eq!(number(&pool, "SELECT count(*) FROM billing.run").await, 0);

    // Once more there is nothing to do.
    body["also"] = json!([]);
    let again = asks(&ada, LOOK, &body).await.body;
    assert_eq!(again["changes"], json!([]));
    body["seen"] = again["seen"].clone();
    assert_eq!(asks(&ada, SAVE, &body).await.status, 409);
    assert_eq!(number(&pool, LINES).await, 249);

    // And back to a person. The time in which Harbor billed ends at every club.
    const OPEN: &str = "SELECT count(*) FROM billing.by_itself_time WHERE until_month IS NULL";
    assert_eq!(number(&pool, OPEN).await, 247);
    let off = saves(&ada, &json!({ "clubs": all, "bills": false, "also": ["decided"] })).await;
    assert_eq!(off["changes"].as_array().unwrap().len(), 247);
    assert_eq!(number(&pool, OPEN).await, 0);
    assert_eq!(number(&pool, "SELECT count(*) FROM platform.audit_log WHERE action = 'billing_by_itself.off'").await, 247);
    assert_eq!(
        number(&pool, "SELECT count(*) FROM platform.outbox_event e JOIN billing.by_itself b ON b.club_id = e.subject_id AND b.version = e.sequence WHERE e.type = 'billing_by_itself.off' AND NOT e.actor ? 'name'").await,
        247
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_day_that_has_passed_counts_from_the_next_month(pool: PgPool) {
    let app = app(pool.clone());
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let all = clubs(&app, 5).await;
    let look = asks(&ada, LOOK, &json!({ "clubs": all, "bills": true, "day": 1, "hour": 0 })).await.body;
    for c in look["changes"].as_array().unwrap() {
        let zone = Zone::of_club(c["time_zone"].as_str().unwrap());
        let (now, first) = (Utc::now().with_timezone(&zone), c["first_at"].as_str().unwrap().parse::<DateTime<Utc>>().unwrap().with_timezone(&zone));
        assert_eq!((first.month0(), first.day()), ((now.month0() + 1) % 12, 1), "{c}");
    }
    let look = asks(&ada, LOOK, &json!({ "clubs": all, "bills": false })).await.body;
    assert!(look["changes"].as_array().unwrap().iter().all(|c| c["first_at"].is_null()), "a person starts it, so there is no date: {look}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn all_of_them_change_or_none_and_only_by_somebody_who_may_at_each(pool: PgPool) {
    let app = app(pool.clone());
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let all = clubs(&app, 3).await;
    let (body, north) = (json!({ "clubs": all, "bills": true, "day": 5, "hour": 6 }), all[0]);

    // Somebody who may do it at two of the three, and a key that may do all there is.
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Billing lead', '{settings.manage,billing.write,billing.read}')")
        .execute(&pool)
        .await
        .unwrap();
    let ben = Browser::staff(&app, "ben@example.com", &[("Billing lead", Some(all[..2].to_vec()))]).await;
    for path in [LOOK, SAVE] {
        let r = asks(&ben, path, &body).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("forbidden")), "{path}: {}", r.body);
        assert_eq!(
            with_key(&app, PERMISSIONS).await.with("idempotency-key", path).send("POST", path, Some(body.clone())).await.status,
            403,
            "{path} with a key"
        );
    }
    let r = asks(&ada, LOOK, &json!({ "clubs": [north, Uuid::now_v7()], "bills": false })).await;
    assert_eq!(r.status, 404, "{}", r.body);
    for (wrong, field) in [
        (json!({ "clubs": [], "bills": false }), "clubs"),
        (json!({ "clubs": all, "bills": true, "hour": 6 }), "day"),
        (json!({ "clubs": all, "bills": true, "day": 29, "hour": 6 }), "day"),
        (json!({ "clubs": all, "bills": true, "day": 5, "hour": 24 }), "hour"),
        (json!({ "clubs": all, "bills": false, "also": ["other_system"] }), "also"),
    ] {
        let r = asks(&ada, LOOK, &wrong).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some(field)), "{}", r.body);
    }

    assert_eq!(asks(&ben, LOOK, &json!({ "clubs": all[..2], "bills": false })).await.status, 200);

    // Signed in too long ago: the look is there, and the save is not.
    let mut seen = body.clone();
    seen["seen"] = asks(&ada, LOOK, &body).await.body["seen"].clone();
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&pool).await.unwrap();
    assert_eq!(asks(&ada, LOOK, &body).await.status, 200);
    assert_eq!(asks(&ada, SAVE, &seen).await.body["type"], "prove_again");
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&pool).await.unwrap();

    // Somebody decides about one of them in between.
    saves(&ada, &json!({ "clubs": [north], "bills": false })).await;
    let r = asks(&ada, SAVE, &seen).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("look_first")), "{}", r.body);
    assert_eq!(number(&pool, DECIDED).await, 1, "none of the others was changed");

    // The answer was lost, and the page sends it again.
    seen["seen"] = asks(&ada, LOOK, &body).await.body["seen"].clone();
    let page = Client { app: app.clone(), headers: vec![] }
        .with("cookie", &format!("harbor={}", ada.token()))
        .with("x-harbor-request", "1")
        .with("idempotency-key", "days-of-three-clubs");
    let twice = [page.send("POST", SAVE, Some(seen.clone())).await, page.send("POST", SAVE, Some(seen)).await];
    assert_eq!((twice[0].status.as_u16(), &twice[0].body), (200, &twice[1].body), "{}", twice[0].body);
    assert_eq!((number(&pool, DECIDED).await, number(&pool, LINES).await), (3, 3));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_who_decide_at_once_do_not_stop_each_other(pool: PgPool) {
    let app = app(pool.clone());
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let all = clubs(&app, 40).await;
    let back: Vec<Uuid> = all.iter().rev().copied().collect();
    let ask = async |clubs: &[Uuid], day: i32| {
        let mut body = json!({ "clubs": clubs, "bills": true, "day": day, "hour": 6 });
        body["seen"] = asks(&ada, LOOK, &body).await.body["seen"].clone();
        body
    };
    let (one, two) = (ask(&all, 5).await, ask(&back, 9).await);
    let (a, b) = tokio::join!(asks(&ada, SAVE, &one), asks(&ada, SAVE, &two));
    let mut both = [a.status.as_u16(), b.status.as_u16()];
    both.sort();
    assert_eq!(both, [200, 409], "{} {}", a.body, b.body);
    assert_eq!(number(&pool, "SELECT count(DISTINCT day) FROM billing.by_itself").await, 1, "all have the day of one of the two");
}
