//! One thing done to many rows: first a look, then exactly that, once for each row.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Browser, Reply, app, program};
use harbor::app::{App, Job};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const HOURS: &str = "/v1/bulk/club-hours.day";

struct Town {
    app: App,
    boss: Browser,
    clubs: Vec<Uuid>,
    day: String,
}

/// So many clubs, each with hours of its own.
async fn town(pool: PgPool, many: usize) -> Town {
    let app = app(pool);
    let boss = Browser::staff(&app, "boss@example.com", &[]).await;
    let clubs: Vec<Uuid> = (0..many).map(|_| Uuid::now_v7()).collect();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT id, 'Tidewater ' || lpad(n::text, 3, '0'), 'America/New_York', 'USD', 'US' FROM unnest($1::uuid[]) WITH ORDINALITY AS c (id, n)")
        .bind(&clubs)
        .execute(&app.pool)
        .await
        .unwrap();
    let day = (chrono::Utc::now().date_naive() + chrono::Days::new(20)).to_string();
    let t = Town { app, boss, clubs, day };
    let all: Vec<Vec<Uuid>> = t.clubs.iter().map(|c| vec![*c]).collect();
    hours(&t, &all).await;
    t
}

/// Hours that are published, one record for each set of clubs.
async fn hours(t: &Town, sets: &[Vec<Uuid>]) {
    for (n, clubs) in sets.iter().enumerate() {
        let id = Uuid::now_v7();
        let body = json!({ "name": format!("Tidewater {n}"), "clubs": clubs, "hours": [{ "days": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"], "opens": "06:00", "closes": "22:00" }] });
        sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, 'club_details')").bind(id).execute(&t.app.pool).await.unwrap();
        sqlx::query(
            "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by) VALUES (gen_random_uuid(), $1, 1, $2, $3, $4, '2020-01-01', 'harbor', '[]', '{}')",
        )
        .bind(id)
        .bind(format!("Tidewater {n}"))
        .bind(body)
        .bind(clubs)
        .execute(&t.app.pool)
        .await
        .unwrap();
    }
}

impl Town {
    fn ask(&self, ids: &[Uuid]) -> Value {
        json!({ "select": { "ids": ids }, "set": { "on": self.day, "closed": true, "why": "Snow" } })
    }
    async fn look(&self, who: &Browser, ask: &Value) -> Value {
        let mut ask = ask.clone();
        ask["dry_run"] = json!(true);
        let r = who.post(HOURS, ask).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let sum: i64 = r.body["cannot"].as_array().unwrap().iter().map(|c| c["count"].as_i64().unwrap()).sum();
        assert_eq!(r.body["count"].as_i64().unwrap(), r.body["can"].as_i64().unwrap() + sum, "{}", r.body);
        r.body
    }
    async fn go(&self, who: &Browser, ask: &Value, mark: &Value) -> Reply {
        let mut ask = ask.clone();
        ask["mark"] = mark.clone();
        who.post(HOURS, ask).await
    }
    /// How often the day stands in what is published, and how many lines of activity there are for it.
    async fn done(&self) -> (i64, i64) {
        let there = sqlx::query_scalar("SELECT count(*) FROM catalog.version v, jsonb_array_elements(v.body -> 'other_days') d WHERE d ->> 'on' = $1")
            .bind(&self.day)
            .fetch_one(&self.app.pool);
        let said = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'content.published' AND after ->> 'part_of' IS NOT NULL")
            .fetch_one(&self.app.pool);
        (there.await.unwrap(), said.await.unwrap())
    }
    async fn run(&self, id: Uuid) {
        program(&self.app).await.run(Job::Long(id), None).await.unwrap();
    }
}
fn reasons(look: &Value) -> Vec<(String, i64)> {
    look["cannot"].as_array().unwrap().iter().map(|c| (c["why"].as_str().unwrap().into(), c["count"].as_i64().unwrap())).collect()
}
async fn job(who: &Browser, id: &Value) -> Value {
    who.get(&format!("/v1/jobs/{}", id.as_str().unwrap())).await.body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_looked_at_is_done_once(pool: PgPool) {
    let t = town(pool, 3).await;
    let ask = t.ask(&t.clubs);
    let look = t.look(&t.boss, &ask).await;
    assert_eq!((&look["can"], &look["rows"][0]["was"], &look["rows"][0]["value"]), (&json!(3), &json!("06:00 to 22:00"), &json!("Closed, Snow")));
    assert_eq!(t.done().await, (0, 0), "a look changes nothing");
    assert_eq!(t.go(&t.boss, &ask, &Value::Null).await.status, 422, "nobody starts without a look");
    let mut other = ask.clone();
    other["set"]["why"] = json!("Flood");
    assert_eq!(t.go(&t.boss, &other, &look["mark"]).await.status, 409, "the mark is of what was shown");

    let went = t.go(&t.boss, &ask, &look["mark"]).await;
    assert_eq!(went.status, 202, "{}", went.body);
    let its = job(&t.boss, &went.body["job_id"]).await;
    assert_eq!((&its["state"], &its["done"], &its["failed"], &its["kind"]), (&json!("done"), &json!(3), &json!(0), &json!("bulk")), "{its}");
    assert_eq!(t.done().await, (3, 3));
    let count: Vec<i64> = sqlx::query_scalar("SELECT (after ->> 'count')::bigint FROM platform.audit_log WHERE after ->> 'part_of' = $1")
        .bind(went.body["job_id"].as_str())
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(count, [3, 3, 3]);
    // The mark is used up, and running the job again finds nothing to do.
    assert_eq!(t.go(&t.boss, &ask, &look["mark"]).await.status, 409);
    t.run(went.body["job_id"].as_str().unwrap().parse().unwrap()).await;
    assert_eq!(t.done().await, (3, 3));
    let again = t.look(&t.boss, &ask).await;
    assert_eq!((reasons(&again), &again["mark"]), (vec![("No change needed".into(), 3)], &Value::Null));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_done_when_it_would_not_be_what_was_shown(pool: PgPool) {
    let t = town(pool, 3).await;
    let ask = t.ask(&t.clubs);
    let look = t.look(&t.boss, &ask).await;
    let item: Uuid = sqlx::query_scalar("SELECT item_id FROM catalog.version WHERE clubs = ARRAY[$1]").bind(t.clubs[0]).fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(t.boss.post(&format!("/v1/content/{item}/draft"), json!({})).await.status, 200);
    let went = t.go(&t.boss, &ask, &look["mark"]).await;
    assert_eq!((went.status.as_u16(), &went.body["type"]), (409, &json!("look_again")));
    assert_eq!(t.done().await, (0, 0));
    assert_eq!(reasons(&t.look(&t.boss, &ask).await), [("Has a draft".into(), 1)]);
    // Nobody uses the mark of somebody else, and an old one is no good.
    let look = t.look(&t.boss, &ask).await;
    let two = Browser::staff(&t.app, "two@example.com", &[("Administrator", None)]).await;
    assert_eq!(t.go(&two, &ask, &look["mark"]).await.status, 409);
    sqlx::query("UPDATE platform.bulk_look SET created_at = now() - interval '61 minutes'").execute(&t.app.pool).await.unwrap();
    assert_eq!(t.go(&t.boss, &ask, &look["mark"]).await.status, 409);
    assert_eq!(t.done().await, (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn hours_that_clubs_share_are_changed_only_for_all_of_them(pool: PgPool) {
    let t = town(pool, 1).await;
    let more: Vec<Uuid> = (0..4).map(|_| Uuid::now_v7()).collect();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT id, 'Harbour ' || n, 'America/New_York', 'USD', 'US' FROM unnest($1::uuid[]) WITH ORDINALITY AS c (id, n)")
        .bind(&more)
        .execute(&t.app.pool)
        .await
        .unwrap();
    hours(&t, &[more[..3].to_vec()]).await;
    let look = t.look(&t.boss, &t.ask(&[t.clubs[0], more[0], more[3]])).await;
    assert_eq!(reasons(&look), [("Shares its hours with Harbour 2 and 1 other".into(), 1), ("No hours yet".into(), 1)]);
    let ask = t.ask(&more[..3]);
    let look = t.look(&t.boss, &ask).await;
    assert_eq!(look["can"], 3);
    let went = t.go(&t.boss, &ask, &look["mark"]).await;
    assert_eq!(job(&t.boss, &went.body["job_id"]).await["done"], 3);
    assert_eq!(t.done().await, (1, 1), "one record, published once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_count_at_each_row(pool: PgPool) {
    let t = town(pool, 3).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Hours', ARRAY['content.read', 'content.write', 'content.publish']), ('Writes', ARRAY['content.read', 'content.write'])")
        .execute(&t.app.pool)
        .await
        .unwrap();
    let one = Browser::staff(&t.app, "one@example.com", &[("Hours", Some(vec![t.clubs[0]])), ("Writes", None)]).await;
    let ask = t.ask(&t.clubs);
    let look = t.look(&one, &ask).await;
    assert_eq!((&look["can"], reasons(&look)), (&json!(1), vec![("No longer exists, or your role doesn't cover it".into(), 2)]));
    assert!(!look.to_string().contains("Tidewater 002"));
    assert_eq!(one.get("/v1/bulk").await.body, json!(["club-hours.day"]));
    let writes = Browser::staff(&t.app, "writes@example.com", &[("Writes", None)]).await;
    let mut look_only = ask.clone();
    look_only["dry_run"] = json!(true);
    assert_eq!(writes.post(HOURS, look_only.clone()).await.status, 403);
    assert_eq!(writes.get("/v1/bulk").await.body, json!([]));
    let key = common::with_key(&t.app, harbor::auth::PERMISSIONS).await.with("idempotency-key", "one");
    assert_eq!(key.send("POST", HOURS, Some(look_only)).await.status, 403);
    assert_eq!(t.boss.post("/v1/bulk/nothing", ask).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_go_on_by_themselves_and_say_what_did_not_work(pool: PgPool) {
    let t = town(pool, 230).await;
    let ask = t.ask(&t.clubs);
    let look = t.look(&t.boss, &ask).await;
    assert!(look["effect"].as_array().unwrap().iter().any(|e| e["value"] == "In about 3 parts"), "{look}");
    let went = t.go(&t.boss, &ask, &look["mark"]).await;
    let id: Uuid = went.body["job_id"].as_str().unwrap().parse().unwrap();
    assert_eq!((t.done().await, &job(&t.boss, &went.body["job_id"]).await["state"]), ((0, 0), &json!("waiting")));
    // Before its turn comes, somebody begins a draft of one of them.
    let item: Uuid = sqlx::query_scalar("SELECT item_id FROM catalog.version WHERE clubs = ARRAY[$1]").bind(t.clubs[150]).fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(t.boss.post(&format!("/v1/content/{item}/draft"), json!({})).await.status, 200);
    // With no time left it stops after each part, and the next one goes on from there.
    for left in [130, 30, 0] {
        program(&t.app).await.run(Job::Long(id), Some(std::time::Duration::ZERO)).await.unwrap();
        let waits: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.long_job_row WHERE job_id = $1 AND state = 'waiting'")
            .bind(id)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(waits, left);
    }
    t.run(id).await;
    let its = job(&t.boss, &went.body["job_id"]).await;
    assert_eq!((&its["state"], &its["done"], &its["failed"]), (&json!("done"), &json!(229), &json!(1)), "{its}");
    assert_eq!(t.done().await, (229, 229));
    let not = t.boss.get(&format!("/v1/jobs/{id}/problems")).await.body;
    assert_eq!(not, json!([{ "id": t.clubs[150], "name": "Tidewater 151", "why": "Has a draft" }]));
    let two = Browser::staff(&t.app, "two@example.com", &[("Administrator", None)]).await;
    assert_eq!(two.get(&format!("/v1/jobs/{id}/problems")).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_lost_the_right_stops_what_waits(pool: PgPool) {
    let t = town(pool, 101).await;
    let one = Browser::staff(&t.app, "one@example.com", &[("Administrator", None)]).await;
    let ask = t.ask(&t.clubs);
    let look = t.look(&one, &ask).await;
    let went = t.go(&one, &ask, &look["mark"]).await;
    sqlx::query("UPDATE platform.staff_user SET disabled_at = now() WHERE email = 'one@example.com'").execute(&t.app.pool).await.unwrap();
    t.run(went.body["job_id"].as_str().unwrap().parse().unwrap()).await;
    assert_eq!(t.done().await, (0, 0));
    let its: (String, i64, Option<String>) = sqlx::query_as("SELECT state, failed, problem FROM platform.long_job").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(its, ("failed".into(), 0, Some("The person who asked for this can no longer sign in.".into())));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn too_many_are_refused_with_what_to_do(pool: PgPool) {
    let t = town(pool, 1).await;
    let ids: Vec<Uuid> = (0..10_001).map(|_| Uuid::now_v7()).collect();
    let mut ask = t.ask(&ids);
    ask["dry_run"] = json!(true);
    let r = t.boss.post(HOURS, ask).await;
    assert_eq!((r.status.as_u16(), &r.body["detail"]), (422, &json!("Choose fewer than 10,000 rows, for example one region.")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_row_of_a_filter_is_done_without_the_ones_taken_out(pool: PgPool) {
    let t = town(pool, 4).await;
    let bare = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater Foundry', 'America/New_York', 'USD', 'US')")
        .bind(bare)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let select = |filter: &str| json!({ "list": "club-hours", "where": [filter], "sort": "-name", "except": [t.clubs[0]] });
    let ask = |filter: &str| json!({ "select": select(filter), "set": t.ask(&[])["set"] });
    let look = t.look(&t.boss, &ask("set:is:no")).await;
    assert_eq!((&look["count"], &look["can"]), (&json!(1), &json!(0)), "nobody wrote the hours of this one");
    let set = ask("set:is:yes");
    let look = t.look(&t.boss, &set).await;
    assert_eq!((&look["can"], &look["rows"][0]["name"]), (&json!(3), &json!("Tidewater 004")));
    // One more club has hours now, so it is no longer what was shown.
    hours(&t, &[vec![bare]]).await;
    assert_eq!(t.go(&t.boss, &set, &look["mark"]).await.status, 409);
    let look = t.look(&t.boss, &set).await;
    assert_eq!(t.go(&t.boss, &set, &look["mark"]).await.status, 202);
    assert_eq!(t.done().await, (4, 4));
}
