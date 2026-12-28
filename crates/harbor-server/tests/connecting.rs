//! From nothing to a connected system: its key, which clubs are which, and what people can do in Harbor then.
#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Browser, app, program};
use harbor::app::{App, Job};
use harbor::connectors::{PRETEND_KEY, PRETEND_LESS_KEY, add_the_pretend_one};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const THERE: &str = "/v1/feeds/harbour-cloud/app";
const CLUBS: &str = "/v1/feeds/harbour-cloud/clubs";
const CONNECT: &str = "/v1/feeds/harbour-cloud/connect";

async fn tested(pool: PgPool, key: &str) -> (App, Browser) {
    add_the_pretend_one().unwrap();
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@tidewater.example", &[("Administrator", None)]).await;
    let typed = json!({ "connector": "harbour-cloud", "settings": { "account": "tidewater", "currency": "USD", "country": "US" }, "key": key });
    assert_eq!(ada.send("PUT", THERE, None, Some(typed)).await.status, 200);
    (app, ada)
}

async fn a_club(app: &App, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), $1, 'America/Chicago', 'USD', 'US') RETURNING id",
    )
    .bind(name)
    .fetch_one(&app.pool)
    .await
    .unwrap()
}

/// Everything that was read is checked and loaded. What Harbor holds for somebody to look at first is loaded by Ada.
async fn arrive(app: &App, ada: &Browser) -> Vec<String> {
    let mut held = Vec::new();
    program(app).await.run(Job::Follow, None).await.unwrap();
    let came: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE state = 'checking' ORDER BY id").fetch_all(&app.pool).await.unwrap();
    assert!(!came.is_empty(), "nothing was read");
    for batch in came {
        program(app).await.run(Job::Check(batch), None).await.unwrap();
        let why: Vec<String> = sqlx::query_scalar("SELECT held_why FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&app.pool).await.unwrap();
        if !why.is_empty() {
            let sum = ada.get(&format!("/v1/imports/{batch}")).await.body["files_sum"].clone();
            let loads = ada.post(&format!("/v1/imports/{batch}/load"), json!({ "files_sum": sum })).await;
            assert_eq!(loads.status, 202, "{}", loads.body);
            held.extend(why);
        }
        program(app).await.run(Job::Load(batch), None).await.unwrap();
        let (state, why): (String, Option<String>) =
            sqlx::query_as("SELECT state, failure FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&app.pool).await.unwrap();
        assert_eq!((state.as_str(), why), ("done", None));
    }
    held
}

fn soon() -> Value {
    json!({ "switch_on": chrono::Utc::now().date_naive() + chrono::Days::new(60) })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_test_says_what_can_be_done_and_which_rights_are_missing(pool: PgPool) {
    let (_app, ada) = tested(pool, PRETEND_LESS_KEY).await;
    let listed = ada.get("/v1/connectors").await.body;
    let one = listed.as_array().unwrap().iter().find(|c| c["code"] == "harbour-cloud").unwrap();
    assert_eq!(one["rights"][1], json!({ "area": "classes", "names": ["Book", "Cancel bookings", "Mark attendance"] }));
    assert!(one["passes_on"].as_array().unwrap().contains(&json!("classes")));

    let there = ada.get(THERE).await;
    assert_eq!(there.status, 200, "{}", there.body);
    assert_eq!(there.body["found"]["clubs"], json!([{ "id": "S1", "name": "Tidewater North", "time_zone": "America/New_York" }]));
    assert!(there.body["found"]["took_ms"].is_u64());
    let short: Vec<&Value> = there.body["areas"].as_array().unwrap().iter().filter(|a| a["lacks"] != json!([])).collect();
    assert_eq!((short.len(), &short[0]["area"], &short[0]["lacks"]), (1, &json!("memberships"), &json!(["Freeze memberships"])));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_matched_club_is_connected_keeps_its_name_and_starts_with_everything_off(pool: PgPool) {
    let (app, ada) = tested(pool, PRETEND_LESS_KEY).await;
    let club = a_club(&app, "Tidewater, north").await;
    a_club(&app, "Somewhere Else").await;
    let shown = ada.get(CLUBS).await.body;
    assert_eq!((&shown["clubs"][0]["club_id"], &shown["clubs"][0]["because"]), (&json!(club), &json!("Same name")), "{shown}");
    let early = ada.send("POST", CONNECT, None, Some(soon())).await;
    assert_eq!(early.status, StatusCode::CONFLICT, "nobody said which club is which: {}", early.body);

    for (wrong, why) in [
        (json!([]), "missing"),
        (json!([{ "id": "S1", "club_id": club, "new": true }]), "make a new one, or leave it out"),
        (json!([{ "id": "S1", "club_id": Uuid::new_v4() }]), "not in Harbor"),
        (json!([{ "id": "S1", "new": true }, { "id": "S9", "new": true }]), "no club S9"),
    ] {
        let said = ada.send("PUT", CLUBS, Some(0), Some(json!({ "clubs": wrong }))).await;
        assert!(said.status == 422 && said.body.to_string().contains(why), "{}", said.body);
    }
    let one = json!({ "clubs": [{ "id": "S1", "club_id": club }] });
    assert_eq!(ada.send("PUT", CLUBS, Some(0), Some(one.clone())).await.status, 200);
    assert_eq!(ada.send("PUT", CLUBS, Some(0), Some(one)).await.status, 412);

    let done = ada.send("POST", CONNECT, None, Some(soon())).await;
    assert_eq!((done.status, &done.body), (StatusCode::OK, &json!({ "clubs": 1, "new": 0 })));
    assert_eq!(arrive(&app, &ada).await, Vec::<String>::new(), "their system charges the members of this club");
    let (name, zone, n): (String, String, i64) =
        sqlx::query_as("SELECT name, time_zone, (SELECT count(*) FROM platform.club) FROM platform.club WHERE id = $1")
            .bind(club)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!((name.as_str(), zone.as_str(), n), ("Tidewater, north", "America/Chicago", 2), "no second club was made, and the one here stays as it was");
    let at: i64 = sqlx::query_scalar("SELECT count(*) FROM memberships.membership WHERE club_id = $1").bind(club).fetch_one(&app.pool).await.unwrap();
    assert!(at > 0, "the memberships there came to this club");

    let front = ada.get(&format!("/v1/clubs/{club}/front")).await.body;
    let of = |f: &Value, area: &str| f["areas"].as_array().unwrap().iter().find(|a| a["area"] == area).unwrap().clone();
    assert!(["access", "classes", "people", "memberships", "payments"].iter().all(|a| of(&front, a)["state"] == "followed"), "{front}");
    assert_eq!(of(&front, "classes")["can"], "Books, cancels and marks who came.");
    assert!(front["in_the_way"].as_array().unwrap().iter().any(|w| w["key"] == "bills"), "{}", front["in_the_way"]);
    let turn_on = async |version: i64, areas: Value| {
        ada.send("PUT", &format!("/v1/clubs/{club}/front"), Some(version), Some(json!({ "areas": areas, "doors": front["doors"] }))).await
    };
    let short = turn_on(0, json!(["memberships"])).await;
    assert!(short.status == 422 && short.body.to_string().contains("Freeze memberships"), "{}", short.body);
    let on = turn_on(0, json!(["classes"])).await;
    assert_eq!(on.status, 200, "{}", on.body);
    assert_eq!((&of(&on.body, "classes")["state"], &of(&on.body, "classes")["differ"]), (&json!("connected"), &json!(0)));

    // Pressed again, there is nothing left to connect.
    program(&app).await.run(Job::Follow, None).await.unwrap();
    let again = ada.send("POST", CONNECT, None, Some(soon())).await;
    assert_eq!((again.status, &again.body["clubs"]), (StatusCode::OK, &json!(0)), "{}", again.body);
    let moves: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.move").fetch_one(&app.pool).await.unwrap();
    assert_eq!(moves, 1);
    let shown = ada.get(CLUBS).await.body;
    let other = ada.send("PUT", CLUBS, shown["version"].as_i64(), Some(json!({ "clubs": [{ "id": "S1", "new": true }] }))).await;
    assert!(other.status == 422 && other.body.to_string().contains("connected already"), "{}", other.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_club_is_made_and_one_that_is_left_out_never_comes(pool: PgPool) {
    let (app, ada) = tested(pool, PRETEND_KEY).await;
    ada.get(THERE).await;
    // The test found one more.
    sqlx::query("UPDATE platform.app_connection SET found = jsonb_set(found, '{clubs,1}', '{\"id\": \"S2\", \"name\": \"Head office\", \"time_zone\": \"America/New_York\"}')")
        .execute(&app.pool)
        .await
        .unwrap();
    let shown = ada.get(CLUBS).await.body;
    assert_eq!(shown["clubs"][0]["new"], json!(true), "Harbor has no club yet: {shown}");
    let choices = json!({ "clubs": [{ "id": "S1", "new": true }, { "id": "S2", "left_out": true }] });
    assert_eq!(ada.send("PUT", CLUBS, Some(0), Some(choices)).await.status, 200);
    let done = ada.send("POST", CONNECT, None, Some(soon())).await;
    assert_eq!((done.status, &done.body), (StatusCode::OK, &json!({ "clubs": 1, "new": 1 })));
    let held = arrive(&app, &ada).await;
    assert!(held.len() == 1 && held[0].contains("Nobody has said yet who charges the members at Tidewater North"), "{held:?}");
    let clubs: Vec<(String, bool)> =
        sqlx::query_as("SELECT c.name, EXISTS (SELECT 1 FROM platform.move m WHERE m.club_id = c.id AND m.state = 'preparing') FROM platform.club c")
            .fetch_all(&app.pool)
            .await
            .unwrap();
    assert_eq!(clubs, [("Tidewater North".to_string(), true)]);
    let chosen: Value = sqlx::query_scalar("SELECT chosen FROM platform.import_batch LIMIT 1").fetch_one(&app.pool).await.unwrap();
    assert_eq!(chosen["clubs"], json!(["S1"]));

    // A month after it was stopped the connection goes, with what was saved about its clubs. The club and its data stay.
    sqlx::query("UPDATE platform.feed SET stopped_at = now() - interval '31 days'").execute(&app.pool).await.unwrap();
    program(&app).await.run(Job::Follow, None).await.unwrap();
    let left: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM platform.app_connection), (SELECT count(*) FROM platform.connected_match), (SELECT count(*) FROM platform.club)",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(left, (0, 0, 1));
}

/// Kiritimati is 25 hours ahead of Pago Pago, so at any hour one of the two has another day than the database.
async fn a_club_switches_from_its_own_tomorrow_on(pool: PgPool, new: bool) {
    let (app, ada) = tested(pool, PRETEND_KEY).await;
    ada.get(THERE).await;
    let club = if new { None } else { Some(a_club(&app, "Tidewater North").await) };
    let choice = json!({ "clubs": [{ "id": "S1", "club_id": club, "new": new }] });
    assert_eq!(ada.send("PUT", CLUBS, Some(0), Some(choice)).await.status, 200);
    for (zone, days, status) in [("Pacific/Kiritimati", 0, 422), ("Pacific/Pago_Pago", 0, 422), ("Pacific/Pago_Pago", 1, 200)] {
        let day: chrono::NaiveDate = if new {
            sqlx::query("UPDATE platform.app_connection SET found = jsonb_set(found, '{clubs,0,time_zone}', to_jsonb($1::text))")
                .bind(zone)
                .execute(&app.pool)
                .await
                .unwrap();
            // A server has the rules of every zone. This database asks for them one by one.
            sqlx::query("SELECT platform.zone_named($1)").bind(zone).execute(&app.pool).await.unwrap();
            sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date").bind(zone).fetch_one(&app.pool).await.unwrap()
        } else {
            sqlx::query("UPDATE platform.club SET time_zone = $1").bind(zone).execute(&app.pool).await.unwrap();
            sqlx::query_scalar("SELECT platform.today($1)").bind(club).fetch_one(&app.pool).await.unwrap()
        };
        let said = ada.send("POST", CONNECT, None, Some(json!({ "switch_on": day + chrono::Days::new(days) }))).await;
        assert_eq!(said.status, status, "{zone}, {days} days from its today: {}", said.body);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_matched_club_switches_after_its_own_day(pool: PgPool) {
    a_club_switches_from_its_own_tomorrow_on(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_club_switches_after_the_day_it_has_there(pool: PgPool) {
    a_club_switches_from_its_own_tomorrow_on(pool, true).await;
}
