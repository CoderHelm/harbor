#![allow(dead_code, clippy::unwrap_used)]

pub mod club;
pub mod desk;
pub mod far;
pub mod front;
pub mod limits;
pub mod members;
pub mod payer;
pub mod pdf;
pub mod phone;
pub mod provider;
#[cfg(feature = "aws")]
pub mod s3;
pub mod shape;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use harbor::address::{Address, EDGE_RAN, EDGE_SAW};
use harbor::app::{App, Work, behind, router};
use harbor::developer::{open, parts};
use harbor::directory::{Accounts, Directory, Keep};
use harbor::files::Files;
use harbor::reader::outside::Outside;
use harbor::signin::Install;
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

pub fn app(pool: PgPool) -> App {
    let dir = tempfile::tempdir().unwrap().keep();
    let directory = Directory::new(Keep::Folder(dir.join("secrets")), Accounts::None, None, true).unwrap();
    let reader = Outside::new(Keep::Folder(dir.join("secrets/connections")), dir.join("reading/work"), true);
    App {
        sign_in: Arc::new(Install { links: true, ..Install::default() }),
        directory: Some(Arc::new(directory)),
        reader: Some(Arc::new(reader)),
        ..App::new(pool, Files::Folder(dir), Work::Caller)
    }
}

/// The files of a folder, by name. A file that is still being written has a name with a point before it, as in `files.rs`.
pub fn whole(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(all) = std::fs::read_dir(folder) else { return vec![] };
    let mut all: Vec<_> = all.map(|f| f.unwrap()).filter(|f| !f.file_name().to_string_lossy().starts_with('.')).map(|f| f.path()).collect();
    all.sort();
    all
}

/// Writes a list to a file as this person, and reads it.
pub async fn list_file(app: &App, who: &Browser, ask: serde_json::Value) -> Vec<Vec<String>> {
    let started = who.post("/v1/list-exports", ask).await;
    assert_eq!(started.status, 202, "{}", started.body);
    let id: uuid::Uuid = started.body["job_id"].as_str().unwrap().parse().unwrap();
    program(app).await.run(harbor::app::Job::Long(id), None).await.unwrap();
    let r = who.get(&format!("/v1/jobs/{id}/file")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mut file = csv::ReaderBuilder::new().has_headers(false).from_reader(&r.bytes[3..]);
    file.records().map(|r| r.unwrap().iter().map(String::from).collect()).collect()
}

/// Five minutes go by for every question that may still be on its way to a provider.
pub fn marks_are_old(files: &Files) {
    marks_are(files, 301);
}

pub fn marks_are(files: &Files, seconds: u64) {
    let Files::Folder(root) = files else { return };
    let Ok(all) = std::fs::read_dir(root.join("payments/asking")) else { return };
    for mark in all.flat_map(|of| whole(&of.unwrap().path())) {
        let file = std::fs::File::options().write(true).open(mark).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds)).unwrap();
    }
}

/// Harbor as a club runs it. The program works in the database as a user of its own, with the rights in src/grants.sql and
/// no more, and a test sets things up as the owner. So a right that is missing turns a test red here, and not at a club.
pub async fn program(app: &App) -> App {
    // The program of a team has its own user already.
    if app.team.is_some() {
        return app.clone();
    }
    // One for each database, with as many connections as the test itself may have.
    static KNOWN: tokio::sync::Mutex<BTreeMap<(String, u32), PgPool>> = tokio::sync::Mutex::const_new(BTreeMap::new());
    let owner = app.pool.connect_options();
    let (name, most) = (owner.get_database().unwrap().to_string(), app.pool.options().get_max_connections());
    let mut known = KNOWN.lock().await;
    if let Some(pool) = known.get(&(name.clone(), most)).filter(|p| !p.is_closed()) {
        return App { pool: pool.clone(), ..app.clone() };
    }
    if !known.keys().any(|k| k.0 == name) {
        // Every test has a database of its own, and all of them share the users of the server.
        let role = "DO $$ BEGIN CREATE ROLE harbor_app NOLOGIN; EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$";
        sqlx::raw_sql(role).execute(&app.pool).await.unwrap();
        harbor::db::grant(&app.pool).await.unwrap();
    }
    let pool = harbor::db::options(most)
        .acquire_timeout(app.pool.options().get_acquire_timeout())
        .idle_timeout(std::time::Duration::from_secs(1))
        .after_connect(|db, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE harbor_app").execute(&mut *db).await?;
                sqlx::query("SELECT set_config('harbor.clock', $1, false)").bind(harbor_core::zone::rules().release()).execute(db).await.map(drop)
            })
        })
        .connect_lazy_with(owner.as_ref().clone());
    // Closed when the test closes its own, because a database that somebody is connected to cannot be removed.
    tokio::spawn({
        let (test, pool) = (app.pool.clone(), pool.clone());
        async move {
            test.close_event().await;
            pool.close().await;
        }
    });
    known.insert((name, most), pool.clone());
    App { pool, ..app.clone() }
}

/// What a phone writes into a picture beside the picture: here its model, and a table with where it was taken.
pub const TAKEN_WITH: &[u8] = b"Example One";

/// A picture as a phone takes it.
pub fn phone_picture() -> Vec<u8> {
    use image::ImageEncoder;
    let mut said = b"MM\0*\0\0\0\x08\0\x02\x01\x10\0\x02\0\0\0\x0c\0\0\0\x26\x88\x25\0\x04\0\0\0\x01\0\0\0\x32\0\0\0\0".to_vec();
    said.extend([TAKEN_WITH, b"\0\0\x01\0\x01\0\x02\0\0\0\x02N\0\0\0\0\0\0\0"].concat());
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut out);
    encoder.set_exif_metadata(said).unwrap();
    encoder.write_image(&[120; 60 * 40 * 3], 60, 40, image::ExtendedColorType::Rgb8).unwrap();
    out
}

/// Whether a file holds these bytes anywhere.
pub fn holds(file: &[u8], what: &[u8]) -> bool {
    file.windows(what.len()).any(|w| w == what)
}

pub fn actor() -> Value {
    json!({ "kind": "test", "name": "Test" })
}

pub fn day() -> chrono::NaiveDate {
    chrono::Utc::now().date_naive()
}

/// Makes the bills of a club older. They are only added to, so nothing in Harbor can do this.
pub async fn age_bills(pool: &PgPool, club: uuid::Uuid, days: i32) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("ALTER TABLE billing.invoice DISABLE TRIGGER invoice_kept").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE billing.invoice SET issued_on = issued_on - $2::int, due_on = due_on - $2::int WHERE club_id = $1")
        .bind(club)
        .bind(days)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE billing.invoice ENABLE TRIGGER invoice_kept").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

/// Two clubs' worth of the least a move needs, plus any other files.
pub fn folder(files: &[(&str, &str)]) -> Folder {
    let mut f = Folder::from([
        (MANIFEST.to_string(), manifest("old").into_bytes()),
        ("clubs.csv".into(), b"id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\n".to_vec()),
        ("people.csv".into(), b"id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\n".to_vec()),
    ]);
    for (name, text) in files {
        f.insert(format!("{name}.csv"), text.as_bytes().to_vec());
    }
    f
}

/// Puts the payments of every club in the hands of another system, or gives them back to Harbor.
pub async fn charged_elsewhere(pool: &PgPool, elsewhere: bool) {
    let sql = if elsewhere {
        "INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), id, 'payments', 'there' FROM platform.club ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM platform.run_by WHERE area = 'payments'"
    };
    sqlx::query(sql).execute(pool).await.unwrap();
}

/// An id that nothing has.
pub const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

/// A route from the description.
pub struct Described {
    pub method: String,
    /// With a value of its own kind in the place of each part, so that the route can be asked.
    pub path: String,
    pub name: String,
    /// The description says that it needs nobody signed in.
    pub open: bool,
}

/// Every route there is.
pub fn described() -> Vec<Described> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut all = Vec::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, about) in methods.as_object().unwrap() {
            let mut filled = path.clone();
            for part in about["parameters"].as_array().into_iter().flatten().filter(|p| p["in"] == "path") {
                let value = match (part["schema"]["type"].as_str(), part["schema"]["format"].as_str()) {
                    (Some("string"), None | Some("uuid")) => NOBODY,
                    (Some("string"), Some("date")) if part["name"] == "month" => "2030-01-01",
                    (Some("string"), Some("date")) => "2030-01-07",
                    (Some("integer"), _) => "320",
                    _ => panic!("say here what stands for {part} in {path}"),
                };
                filled = filled.replace(&format!("{{{}}}", part["name"].as_str().unwrap()), value);
            }
            assert!(!filled.contains('{'), "{method} {path} does not describe every part of its path");
            let (name, open) = (about["operationId"].as_str().unwrap().to_string(), about["security"] == json!([]));
            all.push(Described { method: method.to_uppercase(), path: filled, name, open });
        }
    }
    all
}

/// What belongs to members and to other websites. Written here once more, so that nothing opens because the program's own
/// list lost a line.
const NOT_FOR_ANYONE: &[&str] = &["/v1/me", "/v1/oauth", "/v1/public", "/v1/apps", "/v1/member-sign-in", "/v1/email-changes"];
/// The pages a member goes through to sign in. The description leaves them out.
const SIGN_IN_PAGES: &[(&str, &str)] = &[
    ("POST", "email"),
    ("POST", "code"),
    ("POST", "person"),
    ("POST", "password"),
    ("POST", "passkey"),
    ("POST", "passkey/ask"),
    ("POST", "go-on"),
    ("GET", "provider"),
    ("GET", "back"),
    ("GET", "my-sign-in"),
    ("POST", "my-sign-in"),
    ("POST", "my-sign-in/ask"),
    ("GET", "not-me"),
    ("POST", "not-me"),
];

/// Every address of members and of other websites, with every method and the question a browser asks first.
pub fn closed(club: uuid::Uuid) -> Vec<(String, String)> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut all: Vec<(String, String)> = SIGN_IN_PAGES.iter().map(|(method, page)| (method.to_string(), format!("/v1/oauth/{page}"))).collect();
    let mut found: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        let area = NOT_FOR_ANYONE.iter().find(|area| path.strip_prefix(**area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
        // Also one that a member's token or a website's key opens, wherever it stands.
        let ways = methods.as_object().unwrap().values().filter_map(|o| o["security"].as_array()).flatten();
        let theirs = ways.filter_map(Value::as_object).any(|way| way.contains_key("member") || way.contains_key("publishable_key"));
        if area.is_none() && !theirs && !open::is_closed(path) {
            continue;
        }
        found.extend(area.copied());
        let nobody = uuid::Uuid::nil().to_string();
        let path = path.replace("{id}", &nobody).replace("{connection}", &nobody).replace("{width}", "320");
        assert!(!path.contains('{'), "{path}");
        // Also with a method it does not have.
        all.extend(["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"].map(|m| (m.into(), path.clone())));
    }
    assert_eq!(found.len(), NOT_FOR_ANYONE.len(), "{found:?}");
    all.extend(["/elements/harbor.js", "/.well-known/oauth-authorization-server", "/v1/me/", "/v1/public"].map(|p| ("GET".into(), p.into())));
    all.into_iter().map(|(method, path)| (method, format!("{path}?club_id={club}"))).collect()
}

/// As the value of `idempotency-key`: another key for each request.
pub const A_NEW_KEY: &str = "a new key";

pub struct Client {
    pub app: App,
    pub headers: Vec<(String, String)>,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Value,
    pub bytes: Vec<u8>,
}

impl Client {
    pub fn new(app: &App) -> Self {
        Self { app: app.clone(), headers: Vec::new() }
    }
    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    pub async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let mut r = Request::builder().method(method).uri(path);
        for (n, v) in &self.headers {
            r = if v == A_NEW_KEY { r.header(n, uuid::Uuid::now_v7().to_string()) } else { r.header(n, v) };
        }
        let r = match body {
            Some(b) => r.header("content-type", "application/json").body(Body::from(b.to_string())),
            None => r.body(Body::empty()),
        };
        let mut r = r.unwrap();
        if r.headers().contains_key(EDGE_SAW) {
            let key = uuid::Uuid::now_v7().to_string();
            r.headers_mut().insert(EDGE_RAN, key.parse().unwrap());
            let from = Address::from_the_edge(r.headers(), &key);
            r.extensions_mut().insert(from);
        }
        let app = program(&self.app).await;
        // What is closed on every server is still tested, by the tests of its own.
        let routes = if open::is_closed(r.uri().path()) { behind(app, Arc::new(parts::NotYet)) } else { router(app) };
        let reply = routes.oneshot(r).await.unwrap();
        let (parts, body) = reply.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        Reply { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes }
    }
    pub async fn get(&self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }
}

/// Changes what never changes, such as the time of something that is over. Harbor may be at work on the same table, so only
/// the rows are held, and the rules stay on for everybody else.
pub async fn past_the_rules(pool: &PgPool, sql: &str) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

/// For how many hours the list a door gets now is good.
pub async fn list_hours(door: &Client) -> i64 {
    let list = door.get("/v1/machine/allow-list").await;
    assert_eq!(list.status, 200, "{}", list.body);
    let list: Value = serde_json::from_str(list.body["list"].as_str().unwrap()).unwrap();
    let at = |field: &str| list[field].as_str().unwrap().parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    (at("good_until") - at("issued_at")).num_hours()
}

/// A key with these permissions, also those that no new key is given. One from before that rule still has them.
pub async fn a_key(pool: &sqlx::PgPool, permissions: &[&str]) -> String {
    let all: Vec<String> = permissions.iter().map(|p| p.to_string()).collect();
    let may: Vec<String> = all.iter().filter(|p| !harbor::auth::NEVER_FOR_A_KEY.contains(&p.as_str())).cloned().collect();
    let key = harbor::auth::create_key(pool, "test", &may).await.unwrap();
    if may.len() < all.len() {
        let changed =
            sqlx::query("UPDATE platform.api_key SET permissions = $1 WHERE key_hash = $2").bind(all).bind(harbor::auth::hash(&key)).execute(pool).await;
        assert_eq!(changed.unwrap().rows_affected(), 1);
    }
    key
}

/// A caller with a key that can do these things.
pub async fn with_key(app: &App, permissions: &[&str]) -> Client {
    Client::new(app).with("x-api-key", &a_key(&app.pool, permissions).await)
}

/// A person who just signed in and may do these things at every club. Each call is somebody else.
pub async fn with_person(app: &App, permissions: &[&str]) -> Client {
    // Whoever comes in first becomes the administrator, who may do everything.
    harbor::auth::sign_in_link(&app.pool, "administrator@example.com", "Administrator").await.unwrap();
    let name = format!("person-{}", uuid::Uuid::now_v7().simple());
    let list: Vec<String> = permissions.iter().map(|p| p.to_string()).collect();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, $2)").bind(&name).bind(list).execute(&app.pool).await.unwrap();
    let it = Browser::staff(app, &format!("{name}@example.com"), &[(&name, None)]).await;
    Client::new(app).with("cookie", &format!("harbor={}", it.token())).with("x-harbor-request", "1")
}

/// The same, and every request is a new one.
pub async fn someone(app: &App, permissions: &[&str]) -> Client {
    with_person(app, permissions).await.with("idempotency-key", A_NEW_KEY)
}

/// Someone in a browser: keeps cookies, and sends the header Harbor's own page sends.
pub struct Browser {
    pub client: Client,
    pub cookies: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
}

impl Browser {
    pub fn new(app: &App) -> Self {
        Self { client: Client::new(app), cookies: Default::default() }
    }

    /// A browser at this address.
    pub fn at(app: &App, address: &str) -> Self {
        Self { client: Client::new(app).with(EDGE_SAW, address), cookies: Default::default() }
    }

    /// Signed in with a one time link, with these roles at these clubs.
    pub async fn staff(app: &App, email: &str, roles: &[(&str, Option<Vec<uuid::Uuid>>)]) -> Self {
        let it = Self::new(app);
        it.link(email).await;
        for (role, clubs) in roles {
            sqlx::query("INSERT INTO platform.role_grant (staff_user_id, role_id, clubs) SELECT u.id, r.id, $3 FROM platform.staff_user u, platform.role r WHERE u.email = $1 AND r.name = $2 ON CONFLICT DO NOTHING")
                .bind(email).bind(role).bind(clubs).execute(&app.pool).await.unwrap();
        }
        it
    }

    pub async fn link(&self, email: &str) {
        let (token, _) = harbor::auth::sign_in_link(&self.client.app.pool, email, email.split('@').next().unwrap()).await.unwrap();
        assert_eq!(self.post("/v1/session", json!({ "token": token })).await.status, 204);
    }

    pub async fn send(&self, method: &str, path: &str, version: Option<i64>, body: Option<Value>) -> Reply {
        let cookies = self.cookies.lock().unwrap().iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ");
        let mut c = Client::new(&self.client.app).with("x-harbor-request", "1").with("user-agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X) Safari/605");
        c.headers.extend(self.client.headers.iter().cloned());
        if !cookies.is_empty() {
            c = c.with("cookie", &cookies);
        }
        if method != "GET" {
            c = c.with("idempotency-key", &uuid::Uuid::now_v7().to_string());
        }
        if let Some(v) = version {
            c = c.with("if-match", &format!("\"{v}\""));
        }
        let reply = c.send(method, path, body).await;
        for set in reply.headers.get_all("set-cookie") {
            let (name, value) = set.to_str().unwrap().split(';').next().unwrap().split_once('=').unwrap();
            let mut all = self.cookies.lock().unwrap();
            if value.is_empty() {
                all.remove(name)
            } else {
                all.insert(name.into(), value.into())
            };
        }
        reply
    }
    pub async fn get(&self, path: &str) -> Reply {
        self.send("GET", path, None, None).await
    }
    pub async fn post(&self, path: &str, body: Value) -> Reply {
        self.send("POST", path, None, Some(body)).await
    }
    pub fn token(&self) -> String {
        self.cookies.lock().unwrap().get("harbor").cloned().unwrap_or_default()
    }
}
