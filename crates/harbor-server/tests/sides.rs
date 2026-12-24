#![allow(clippy::unwrap_used)]

//! Members and staff open Harbor at two addresses, and neither answers what belongs to the other.

mod billing_help;
mod common;
mod routes;

use std::collections::BTreeSet;

use billing_help::world;
use common::members::World;
use common::{Browser, Client, MEMBERS, app, members_can_sign_in, program, with_key};
use harbor::app::{App, Job, Work};
use harbor::billing::provider::What;
use harbor::directory::{Accounts, Directory, Keep, Question};
use harbor::side::Side;
use routes::NOBODY;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ADA: &str = "ada@example.com";

fn at(app: &App, side: Side) -> App {
    App { side, ..app.clone() }
}

/// Every address there is, with its methods, also those no description names.
fn everything() -> Vec<String> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut all: Vec<String> = spec["paths"].as_object().unwrap().keys().cloned().collect();
    let pages = ["email", "code", "person", "password", "passkey", "passkey/ask", "go-on", "provider", "back", "my-sign-in", "my-sign-in/ask", "not-me"];
    all.extend(pages.iter().map(|p| format!("/v1/oauth/{p}")));
    for more in [
        "/v1/openapi.json",
        "/v1/reference",
        "/v1/pages/sign-in.css",
        "/elements/v1.js",
        "/v1/payments/notices/{id}",
        "/v1/imports/{id}/files/1",
        "/v1/content/images/{id}/file",
    ] {
        all.push(more.into());
    }
    let filled = |path: String| {
        let part = |p: &str| match p {
            "{day}" => "2030-01-07".to_string(),
            "{width}" => "320".into(),
            p if p.starts_with('{') => NOBODY.into(),
            p => p.into(),
        };
        path.split('/').map(part).collect::<Vec<_>>().join("/")
    };
    all.into_iter().map(filled).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn each_side_knows_nothing_of_the_other(pool: PgPool) {
    let app = members_can_sign_in(app(pool)).await;
    // Whoever asks may do everything at their own side, so that nothing is refused for another reason.
    let staff = Browser::staff(&app, "ivy@example.com", &[]).await;
    let cookie = format!("harbor={}", staff.token());
    let mut hidden = (0, 0);
    for (side, n) in [(Side::Staff, &mut hidden.0), (Side::Members, &mut hidden.1)] {
        let here = at(&app, side);
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"] {
            let ask = async |path: &str| {
                let c = Client::new(&here).with("cookie", &cookie).with("x-harbor-request", "1").with("origin", "https://www.example.com");
                c.with("host", "members.example.com")
                    .with("x-harbor-side", "staff")
                    .send_here(method, path, (!["GET", "HEAD"].contains(&method)).then(|| json!({})))
                    .await
            };
            let (unknown, page) = (ask("/v1/nothing-here").await, ask("/.well-known/nothing-here").await);
            assert_eq!((unknown.status.as_u16(), unknown.body["type"].as_str()), (404, (method != "HEAD").then_some("not_found")), "{method}");
            for path in everything().iter().filter(|p| !side.answers(p)) {
                let (one, other) = (ask(path).await, if path.starts_with("/v1/") { &unknown } else { &page });
                assert_eq!((one.status, &one.headers, &one.bytes), (other.status, &other.headers, &other.bytes), "{method} {path} for {side:?}");
                *n += 1;
            }
        }
    }
    assert!(hidden.0 > 200 && hidden.1 > 1000, "{hidden:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn each_side_describes_its_own_routes(pool: PgPool) {
    let app = members_can_sign_in(app(pool)).await;
    let mut all = BTreeSet::new();
    for side in [Side::Staff, Side::Members] {
        let spec = Client::new(&at(&app, side)).send_here("GET", "/v1/openapi.json", None).await.body;
        let paths: Vec<String> = spec["paths"].as_object().unwrap().keys().cloned().collect();
        assert!(paths.iter().all(|p| side.answers(p)) && paths.len() > 15, "{side:?} {}", paths.len());
        all.extend(paths);
    }
    let whole = serde_json::to_value(harbor::app::openapi()).unwrap();
    assert_eq!(all.len(), whole["paths"].as_object().unwrap().len());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_an_address_for_members_nobody_can_switch_it_on(pool: PgPool) {
    let app = app(pool);
    let staff = Browser::staff(&app, "ivy@example.com", &[]).await;
    let now = staff.get("/v1/member-sign-in").await.body;
    assert_eq!((&now["here"], &now["address"], &now["on"]), (&Value::Null, &Value::Null, &json!(false)));
    for body in [json!({ "on": true }), json!({ "address": MEMBERS }), json!({ "address": MEMBERS, "on": true })] {
        assert_eq!(staff.send("PUT", "/v1/member-sign-in", now["version"].as_i64(), Some(body.clone())).await.status, 409, "{body}");
    }
    // Also when somebody writes it into the database: the program does not know where members would come from.
    sqlx::query("UPDATE members.setting SET open = true, address = $1").bind(MEMBERS).execute(&app.pool).await.unwrap();
    for side in [Side::Staff, Side::Members] {
        assert_eq!(Client::new(&at(&app, side)).send_here("GET", "/v1/me", None).await.status, 404, "{side:?}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_address_has_to_be_confirmed(pool: PgPool) {
    let mut w = World::new(pool).await;
    let tokens = w.sign_in(ADA, None).await;
    assert_eq!(w.me("Bearer", &tokens, None).await.status, 200);
    sqlx::query(
        "INSERT INTO members.passkey (id, person_id, email, credential_id, passkey) SELECT gen_random_uuid(), id, 'ada@example.com', 'x', '{}' FROM people.person WHERE first_name = 'Ada'",
    )
    .execute(&w.app.pool)
    .await
    .unwrap();
    let staff = w.staff().await;
    w.app.members = Some("https://members.tidewater.example.com".into());
    // Nobody signs in at an address no administrator has seen, and whoever was signed in waits too.
    assert_eq!(w.me("Bearer", &tokens, None).await.status, 404);
    assert_eq!(w.call("GET", &w.way_in(&[]), &[], None).await.status, 404);
    let staff = Browser { client: Client::new(&w.app), cookies: staff.cookies };
    let now = staff.get("/v1/member-sign-in").await.body;
    assert_eq!((now["here"].as_str(), now["address"].as_str(), &now["on"]), (Some("https://members.tidewater.example.com"), Some(MEMBERS), &json!(true)));
    assert_eq!(now["passkeys_that_end"], 1);
    let version = now["version"].as_i64();
    assert_eq!(staff.send("PUT", "/v1/member-sign-in", version, Some(json!({ "on": true }))).await.status, 422, "it says to confirm the address first");
    assert_eq!(staff.send("PUT", "/v1/member-sign-in", version, Some(json!({ "address": MEMBERS }))).await.status, 422);
    let key = with_key(&w.app, harbor::auth::PERMISSIONS).await.with("if-match", &format!("\"{}\"", version.unwrap()));
    assert_eq!(key.send("PUT", "/v1/member-sign-in", Some(json!({ "address": "https://members.tidewater.example.com" }))).await.status, 403);
    let done = staff.send("PUT", "/v1/member-sign-in", version, Some(json!({ "address": "https://members.tidewater.example.com" }))).await;
    assert_eq!((done.status.as_u16(), &done.body["passkeys_that_end"]), (200, &json!(0)), "{}", done.body);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM members.passkey").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(left, 0, "it worked only at the other host");
    assert_eq!(w.call("GET", &w.way_in(&[]), &[], None).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_to_pay_leads_to_the_members_address_and_an_old_one_still_works(pool: PgPool) {
    let mut w = world(app(pool), &["declined"]).await;
    w.billed().await;
    let link = async |w: &billing_help::World| {
        let made = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[0]), json!({ "kind": "card" })).await;
        made["url"].as_str().unwrap().to_string()
    };
    let read = async |app: &App, url: &str| {
        let secret = url.split_once('#').unwrap().1;
        Client::new(app).send_here("POST", "/v1/method-links/read", Some(json!({ "secret": secret }))).await.status.as_u16()
    };
    let old = link(&w).await;
    assert!(!old.starts_with(MEMBERS));
    w.app.members = Some(MEMBERS.into());
    // Member sign-in is off, and a link does not need it.
    assert_eq!((read(&at(&w.app, Side::Staff), &old).await, read(&at(&w.app, Side::Members), &old).await), (200, 200));
    let staff = common::with_person(&w.app, harbor::auth::PERMISSIONS).await.with("idempotency-key", "again");
    let made = staff.send("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[0]), Some(json!({ "kind": "card" }))).await.body;
    let new = made["url"].as_str().unwrap();
    assert!(new.starts_with(&format!("{MEMBERS}/pay#")), "{new}");
    assert_eq!(read(&at(&w.app, Side::Members), new).await, 200);

    // On AWS the question waits in the place of the members, and the page leads back to where the payer is.
    let here = App { work: Work::Queue, ..at(&program(&w.app).await, Side::Members) };
    let secret = new.split_once('#').unwrap().1;
    let opened = Client::new(&here).send_here("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!(opened.status, 200, "{}", opened.body);
    let asked = here.files.list("payments/asks").await.unwrap();
    assert!(asked.len() == 1 && asked[0].starts_with("payments/asks/members/"), "{asked:?}");
    let mut ask: Value = serde_json::from_slice(&here.files.get(&asked[0]).await.unwrap().unwrap()).unwrap();
    assert!(ask.to_string().contains(&format!("{MEMBERS}/pay")), "{ask}");

    // Whoever took over the members' side could write there, and gets no charge, no refund and no look at the account.
    let keys = std::collections::HashMap::new();
    for what in [json!(What::Works), json!({ "charge": {} })] {
        ask["what"] = what.clone();
        let key = format!("payments/asks/members/{}.json", Uuid::now_v7());
        here.files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        let done = harbor::billing::payments::tell(&here.files, &keys, &key).await;
        assert!(done.is_err() || here.files.get(&key).await.unwrap().is_none(), "{what}");
        assert!(here.files.list("payments/answers").await.unwrap().is_empty() && here.files.list("payments/begun").await.unwrap().is_empty(), "{what}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_members_side_can_ask_for_little(pool: PgPool) {
    let app = members_can_sign_in(app(pool)).await;
    let here = App { work: Work::Queue, ..at(&app, Side::Members) };
    // It hands nothing on by itself, and asks the worker to.
    here.publish().await;
    let jobs = here.files.list("jobs").await.unwrap();
    assert!(jobs.len() == 1 && jobs[0].starts_with("jobs/members/"), "{jobs:?}");
    let job: Job = serde_json::from_slice(&here.files.get(&jobs[0]).await.unwrap().unwrap()).unwrap();
    assert!(job.is_for_members());
    for never in [Job::Tidy, Job::Bill(Uuid::nil()), Job::Export(Uuid::nil()), Job::Heard(Uuid::nil()), Job::Turn(Uuid::nil()), Job::Load(Uuid::nil())] {
        assert!(!never.is_for_members());
    }

    // The directory does not invite anybody, look a provider up or throw a secret away for it.
    let folder = tempfile::tempdir().unwrap();
    let directory = Directory::new(Keep::Folder(folder.path().join("secrets")), Accounts::None, None, true).unwrap();
    let ask = async |place: &str, question: Question| {
        let id = Uuid::now_v7();
        let key = format!("{place}/{id}.json");
        here.files.put(&key, serde_json::to_vec(&question).unwrap()).await.unwrap();
        directory.act_on_file(&here.files, &key).await.unwrap();
        assert!(here.files.get(&key).await.unwrap().is_none(), "it is not asked again");
        here.files.get(&format!("directory/answers/{id}.json")).await.unwrap().is_some()
    };
    let forget = || Question::Forget { provider: Uuid::now_v7() };
    assert!(ask("directory/requests", forget()).await);
    assert!(!ask("directory/requests/members", forget()).await);
    assert!(!ask("directory/requests/members", Question::Close).await);
    let exchange =
        Question::Exchange { way: NOBODY.into(), code: "x".into(), verifier: "x".into(), back_to: "x".into(), nonce: "x".into(), groups_claim: None };
    assert!(ask("directory/requests/members", exchange).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_that_was_stopped_says_that_nothing_was_changed(pool: PgPool) {
    let w = World::new(pool.clone()).await;
    let tokens = w.sign_in(ADA, None).await;
    let ours = pool.connect_options().as_ref().clone();
    let hurried = sqlx::PgPool::connect_with(ours.options([("statement_timeout", "300ms")])).await.unwrap();
    let app = App { pool: hurried, ..w.app.clone() };
    let me = Client::new(&app).with("authorization", &format!("Bearer {}", tokens["access_token"].as_str().unwrap()));
    let version = me.get("/v1/me").await.headers["etag"].to_str().unwrap().to_string();
    let change = || Client { app: app.clone(), headers: me.headers.clone() }.with("if-match", &version).with("idempotency-key", "one");
    let body = json!({ "preferred_name": "Addie" });
    // Somebody else has the row, so the change has begun and waits.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.person FOR UPDATE").execute(&mut *held).await.unwrap();
    let r = change().send("PATCH", "/v1/me", Some(body.clone())).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (503, Some("too_long")), "{}", r.body);
    assert!(r.body["detail"].as_str().unwrap().contains("Nothing was changed"), "{}", r.body);
    held.rollback().await.unwrap();
    let name: Option<String> = sqlx::query_scalar("SELECT preferred_name FROM people.person WHERE first_name = 'Ada'").fetch_one(&pool).await.unwrap();
    assert_eq!(name, None);
    // The same request with the same key does it now.
    assert_eq!(change().send("PATCH", "/v1/me", Some(body)).await.status, 200);

    // Before it began nothing is claimed: the key may be of a request that was saved.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE platform.request_key IN ACCESS EXCLUSIVE MODE").execute(&mut *held).await.unwrap();
    let r = change().send("PATCH", "/v1/me", Some(json!({ "preferred_name": "Bea" }))).await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str().unwrap().contains("changed")), (503, false), "{}", r.body);
    held.rollback().await.unwrap();
}

#[test]
fn a_program_without_a_side_is_for_staff() {
    assert_eq!(Side::default(), Side::Staff);
}
