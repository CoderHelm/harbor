#![allow(dead_code, clippy::unwrap_used)]

//! Staff who have to come in with the company directory, and the one administrator who still can without it.

mod common;
mod routes;

use std::collections::BTreeSet;

use common::provider::{CLIENT, HOME, Provider, SECRET, trip, with_passwords};
use common::{Browser, Client, Reply, app};
use harbor::app::{App, Job};
use harbor::auth::PERMISSIONS;
use routes::{Asks, NOBODY};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Grace is the administrator and has a password and a directory account. Ada is one too, with the directory only.
/// Ben works at the front desk and has only a password.
struct Club {
    app: App,
    passwords: Provider,
    directory: Provider,
    id: String,
    grace: Browser,
    ada: Browser,
    ben: Browser,
}

async fn exec(app: &App, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&app.pool).await.unwrap();
}

async fn id_of(app: &App, email: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM platform.staff_user WHERE email = $1").bind(email).fetch_one(&app.pool).await.unwrap()
}

async fn role(app: &App, name: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM platform.role WHERE name = $1").bind(name).fetch_one(&app.pool).await.unwrap()
}

async fn give(app: &App, email: &str, role: &str) {
    sqlx::query("INSERT INTO platform.role_grant (staff_user_id, role_id) SELECT u.id, r.id FROM platform.staff_user u, platform.role r WHERE u.email = $1 AND r.name = $2")
        .bind(email)
        .bind(role)
        .execute(&app.pool)
        .await
        .unwrap();
}

impl Club {
    async fn open(pool: PgPool) -> Self {
        let (passwords, directory) = (Provider::start().await, Provider::start().await);
        let app = with_passwords(app(pool), &passwords);
        let grace = Browser::new(&app);
        assert_eq!(trip(&grace, &passwords, "sign_in", Some("password")).await.status, 200);
        let added = grace
            .post(
                "/v1/sign-in/providers",
                json!({ "kind": "openid", "name": "Tidewater", "issuer": directory.issuer, "client_id": CLIENT, "client_secret": SECRET, "address": HOME,
                    "domains": ["tidewater.example.com"], "groups_claim": "groups" }),
            )
            .await;
        assert_eq!(added.status, 201, "{}", added.body);
        let id = added.body["id"].as_str().unwrap().to_string();
        directory.person(json!({ "sub": "d-grace" }));
        assert_eq!(trip(&grace, &directory, "try", Some(&id)).await.status, 200);
        assert_eq!(grace.post(&format!("/v1/sign-in/providers/{id}/on"), json!({})).await.status, 200);
        let it = Self { ada: Browser::new(&app), ben: Browser::new(&app), app, passwords, directory, id, grace };
        it.with_directory(&it.ada, "ada").await;
        give(&it.app, "ada@tidewater.example.com", "Administrator").await;
        exec(
            &it.app,
            "INSERT INTO platform.staff_user (id, email, name, invited_to) VALUES (gen_random_uuid(), 'ben@tidewater.example.com', 'Ben Ode', 'password')",
        )
        .await;
        give(&it.app, "ben@tidewater.example.com", "Front desk").await;
        assert_eq!(it.password(&it.ben, "ben").await.status, 200);
        it
    }

    fn who(prefix: &str, name: &str) -> Value {
        json!({ "sub": format!("{prefix}-{name}"), "email": format!("{name}@tidewater.example.com"), "name": name })
    }

    async fn with_directory(&self, b: &Browser, name: &str) -> Reply {
        self.directory.person(Self::who("d", name));
        trip(b, &self.directory, "sign_in", Some(&self.id)).await
    }

    async fn password(&self, b: &Browser, name: &str) -> Reply {
        // The first administrator came in as whom the sign-in page says by itself.
        self.passwords.person(if name == "grace" { json!({}) } else { Self::who("p", name) });
        trip(b, &self.passwords, "sign_in", Some("password")).await
    }

    /// Changes the rule as this person.
    async fn rule(&self, by: &Browser, directory_only: bool, emergency: Option<Uuid>) -> Reply {
        let version: i32 = sqlx::query_scalar("SELECT rule_version FROM platform.sign_in_setting").fetch_one(&self.app.pool).await.unwrap();
        by.send("PUT", "/v1/sign-in/rule", Some(version.into()), Some(json!({ "directory_only": directory_only, "emergency_id": emergency }))).await
    }

    async fn needs(&self, by: &Browser, name: &str, needs: bool) -> Reply {
        let (id, version): (Uuid, i32) =
            sqlx::query_as("SELECT id, version FROM platform.role WHERE name = $1").bind(name).fetch_one(&self.app.pool).await.unwrap();
        by.send("PUT", &format!("/v1/roles/{id}/directory"), Some(version.into()), Some(json!({ "needs_directory": needs }))).await
    }

    async fn directory_only(&self) -> Uuid {
        let grace = id_of(&self.app, "grace@tidewater.example.com").await;
        let r = self.rule(&self.ada, true, Some(grace)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        grace
    }
}

fn why(r: &Reply) -> (u16, &str) {
    (r.status.as_u16(), r.body["type"].as_str().unwrap_or_default())
}

fn permissions(r: &Reply) -> BTreeSet<&str> {
    r.body["permissions"].as_object().unwrap().keys().map(String::as_str).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_changes_until_somebody_switches_it_on(pool: PgPool) {
    let c = Club::open(pool).await;
    let options = c.ben.get("/v1/session/options").await.body;
    assert_eq!(options["ways"].as_array().unwrap().len(), 2);
    assert_eq!((&options["emergency"], &options["not_answering"]), (&Value::Null, &json!([])));
    let rule = c.ada.get("/v1/sign-in/rule").await.body;
    assert_eq!((&rule["directory_only"], &rule["emergency"], &rule["needs_emergency"]), (&json!(false), &Value::Null, &json!(false)));
    assert!(c.ada.get("/v1/roles").await.body["roles"].as_array().unwrap().iter().all(|r| r["needs_directory"] == false));
    // Whoever has a password comes in, and stays for as long as before.
    let me = c.ben.get("/v1/session").await;
    assert_eq!((&me.body["emergency"], &me.body["waiting_roles"], &me.body["notices"]), (&json!(false), &json!([]), &json!([])));
    assert!(permissions(&me).contains("people.read"));
    assert_eq!(c.grace.get("/v1/session").await.body["emergency"], false);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn with_the_directory_only_nobody_else_comes_in(pool: PgPool) {
    let c = Club::open(pool).await;
    let grace = id_of(&c.app, "grace@tidewater.example.com").await;
    let ada = id_of(&c.app, "ada@tidewater.example.com").await;
    // A password does not switch it on, not even of an administrator, and nobody without all rights does.
    assert_eq!(why(&c.rule(&c.grace, true, Some(grace)).await), (403, "directory_needed"));
    assert_eq!(why(&c.rule(&c.ben, true, Some(grace)).await), (403, "forbidden"));
    // It takes somebody who can still come in later: one who used a password before.
    assert_eq!(c.rule(&c.ada, true, None).await.status, 422);
    assert_eq!(c.rule(&c.ada, true, Some(ada)).await.status, 422);
    assert_eq!(c.rule(&c.ada, true, Some(id_of(&c.app, "ben@tidewater.example.com").await)).await.status, 422);
    exec(&c.app, "UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(why(&c.rule(&c.ada, true, Some(grace)).await), (403, "prove_again"));
    exec(&c.app, "UPDATE platform.staff_session SET proved_at = now()").await;
    let before = c.ada.get("/v1/sign-in/rule").await.body;
    assert_eq!((&before["left_out"], &before["can_be_emergency"][0]["id"]), (&json!(1), &json!(grace)));
    let left = c.ada.get("/v1/staff/page?where=only_password:is:yes").await.body;
    assert_eq!((left["rows"].as_array().unwrap().len(), &left["rows"][0]["name"]), (1, &json!("Ben Ode")));

    c.directory_only().await;
    // Whoever came in with a password is out at once, and the others are not.
    assert_eq!(c.ben.get("/v1/session").await.status, 401);
    assert_eq!(c.grace.get("/v1/session").await.status, 401);
    assert_eq!(c.ada.get("/v1/people").await.status, 200);
    let r = c.password(&Browser::new(&c.app), "ben").await;
    assert_eq!(why(&r), (403, "refused"));
    let options = c.ben.get("/v1/session/options").await.body;
    assert_eq!((options["ways"].as_array().unwrap().len(), &options["ways"][0]["id"], &options["emergency"]), (1, &json!(c.id), &json!("password")));
    assert!(!options.to_string().contains("Grace"), "nobody outside learns who it is");
    // A session that slipped in while the rule was saved is worth nothing either.
    exec(&c.app, "UPDATE platform.staff_session SET ended_at = NULL").await;
    assert_eq!(c.ben.get("/v1/session").await.status, 401);
    assert_eq!(
        why(&c.ada.post("/v1/staff", json!({ "name": "X", "email": "x@tidewater.example.com", "way": "password", "roles": [] })).await),
        (422, "invalid")
    );

    // What it stands on stays: the last directory, and the emergency administrator with their role and access.
    assert_eq!(c.ada.post(&format!("/v1/sign-in/providers/{}/off", c.id), json!({})).await.status, 409);
    assert_eq!(c.ada.send("DELETE", &format!("/v1/sign-in/providers/{}", c.id), None, None).await.status, 409);
    let path = format!("/v1/staff/{grace}");
    assert_eq!(c.ada.send("PATCH", &path, Some(1), Some(json!({ "off": true }))).await.status, 409);
    assert_eq!(c.ada.send("PATCH", &path, Some(1), Some(json!({ "roles": [] }))).await.status, 409);
    assert_eq!(c.rule(&c.ada, true, None).await.status, 422);

    // Off again, everything is as it was.
    assert_eq!(c.rule(&c.ada, false, Some(grace)).await.status, 200);
    assert_eq!(c.password(&c.ben, "ben").await.status, 200);
    let me = Browser::new(&c.app);
    assert_eq!(c.password(&me, "grace").await.status, 200);
    assert!(permissions(&me.get("/v1/session").await).len() > 10);
}

/// All that the emergency administrator may ask for. Kept apart from the list in the program, so that one more there is seen here.
const EMERGENCY: [&str; 20] = [
    "readSession",
    "readProfile",
    "lockSession",
    "endSession",
    "listClubs",
    "listClubClocks",
    "listRoles",
    "changeRoleDirectory",
    "listStaff",
    "pageStaff",
    "markStaff",
    "changeStaff",
    "endStaffSessions",
    "readSignInSettings",
    "listProviders",
    "changeProvider",
    "readSignInRule",
    "saveSignInRule",
    "readAuditLog",
    // Ends the session and asks nobody who it is.
    "signOut",
];

/// Every route: its method and path by name.
fn addresses() -> Vec<(String, String, String)> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut all = Vec::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        let filled = path.split('/').map(|part| match part {
            "{day}" => "2030-01-07",
            "{width}" => "320",
            part if part.starts_with('{') => NOBODY,
            part => part,
        });
        let path = filled.collect::<Vec<_>>().join("/");
        for (method, about) in methods.as_object().unwrap() {
            all.push((about["operationId"].as_str().unwrap().to_string(), method.to_uppercase(), path.clone()));
        }
    }
    all
}

async fn ask(b: &Browser, all: &[(String, String, String)], name: &str, body: &Value) -> Reply {
    let (_, method, path) = all.iter().find(|a| a.0 == name).unwrap();
    let path = body.as_str().map_or(path.clone(), |q| format!("{path}?{q}"));
    b.send(method, &path, Some(1), (method != "GET").then(|| body.clone())).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_emergency_administrator_only_repairs_the_sign_in(pool: PgPool) {
    let c = Club::open(pool).await;
    let grace = c.directory_only().await;
    let b = Browser::new(&c.app);
    assert_eq!(c.password(&b, "grace").await.status, 200);
    let me = b.get("/v1/session").await;
    assert_eq!(me.body["emergency"], true);
    exec(&c.app, "UPDATE platform.setup_now SET left_now = 3, finished = false").await;
    assert!(b.get("/v1/session").await.body["setup"].is_null() && c.ada.get("/v1/session").await.body["setup"]["left"] == 3);
    assert_eq!(permissions(&me), BTreeSet::from(["audit.read", "settings.manage", "staff.manage"]));
    let left = me.body["expires_at"].as_str().unwrap().parse::<chrono::DateTime<chrono::Utc>>().unwrap() - chrono::Utc::now();
    assert!(left.num_minutes() < 61, "{left}");

    let all = addresses();
    for (name, asks, body) in routes::all() {
        // These two are asked for below. One of them would lock this session.
        if asks == Asks::Nothing || ["lockSession", "changeStaff"].contains(&name) {
            continue;
        }
        let r = ask(&b, &all, name, &body).await;
        if asks == Asks::ItsOwnKey {
            assert!(matches!(r.status.as_u16(), 401 | 404), "{name}: {} {}", r.status, r.body);
            continue;
        }
        assert_eq!(why(&r) == (403, "emergency"), !EMERGENCY.contains(&name), "{name}: {} {}", r.status, r.body);
        assert_ne!(r.status, 401, "{name}");
    }

    // Even what is on the list does no more than it has to.
    let ben = format!("/v1/staff/{}", id_of(&c.app, "ben@tidewater.example.com").await);
    let ada = format!("/v1/staff/{}", id_of(&c.app, "ada@tidewater.example.com").await);
    let everything = role(&c.app, "Administrator").await;
    for (path, body) in [
        (&ben, json!({ "roles": [{ "role_id": everything, "clubs": null }] })),
        (&ben, json!({ "name": "Somebody" })),
        (&ben, json!({ "off": false })),
        (&ada, json!({ "off": true })),
    ] {
        assert_eq!(why(&b.send("PATCH", path, Some(1), Some(body.clone())).await), (403, "emergency"), "{body}");
    }
    assert_eq!(b.send("PATCH", &ben, Some(1), Some(json!({ "off": true }))).await.status, 200);
    assert_eq!(b.send("DELETE", &format!("{ada}/sessions"), None, None).await.status, 200);
    assert_eq!(c.ada.get("/v1/session").await.status, 401);

    // The directory gets a new secret and nothing else, and no account of somebody else's choosing.
    let provider = format!("/v1/sign-in/providers/{}", c.id);
    let version = b.get("/v1/sign-in/providers").await.body[0]["version"].as_i64();
    assert_eq!(why(&b.send("PATCH", &provider, version, Some(json!({ "domains": ["evil.example"] }))).await), (403, "emergency"));
    assert_eq!(why(&b.send("PATCH", &provider, version, Some(json!({ "client_id": "x", "client_secret": SECRET }))).await), (403, "emergency"));
    assert_eq!(b.send("PATCH", &provider, version, Some(json!({ "client_secret": SECRET }))).await.status, 200);
    let link = b.post("/v1/session/begin", json!({ "purpose": "link", "way": c.id, "address": HOME })).await;
    assert_eq!(why(&link), (403, "emergency"));
    c.directory.person(Club::who("d", "mallory"));
    assert_eq!(trip(&b, &c.directory, "try", Some(&c.id)).await.status, 200);
    let added: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.staff_identity WHERE subject = 'd-mallory')").fetch_one(&c.app.pool).await.unwrap();
    assert!(!added, "trying the directory must not hand the emergency account to whoever tried it");

    // The password alone cannot be handed on, and switching the rule off opens nothing before the next sign in.
    let ada = id_of(&c.app, "ada@tidewater.example.com").await;
    assert_eq!(why(&c.rule(&b, true, Some(ada)).await), (403, "emergency"));
    assert_eq!(why(&c.rule(&b, false, Some(ada)).await), (403, "emergency"));
    assert_eq!(c.rule(&b, false, Some(grace)).await.status, 200);
    assert_eq!(why(&b.get("/v1/people").await), (403, "emergency"));
    assert_eq!(b.get("/v1/session").await.body["emergency"], true);
    assert_eq!(c.password(&b, "grace").await.status, 200);
    assert_eq!(b.get("/v1/people").await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_administrator_is_told_until_they_have_read_it(pool: PgPool) {
    let c = Club::open(pool).await;
    let grace = c.directory_only().await;
    exec(&c.app, "INSERT INTO people.person (id, first_name, last_name) VALUES (gen_random_uuid(), 'Private', 'Member')").await;
    exec(&c.app, "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id) SELECT gen_random_uuid(), '{}', 'person.changed', 'person', id, id FROM people.person").await;
    let b = Browser::new(&c.app);
    c.password(&b, "grace").await;
    let notices = c.ada.get("/v1/session").await.body["notices"].clone();
    assert_eq!((notices.as_array().unwrap().len(), &notices[0]["what"], &notices[0]["name"]), (1, &json!("signed_in"), &json!("Grace Lin")));
    assert_eq!((&notices[0]["own"], &notices[0]["used_before"]), (&json!(false), &json!(0)));
    // Whoever used it cannot make it disappear, and staff without all rights do not see it.
    assert_eq!(why(&b.post("/v1/sign-in/emergency/read", json!({ "id": notices[0]["id"] })).await), (403, "emergency"));
    c.directory.person(Club::who("d", "ola"));
    let ola = Browser::new(&c.app);
    trip(&ola, &c.directory, "sign_in", Some(&c.id)).await;
    give(&c.app, "ola@tidewater.example.com", "Front desk").await;
    assert_eq!(ola.get("/v1/session").await.body["notices"], json!([]));
    // What they read under Activity holds nobody's membership.
    let read = b.get("/v1/audit-log?limit=200").await.body;
    assert!(read.to_string().contains("emergency.signed_in") && !read.to_string().contains("person.changed"));
    assert!(c.ada.get("/v1/audit-log?limit=200").await.body.to_string().contains("person.changed"));

    assert_eq!(c.ada.post("/v1/sign-in/emergency/read", json!({ "id": notices[0]["id"] })).await.status, 204);
    assert_eq!(c.ada.get("/v1/session").await.body["notices"], json!([]));
    let other = Browser::new(&c.app);
    c.with_directory(&other, "grace").await;
    let own = other.get("/v1/session").await.body["notices"].clone();
    assert_eq!((own.as_array().unwrap().len(), &own[0]["own"]), (1, &json!(true)));

    // Resetting their second step is told in the same way, and takes the directory.
    let reset = c.ada.post(&format!("/v1/staff/{grace}/second-step"), json!({})).await;
    assert_eq!(reset.status, 202, "{}", reset.body);
    assert_eq!(b.get("/v1/session").await.status, 401);
    let notices = c.ada.get("/v1/session").await.body["notices"].clone();
    assert_eq!((&notices[0]["what"], &notices[0]["by"], &notices[0]["name"]), (&json!("second_step_reset"), &json!("ada"), &json!("Grace Lin")));
    assert_eq!((&notices[0]["own"], &notices[0]["used_before"]), (&json!(true), &json!(1)));
    // Naming somebody else ends what is open.
    c.password(&b, "grace").await;
    exec(&c.app, "INSERT INTO platform.staff_identity (id, staff_user_id, issuer, subject, email) SELECT gen_random_uuid(), id, 'x', 'p-ada', email FROM platform.staff_user WHERE name = 'ada'").await;
    assert_eq!(c.rule(&c.ada, true, Some(id_of(&c.app, "ada@tidewater.example.com").await)).await.status, 200);
    assert_eq!(b.get("/v1/session").await.status, 401);
    assert_eq!(why(&c.password(&b, "grace").await), (403, "refused"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_role_that_needs_the_directory_waits_for_it(pool: PgPool) {
    let c = Club::open(pool).await;
    let r = c.needs(&c.ada, "Finance", true).await;
    assert_eq!((r.status.as_u16(), &r.body["needs_directory"]), (200, &json!(true)));
    give(&c.app, "ben@tidewater.example.com", "Finance").await;
    let roles = c.ada.get("/v1/roles").await.body;
    assert_eq!(roles["roles"].as_array().unwrap().iter().find(|r| r["name"] == "Finance").unwrap()["without_directory"], 1);

    // The other role still counts.
    let me = c.ben.get("/v1/session").await;
    assert_eq!(me.body["waiting_roles"], json!(["Finance"]));
    assert!(permissions(&me).contains("bookings.write") && !permissions(&me).contains("audit.read"));
    let r = c.ben.get("/v1/audit-log").await;
    assert_eq!(why(&r), (403, "directory_needed"));
    assert!(r.body["detail"].as_str().unwrap().contains("Finance"));
    exec(&c.app, "DELETE FROM platform.role_grant g USING platform.role r WHERE r.id = g.role_id AND r.name = 'Front desk'").await;
    assert_eq!(why(&c.ben.get("/v1/people").await), (403, "directory_needed"));
    assert_eq!(c.ben.get("/v1/session/profile").await.status, 200);

    // Whoever has the password cannot bring a directory account of their own. The one with the same address is taken.
    c.directory.person(Club::who("d", "mallory"));
    assert_eq!(why(&trip(&c.ben, &c.directory, "link", Some(&c.id)).await), (403, "refused"));
    c.directory.person(Club::who("d", "ben"));
    assert_eq!(trip(&c.ben, &c.directory, "link", Some(&c.id)).await.status, 200);
    assert_eq!(why(&c.ben.get("/v1/people").await), (403, "directory_needed"), "having it is not coming in with it");
    assert_eq!(c.with_directory(&c.ben, "ben").await.status, 200);
    assert_eq!(c.ben.get("/v1/audit-log").await.status, 200);

    // The same for a role that comes from a group, and a key goes on as before.
    c.directory.person(Club::who("d", "ola"));
    let ola = Browser::new(&c.app);
    trip(&ola, &c.directory, "sign_in", Some(&c.id)).await;
    let finance = role(&c.app, "Finance").await;
    let added = c.ada.post(&format!("/v1/sign-in/providers/{}/groups", c.id), json!({ "group_value": "club-desk", "role_id": finance })).await;
    assert_eq!(added.status, 201, "{}", added.body);
    assert_eq!(ola.get("/v1/audit-log").await.status, 200);
    let key = common::with_key(&c.app, &["audit.read"]).await;
    assert_eq!(key.get("/v1/audit-log").await.status, 200);
    // The last directory stays while a role needs one.
    assert_eq!(c.ada.post(&format!("/v1/sign-in/providers/{}/off", c.id), json!({})).await.status, 409);
    assert_eq!(c.needs(&c.ada, "Finance", false).await.status, 200);
    assert_eq!(c.ada.post(&format!("/v1/sign-in/providers/{}/off", c.id), json!({})).await.status, 200);
    assert_eq!(c.needs(&c.grace, "Finance", true).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_waiting_role_opens_no_route(pool: PgPool) {
    let c = Club::open(pool).await;
    let every: Vec<String> = PERMISSIONS.iter().map(|p| p.to_string()).collect();
    sqlx::query("INSERT INTO platform.role (name, permissions, needs_directory) VALUES ('Waits', $1, true), ('Kept', '{people.read}', false)")
        .bind(every)
        .execute(&c.app.pool)
        .await
        .unwrap();
    let person = async |name: &str, roles: &[&str]| {
        let email = format!("{name}@tidewater.example.com");
        sqlx::query("INSERT INTO platform.staff_user (id, email, name, invited_to) VALUES ($1, $2, $3, 'password')")
            .bind(Uuid::now_v7())
            .bind(&email)
            .bind(name)
            .execute(&c.app.pool)
            .await
            .unwrap();
        for role in roles {
            give(&c.app, &email, role).await;
        }
        let b = Browser::new(&c.app);
        assert_eq!(c.password(&b, name).await.status, 200);
        b
    };
    let (only, both, kept) = (person("only", &["Waits"]).await, person("both", &["Waits", "Kept"]).await, person("kept", &["Kept"]).await);
    let all = addresses();
    for (name, asks, body) in routes::all() {
        let inner = if let Asks::PersonOnly(inner) = &asks { inner } else { &asks };
        if matches!(inner, Asks::Nothing | Asks::SignedIn) {
            continue;
        }
        let r = ask(&only, &all, name, &body).await;
        if matches!(inner, Asks::ItsOwnKey) {
            assert!(matches!(r.status.as_u16(), 401 | 404), "{name}: {} {}", r.status, r.body);
            continue;
        }
        assert_eq!(why(&r), (403, "directory_needed"), "{name} with a role that waits: {}", r.body);
        // With a second role they get exactly what somebody gets who has only that one.
        let (r, same) = (ask(&both, &all, name, &body).await, ask(&kept, &all, name, &body).await);
        assert_eq!(r.status, same.status, "{name} with a role that waits and another: {} and {}", r.body, same.body);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn administrators_can_need_the_directory_too(pool: PgPool) {
    let c = Club::open(pool).await;
    let grace = id_of(&c.app, "grace@tidewater.example.com").await;
    // First somebody has to be named for the day it does not work.
    assert_eq!(c.needs(&c.ada, "Administrator", true).await.status, 409);
    assert_eq!(c.rule(&c.grace, false, Some(grace)).await.status, 200);
    assert_eq!(why(&c.needs(&c.grace, "Administrator", true).await), (403, "directory_needed"));
    assert_eq!(c.needs(&c.ada, "Administrator", true).await.status, 200);
    assert_eq!(c.rule(&c.ada, false, None).await.status, 422);
    assert_eq!(why(&c.grace.get("/v1/people").await), (403, "directory_needed"));
    // The others still come in with a password, and she comes in for the repair only.
    assert_eq!(c.password(&c.ben, "ben").await.status, 200);
    assert_eq!(c.ben.get("/v1/people").await.status, 200);
    assert_eq!(c.password(&c.grace, "grace").await.status, 200);
    assert_eq!(c.grace.get("/v1/session").await.body["emergency"], true);
    assert_eq!(why(&c.needs(&c.grace, "Finance", true).await), (403, "emergency"));
    assert_eq!(c.needs(&c.grace, "Administrator", false).await.status, 200);
    assert_eq!(c.grace.get("/v1/session").await.body["emergency"], true);
    assert_eq!(c.password(&c.grace, "grace").await.status, 200);
    assert_eq!(c.grace.get("/v1/people").await.status, 200);
    let told = c.ada.get("/v1/session").await.body["notices"].clone();
    assert_eq!(told.as_array().unwrap().iter().map(|n| n["what"].as_str().unwrap()).collect::<Vec<_>>(), ["rule_off", "signed_in"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn people_with_a_password_are_invited_to_the_directory(pool: PgPool) {
    let c = Club::open(pool).await;
    exec(
        &c.app,
        "INSERT INTO platform.staff_user (id, email, name, invited_to) VALUES (gen_random_uuid(), 'far@saltmarsh.example.com', 'Far Away', 'password')",
    )
    .await;
    let path = format!("/v1/sign-in/providers/{}/invitations", c.id);
    let (ben, far) = (id_of(&c.app, "ben@tidewater.example.com").await, id_of(&c.app, "far@saltmarsh.example.com").await);
    assert_eq!(why(&c.ben.post(&path, json!({})).await), (403, "forbidden"));
    // Looking after staff is not enough: an invitation opens accounts that may do more than that.
    give(&c.app, "ben@tidewater.example.com", "Club manager").await;
    assert_eq!(why(&c.ben.post(&path, json!({})).await), (403, "forbidden"));
    assert_eq!(c.ada.post(&path, json!({ "staff": [far] })).await.status, 409);
    // The list names who is left, and who of them this directory can take.
    let left = async |question: &str| {
        let r = c.ada.get(&format!("/v1/staff/page?limit=25&where={question}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let names: Vec<String> = r.body["rows"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().into()).collect();
        assert_eq!(r.body["total"]["count"], names.len());
        names
    };
    let can = format!("invitable_to:any:{}", c.id);
    let both = left("only_password:is:yes").await;
    assert_eq!(c.ada.get("/v1/sign-in/rule").await.body["left_out"], both.len());
    assert!(both.contains(&"Far Away".to_string()) && !both.contains(&"ada".to_string()), "{both:?}");
    assert_eq!(left(&can).await.len(), both.len() - 1);
    assert_eq!(left(&format!("invitable_to:any:{}", Uuid::nil())).await.len(), 0);
    // The email alone still opens nothing.
    let b = Browser::new(&c.app);
    assert_eq!(why(&c.with_directory(&b, "ben").await), (403, "refused"));
    let r = c.ada.post(&path, json!({})).await;
    assert_eq!((r.status.as_u16(), &r.body), (200, &json!({ "invited": 1, "more": false })));
    let rule = c.ada.get("/v1/sign-in/rule").await.body;
    assert_eq!(rule["left_out"], 1);
    assert_eq!(left("only_password:is:yes").await, ["Far Away"]);
    assert!(left(&can).await.is_empty(), "an address elsewhere cannot be invited to it");
    c.directory_only().await;
    assert_eq!(c.with_directory(&b, "ben").await.status, 200);
    let me = b.get("/v1/session").await.body;
    assert_eq!(me["id"], json!(ben));
    assert_eq!(b.get("/v1/people").await.status, 200);
    // It was good once.
    c.directory.person(json!({ "sub": "d-other", "email": "ben@tidewater.example.com" }));
    assert_eq!(why(&trip(&Browser::new(&c.app), &c.directory, "sign_in", Some(&c.id)).await), (403, "refused"));
    let said = c.ada.get("/v1/audit-log?limit=200").await.body.to_string();
    assert!(said.contains("staff.invited_to_directory") && said.contains("sign_in.rule_changed"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_sign_in_page_says_when_the_directory_is_silent(pool: PgPool) {
    let c = Club::open(pool).await;
    c.directory_only().await;
    let look = async || {
        exec(&c.app, "UPDATE platform.sign_in_provider SET looked_at = now() - interval '2 minutes'").await;
        let guest = Client::new(&c.app);
        guest.get("/v1/session/options").await;
        guest.get("/v1/session/options").await.body["not_answering"].clone()
    };
    assert_eq!(look().await, json!([]));
    c.directory.says.lock().unwrap().down = true;
    assert_eq!(look().await, json!(["Tidewater"]));
    // However many ask, the directory is looked at once a minute.
    let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT looked_at FROM platform.sign_in_provider").fetch_one(&c.app.pool).await.unwrap();
    for _ in 0..5 {
        Client::new(&c.app).get("/v1/session/options").await;
    }
    let after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT looked_at FROM platform.sign_in_provider").fetch_one(&c.app.pool).await.unwrap();
    assert_eq!(before, after);
    c.directory.says.lock().unwrap().down = false;
    assert_eq!(look().await, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn on_a_persons_own_machine_the_emergency_way_is_a_link(pool: PgPool) {
    let app = app(pool);
    let p = Provider::start().await;
    let admin = Browser::staff(&app, "grace@tidewater.example.com", &[]).await;
    let body = json!({ "kind": "openid", "name": "Tidewater", "issuer": p.issuer, "client_id": CLIENT, "client_secret": SECRET, "address": HOME, "domains": ["tidewater.example.com"] });
    let id = admin.post("/v1/sign-in/providers", body).await.body["id"].as_str().unwrap().to_string();
    assert_eq!(trip(&admin, &p, "try", Some(&id)).await.status, 200);
    assert_eq!(admin.post(&format!("/v1/sign-in/providers/{id}/on"), json!({})).await.status, 200);
    let ben = Browser::staff(&app, "ben@tidewater.example.com", &[("Front desk", None)]).await;
    let grace = Browser::new(&app);
    assert_eq!(trip(&grace, &p, "sign_in", Some(&id)).await.status, 200);
    let me = id_of(&app, "grace@tidewater.example.com").await;
    assert_eq!(grace.send("PUT", "/v1/sign-in/rule", Some(1), Some(json!({ "directory_only": true, "emergency_id": me }))).await.status, 200);
    assert_eq!(ben.get("/v1/session").await.status, 401);
    let options = ben.get("/v1/session/options").await.body;
    assert_eq!((&options["links"], &options["emergency"]), (&json!(false), &json!("link")));
    let (token, _) = harbor::auth::sign_in_link(&app.pool, "ben@tidewater.example.com", "Ben").await.unwrap();
    assert_eq!(why(&ben.post("/v1/session", json!({ "token": token })).await), (403, "refused"));
    admin.link("grace@tidewater.example.com").await;
    assert_eq!(admin.get("/v1/session").await.body["emergency"], true);
}

/// A list that is written later is written as whoever asked could still see it, the way they had signed in.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_is_written_only_for_somebody_who_could_still_come_in(pool: PgPool) {
    let c = Club::open(pool).await;
    let ask = async |by: &Browser| {
        let r = by.post("/v1/list-exports", json!({ "list": "people" })).await;
        assert_eq!(r.status, 202, "{}", r.body);
        r.body["job_id"].as_str().unwrap().parse::<Uuid>().unwrap()
    };
    let (with_directory, with_password) = (ask(&c.ada).await, ask(&c.grace).await);
    c.directory_only().await;
    assert_eq!(c.needs(&c.ada, "Administrator", true).await.status, 200);
    for (job, state) in [(with_directory, "done"), (with_password, "failed")] {
        common::program(&c.app).await.run(Job::Long(job), None).await.unwrap();
        let is: String = sqlx::query_scalar("SELECT state FROM platform.long_job WHERE id = $1").bind(job).fetch_one(&c.app.pool).await.unwrap();
        assert_eq!(is, state);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_role_over_a_region_waits_for_the_directory_like_any_other(pool: PgPool) {
    let c = Club::open(pool).await;
    exec(
        &c.app,
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater North', 'America/New_York', 'USD', 'US');
         INSERT INTO platform.region (id, name) VALUES (gen_random_uuid(), 'East');
         INSERT INTO platform.club_region (club_id, region_id) SELECT c.id, r.id FROM platform.club c, platform.region r WHERE c.name = 'Tidewater North';
         INSERT INTO platform.role (name, permissions, needs_directory) VALUES ('Exports', '{export.read}', true);
         INSERT INTO platform.role_over (staff_user_id, role_id, region_id) SELECT u.id, o.id, r.id FROM platform.staff_user u, platform.role o, platform.region r
           WHERE u.email = 'ben@tidewater.example.com' AND o.name = 'Exports'",
    )
    .await;
    let me = c.ben.get("/v1/session").await;
    assert_eq!(me.body["waiting_roles"], json!(["Exports"]));
    assert!(!permissions(&me).contains("export.read"));
    let list = c.ada.get("/v1/staff/page?where=waits_for_directory:is:yes").await.body;
    assert_eq!(list["rows"][0]["name"], "Ben Ode", "{list}");
    let held = list["rows"][0]["roles"].as_array().unwrap().iter().find(|r| r["name"] == "Exports").unwrap();
    assert_eq!((&held["region"], &held["waits"]), (&json!("East"), &json!(true)));
    let roles = c.ada.get("/v1/roles").await.body;
    let role = roles["roles"].as_array().unwrap().iter().find(|r| r["name"] == "Exports").unwrap();
    assert_eq!((&role["people"], &role["without_directory"]), (&json!(1), &json!(1)));
    c.directory.person(Club::who("d", "ben"));
    assert_eq!(trip(&c.ben, &c.directory, "link", Some(&c.id)).await.status, 200);
    assert_eq!(c.with_directory(&c.ben, "ben").await.status, 200);
    let me = c.ben.get("/v1/session").await;
    assert!(permissions(&me).contains("export.read"), "{}", me.body);
}
