//! Setting Harbor up: every step not done, done and broken, worked out from what is true.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::world;
use chrono::{TimeDelta, Utc};
use common::{Browser, Client, app, program, with_key};
use harbor::app::{App, Work};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Harbor as it runs on AWS, where only a function outside the network sees the install.
fn on_aws(pool: PgPool) -> App {
    App { work: Work::Queue, ..app(pool) }
}

async fn administrator(app: &App, name: &str) -> Client {
    let it = Browser::staff(app, &format!("{}@example.com", name.to_lowercase()), &[("Administrator", None)]).await;
    Client::new(app).with("cookie", &format!("harbor={}", it.token())).with("x-harbor-request", "1")
}

async fn setup(who: &Client) -> Value {
    let r = who.get("/v1/setup").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

async fn step(who: &Client, code: &str) -> Value {
    let all = setup(who).await;
    all["steps"].as_array().unwrap().iter().find(|s| s["code"] == code).unwrap_or_else(|| panic!("no step {code} in {all}")).clone()
}

/// The state of a step, and words that what it says has to hold.
async fn is(who: &Client, code: &str, state: &str, words: &str) {
    let s = step(who, code).await;
    assert_eq!(s["state"], state, "{s}");
    assert!(s["found"].as_str().unwrap().contains(words), "{s} does not say {words}");
    // Whatever is not done says how to go on.
    assert_eq!(s["mend"].is_null(), state == "done", "{s}");
    assert!(!s["who"].as_str().unwrap().is_empty());
}

fn codes(all: &Value) -> Vec<&str> {
    all["steps"].as_array().unwrap().iter().map(|s| s["code"].as_str().unwrap()).collect()
}

/// What the updater function leaves behind.
async fn found(app: &App, minutes_ago: i64, more: Value) {
    let mut all = json!({
        "checked_at": Utc::now() - TimeDelta::minutes(minutes_ago),
        "address": { "host": "harbor.example.com", "answers": true, "certificate_until": Utc::now() + TimeDelta::days(200), "problem": null },
        "alarms": { "confirmed": 1, "waiting": 0, "problem": null },
        "backups": { "oldest": Utc::now() - TimeDelta::days(9), "newest": Utc::now() - TimeDelta::minutes(5), "days": 14, "problem": null },
    });
    for (part, value) in more.as_object().unwrap() {
        all[part] = value.clone();
    }
    app.files.put("updates/install.json", serde_json::to_vec(&all).unwrap()).await.unwrap();
}

async fn at(who: &Client, version: &Value, path: &str, body: Value) -> common::Reply {
    let who = Client { app: who.app.clone(), headers: who.headers.clone() }.with("if-match", &format!("\"{version}\""));
    who.send("POST", path, Some(body)).await
}

/// Written by one person and approved by another.
async fn approved(ada: &Client, ben: &Client, kind: &str, values: Value) -> String {
    let made = ada.send("POST", "/v1/content", Some(json!({ "kind": kind, "values": values }))).await;
    assert!(made.status.is_success(), "{}", made.body);
    let id = made.body["id"].as_str().unwrap().to_string();
    // What needs no second person refuses the answer, and is published without one.
    at(ben, &draft(ada, &id).await, &format!("/v1/content/{id}/answer"), json!({ "approved": true })).await;
    id
}

async fn draft(ada: &Client, id: &str) -> Value {
    ada.get(&format!("/v1/content/{id}")).await.body["draft"]["version"].clone()
}

async fn publish(ada: &Client, ben: &Client, kind: &str, values: Value) {
    let id = approved(ada, ben, kind, values).await;
    let r = at(ada, &draft(ada, &id).await, &format!("/v1/content/{id}/publish"), json!({ "starts_on": null })).await;
    assert!(r.status.is_success(), "{}", r.body);
}

async fn add_club(ada: &Client, name: &str, currency: &str) -> Uuid {
    let r = ada.send("POST", "/v1/clubs", Some(json!({ "name": name, "time_zone": "Europe/Amsterdam", "currency": currency, "country": "NL" }))).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.body["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_address_the_alarms_and_the_backups_are_what_was_found(pool: PgPool) {
    let app = on_aws(pool);
    let ada = administrator(&app, "Ada").await;
    for code in ["address", "alarms", "backups"] {
        is(&ada, code, "unknown", "has not looked").await;
    }

    found(&app, 1, json!({})).await;
    is(&ada, "address", "done", "harbor.example.com").await;
    is(&ada, "alarms", "done", "one address").await;
    is(&ada, "backups", "done", "14 days").await;

    let wrong = |problem: &str| json!({ "address": { "host": "harbor.example.com", "answers": false, "certificate_until": null, "problem": problem } });
    // The record stands there to copy, and the help opens by itself after an hour.
    for (minutes, late) in [(5, false), (90, true)] {
        let mut unknown = wrong("[Errno -2] Name or service not known");
        unknown["address"]["target"] = json!("d1.cloudfront.net");
        unknown["address"]["since"] = json!(Utc::now() - TimeDelta::minutes(minutes));
        found(&app, 1, unknown).await;
        is(&ada, "address", "todo", "harbor.example.com does not point").await;
        let now = step(&ada, "address").await;
        assert_eq!(now["late"], late);
        assert_eq!(now["copy"], json!([{ "name": "Name", "value": "harbor.example.com" }, { "name": "Value", "value": "d1.cloudfront.net" }]));
    }
    // Where AWS keeps the domain there is nothing to copy.
    found(&app, 1, wrong("[Errno -2] Name or service not known")).await;
    is(&ada, "address", "waiting", "does not point").await;
    assert_eq!(step(&ada, "address").await["copy"], json!([]));
    for (problem, words) in [
        ("[SSL: CERTIFICATE_VERIFY_FAILED] Hostname mismatch, certificate is not valid for 'harbor.example.com'", "certificate for another name"),
        ("It answered with 403, and not as Harbor does.", "It answered with 403"),
    ] {
        found(&app, 1, wrong(problem)).await;
        is(&ada, "address", "wrong", words).await;
        // One that is broken hides nothing else.
        is(&ada, "backups", "done", "").await;
    }
    let soon = Utc::now() + TimeDelta::days(5);
    found(&app, 1, json!({ "address": { "host": "harbor.example.com", "answers": true, "certificate_until": soon } })).await;
    is(&ada, "address", "wrong", "runs out").await;

    for (alarms, state, words) in [
        (json!({ "confirmed": 0, "waiting": 1, "problem": null }), "waiting", "AWS waits for somebody to confirm"),
        (json!({ "confirmed": 0, "waiting": 0, "problem": null, "topic": "harbor-alerts" }), "wrong", "No email address"),
        // Not being allowed to ask is not the same as nobody.
        (json!({ "problem": "AccessDenied" }), "unknown", "could not ask"),
    ] {
        found(&app, 1, json!({ "alarms": alarms })).await;
        is(&ada, "alarms", state, words).await;
        assert_eq!(step(&ada, "alarms").await["copy"].as_array().unwrap().len(), usize::from(state == "wrong"));
    }
    for (backups, state, words) in [
        (json!({ "newest": null, "days": 14, "problem": null }), "waiting", "not reported a backup yet"),
        (json!({ "newest": Utc::now() - TimeDelta::days(3), "days": 14, "problem": null }), "wrong", "The newest backup is from"),
        (json!({ "problem": "AccessDenied" }), "unknown", "could not ask"),
    ] {
        found(&app, 1, json!({ "backups": backups })).await;
        is(&ada, "backups", state, words).await;
    }

    // Good news from yesterday is no news.
    found(&app, 60 * 24, json!({})).await;
    is(&ada, "address", "unknown", "has not looked").await;
    app.files.put("updates/install.json", b"not json".to_vec()).await.unwrap();
    is(&ada, "alarms", "unknown", "has not looked").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_look_is_asked_of_the_updater(pool: PgPool) {
    let app = on_aws(pool);
    let ada = administrator(&app, "Ada").await;
    assert_eq!(setup(&ada).await["can_look"], true);
    for _ in 0..2 {
        assert_eq!(ada.send("POST", "/v1/setup/look", None).await.status, StatusCode::ACCEPTED);
    }
    assert_eq!(app.files.list("updates/requests/").await.unwrap().len(), 1, "pressing twice asks once");
    let asked: Value = serde_json::from_slice(&app.files.get("updates/requests/look.json").await.unwrap().unwrap()).unwrap();
    // One that was asked for by somebody else counts for everybody, until a minute has passed.
    app.files.remove("updates/requests/look.json").await.unwrap();
    let ben = administrator(&app, "Ben").await;
    ben.send("POST", "/v1/setup/look", None).await;
    assert!(app.files.list("updates/requests/").await.unwrap().is_empty());
    sqlx::query("UPDATE platform.setup_now SET asked_at = now() - interval '1 minute'").execute(&app.pool).await.unwrap();
    ben.send("POST", "/v1/setup/look", None).await;
    assert_eq!(app.files.list("updates/requests/").await.unwrap().len(), 1);
    // The updater starts nothing for a request that says this and no version.
    assert_eq!(asked, json!({ "look": true }));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn outside_aws_there_is_nothing_to_look_at_from_outside(pool: PgPool) {
    let app = app(pool);
    let ada = administrator(&app, "Ada").await;
    let all = setup(&ada).await;
    assert_eq!(
        codes(&all),
        ["administrator", "sign_in", "club", "plans", "data", "payments", "test_payment", "billing", "doors", "pay_ways", "papers", "messages"]
    );
    assert_eq!((&all["can_look"], &all["checked_at"], &all["next"]), (&json!(false), &Value::Null, &json!("administrator")));
    assert_eq!(ada.send("POST", "/v1/setup/look", None).await.status, StatusCode::CONFLICT);
    assert_eq!(ada.send("PUT", "/v1/setup/steps/address", Some(json!({ "later": true }))).await.status, StatusCode::NOT_FOUND);
    let key = with_key(&app, harbor::auth::PERMISSIONS).await;
    assert_eq!(key.get("/v1/setup").await.status, StatusCode::FORBIDDEN);
    // Whoever may not do it hears that, and nothing about how the request is written.
    assert_eq!(key.send("PUT", "/v1/setup/steps/club", Some(json!({ "later": "soon" }))).await.status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_administrator_counts_once_they_were_in(pool: PgPool) {
    let app = app(pool.clone());
    let ada = administrator(&app, "Ada").await;
    is(&ada, "administrator", "todo", "You are the only").await;
    // Somebody who runs one club cannot let anybody back in.
    Browser::staff(&app, "cleo@example.com", &[("Club manager", None)]).await;
    is(&ada, "administrator", "todo", "You are the only").await;
    administrator(&app, "Ben").await;
    is(&ada, "administrator", "done", "ada and ben have signed in").await;

    sqlx::query("UPDATE platform.staff_user SET last_sign_in_at = NULL WHERE email = 'ben@example.com'").execute(&pool).await.unwrap();
    is(&ada, "administrator", "waiting", "ben has not signed in").await;
    assert_eq!(step(&ada, "administrator").await["late"], false);
    sqlx::query("UPDATE platform.staff_user SET created_at = now() - interval '2 days' WHERE email = 'ben@example.com'").execute(&pool).await.unwrap();
    assert_eq!(step(&ada, "administrator").await["late"], true);
    sqlx::query("UPDATE platform.staff_user SET problem = 'The email was refused.' WHERE email = 'ben@example.com'").execute(&pool).await.unwrap();
    is(&ada, "administrator", "wrong", "The email was refused.").await;
    sqlx::query("UPDATE platform.staff_user SET disabled_at = now() WHERE email = 'ben@example.com'").execute(&pool).await.unwrap();
    is(&ada, "administrator", "todo", "You are the only").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_sign_in_is_done_when_a_provider_is_on(pool: PgPool) {
    let app = app(pool.clone());
    let ada = administrator(&app, "Ada").await;
    is(&ada, "sign_in", "todo", "password").await;
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains) VALUES ($1, 'okta', 'Okta', 'https://id.example.com', 'x', 'https://harbor.example.com', '{example.com}')",
    )
    .bind(Uuid::now_v7())
    .execute(&pool)
    .await
    .unwrap();
    for (change, state, words) in [
        ("checked_at = now()", "waiting", "Nobody has tried Okta"),
        ("tried_at = now()", "todo", "not on yet"),
        ("on_at = now()", "done", "Okta"),
        ("problem = 'The secret has run out.'", "wrong", "The secret has run out."),
        ("on_at = NULL, removed_at = now()", "todo", "password"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE platform.sign_in_provider SET {change}"))).execute(&pool).await.unwrap();
        is(&ada, "sign_in", state, words).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_guide_says_who_can_come_in_when_staff_need_the_directory(pool: PgPool) {
    let app = app(pool.clone());
    let ada = administrator(&app, "Ada").await;
    let okta = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains, checked_at, tried_at, on_at)
         VALUES ($1, 'okta', 'Okta', 'https://id.example.com', 'x', 'https://harbor.example.com', '{example.com}', now(), now(), now())",
    )
    .bind(okta)
    .execute(&pool)
    .await
    .unwrap();
    is(&ada, "sign_in", "done", "Staff can sign in with Okta.").await;
    sqlx::query("UPDATE platform.sign_in_provider SET problem = 'The secret has run out.'").execute(&pool).await.unwrap();
    assert_eq!(step(&ada, "sign_in").await["mend"], "Correct it under Sign in. Whoever has a password can still sign in with it.");

    // Whoever is invited to the directory gets no email, so the guide does not send anybody to look for one.
    administrator(&app, "Ben").await;
    sqlx::query("UPDATE platform.staff_user SET last_sign_in_at = NULL, invited_to = $1 WHERE email = 'ben@example.com'")
        .bind(okta.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let ben = step(&ada, "administrator").await;
    assert_eq!(ben["state"], "waiting", "{ben}");
    assert!(ben["mend"].as_str().unwrap().contains("sign in with Okta. No email goes out"), "{ben}");

    // Somebody who signs in with the directory, now that it is asked of everybody.
    sqlx::query(
        "WITH way AS (INSERT INTO platform.staff_identity (id, staff_user_id, provider_id, issuer, subject, email) SELECT gen_random_uuid(), id, $1, 'https://id.example.com', 'ada', email FROM platform.staff_user WHERE email = 'ada@example.com' RETURNING id)
         UPDATE platform.staff_session SET identity_id = way.id FROM way WHERE staff_user_id = (SELECT id FROM platform.staff_user WHERE email = 'ada@example.com')",
    )
    .bind(okta)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE platform.sign_in_setting SET directory_only = true, emergency_id = (SELECT id FROM platform.staff_user WHERE email = 'ada@example.com')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let broken = step(&ada, "sign_in").await;
    assert_eq!(broken["state"], "wrong", "{broken}");
    assert_eq!(broken["mend"], "Correct it under Sign in. Staff may be locked out until it works. ada can come in without it and repair it.");
    sqlx::query("UPDATE platform.sign_in_provider SET problem = NULL").execute(&pool).await.unwrap();
    is(&ada, "sign_in", "done", "Staff sign in with Okta only. ada can come in without it if it does not work.").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_has_hours_and_a_plan_with_a_price(pool: PgPool) {
    let app = app(pool.clone());
    let (ada, ben) = (administrator(&app, "Ada").await, administrator(&app, "Ben").await);
    is(&ada, "club", "todo", "no club yet").await;
    is(&ada, "plans", "todo", "no plan yet").await;

    let north = add_club(&ada, "Tidewater North", "EUR").await;
    is(&ada, "club", "todo", "Tidewater North").await;
    assert_eq!(step(&ada, "club").await["part"], "hours");
    let hours = json!([{ "days": ["mon", "tue"], "opens": "06:00", "closes": "22:00" }]);
    publish(&ada, &ben, "club_details", json!({ "name": "Tidewater North", "clubs": [north], "hours": hours })).await;
    is(&ada, "club", "done", "Tidewater North").await;

    let written = ada
        .send("POST", "/v1/content", Some(json!({ "kind": "plan", "values": { "name": "Off Peak", "billing_cadence": "monthly", "people_covered": 1 } })))
        .await;
    assert!(written.status.is_success(), "{}", written.body);
    is(&ada, "plans", "waiting", "not published").await;
    sqlx::query("DELETE FROM catalog.draft").execute(&pool).await.unwrap();
    is(&ada, "plans", "todo", "no plan yet").await;

    // A plan goes out together with its price.
    let plan = approved(&ada, &ben, "plan", json!({ "name": "All Clubs", "billing_cadence": "monthly", "people_covered": 1 })).await;
    let price = |currency: &str| json!({ "product": plan, "amount": { "amount_minor": 8_900, "currency": currency } });
    let euros = approved(&ada, &ben, "price", price("EUR")).await;
    is(&ada, "plans", "waiting", "not published").await;
    let release = ada.send("POST", "/v1/content/releases", Some(json!({ "name": "Opening", "add": [plan, euros] }))).await.body;
    let out = at(&ada, &release["version"], &format!("/v1/content/releases/{}/publish", release["id"].as_str().unwrap()), json!(null)).await;
    assert!(out.status.is_success(), "{}", out.body);
    is(&ada, "plans", "done", "One plan").await;

    // A second club has a currency and hours of its own.
    let south = add_club(&ada, "Tidewater South", "USD").await;
    is(&ada, "club", "todo", "Tidewater South").await;
    is(&ada, "plans", "wrong", "No plan has a price at Tidewater South").await;
    let mut dollars = price("USD");
    dollars["clubs"] = json!([south]);
    publish(&ada, &ben, "price", dollars).await;
    is(&ada, "plans", "done", "One plan").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn data_is_here_when_an_import_is_done(pool: PgPool) {
    let app = app(pool.clone());
    let ada = administrator(&app, "Ada").await;
    is(&ada, "data", "todo", "Nothing was brought").await;
    let batch = "INSERT INTO platform.import_batch (id, name, state, failure, started_by) VALUES ($1, $2, $3, $4, '{}')";
    for (name, state, failure, now, words) in [
        ("First try", "ready", None, "waiting", "First try is not saved yet"),
        ("Second try", "failed", Some("people.csv has no id."), "wrong", "people.csv has no id."),
        ("Third try", "done", None, "done", "Your data is here"),
    ] {
        sqlx::query(batch).bind(Uuid::now_v7()).bind(name).bind(state).bind(failure).execute(&pool).await.unwrap();
        is(&ada, "data", now, words).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_through_the_provider_is_the_proof(pool: PgPool) {
    let app = app(pool);
    let ada = administrator(&app, "Ada").await;
    is(&ada, "payments", "todo", "Add a club first").await;
    let w = world(app.clone(), &["good", "stolen"]).await;
    is(&ada, "payments", "done", "no real money").await;
    // The demo provider proves nothing on an install that is meant for members.
    let aws = Client { app: App { work: Work::Queue, ..app.clone() }, headers: ada.headers.clone() };
    is(&aws, "payments", "todo", "Only the demo provider").await;

    is(&ada, "test_payment", "todo", "No payment").await;
    let owed = |n: usize| json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": 1_000 }] });
    let pay = |n: usize| json!({ "account_id": w.accounts[n], "amount_minor": 1_000, "how": "stored" });
    w.done("POST", "/v1/invoices", owed(1)).await;
    w.ask("POST", "/v1/payments", pay(1)).await;
    is(&ada, "test_payment", "wrong", "reported stolen").await;
    w.done("POST", "/v1/invoices", owed(0)).await;
    w.done("POST", "/v1/payments", pay(0)).await;
    is(&ada, "test_payment", "done", "It was not real money").await;
    // What the old system took says nothing about this provider.
    sqlx::query("UPDATE billing.payment SET cause = 'history' WHERE state = 'paid'").execute(&w.pool).await.unwrap();
    is(&ada, "test_payment", "wrong", "reported stolen").await;

    // One the provider refuses is charged by nobody until a person says that it works again.
    sqlx::query("INSERT INTO billing.provider_refusal (id, provider_account_id, said) SELECT gen_random_uuid(), id, 'Invalid key' FROM billing.provider_account WHERE state = 'on'")
        .execute(&w.pool)
        .await
        .unwrap();
    is(&ada, "payments", "wrong", "Nothing is charged there").await;
    sqlx::query("UPDATE billing.provider_refusal SET ended_at = now(), ended_by = '{}'").execute(&w.pool).await.unwrap();
    is(&ada, "payments", "done", "no real money").await;

    // A second club without a provider, then one whose keys are refused.
    add_club(&ada, "Tidewater South", "EUR").await;
    is(&ada, "payments", "todo", "Tidewater South").await;
    sqlx::query("UPDATE billing.provider_ask SET answer = 'refused'").execute(&w.pool).await.unwrap();
    is(&ada, "payments", "wrong", "did not take the last question").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_step_that_is_left_goes_from_the_first_page_and_two_of_them_do_not(pool: PgPool) {
    let app = on_aws(pool.clone());
    found(&app, 1, json!({ "alarms": { "confirmed": 0, "waiting": 1, "problem": null } })).await;
    let ada = administrator(&app, "Ada").await;
    let leave = async |code: &str, later: bool| {
        let r = ada.send("PUT", &format!("/v1/setup/steps/{code}"), Some(json!({ "later": later }))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.body
    };
    let today = |all: &Value| {
        all["steps"].as_array().unwrap().iter().filter(|s| s["on_today"] == true).map(|s| s["code"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let first = setup(&ada).await;
    assert_eq!(
        codes(&first),
        [
            "address",
            "alarms",
            "backups",
            "administrator",
            "sign_in",
            "club",
            "plans",
            "data",
            "payments",
            "test_payment",
            "billing",
            "doors",
            "pay_ways",
            "papers",
            "messages"
        ]
    );
    assert_eq!(first["next"], "alarms", "the address is right, so it comes after it");

    leave("alarms", true).await;
    let now = leave("administrator", true).await;
    assert_eq!(now["next"], "sign_in");
    let left = step(&ada, "administrator").await;
    assert_eq!((&left["later"]["by"], &left["on_today"]), (&json!("ada"), &json!(true)));
    for code in ["sign_in", "club", "plans", "data", "payments", "billing", "doors", "pay_ways", "papers", "messages"] {
        leave(code, true).await;
    }
    let now = leave("test_payment", true).await;
    assert_eq!((&now["next"], today(&now)), (&Value::Null, vec!["alarms".to_string(), "administrator".into()]));

    // Taken up again, it is the next one.
    assert_eq!(leave("data", false).await["next"], "data");
    // Twice the same is written down once.
    leave("data", false).await;
    let said: Vec<String> =
        sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE after ->> 'step' = 'data' ORDER BY occurred_at, id").fetch_all(&pool).await.unwrap();
    assert_eq!(said, ["setup.left", "setup.taken_up"]);

    // What is true counts for more than what was left.
    found(&app, 1, json!({})).await;
    let alarms = step(&ada, "alarms").await;
    assert_eq!((&alarms["state"], &alarms["later"], &alarms["on_today"]), (&json!("done"), &Value::Null, &json!(false)));
    assert_eq!(ada.send("PUT", "/v1/setup/steps/nothing", Some(json!({ "later": true }))).await.status, StatusCode::NOT_FOUND);
    assert_eq!(ada.send("PUT", "/v1/setup/steps/password", Some(json!({ "later": true }))).await.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn how_many_steps_are_left_comes_with_who_is_signed_in(pool: PgPool) {
    let app = on_aws(pool.clone());
    let ada = administrator(&app, "Ada").await;
    let cleo = Browser::staff(&app, "cleo@example.com", &[("Club manager", None)]).await;
    let desk = Client::new(&app).with("cookie", &format!("harbor={}", cleo.token())).with("x-harbor-request", "1");
    let said = async |who: &Client| who.get("/v1/session").await.body["setup"].clone();
    // Nobody has looked yet, and asking who is signed in looks at nothing.
    assert_eq!(said(&ada).await, Value::Null);
    found(&app, 1, json!({})).await;
    harbor::setup::keep(&program(&app).await).await.unwrap();
    let before = said(&ada).await;
    let left = before["left"].as_i64().unwrap();
    assert_eq!(before["finished"], false);
    // Whoever may not set Harbor up is told nothing about it.
    assert_eq!(said(&desk).await, Value::Null);
    let shown = setup(&ada).await["steps"].as_array().unwrap().iter().filter(|s| s["code"] != "password" && s["on_today"] == true).count();
    assert_eq!(left, shown as i64);
    assert!(app.files.list("updates/requests/").await.unwrap().is_empty());

    // What breaks is seen by the regular work, without anybody opening the page.
    found(&app, 60, json!({ "alarms": { "confirmed": 0, "waiting": 0, "problem": null } })).await;
    assert_eq!(said(&ada).await["left"], left);
    harbor::setup::keep(&program(&app).await).await.unwrap();
    assert_eq!(said(&ada).await["left"], left + 1);
    // It asks AWS again by itself when the last answer is old.
    assert_eq!(app.files.list("updates/requests/").await.unwrap().len(), 1);
    // Opening the page counts as well.
    found(&app, 1, json!({})).await;
    setup(&ada).await;
    assert_eq!(said(&ada).await["left"], left);

    // So does a step somebody has just finished: it leaves the count with the next look of the open page, not with the hourly work.
    administrator(&app, "Ben").await;
    let done = setup(&ada).await["steps"].as_array().unwrap().iter().find(|s| s["code"] == "administrator").unwrap()["state"].clone();
    assert_eq!((done, said(&ada).await["left"].as_i64()), (json!("done"), Some(left - 1)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_every_step_is_done_nothing_is_left_until_one_breaks(pool: PgPool) {
    let w = world(app(pool.clone()), &["good"]).await;
    let (ada, ben) = (administrator(&w.app, "Ada").await, administrator(&w.app, "Ben").await);
    let said = async || {
        let its = ada.get("/v1/session").await.body["setup"].clone();
        (its["left"].as_i64(), its["finished"].as_bool())
    };
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains, checked_at, tried_at, on_at)
         VALUES ($1, 'okta', 'Okta', 'https://id.example.com', 'x', 'https://harbor.example.com', '{example.com}', now(), now(), now())",
    )
    .bind(Uuid::now_v7())
    .execute(&pool)
    .await
    .unwrap();
    let hours = json!([{ "days": ["mon", "tue"], "opens": "06:00", "closes": "22:00" }]);
    publish(&ada, &ben, "club_details", json!({ "name": "Tidewater a", "clubs": [w.club], "hours": hours })).await;
    let plan = approved(&ada, &ben, "plan", json!({ "name": "All Clubs", "billing_cadence": "monthly", "people_covered": 1 })).await;
    let price = approved(&ada, &ben, "price", json!({ "product": plan, "amount": { "amount_minor": 8_900, "currency": "USD" } })).await;
    let release = ada.send("POST", "/v1/content/releases", Some(json!({ "name": "Opening", "add": [plan, price] }))).await.body;
    let out = at(&ada, &release["version"], &format!("/v1/content/releases/{}/publish", release["id"].as_str().unwrap()), json!(null)).await;
    assert!(out.status.is_success(), "{}", out.body);
    desk_is_ready(&ada, w.club).await;
    assert_eq!(setup(&ada).await["next"], "test_payment");
    assert_eq!(said().await, (Some(2), Some(false)));

    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 1_000 }] })).await;
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 1_000, "how": "stored" })).await;
    assert_eq!(setup(&ada).await["next"], "billing");
    decides(&ada, w.club, 0, json!({ "bills": true })).await;
    let all = setup(&ada).await;
    assert_eq!(all["next"], Value::Null, "{all}");
    assert_eq!(said().await, (Some(0), Some(true)));

    sqlx::query("UPDATE platform.sign_in_provider SET problem = 'The secret has run out.'").execute(&pool).await.unwrap();
    harbor::setup::keep(&program(&w.app).await).await.unwrap();
    assert_eq!(said().await, (Some(1), Some(false)));
}

/// Who bills a club, and on which day.
async fn decides(ada: &Client, club: Uuid, version: i32, body: Value) {
    let who = Client { app: ada.app.clone(), headers: ada.headers.clone() }.with("if-match", &format!("\"{version}\""));
    sends(&who, "PUT", &format!("/v1/clubs/{club}/billing/by-itself"), body).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_club_says_who_bills_it_and_on_which_day(pool: PgPool) {
    let app = app(pool.clone());
    let ada = administrator(&app, "Ada").await;
    let says = async |state: &str, words: &str| is(&ada, "billing", state, words).await;
    says("todo", "Add a club first").await;
    assert_eq!(step(&ada, "billing").await["part"], "club");
    let north = add_club(&ada, "Tidewater North", "EUR").await;
    says("todo", "Nobody has decided who bills Tidewater North.").await;
    assert_eq!(step(&ada, "billing").await["part"], Value::Null);
    decides(&ada, north, 0, json!({ "bills": false })).await;
    says("done", "A person starts the billing of each month.").await;
    decides(&ada, north, 1, json!({ "bills": true, "day": 5 })).await;
    says("done", "Harbor bills Tidewater North by itself on day 5 of each month.").await;

    let south = add_club(&ada, "Tidewater South", "EUR").await;
    says("todo", "Nobody has decided who bills Tidewater South.").await;
    assert_eq!(step(&ada, "billing").await["part"], "clubs", "more than one club is decided about at once");
    decides(&ada, south, 0, json!({ "bills": true, "day": 5 })).await;
    says("done", "Harbor bills 2 clubs by itself on day 5 of each month.").await;
    decides(&ada, south, 1, json!({ "bills": true, "day": 8 })).await;
    says("done", "Harbor bills 2 clubs by itself, each on its own day.").await;
    decides(&ada, south, 2, json!({ "bills": false })).await;
    says("done", "Harbor bills Tidewater North by itself on day 5 of each month. A person starts the billing of one club.").await;

    // A pause of a person is meant, and one of Harbor needs somebody.
    let pause = "UPDATE billing.by_itself SET paused_at = now(), paused_by = '{}', paused_why = $2 WHERE club_id = $1";
    sqlx::query(pause).bind(north).bind(None::<String>).execute(&pool).await.unwrap();
    says("done", "Harbor bills Tidewater North").await;
    sqlx::query(pause).bind(north).bind("Most cards were declined.").execute(&pool).await.unwrap();
    says("wrong", "Harbor paused billing for Tidewater North.").await;
    assert_eq!(step(&ada, "billing").await["part"], "runs");

    // Where another system charges the members nobody has to decide, and a decision of before says nothing.
    let there = "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')
      ON CONFLICT (club_id, area, activity_id) DO UPDATE SET runner = 'there', charge_from = NULL";
    for club in [north, south] {
        sqlx::query(there).bind(club).execute(&pool).await.unwrap();
    }
    says("done", "Another system charges the members. Harbor bills nobody.").await;
}

/// Sends with a key of its own, as a page does.
async fn sends(who: &Client, method: &str, path: &str, body: Value) -> Value {
    let who = Client { app: who.app.clone(), headers: who.headers.clone() }.with("idempotency-key", &Uuid::now_v7().to_string());
    let r = who.send(method, path, Some(body)).await;
    assert!(r.status.is_success(), "{method} {path}: {}", r.body);
    r.body
}

/// Written, and not published yet.
async fn waiver(ada: &Client) -> Value {
    sends(ada, "POST", "/v1/document-templates", json!({ "name": "Waiver", "kind": "waiver", "title": "Waiver", "body": "At your own risk." })).await
}

async fn published(ada: &Client, text: &Value) {
    let who = Client { app: ada.app.clone(), headers: ada.headers.clone() }.with("if-match", "\"1\"");
    sends(&who, "POST", &format!("/v1/document-templates/{}/publish", text["id"].as_str().unwrap()), json!({})).await;
}

fn letters(club: Uuid) -> Value {
    json!({ "club_id": club, "sends_from": Utc::now(), "quiet_from": "21:00:00", "quiet_until": "08:00:00", "most_a_day": 4, "price_days": 30, "postal": "1 Harbor Road", "version": 0 })
}

async fn desk_is_ready(ada: &Client, club: Uuid) {
    sends(ada, "POST", "/v1/access/points", json!({ "club_id": club, "name": "Front desk", "kind": "desk" })).await;
    sends(ada, "PUT", "/v1/desk/pay-methods", json!({ "club_id": club, "methods": ["cash"] })).await;
    let text = waiver(ada).await;
    published(ada, &text).await;
    sends(ada, "POST", "/v1/document-requirements", json!({ "template_id": text["id"] })).await;
    sends(ada, "PUT", "/v1/message-rules", letters(club)).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_front_desk_has_doors_ways_to_pay_papers_and_messages(pool: PgPool) {
    let app = app(pool.clone());
    let ada = administrator(&app, "Ada").await;
    for code in ["doors", "pay_ways", "messages"] {
        is(&ada, code, "todo", "Add a club first").await;
        assert_eq!(step(&ada, code).await["part"], "club");
    }
    is(&ada, "papers", "todo", "nothing to sign").await;
    let north = add_club(&ada, "Tidewater North", "EUR").await;
    for code in ["doors", "pay_ways", "messages"] {
        is(&ada, code, "todo", "Tidewater North").await;
    }

    let text = waiver(&ada).await;
    is(&ada, "papers", "todo", "not published").await;
    published(&ada, &text).await;
    is(&ada, "papers", "todo", "Nobody has to sign").await;
    assert_eq!(step(&ada, "papers").await["part"], "rules");
    // One for this club says nothing about the next one.
    let asked = sends(&ada, "POST", "/v1/document-requirements", json!({ "template_id": text["id"], "club_id": north })).await;
    is(&ada, "papers", "done", "signature").await;

    let desk = sends(&ada, "POST", "/v1/access/points", json!({ "club_id": north, "name": "Front desk", "kind": "desk" })).await;
    is(&ada, "doors", "done", "Tidewater North").await;
    sends(&ada, "PUT", "/v1/desk/pay-methods", json!({ "club_id": north, "methods": ["cash"] })).await;
    is(&ada, "pay_ways", "done", "Tidewater North").await;
    sends(&ada, "PUT", "/v1/message-rules", letters(north)).await;
    is(&ada, "messages", "done", "Tidewater North").await;
    // On AWS files on the machine reach nobody.
    let aws = Client { app: App { work: Work::Queue, ..app.clone() }, headers: ada.headers.clone() };
    is(&aws, "messages", "wrong", "no way out").await;
    sqlx::query("INSERT INTO messages.adapter (id, name, kind, channel) VALUES ($1, 'Email', 'ses', 'email')")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .unwrap();
    is(&aws, "messages", "done", "Tidewater North").await;

    // A desk computer rests at night. A door that is quiet for a day needs somebody.
    let machine = "INSERT INTO access.machine (id, club_id, point_id, name, kind, paired_at, last_seen_at) VALUES ($1, $2, $3, $4, $5, now() - interval '9 days', now() - interval '2 days')";
    let point: Uuid = desk["id"].as_str().unwrap().parse().unwrap();
    for (name, kind, state, words) in [("Counter", "desk", "done", "Tidewater North"), ("Side door", "door", "wrong", "not heard from Side door")] {
        sqlx::query(machine).bind(Uuid::now_v7()).bind(north).bind(point).bind(name).bind(kind).execute(&pool).await.unwrap();
        is(&ada, "doors", state, words).await;
    }
    sqlx::query("UPDATE access.machine SET last_seen_at = now()").execute(&pool).await.unwrap();
    is(&ada, "doors", "done", "").await;

    let south = add_club(&ada, "Tidewater South", "EUR").await;
    for code in ["doors", "pay_ways", "papers", "messages"] {
        is(&ada, code, "todo", "Tidewater South").await;
    }
    // One rule can be for several clubs.
    let rule = format!("/v1/signature-rules/{}", asked["id"].as_str().unwrap());
    let read = |version: &Value| Client { app: ada.app.clone(), headers: ada.headers.clone() }.with("if-match", &format!("\"{version}\""));
    let version = ada.get(&rule).await.body["version"].clone();
    let saved = sends(&read(&version), "PATCH", &rule, json!({ "club_ids": [north, south] })).await;
    is(&ada, "papers", "todo", "Tidewater South").await;
    sends(&read(&saved["version"]), "POST", &format!("{rule}/publish"), json!({})).await;
    is(&ada, "papers", "done", "signature").await;
    sends(&ada, "POST", &format!("/v1/document-requirements/{}/end", asked["id"].as_str().unwrap()), json!({})).await;
    is(&ada, "papers", "todo", "Nobody has to sign anything yet.").await;
}
