#![allow(dead_code, clippy::unwrap_used)]

pub mod club;
pub mod provider;
pub mod shape;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use harbor::app::{App, Work, router};
use harbor::directory::{Accounts, Directory, Keep};
use harbor::files::Files;
use harbor::signin::Install;
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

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
                let schema = &part["schema"];
                let value = match (schema["type"].as_str(), schema["format"].as_str()) {
                    (Some("string"), Some("uuid")) => NOBODY,
                    (Some("string"), Some("date")) => "2030-01-07",
                    (Some("string"), None) => "x",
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

pub fn app(pool: PgPool) -> App {
    let dir = tempfile::tempdir().unwrap().keep();
    let directory = Directory::new(Keep::Folder(dir.join("secrets")), Accounts::None, None, true).unwrap();
    App {
        pool,
        files: Files::Folder(dir),
        work: Work::Caller,
        secure_cookie: false,
        sign_in: Arc::new(Install { links: true, ..Install::default() }),
        directory: Some(Arc::new(directory)),
        may_call: Arc::default(),
        address: None,
        place: None,
        team: None,
    }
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
        let reply = router(self.app.clone()).oneshot(r.unwrap()).await.unwrap();
        let (parts, body) = reply.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        Reply { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes }
    }
    pub async fn get(&self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }
}

/// A caller with a key that can do these things.
pub async fn with_key(app: &App, permissions: &[&str]) -> Client {
    let permissions: Vec<String> = permissions.iter().map(|p| p.to_string()).collect();
    let key = harbor::auth::create_key(&app.pool, "test", &permissions).await.unwrap();
    Client::new(app).with("x-api-key", &key)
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

/// Someone in a browser: keeps cookies, and sends the header Harbor's own page sends.
pub struct Browser {
    pub client: Client,
    pub cookies: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
}

impl Browser {
    pub fn new(app: &App) -> Self {
        Self { client: Client::new(app), cookies: Default::default() }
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
