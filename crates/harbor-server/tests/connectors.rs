//! An app is read over the web by itself, as a trial first and then again and again.
#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Browser, app};
use harbor::app::{App, Job};
use harbor::connectors::{PRETEND_KEY, add_the_pretend_one};
use harbor::files::Files;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const THERE: &str = "/v1/feeds/tidewater-old/app";

fn typed(key: &str) -> Value {
    json!({ "connector": "harbour-cloud", "settings": { "account": "tidewater", "currency": "USD", "country": "US" }, "key": key })
}

async fn place(pool: PgPool) -> (App, Browser) {
    add_the_pretend_one().unwrap();
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@tidewater.example", &[("Administrator", None)]).await;
    (app, ada)
}

async fn count(app: &App, what: &'static str) -> i64 {
    sqlx::query_scalar(what).fetch_one(&app.pool).await.unwrap()
}

/// Everything Harbor keeps, in the database and in its files, without what only the reader opens.
async fn kept(app: &App) -> String {
    let mut all: String = sqlx::query_scalar(
        "SELECT concat_ws(' ', (SELECT string_agg(c::text, ' ') FROM platform.app_connection c), (SELECT string_agg(e::text, ' ') FROM platform.audit_log e),
           (SELECT string_agg(e::text, ' ') FROM platform.outbox_event e))",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let Files::Folder(folder) = &app.files else { panic!("the test keeps files in a folder") };
    let mut folders = vec![folder.clone()];
    while let Some(at) = folders.pop() {
        for entry in std::fs::read_dir(at).into_iter().flatten().flatten() {
            match entry.path() {
                p if p.ends_with("secrets") => {}
                p if p.is_dir() => folders.push(p),
                p => all += &String::from_utf8_lossy(&std::fs::read(p).unwrap()),
            }
        }
    }
    all
}

#[sqlx::test]
async fn a_trial_keeps_nothing_and_then_harbor_follows_the_app(pool: PgPool) {
    let (app, ada) = place(pool).await;
    let listed = ada.get("/v1/connectors").await.body;
    let one = listed.as_array().unwrap().iter().find(|c| c["code"] == "harbour-cloud").unwrap();
    assert_eq!((&one["by"], &one["acts"], &one["tried"]), (&json!("api"), &json!(false), &Value::Null));

    let saved = ada.send("PUT", THERE, None, Some(typed(PRETEND_KEY))).await;
    assert_eq!((saved.status, &saved.body["doing"]), (StatusCode::OK, &json!("trying")), "{}", saved.body);
    assert!(!saved.body.to_string().contains(PRETEND_KEY));
    let there = ada.get("/v1/connected-apps").await.body[0].clone();
    assert_eq!((&there["doing"], &there["problem"], &there["keeps"]), (&json!("quiet"), &Value::Null, &json!(false)), "{there}");
    let people = there["found"]["files"].as_array().unwrap().iter().find(|f| f["file"] == "people").unwrap()["rows"].as_i64().unwrap();
    assert!(people > 0);
    let why = json!([
        "Memberships, A-3: The app does not say until which day this is paid.",
        "People on memberships, A-3-holder: It needs A-3 from memberships, which would not come."
    ]);
    assert_eq!(there["found"]["problems"], why);
    app.run(Job::Follow, None).await.unwrap();
    assert_eq!(count(&app, "SELECT count(*) FROM platform.import_batch").await + count(&app, "SELECT count(*) FROM people.person").await, 0);
    assert!(!kept(&app).await.contains(PRETEND_KEY));

    assert_eq!(ada.post(THERE, json!({ "do": "keep" })).await.status, 200);
    app.run(Job::Follow, None).await.unwrap();
    let came: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.import_batch").fetch_all(&app.pool).await.unwrap();
    assert_eq!(came.len(), 1);
    app.run(Job::Check(came[0]), None).await.unwrap();
    app.run(Job::Load(came[0]), None).await.unwrap();
    assert_eq!(count(&app, "SELECT count(*) FROM people.person").await, 0, "nobody has said yet who charges there, so somebody looks at it first");
    let sum = ada.get(&format!("/v1/imports/{}", came[0])).await.body["files_sum"].clone();
    assert_eq!(ada.post(&format!("/v1/imports/{}/load", came[0]), json!({ "files_sum": sum })).await.status, 202);
    app.run(Job::Load(came[0]), None).await.unwrap();
    assert_eq!(count(&app, "SELECT count(*) FROM people.person").await, people);
    app.run(Job::Follow, None).await.unwrap();
    assert_eq!(count(&app, "SELECT count(*) FROM platform.import_batch").await, 1, "not again before it is time");
    assert!(!kept(&app).await.contains(PRETEND_KEY));

    assert_eq!(ada.send("DELETE", THERE, None, None).await.status, 200);
    assert_eq!(ada.get("/v1/connected-apps").await.body, json!([]));
    assert_eq!(count(&app, "SELECT count(*) FROM people.person").await, people, "what was brought stays");
}

#[sqlx::test]
async fn a_long_read_goes_on_until_somebody_stops_it(pool: PgPool) {
    let (app, ada) = place(pool).await;
    assert_eq!(ada.send("PUT", THERE, None, Some(typed(PRETEND_KEY))).await.status, 200);
    ada.get("/v1/connected-apps").await;
    assert_eq!(ada.post(THERE, json!({ "do": "read" })).await.status, 409, "nobody said that Harbor should follow it");
    let id: Uuid = sqlx::query_scalar("SELECT id FROM platform.app_connection").fetch_one(&app.pool).await.unwrap();
    let part = format!("reading/partial/{id}.json");
    for (keeps, came) in [(false, 0), (true, 1)] {
        // The time was over before the read was.
        let asked = Uuid::now_v7();
        sqlx::query("UPDATE platform.app_connection SET asked = $1, asked_at = now(), trial = false, keeps = $2")
            .bind(asked)
            .bind(keeps)
            .execute(&app.pool)
            .await
            .unwrap();
        app.files
            .put(&format!("reading/answers/{asked}.json"), json!({ "trouble": null, "found": null, "proposed": null, "more": true }).to_string().into_bytes())
            .await
            .unwrap();
        app.files.put(&part, br#"{"place":"another"}"#.to_vec()).await.unwrap();
        if !keeps {
            assert_eq!(ada.get("/v1/connected-apps").await.body[0]["doing"], "quiet");
            assert!(app.files.get(&part).await.unwrap().is_none(), "nothing of a stopped read stays");
        } else {
            app.files.remove(&part).await.unwrap();
            app.run(Job::Follow, None).await.unwrap();
        }
        app.run(Job::Follow, None).await.unwrap();
        assert_eq!(count(&app, "SELECT count(*) FROM platform.import_batch").await, came);
    }
}

#[sqlx::test]
async fn a_wrong_key_is_said_and_never_kept(pool: PgPool) {
    let (app, ada) = place(pool).await;
    assert_eq!(ada.send("PUT", THERE, None, Some(typed("wrong-green-boat"))).await.status, 200);
    let there = ada.get("/v1/connected-apps").await.body[0].clone();
    assert!(there["problem"].is_string() && there["found"].is_null(), "{there}");
    assert!(!kept(&app).await.contains("wrong-green-boat"));
    ada.post(THERE, json!({ "do": "try" })).await;
    let there = ada.get("/v1/connected-apps").await.body[0].clone();
    assert!(there["problem"].as_str().unwrap().contains("Type it again"), "{there}");
}

#[sqlx::test]
async fn another_place_needs_the_key_again_and_one_source_has_one_way_in(pool: PgPool) {
    let (app, ada) = place(pool).await;
    assert_eq!(ada.send("PUT", THERE, None, Some(typed(PRETEND_KEY))).await.status, 200);
    ada.get("/v1/connected-apps").await;
    let mut other = typed("");
    other["settings"]["account"] = json!("somewhere-else");
    let said = ada.send("PUT", THERE, Some(1), Some(other.clone())).await;
    assert_eq!((said.status, said.body.to_string().contains("another place")), (StatusCode::UNPROCESSABLE_ENTITY, true), "{}", said.body);
    other["settings"]["account"] = json!("evil.example/");
    other["key"] = json!(PRETEND_KEY);
    assert_eq!(ada.send("PUT", THERE, Some(1), Some(other)).await.status, 422);
    assert_eq!(ada.send("PUT", THERE, Some(9), Some(typed(PRETEND_KEY))).await.status, 412);

    let database = json!({ "engine": "postgres", "host": "db.example.com", "port": 5432, "database": "x", "user": "x", "password": "x", "time_zone": "America/New_York",
        "recipe": "" });
    let said = ada.send("PUT", "/v1/feeds/tidewater-old/connection", None, Some(database)).await;
    assert!(said.status == 409 || said.status == 422, "{}", said.body);
    assert_eq!(count(&app, "SELECT count(*) FROM platform.connection").await, 0);
    let boss = Browser::staff(&app, "rosa@tidewater.example", &[("Front desk", None)]).await;
    assert_eq!(boss.send("PUT", THERE, Some(1), Some(typed(PRETEND_KEY))).await.status, 403);
}

#[sqlx::test]
async fn files_with_bank_accounts_are_thrown_away(pool: PgPool) {
    let (app, _) = place(pool).await;
    let csv = "id,first name,last name,Account Number,ACH Type\n1,Ada,Moss,000123456789,checking\n";
    let folder = common::folder(&[("members", csv)]).into_iter().filter(|(n, _)| n == "members.csv").collect();
    harbor::imports::run_folder(&app, &folder, "members", false, &common::actor()).await.ok();
    let failure: String = sqlx::query_scalar("SELECT failure FROM platform.import_batch WHERE state = 'failed'").fetch_one(&app.pool).await.unwrap();
    assert!(failure.contains("\"Account Number\" in members.csv"), "{failure}");
    assert!(!kept(&app).await.contains("000123456789"));
}
