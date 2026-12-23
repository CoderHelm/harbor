#![allow(clippy::unwrap_used)]
// Files are only ever a folder without the aws feature.
#![allow(irrefutable_let_patterns)]

mod common;

use std::sync::Arc;

use common::provider::{CLIENT, Provider, SECRET};
use common::{Browser, Client, Reply, app};
use harbor::app::App;
use harbor::directory::{Accounts, Directory, Keep, Kept};
use harbor::signin::{Install, PasswordPage};
use serde_json::{Value, json};
use sqlx::PgPool;

const HOME: &str = "https://harbor.example.com";

/// Goes to the sign-in page and comes back.
async fn trip(b: &Browser, p: &Provider, purpose: &str, way: Option<&str>) -> Reply {
    let begun = b.post("/v1/session/begin", json!({ "purpose": purpose, "way": way, "address": HOME })).await;
    assert_eq!(begun.status, 200, "{}", begun.body);
    let (state, code) = p.visit(begun.body["url"].as_str().unwrap());
    b.post("/v1/session/return", json!({ "state": state, "code": code })).await
}

async fn role(app: &App, name: &str) -> String {
    sqlx::query_scalar::<_, uuid::Uuid>("SELECT id FROM platform.role WHERE name = $1").bind(name).fetch_one(&app.pool).await.unwrap().to_string()
}

async fn add(admin: &Browser, p: &Provider, more: Value) -> Reply {
    let mut body = json!({ "kind": "openid", "name": "Tidewater", "issuer": p.issuer, "client_id": CLIENT, "client_secret": SECRET, "address": HOME,
        "domains": ["tidewater.example.com"], "groups_claim": "groups" });
    for (k, v) in more.as_object().unwrap() {
        body[k] = v.clone();
    }
    admin.post("/v1/sign-in/providers", body).await
}

/// An install with an administrator and a provider that is on.
async fn ready(pool: PgPool) -> (App, Browser, Provider, String) {
    let app = app(pool);
    let p = Provider::start().await;
    let admin = Browser::staff(&app, "ada@example.com", &[]).await;
    let added = add(&admin, &p, json!({})).await;
    assert_eq!(added.status, 201, "{}", added.body);
    let id = added.body["id"].as_str().unwrap().to_string();
    p.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com", "name": "Ada" }));
    let tried = trip(&admin, &p, "try", Some(&id)).await;
    assert_eq!((tried.status.as_u16(), &tried.body["done"]), (200, &json!(true)), "{}", tried.body);
    assert_eq!(admin.post(&format!("/v1/sign-in/providers/{id}/on"), json!({})).await.status, 200);
    p.person(json!({}));
    (app, admin, p, id)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_provider_is_set_up_tried_switched_on_and_used(pool: PgPool) {
    let app = app(pool);
    let p = Provider::start().await;
    let admin = Browser::staff(&app, "ada@example.com", &[]).await;
    let added = add(&admin, &p, json!({})).await;
    assert_eq!(added.status, 201, "{}", added.body);
    let id = added.body["id"].as_str().unwrap();
    assert_eq!(added.body["return_address"], format!("{HOME}/sign-in"));
    let on = format!("/v1/sign-in/providers/{id}/on");
    let state = async || admin.get("/v1/sign-in/providers").await.body[0]["state"].as_str().unwrap().to_string();
    assert_eq!(state().await, "checked");

    // Nobody else sees it, and it cannot be switched on, before it has worked.
    let guest = Browser::new(&app);
    assert_eq!(guest.get("/v1/session/options").await.body["ways"], json!([]));
    assert_eq!(guest.post("/v1/session/begin", json!({ "purpose": "sign_in", "way": id, "address": HOME })).await.status, 404);
    assert_eq!(admin.post(&on, json!({})).await.status, 409);

    p.person(json!({ "sub": "u-ada", "email": "ada@elsewhere.example.com" }));
    assert_eq!(trip(&admin, &p, "try", Some(id)).await.status, 403);
    let trial = admin.get("/v1/sign-in/providers").await.body[0]["trial"].clone();
    assert!(trial["problem"].as_str().unwrap().contains("elsewhere.example.com"));
    assert_eq!(admin.post(&on, json!({})).await.status, 409);

    p.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com" }));
    assert_eq!(trip(&admin, &p, "try", Some(id)).await.status, 200);
    assert_eq!(state().await, "tried");
    assert_eq!(admin.post(&on, json!({})).await.status, 200);
    assert_eq!(guest.get("/v1/session/options").await.body["ways"][0]["name"], "Tidewater");

    // Trying it gave the administrator this way in.
    let again = Browser::new(&app);
    assert_eq!(trip(&again, &p, "sign_in", Some(id)).await.status, 200);
    assert_eq!(again.get("/v1/session").await.body["email"], "ada@example.com");

    // Changing what decides who gets in takes it off until it is tried again. A new secret does not.
    let path = format!("/v1/sign-in/providers/{id}");
    let version = async || admin.get("/v1/sign-in/providers").await.body[0]["version"].as_i64();
    let kept = admin.send("PATCH", &path, version().await, Some(json!({ "client_secret": SECRET, "name": "Tidewater staff" }))).await;
    assert_eq!((kept.status.as_u16(), &kept.body["state"]), (200, &json!("on")));
    let changed = admin.send("PATCH", &path, version().await, Some(json!({ "proof": { "claim": "amr", "values": ["hwk"] } }))).await;
    assert_ne!(changed.body["state"], "on");
    assert_eq!(again.get("/v1/session").await.status, 401);
    assert_eq!(admin.send("PATCH", &path, version().await, Some(json!({ "issuer": "https://other.example.com" }))).await.status, 409);
    assert_eq!(admin.send("DELETE", &path, None, None).await.status, 200);
    assert_eq!(admin.get("/v1/sign-in/providers").await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_client_secret_is_never_stored_or_shown(pool: PgPool) {
    let (app, admin, _, id) = ready(pool).await;
    let listed = admin.get("/v1/sign-in/providers").await;
    assert!(!String::from_utf8(listed.bytes).unwrap().contains(SECRET));
    let tables: Vec<(String,)> =
        sqlx::query_as("SELECT table_schema || '.' || table_name FROM information_schema.tables WHERE table_schema = 'platform' AND table_type = 'BASE TABLE'")
            .fetch_all(&app.pool)
            .await
            .unwrap();
    assert!(tables.len() > 10);
    for (table,) in tables {
        let sql = format!("SELECT coalesce(string_agg(t::text, ' '), '') FROM {table} t");
        let all: String = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(&app.pool).await.unwrap();
        assert!(!all.contains(SECRET), "{table}");
    }
    let harbor::files::Files::Folder(folder) = &app.files else { panic!() };
    let kept = folder.join("secrets").join(&id);
    assert!(std::fs::read_to_string(&kept).unwrap().contains(SECRET));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // No answer is left lying about.
    let left = std::fs::read_dir(folder.join("directory/answers")).unwrap().count();
    assert!(left <= 1, "{left}");
    assert_eq!(admin.send("DELETE", &format!("/v1/sign-in/providers/{id}"), None, None).await.status, 200);
    assert!(!kept.exists());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sign_in_ends_in_the_browser_it_began_in_and_only_once(pool: PgPool) {
    let (app, _, p, id) = ready(pool).await;
    let (victim, thief) = (Browser::new(&app), Browser::new(&app));
    let begin = json!({ "purpose": "sign_in", "way": id, "address": "https://evil.example" });
    let begun = victim.post("/v1/session/begin", begin.clone()).await;
    let url = begun.body["url"].as_str().unwrap().to_string();
    // Where people come back to is the saved address, whatever a caller sends.
    assert!(url.contains("redirect_uri=https%3A%2F%2Fharbor.example.com%2Fsign-in"));
    let (state, code) = p.visit(&url);
    let back = json!({ "state": state, "code": code });
    // Another browser has no use for the code, with its own trip or without.
    assert_eq!(thief.post("/v1/session/return", back.clone()).await.status, 401);
    thief.post("/v1/session/begin", begin).await;
    assert_eq!(thief.post("/v1/session/return", back.clone()).await.status, 401);
    assert_eq!(victim.post("/v1/session/return", json!({ "state": "made-up", "code": code })).await.status, 401);
    assert_eq!(victim.post("/v1/session/return", back.clone()).await.status, 200);
    let token = victim.token();
    assert_eq!(token.len(), 43);
    assert_eq!(victim.post("/v1/session/return", back).await.status, 401);

    // A code from one trip does not fit another.
    let one = victim.post("/v1/session/begin", json!({ "purpose": "sign_in", "way": id, "address": HOME })).await;
    let two = victim.post("/v1/session/begin", json!({ "purpose": "sign_in", "way": id, "address": HOME })).await;
    let (_, code) = p.visit(one.body["url"].as_str().unwrap());
    let (state, _) = p.visit(two.body["url"].as_str().unwrap());
    assert_eq!(victim.post("/v1/session/return", json!({ "state": state, "code": code })).await.status, 403);

    // A trip that took too long is over.
    let begun = victim.post("/v1/session/begin", json!({ "purpose": "sign_in", "way": id, "address": HOME })).await;
    let (state, code) = p.visit(begun.body["url"].as_str().unwrap());
    sqlx::query("UPDATE platform.sign_in_attempt SET expires_at = now()").execute(&app.pool).await.unwrap();
    assert_eq!(victim.post("/v1/session/return", json!({ "state": state, "code": code })).await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_tabs_with_one_code_make_one_session(pool: PgPool) {
    let (app, _, p, id) = ready(pool).await;
    let b = Browser::new(&app);
    let begun = b.post("/v1/session/begin", json!({ "purpose": "sign_in", "way": id, "address": HOME })).await;
    let (state, code) = p.visit(begun.body["url"].as_str().unwrap());
    let back = json!({ "state": state, "code": code });
    let (x, y) = tokio::join!(b.post("/v1/session/return", back.clone()), b.post("/v1/session/return", back));
    let good = [&x, &y].iter().filter(|r| r.status == 200).count();
    assert_eq!(good, 1, "{} {}", x.body, y.body);
    let sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.staff_session s JOIN platform.staff_user u ON u.id = s.staff_user_id WHERE u.email LIKE 'grace%'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(sessions, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_token_that_is_not_right_signs_nobody_in(pool: PgPool) {
    let (app, admin, p, id) = ready(pool).await;
    for (why, claims) in [
        ("issuer", json!({ "iss": "https://other.example.com" })),
        ("audience", json!({ "aud": "another-app" })),
        ("many audiences", json!({ "aud": [CLIENT, "another-app"] })),
        ("made for", json!({ "azp": "another-app" })),
        ("expired", json!({ "exp": 1_000_000 })),
        ("nonce", json!({ "nonce": "someone else's" })),
        ("no nonce", json!({ "nonce": null })),
        ("not verified", json!({ "email_verified": false })),
        ("no word on it", json!({ "email_verified": null })),
        ("other domain", json!({ "email": "grace@evil.example" })),
        ("domain look-alike", json!({ "email": "grace@tidewater.example.com.evil.example" })),
        ("no email", json!({ "email": null })),
        ("no id", json!({ "sub": "" })),
    ] {
        p.person(claims);
        let b = Browser::new(&app);
        assert_eq!(trip(&b, &p, "sign_in", Some(&id)).await.status, 403, "{why}");
        assert!(b.token().is_empty(), "{why}");
    }
    p.person(json!({}));
    for wrong in [|s: &mut common::provider::Says| s.forged = true, |s: &mut common::provider::Says| s.shared_secret = true] {
        *p.says.lock().unwrap() = Default::default();
        wrong(&mut p.says.lock().unwrap());
        assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some(&id)).await.status, 403);
    }
    *p.says.lock().unwrap() = Default::default();
    p.says.lock().unwrap().down = true;
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some(&id)).await.status, 503);
    let refused = Browser::new(&app);
    let begun = refused.post("/v1/session/begin", json!({ "purpose": "sign_in", "way": id, "address": HOME })).await;
    let (state, _) = p.visit(begun.body["url"].as_str().unwrap());
    let r = refused.post("/v1/session/return", json!({ "state": state, "error": "access_denied" })).await;
    assert_eq!(r.status, 403);

    // Every refusal is in the log, and what the provider wrote about a person is not.
    let log = admin.get("/v1/audit-log?limit=200").await.body;
    let refusals: Vec<&Value> = log["entries"].as_array().unwrap().iter().filter(|e| e["action"] == "sign_in.refused").collect();
    assert_eq!(refusals.len(), 17);
    assert!(!log.to_string().contains("private words"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_alone_never_opens_an_account(pool: PgPool) {
    let (app, admin, p, id) = ready(pool).await;
    // The administrator's own address, said by a directory that has never signed them in.
    sqlx::query("UPDATE platform.staff_user SET email = 'boss@tidewater.example.com' WHERE email = 'ada@example.com'").execute(&app.pool).await.unwrap();
    p.person(json!({ "sub": "u-mallory", "email": "boss@tidewater.example.com" }));
    let b = Browser::new(&app);
    let r = trip(&b, &p, "sign_in", Some(&id)).await;
    assert_eq!(r.status, 403);
    assert!(b.token().is_empty());

    // An invitation is good for the one provider it names.
    let desk = role(&app, "Front desk").await;
    let other = Provider::start().await;
    let second = add(&admin, &other, json!({ "name": "Other" })).await.body["id"].as_str().unwrap().to_string();
    other.person(json!({ "sub": "u-ada-2", "email": "ada2@tidewater.example.com" }));
    assert_eq!(trip(&admin, &other, "try", Some(&second)).await.status, 200);
    assert_eq!(admin.post(&format!("/v1/sign-in/providers/{second}/on"), json!({})).await.status, 200);
    let invite = json!({ "name": "Grace Lin", "email": "Grace@tidewater.example.com", "way": id, "roles": [{ "role_id": desk, "clubs": null }] });
    let made = admin.post("/v1/staff", invite).await;
    assert_eq!((made.status.as_u16(), &made.body["state"]), (201, &json!("invited")), "{}", made.body);
    other.person(json!({}));
    assert_eq!(trip(&Browser::new(&app), &other, "sign_in", Some(&second)).await.status, 403);
    p.person(json!({}));
    let grace = Browser::new(&app);
    assert_eq!(trip(&grace, &p, "sign_in", Some(&id)).await.status, 200);
    assert_eq!(grace.get("/v1/people").await.status, 200);
    // It was good once: another person with that address is not Grace.
    p.person(json!({ "sub": "u-impostor" }));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some(&id)).await.status, 403);

    // Grace adds the second one from the inside, and then it works. Nobody can take one that is taken.
    assert_eq!(trip(&grace, &other, "link", Some(&second)).await.status, 200);
    assert_eq!(trip(&Browser::new(&app), &other, "sign_in", Some(&second)).await.status, 200);
    assert_eq!(trip(&admin, &other, "link", Some(&second)).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn someone_new_waits_for_a_role_and_groups_can_give_one(pool: PgPool) {
    let (app, admin, p, id) = ready(pool).await;
    let grace = Browser::new(&app);
    assert_eq!(trip(&grace, &p, "sign_in", Some(&id)).await.status, 200);
    let me = grace.get("/v1/session").await;
    assert_eq!((me.status.as_u16(), &me.body["permissions"]), (200, &json!({})));
    let r = grace.get("/v1/people").await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("no_role")));
    let staff = admin.get("/v1/staff").await.body;
    assert!(staff.as_array().unwrap().iter().any(|s| s["name"] == "Grace Lin" && s["state"] == "waiting"));

    let desk = role(&app, "Front desk").await;
    let groups = format!("/v1/sign-in/providers/{id}/groups");
    let added = admin.post(&groups, json!({ "group_value": "club-desk", "label": "Club desk", "role_id": desk })).await;
    assert_eq!(added.status, 201, "{}", added.body);
    assert_eq!(grace.get("/v1/people").await.status, 200);
    let rule = added.body["groups"][0]["id"].as_str().unwrap();
    assert_eq!(admin.send("DELETE", &format!("{groups}/{rule}"), None, None).await.status, 200);
    assert_eq!(grace.get("/v1/people").await.status, 403);
}

async fn age(app: &App, minutes: i32) {
    sqlx::query("UPDATE platform.staff_identity SET checked_at = checked_at - make_interval(mins => $1), asked_at = NULL")
        .bind(minutes)
        .execute(&app.pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn someone_removed_from_the_directory_is_out_within_the_hour(pool: PgPool) {
    let (app, admin, p, id) = ready(pool).await;
    let desk = role(&app, "Front desk").await;
    admin.post(&format!("/v1/sign-in/providers/{id}/groups"), json!({ "group_value": "club-desk", "role_id": desk })).await;
    let grace = Browser::new(&app);
    trip(&grace, &p, "sign_in", Some(&id)).await;
    let asked = || p.says.lock().unwrap().asked;
    let before = asked();
    age(&app, 30).await;
    assert_eq!(grace.get("/v1/people").await.status, 200);
    assert_eq!(asked(), before);
    // From 40 minutes on it asks again, once, also when many requests come together.
    age(&app, 15).await;
    let (a, b, c) = tokio::join!(grace.get("/v1/people"), grace.get("/v1/clubs"), grace.get("/v1/session"));
    assert_eq!((a.status.as_u16(), b.status.as_u16(), c.status.as_u16()), (200, 200, 200));
    assert_eq!(asked(), before + 1);

    // Out of the group, and out of what it gave.
    p.person(json!({ "groups": [] }));
    age(&app, 61).await;
    assert_eq!(grace.get("/v1/people").await.status, 403);
    p.person(json!({}));
    age(&app, 61).await;
    assert_eq!(grace.get("/v1/people").await.status, 200);

    // No answer is not a yes.
    p.says.lock().unwrap().down = true;
    age(&app, 45).await;
    assert_eq!(grace.get("/v1/people").await.status, 200);
    age(&app, 20).await;
    let r = grace.get("/v1/people").await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("checking")));
    p.says.lock().unwrap().down = false;
    age(&app, 0).await;
    assert_eq!(grace.get("/v1/people").await.status, 200);

    p.says.lock().unwrap().gone = true;
    age(&app, 61).await;
    let r = grace.get("/v1/people").await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("signed_out")));
    assert!(admin.get("/v1/audit-log").await.body.to_string().contains("session.ended_by_directory"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_provider_without_a_pass_asks_the_person_each_hour(pool: PgPool) {
    let (app, _, p, id) = ready(pool).await;
    p.says.lock().unwrap().no_pass = true;
    let grace = Browser::new(&app);
    trip(&grace, &p, "sign_in", Some(&id)).await;
    age(&app, 61).await;
    assert_eq!(grace.get("/v1/session").await.body["type"], "locked");
    assert_eq!(trip(&grace, &p, "again", None).await.status, 200);
    assert_eq!(grace.get("/v1/session").await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_idle_or_locked_screen_opens_only_for_the_same_person(pool: PgPool) {
    let (app, _, p, id) = ready(pool).await;
    let grace = Browser::new(&app);
    trip(&grace, &p, "sign_in", Some(&id)).await;
    let copied = Browser::new(&app);
    *copied.cookies.lock().unwrap() = grace.cookies.lock().unwrap().clone();

    sqlx::query("UPDATE platform.staff_session SET last_seen_at = now() - interval '31 minutes'").execute(&app.pool).await.unwrap();
    for _ in 0..2 {
        let r = grace.get("/v1/session").await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("locked")));
    }
    p.person(json!({ "sub": "u-ben", "email": "ben@tidewater.example.com" }));
    assert_eq!(trip(&grace, &p, "again", None).await.status, 403);
    assert_eq!(grace.get("/v1/session").await.body["type"], "locked");
    // The sign-in page has to have really asked.
    p.person(json!({ "auth_time": chrono::Utc::now().timestamp() - 3600 }));
    assert_eq!(trip(&grace, &p, "again", None).await.status, 403);
    p.person(json!({}));
    let old = grace.token();
    assert_eq!(trip(&grace, &p, "again", None).await.status, 200);
    assert_ne!(grace.token(), old);
    assert_eq!(grace.get("/v1/session").await.status, 200);
    // A copy of the old cookie is worth nothing now.
    assert_eq!(copied.get("/v1/session").await.status, 401);

    assert_eq!(grace.post("/v1/session/lock", json!({})).await.status, 204);
    assert_eq!(grace.get("/v1/people").await.body["type"], "locked");
    let mut quiet = Client::new(&app).with("cookie", &format!("harbor={}", grace.token())).with("x-harbor-quiet", "1");
    assert_eq!(trip(&grace, &p, "again", None).await.status, 200);
    quiet.headers[0].1 = format!("harbor={}", grace.token());
    // A page that only refreshes itself does not count as use.
    sqlx::query("UPDATE platform.staff_session SET last_seen_at = now() - interval '10 minutes'").execute(&app.pool).await.unwrap();
    let seen = async || {
        sqlx::query_scalar::<_, bool>("SELECT bool_or(last_seen_at > now() - interval '1 minute') FROM platform.staff_session")
            .fetch_one(&app.pool)
            .await
            .unwrap()
    };
    quiet.get("/v1/session").await;
    assert!(!seen().await);
    grace.get("/v1/session").await;
    assert!(seen().await);

    // A working day is the most.
    sqlx::query("UPDATE platform.staff_session SET expires_at = now()").execute(&app.pool).await.unwrap();
    assert_eq!(grace.get("/v1/session").await.body["type"], "signed_out");
    assert_eq!(grace.post("/v1/session/begin", json!({ "purpose": "again", "address": HOME })).await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn signing_in_always_makes_a_new_session_and_ends_the_old_one(pool: PgPool) {
    let (app, _, p, id) = ready(pool).await;
    let b = Browser::new(&app);
    // A cookie someone planted is not taken over.
    let planted = "p".repeat(43);
    b.cookies.lock().unwrap().insert("harbor".into(), planted.clone());
    trip(&b, &p, "sign_in", Some(&id)).await;
    let first = b.token();
    assert_ne!(first, planted);
    trip(&b, &p, "sign_in", Some(&id)).await;
    assert_ne!(b.token(), first);
    assert_eq!(Client::new(&app).with("cookie", &format!("harbor={first}")).get("/v1/session").await.status, 401);

    // Sessions are listed, and can be ended from elsewhere. Someone else's cannot.
    let elsewhere = Browser::new(&app);
    trip(&elsewhere, &p, "sign_in", Some(&id)).await;
    let mine = elsewhere.get("/v1/session/profile").await.body;
    let open = mine["sessions"].as_array().unwrap();
    assert_eq!((open.len(), &open[0]["here"], &open[0]["device"]), (2, &json!(true), &json!("Safari on a Mac")));
    let other = format!("/v1/session/open/{}", open[1]["id"].as_str().unwrap());
    let ben = Browser::staff(&app, "ben@example.com", &[("Front desk", None)]).await;
    assert_eq!(ben.send("DELETE", &other, None, None).await.status, 404);
    assert_eq!(b.get("/v1/session").await.status, 200);
    assert_eq!(elsewhere.send("DELETE", &other, None, None).await.status, 204);
    assert_eq!(b.get("/v1/session").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_site_cannot_do_anything_with_a_session(pool: PgPool) {
    let (app, admin, _, id) = ready(pool).await;
    let cookie = format!("harbor={}", admin.token());
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut asked = 0;
    for (path, methods) in spec["paths"].as_object().unwrap() {
        // How an app trades its own codes. It takes no session.
        if path.starts_with("/v1/oauth/") {
            continue;
        }
        // Whoever has a link to sign or to pay with, a code to stop news or the key of a machine needs no session, so one adds nothing.
        let no_session = ["/v1/machine/", "/v1/sign/", "/v1/unsubscribe/", "/v1/method-links/"].iter().any(|p| path.starts_with(p))
            || path == "/v1/sign"
            || path.ends_with("/word");
        // A member's own routes do not look at a session at all.
        let refused = if path == "/v1/me" || path.starts_with("/v1/me/") { 401 } else { 403 };
        let path = path.replace("{id}", &id).replace("{rule}", &id);
        for method in methods.as_object().unwrap().keys().filter(|m| *m != "get") {
            let ask = async |c: Client| {
                c.send(&method.to_uppercase(), &path, Some(json!({ "token": "x", "state": "x", "purpose": "sign_in", "address": HOME }))).await
            };
            let r = ask(Client::new(&app).with("cookie", &cookie)).await;
            if no_session {
                let without = ask(Client::new(&app)).await;
                assert_eq!((r.status, &r.body), (without.status, &without.body), "{method} {path} looks at a session");
                assert!(r.status.is_client_error(), "{method} {path}: {}", r.status);
            } else {
                assert_eq!(r.status, refused, "{method} {path}");
            }
            asked += 1;
        }
    }
    assert!(asked > 25, "{asked}");
    assert_eq!(admin.get("/v1/session").await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn proof_of_a_second_step_is_insisted_on(pool: PgPool) {
    let (app, admin, p, id) = ready(pool).await;
    let version = admin.get("/v1/sign-in/providers").await.body[0]["version"].as_i64();
    let path = format!("/v1/sign-in/providers/{id}");
    assert_eq!(admin.send("PATCH", &path, version, Some(json!({ "proof": { "claim": "amr", "values": ["mfa"] } }))).await.status, 200);
    p.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com", "amr": ["pwd"] }));
    assert_eq!(trip(&admin, &p, "try", Some(&id)).await.status, 403);
    p.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com" }));
    assert_eq!(trip(&admin, &p, "try", Some(&id)).await.status, 200);
    assert_eq!(admin.post(&format!("{path}/on"), json!({})).await.status, 200);
    p.person(json!({ "amr": ["pwd"] }));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some(&id)).await.status, 403);
    p.person(json!({}));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some(&id)).await.status, 200);
}

/// The same install as on AWS, where people have password accounts and links do not work.
fn with_passwords(mut app: App, p: &Provider) -> App {
    let page = PasswordPage {
        authorize_url: format!("{}/authorize", p.issuer),
        sign_out_url: format!("{HOME}/out"),
        add_passkey_url: format!("{HOME}/passkey"),
        client_id: CLIENT.into(),
    };
    let harbor::files::Files::Folder(folder) = &app.files else { panic!() };
    let kept = Kept {
        kind: "password".into(),
        issuer: p.issuer.clone(),
        client_id: CLIENT.into(),
        authorize_url: page.authorize_url.clone(),
        token_url: format!("{}/token", p.issuer),
        keys_url: format!("{}/keys", p.issuer),
        person_url: None,
        in_form: false,
        secret: Some(SECRET.into()),
    };
    app.directory = Some(Arc::new(Directory::new(Keep::Folder(folder.join("secrets")), Accounts::None, Some(kept), true).unwrap()));
    app.sign_in = Arc::new(Install { password: Some(page), links: false, first_admin: Some("Grace@Tidewater.example.com".into()) });
    app
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_administrator_comes_in_once(pool: PgPool) {
    let p = Provider::start().await;
    let app = with_passwords(app(pool), &p);
    assert_eq!(Browser::new(&app).post("/v1/session", json!({ "token": "x" })).await.status, 404);
    // Someone else first: no use, and it does not use the way in up.
    p.person(json!({ "sub": "u-eve", "email": "eve@tidewater.example.com" }));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some("password")).await.status, 403);
    p.person(json!({ "email_verified": false }));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some("password")).await.status, 403);
    p.person(json!({}));
    let grace = Browser::new(&app);
    assert_eq!(trip(&grace, &p, "sign_in", Some("password")).await.status, 200);
    let me = grace.get("/v1/session").await.body;
    assert_eq!((&me["permissions"]["staff.manage"], &me["way"]["id"]), (&Value::Null, &json!("password")));
    assert!(me["permissions"].as_object().unwrap().contains_key("staff.manage"));

    // It worked once. The same address from another account is nobody now, even with no administrator left.
    sqlx::query("DELETE FROM platform.staff_session").execute(&app.pool).await.unwrap();
    p.person(json!({ "sub": "u-second" }));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some("password")).await.status, 403);

    // Signing out also ends it at the sign-in page.
    p.person(json!({}));
    trip(&grace, &p, "sign_in", Some("password")).await;
    assert_eq!(grace.send("DELETE", "/v1/session", None, None).await.body["go_to"], format!("{HOME}/out"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_way_in_stays_on(pool: PgPool) {
    let (mut app, admin, p, id) = ready(pool).await;
    // Without links or passwords, the provider is all there is.
    app.sign_in = Arc::default();
    let only = Browser::new(&app);
    *only.cookies.lock().unwrap() = admin.cookies.lock().unwrap().clone();
    assert_eq!(only.post(&format!("/v1/sign-in/providers/{id}/off"), json!({})).await.status, 409);
    assert_eq!(only.send("DELETE", &format!("/v1/sign-in/providers/{id}"), None, None).await.status, 409);
    p.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com" }));
    assert_eq!(trip(&Browser::new(&app), &p, "sign_in", Some(&id)).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn serious_actions_need_a_fresh_sign_in(pool: PgPool) {
    let (app, admin, p, id) = ready(pool).await;
    p.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com" }));
    let ada = Browser::new(&app);
    trip(&ada, &p, "sign_in", Some(&id)).await;
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&app.pool).await.unwrap();
    let desk = role(&app, "Front desk").await;
    let actions = [
        ("POST", "/v1/exports".to_string(), json!({})),
        ("POST", "/v1/roles".into(), json!({ "name": "X", "permissions": ["people.read"] })),
        ("POST", "/v1/keys".into(), json!({ "name": "X", "permissions": ["people.read"] })),
        ("POST", "/v1/staff".into(), json!({ "name": "X", "email": "x@tidewater.example.com", "way": id, "roles": [] })),
        ("POST", format!("/v1/sign-in/providers/{id}/off"), json!({})),
        ("POST", format!("/v1/sign-in/providers/{id}/groups"), json!({ "group_value": "x", "role_id": desk })),
        ("PUT", "/v1/sign-in/settings".into(), json!({ "idle_minutes": 20, "session_hours": 10 })),
    ];
    for (method, path, body) in &actions {
        let r = ada.send(method, path, Some(1), Some(body.clone())).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")), "{path}");
    }
    assert_eq!(ada.get("/v1/people").await.status, 200);
    assert_eq!(trip(&ada, &p, "again", None).await.status, 200);
    for (method, path, body) in actions.iter().filter(|a| !a.1.ends_with("/off")) {
        let r = ada.send(method, path, Some(1), Some(body.clone())).await;
        assert!(r.status.is_success(), "{path} {}", r.body);
    }
    drop(admin);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_change_is_in_the_activity_list(pool: PgPool) {
    let (app, admin, _p, id) = ready(pool).await;
    let before = admin.get("/v1/audit-log?limit=200").await.body["entries"].as_array().unwrap().len();
    let desk = role(&app, "Front desk").await;
    let club = role(&app, "Club manager").await;
    let id_of = |r: &Reply| r.body["id"].as_str().unwrap_or_default().to_string();
    let provider = format!("/v1/sign-in/providers/{id}");

    let made = admin.post("/v1/roles", json!({ "name": "Trainer", "about": "", "permissions": ["schedule.read"] })).await;
    let trainer = format!("/v1/roles/{}", id_of(&made));
    let more = json!({ "name": "Trainer", "about": "", "permissions": ["schedule.read", "people.read"] });
    let invite = json!({ "name": "Ben", "email": "ben@example.com", "way": "link", "roles": [{ "role_id": desk, "clubs": null }] });
    let ben = admin.post("/v1/staff", invite).await;
    let path = format!("/v1/staff/{}", id_of(&ben));
    let group = admin.post(&format!("{provider}/groups"), json!({ "group_value": "g1", "label": "Desk", "role_id": desk, "clubs": null })).await;
    let key = admin.post("/v1/keys", json!({ "name": "Website", "permissions": ["content.read"] })).await;
    let settings = admin.get("/v1/sign-in/settings").await;
    assert_eq!(settings.status, 200);
    let version: i32 = sqlx::query_scalar("SELECT version FROM platform.sign_in_provider").fetch_one(&app.pool).await.unwrap();

    let steps = [
        ("PUT", trainer.clone(), Some(1), Some(more), "role.changed"),
        ("DELETE", trainer, None, None, "role.removed"),
        ("PATCH", path.clone(), Some(1), Some(json!({ "roles": [{ "role_id": club, "clubs": null }] })), "staff.changed"),
        ("DELETE", format!("{path}/sessions"), None, None, "staff.signed_out"),
        ("PATCH", path.clone(), Some(2), Some(json!({ "off": true })), "staff.off"),
        ("PATCH", path, Some(3), Some(json!({ "off": false })), "staff.on"),
        ("DELETE", format!("{provider}/groups/{}", group.body["groups"][0]["id"].as_str().unwrap()), None, None, "group_rule.removed"),
        ("PATCH", provider.clone(), Some(version.into()), Some(json!({ "name": "Tidewater staff" })), "provider.changed"),
        ("POST", format!("{provider}/off"), None, None, "provider.off"),
        ("POST", format!("{provider}/on"), None, None, "provider.on"),
        ("DELETE", provider, None, None, "provider.removed"),
        ("DELETE", format!("/v1/keys/{}", id_of(&key)), None, None, "key.revoked"),
        ("PUT", "/v1/sign-in/settings".into(), Some(1), Some(json!({ "idle_minutes": 15, "session_hours": 8 })), "sign_in.settings_changed"),
    ];
    let mut expected = vec!["role.added", "staff.invited", "group_rule.added", "key.made"];
    for (method, path, version, body, action) in steps {
        let r = admin.send(method, &path, version, body).await;
        assert!(r.status.is_success(), "{action}: {} {}", r.status, r.body);
        expected.push(action);
    }
    let log = admin.get("/v1/audit-log?limit=200").await.body;
    // The newest come first, so what the set up wrote is at the end.
    let entries = log["entries"].as_array().unwrap();
    let new = &entries[..entries.len() - before];
    for action in expected {
        let lines: Vec<&Value> = new.iter().filter(|e| e["action"] == action).collect();
        assert_eq!(lines.len(), 1, "{action}");
        assert_eq!(lines[0]["actor"]["kind"], "staff", "{action}");
        assert!(lines[0]["actor"]["name"].is_string(), "{action}");
        assert!(lines[0]["subject_name"].is_string() || action == "sign_in.settings_changed", "{action}");
    }
}
