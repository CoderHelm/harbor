#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Browser, Client, actor, app, day, folder, with_key, with_person};
use harbor::app::Job;
use harbor::{auth, demo, imports};
use serde_json::{Value, json};
use sqlx::PgPool;

const ALL: &[&str] = auth::PERMISSIONS;

/// A thread has 2 MB. Whoever asks for the routes needs some of it too.
#[test]
fn the_routes_leave_most_of_the_stack_alone() {
    let small = std::thread::Builder::new().stack_size(1 << 20);
    assert!(small.spawn(|| harbor::app::openapi().paths.paths.len()).unwrap().join().unwrap() > 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_open_without_signing_in(pool: PgPool) {
    let app = app(pool);
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut asked = 0;
    for (path, methods) in spec["paths"].as_object().unwrap() {
        let path =
            path.replace("{id}", "0190a000-0000-7000-8000-000000000000").replace("{rule}", "0190a000-0000-7000-8000-000000000000").replace("{width}", "320");
        for method in methods.as_object().unwrap().keys() {
            // Images a website shows are open, and only once something published shows them.
            let open = matches!(
                (method.as_str(), path.as_str()),
                ("get", "/v1/health" | "/v1/ready" | "/v1/session/options")
                    | (
                        "post",
                        "/v1/session"
                            | "/v1/session/begin"
                            | "/v1/session/return"
                            | "/v1/method-links/read"
                            | "/v1/method-links/open"
                            | "/v1/method-links/back"
                    )
                    | ("delete", "/v1/session")
                    | ("get" | "post", "/v1/unsubscribe/{code}")
            ) || path.starts_with("/v1/published/images/");
            // Members sign in there, with tests of their own in developers.rs.
            if open || path.starts_with("/v1/oauth/") {
                continue;
            }
            let reply = Client::new(&app).send(&method.to_uppercase(), &path, Some(json!({}))).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
            asked += 1;
        }
    }
    assert!(asked > 15);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_answer_to_the_app_says_its_version(pool: PgPool) {
    let app = app(pool);
    let guest = Client::new(&app);
    let version = harbor::version();
    for (method, path, status) in [("GET", "/v1/health", 200), ("GET", "/v1/people", 401), ("POST", "/v1/session", 403)] {
        let reply = guest.send(method, path, Some(json!({ "token": "none" }))).await;
        assert_eq!((reply.status.as_u16(), reply.headers["x-harbor-version"].to_str().unwrap()), (status, version.as_str()), "{method} {path}");
    }
    // Read by other websites, and kept by caches between them and Harbor. Where nothing is found, nothing is told.
    for path in [
        "/v1/nothing-here",
        "/v1/published",
        "/v1/published/images/0190a000-0000-7000-8000-000000000000/320",
        "/v1/public/schedule",
        "/v1/me",
        "/v1/oauth/token",
    ] {
        assert!(!guest.send("GET", path, None).await.headers.contains_key("x-harbor-version"), "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_signs_in_once_and_the_session_ends(pool: PgPool) {
    let app = app(pool);
    let (token, _) = auth::sign_in_link(&app.pool, "ada@example.com", "Ada").await.unwrap();
    // Another site cannot sign someone in as somebody else.
    assert_eq!(Client::new(&app).send("POST", "/v1/session", Some(json!({ "token": token }))).await.status, 403);
    let guest = Client::new(&app).with("x-harbor-request", "1");
    let reply = guest.send("POST", "/v1/session", Some(json!({ "token": token }))).await;
    assert_eq!(reply.status, 204);
    let cookie = reply.headers["set-cookie"].to_str().unwrap().to_string();
    assert!(cookie.contains("HttpOnly; SameSite=Strict"));
    assert_eq!(guest.send("POST", "/v1/session", Some(json!({ "token": token }))).await.status, 401);

    let cookie = cookie.split(';').next().unwrap();
    let staff = Client::new(&app).with("cookie", cookie);
    assert_eq!(staff.get("/v1/session").await.body["name"], "Ada");
    // A change needs the header another site cannot send.
    let new = json!({ "first_name": "Ben", "last_name": "Moss" });
    assert_eq!(staff.send("POST", "/v1/people", Some(new.clone())).await.status, 403);
    let staff = staff.with("x-harbor-request", "1");
    assert_eq!(staff.send("POST", "/v1/people", Some(new)).await.status, 201);
    assert_eq!(staff.send("DELETE", "/v1/session", None).await.status, 200);
    assert_eq!(staff.get("/v1/session").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_does_only_what_it_was_given(pool: PgPool) {
    let app = app(pool);
    let reader = with_key(&app, &["people.read"]).await;
    assert_eq!(reader.get("/v1/people").await.status, 200);
    assert_eq!(reader.send("POST", "/v1/people", Some(json!({ "first_name": "A", "last_name": "B" }))).await.status, 403);
    for path in ["/v1/imports", "/v1/audit-log"] {
        assert_eq!(reader.get(path).await.status, 403, "{path}");
    }
    assert_eq!(reader.send("POST", "/v1/exports", None).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_repeated_request_is_done_once(pool: PgPool) {
    let app = app(pool.clone());
    let me = with_key(&app, ALL).await.with("idempotency-key", "k1");
    let ada = json!({ "first_name": "Ada", "last_name": "Moss", "email": "Ada@Example.com" });
    let (a, b) = tokio::join!(me.send("POST", "/v1/people", Some(ada.clone())), me.send("POST", "/v1/people", Some(ada)));
    assert_eq!((a.status, b.status), (StatusCode::CREATED, StatusCode::CREATED));
    assert_eq!(a.body, b.body);
    let other = me.send("POST", "/v1/people", Some(json!({ "first_name": "Ben", "last_name": "Moss" }))).await;
    assert_eq!((other.status.as_u16(), other.body["type"].as_str()), (422, Some("key_reused")));
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM people.person").fetch_one(&pool).await.unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_needs_the_version_that_was_read(pool: PgPool) {
    let app = app(pool);
    let me = with_key(&app, ALL).await;
    let made = me.send("POST", "/v1/people", Some(json!({ "first_name": "Ada", "last_name": "Moss" }))).await;
    let path = format!("/v1/people/{}", made.body["id"].as_str().unwrap());
    let to = |name: &str| Some(json!({ "first_name": name }));
    assert_eq!(me.send("PATCH", &path, to("Adaline")).await.status, 428);
    let me = me.with("if-match", "\"1\"");
    let changed = me.send("PATCH", &path, to("Adaline")).await;
    assert_eq!((changed.status.as_u16(), changed.headers["etag"].to_str().unwrap()), (200, "\"2\""));
    assert_eq!(me.send("PATCH", &path, to("Addie")).await.status, 412);
    let log = me.get("/v1/audit-log").await.body;
    assert_eq!(log["entries"][0]["before"], json!({ "first_name": "Ada" }));
    assert_eq!(log["entries"][0]["after"], json!({ "first_name": "Adaline" }));
    // The same values again are not a change.
    let me = with_key(&app, ALL).await.with("if-match", "\"2\"");
    let same = me.send("PATCH", &path, to("Adaline")).await;
    assert_eq!((same.status.as_u16(), same.body["version"].as_i64()), (200, Some(2)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn people_are_found_by_what_staff_have_in_hand(pool: PgPool) {
    let app = app(pool);
    let files = folder(&[
        ("contacts", "id,person_id,kind,value\nK1,P1,email,ada@example.com\nK2,P1,phone,+1 212 555 0142\n"),
        ("old_ids", "id,person_id,system,value\nX1,P1,card,TW0007\n"),
    ]);
    imports::run_folder(&app, &files, "x", false, &actor()).await.unwrap();
    let me = with_key(&app, ALL).await;
    for word in ["ada", "ADA%20mo", "ada@example", "(212)%20555-0142", "tw0007", "p1"] {
        let found = me.get(&format!("/v1/people?search={word}")).await.body;
        assert_eq!((found["count"].as_i64(), found["people"][0]["first_name"].as_str()), (Some(1), Some("Ada")), "{word}");
    }
    assert_eq!(me.get("/v1/people?search=%25").await.body["count"], 0);
    let first = me.get("/v1/people?limit=1").await.body;
    let next = me.get(&format!("/v1/people?limit=1&after={}", first["next"].as_str().unwrap())).await.body;
    assert_eq!((first["people"][0]["first_name"].as_str(), next["people"][0]["first_name"].as_str()), (Some("Ada"), Some("Ben")));
    assert!(next["next"].is_null());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn data_moves_in_and_out_through_the_api(pool: PgPool) {
    let app = app(pool);
    let me = with_key(&app, ALL).await;
    let zip = imports::zip_up(&demo::tidewater(60, true, day())).unwrap();
    let started = me.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "move.zip", "size": zip.len() }] }))).await;
    assert_eq!(started.status, 201);
    let id = started.body["id"].as_str().unwrap();
    app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();

    assert_eq!(me.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await.status, 409);
    assert_eq!(me.send("POST", &format!("/v1/imports/{id}/check"), None).await.status, 202);
    crate::common::program(&app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    let ready = me.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((ready["state"].as_str(), ready["source"].as_str()), (Some("ready"), Some("tidewater-old")));
    let problems = me.get(&format!("/v1/imports/{id}/problems")).await.body;
    assert_eq!(problems.as_array().unwrap().len(), 8);
    let list = me.get(&format!("/v1/imports/{id}/problems.csv")).await;
    assert!(!String::from_utf8(list.bytes).unwrap().contains("4111"));

    // They hold ways to pay, so a program may bring them and only a person loads them.
    assert_eq!(me.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await.status, 403);
    let person = with_person(&app, ALL).await.with("idempotency-key", "load");
    assert_eq!(person.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({ "files_sum": ready["files_sum"] }))).await.status, 202);
    crate::common::program(&app).await.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
    let done = me.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((done["state"].as_str(), done["reconcile"]["agrees"].as_bool()), (Some("done"), Some(true)));

    let out = me.send("POST", "/v1/exports", None).await.body;
    let out = out["id"].as_str().unwrap();
    crate::common::program(&app).await.run(Job::Export(out.parse().unwrap()), None).await.unwrap();
    let ready = me.get(&format!("/v1/exports/{out}")).await.body;
    let zip = me.get(ready["url"].as_str().unwrap()).await;
    let mut files = Default::default();
    imports::unzip(&zip.bytes, &mut files).unwrap();
    assert_eq!(files.len(), harbor_core::format::FILES.len() + 1, "every file, and the manifest");

    let overview = me.get("/v1/overview").await.body;
    assert_eq!(overview["clubs"].as_array().unwrap().len(), 4);
    assert_eq!(overview["months"].as_array().unwrap().len(), 12);
    // What the overview counts is what the member list shows, for all clubs and for each.
    let needs = ["owes", "no_payment_method", "nobody_covered", "no_guardian", "endless_freeze", "ending_soon"];
    let clubs: Vec<String> = overview["clubs"].as_array().unwrap().iter().map(|c| format!("club_id={}", c["id"].as_str().unwrap())).collect();
    for at in std::iter::once(String::new()).chain(clubs) {
        let overview = me.get(&format!("/v1/overview?{at}")).await.body;
        let attention = overview["attention"].as_array().unwrap();
        assert!(!at.is_empty() || !attention.is_empty());
        if !at.is_empty() {
            let scoped = me.get(&format!("/v1/overview?{}", at.replace("club_id=", "scope=club:"))).await.body;
            assert_eq!(scoped["attention"], overview["attention"], "{at}");
            assert_eq!(scoped["totals"]["active"], scoped["clubs"][0]["active"], "{at}");
        }
        for code in needs {
            assert!(attention.iter().filter(|a| a["code"] == code).count() < 2, "{code} {at}");
        }
        // Every line leads to the list with its filter on, and nothing that is all right has a line.
        for line in attention {
            let list = me.get(&format!("/v1/people/page?where={}&{}", line["filter"].as_str().unwrap(), at.replace("club_id=", "scope=club:"))).await.body;
            assert_eq!(list["total"], json!({ "count": line["count"], "exact": true }), "{line} {at}");
            assert!(line["count"].as_i64().unwrap() > 0, "{line} {at}");
        }
    }
    let person = me.get("/v1/people?standing=owes").await.body;
    if let Some(p) = person["people"].get(0) {
        let page = me.get(&format!("/v1/people/{}", p["id"].as_str().unwrap())).await.body;
        assert_eq!(page["flags"][0]["code"], "owes");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_that_are_not_an_import_say_so(pool: PgPool) {
    let app = app(pool);
    let me = with_key(&app, ALL).await;
    let started = me.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "photo.zip", "size": 4 }] }))).await.body;
    let id = started["id"].as_str().unwrap();
    app.files.put(&format!("imports/{id}/0"), b"nope".to_vec()).await.unwrap();
    me.send("POST", &format!("/v1/imports/{id}/check"), None).await;
    crate::common::program(&app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    let failed = me.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!(
        (failed["state"].as_str(), failed["failure"].as_str()),
        (Some("failed"), Some("The zip could not be read. Make it again and send it once more."))
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whether_harbor_is_ready_is_said_to_anybody_and_nothing_else(pool: PgPool) {
    let ask = async |from: &axum::Router| {
        let asked = axum::http::Request::get("/v1/ready").body(axum::body::Body::empty()).unwrap();
        let reply = tower::ServiceExt::oneshot(from.clone(), asked).await.unwrap();
        let status = reply.status().as_u16();
        (status, axum::body::to_bytes(reply.into_body(), 1000).await.unwrap())
    };
    let harbor = harbor::app::router(crate::common::program(&app(pool.clone())).await);
    assert_eq!(ask(&harbor).await, (200, r#"{"ok":true}"#.into()));
    pool.close().await;
    // The answer is kept for some seconds, and another server has none yet.
    assert_eq!(ask(&harbor).await.0, 200);
    assert_eq!(ask(&harbor::app::router(app(pool))).await, (503, r#"{"ok":false}"#.into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_every_connection_is_taken_a_request_is_told_soon_when_to_come_back(pool: PgPool) {
    let small = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(2))
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let app = app(small.clone());
    let staff = with_key(&app, ALL).await;
    let person = json!({ "first_name": "Ada", "last_name": "Moss" });
    let taken = crate::common::program(&app).await.pool.acquire().await.unwrap();
    let begun = std::time::Instant::now();
    for reply in [staff.get("/v1/people").await, staff.send("POST", "/v1/people", Some(person.clone())).await] {
        assert_eq!((reply.status.as_u16(), reply.body["type"].as_str()), (503, Some("busy")));
        assert_eq!(reply.headers["retry-after"], "3");
    }
    assert!(begun.elapsed().as_secs() < 20, "sooner than the usual patience");
    drop(taken);
    assert_eq!(staff.send("POST", "/v1/people", Some(person)).await.status, 201);
}

/// A database that starts again, or was slow to let somebody in, closes the door without a word.
#[tokio::test]
async fn a_database_that_hangs_up_is_no_fault_and_says_when_to_come_back() {
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = sqlx::postgres::PgConnectOptions::new().host("127.0.0.1").port(door.local_addr().unwrap().port()).username("harbor");
    tokio::spawn(async move {
        while let Ok((visitor, _)) = door.accept().await {
            drop(visitor);
        }
    });
    let harbor = harbor::app::router(app(harbor::db::options(1).connect_lazy_with(to)));
    for (name, value) in [("x-api-key", "hbr_any"), ("cookie", "harbor=any")] {
        let ask = axum::http::Request::get("/v1/people").header(name, value).body(axum::body::Body::empty()).unwrap();
        let reply = tower::ServiceExt::oneshot(harbor.clone(), ask).await.unwrap();
        assert_eq!((reply.status().as_u16(), reply.headers()["retry-after"].to_str().unwrap()), (503, "3"), "{name}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_for_a_page_stops_when_nobody_waits_any_more(pool: PgPool) {
    let ours = pool.connect_options().as_ref().clone();
    let limit = async |role: &str| -> String {
        let one = sqlx::PgPool::connect_with(harbor::db::within(role, ours.clone())).await.unwrap();
        sqlx::query_scalar("SHOW statement_timeout").fetch_one(&one).await.unwrap()
    };
    assert_eq!(limit("api").await, "25s");
    for long in ["worker", "migrate", "keeper", "operator"] {
        assert_eq!(limit(long).await, "0", "{long}");
    }
    // The same with less patience, and somebody else holding what the page asks for.
    let hurried = sqlx::PgPool::connect_with(harbor::db::within("api", ours).options([("statement_timeout", "300ms")])).await.unwrap();
    let staff = with_key(&app(hurried), ALL).await;
    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE people.person IN ACCESS EXCLUSIVE MODE").execute(&mut *held).await.unwrap();
    let reply = staff.get("/v1/people").await;
    assert_eq!((reply.status.as_u16(), reply.body["type"].as_str()), (503, Some("too_long")), "{}", reply.body);
    // A page cannot know how far a change had come.
    assert!(!reply.body["detail"].as_str().unwrap().contains("changed"), "{}", reply.body);
    held.rollback().await.unwrap();
    assert_eq!(staff.get("/v1/people").await.status, 200);
}

/// A program takes the copy of every night by itself. A person at a screen shows who they are first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_of_everything_is_fetched_with_a_fresh_sign_in_or_a_key_and_every_fetch_is_known(pool: PgPool) {
    let app = common::app(pool);
    let boss = Browser::staff(&app, "boss@example.com", &[("Administrator", None)]).await;
    let made = boss
        .post(
            "/v1/keys",
            json!({ "name": "Warehouse", "permissions": ["export.read"], "clubs": null, "expires_at": chrono::Utc::now() + chrono::Duration::days(30) }),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    let key = Client::new(&app).with("x-api-key", made.body["key"].as_str().unwrap());
    let copy = key.send("POST", "/v1/exports", None).await.body["id"].as_str().unwrap().to_string();
    common::program(&app).await.run(Job::Export(copy.parse().unwrap()), None).await.unwrap();
    let last = async || boss.get("/v1/keys").await.body[0]["last_copy_at"].clone();
    assert_eq!(last().await, Value::Null, "one that was made and never fetched");
    let (file, link) = (format!("/v1/exports/{copy}/file"), format!("/v1/exports/{copy}/link"));
    assert_eq!(key.get(&file).await.status, 200);
    let with_the_key = last().await;
    assert!(with_the_key.is_string());

    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&app.pool).await.unwrap();
    for path in [&file, &link] {
        let r = boss.get(path).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")), "{path}");
    }
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&app.pool).await.unwrap();
    let url = boss.get(&link).await.body["url"].as_str().unwrap().to_string();
    assert_eq!(boss.get(&url).await.status, 200);
    assert_eq!(last().await, with_the_key, "a person who fetches it is not the key");
    let known: Vec<(String, String)> =
        sqlx::query_as("SELECT action, actor ->> 'name' FROM platform.audit_log WHERE action LIKE 'export.%' ORDER BY occurred_at, id")
            .fetch_all(&app.pool)
            .await
            .unwrap();
    let known: Vec<(&str, &str)> = known.iter().map(|(a, n)| (a.as_str(), n.as_str())).collect();
    assert_eq!(known, [("export.started", "Warehouse"), ("export.fetched", "Warehouse"), ("export.fetched", "boss")]);
}
