#![allow(dead_code, clippy::unwrap_used)]

pub mod club;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use harbor::app::{App, Work, router};
use harbor::files::Files;
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

pub fn app(pool: PgPool) -> App {
    let dir = tempfile::tempdir().unwrap().keep();
    App {
        pool,
        files: Files::Folder(dir),
        work: Work::Caller,
        secure_cookie: false,
        sign_in: Arc::default(),
        may_call: Arc::default(),
        address: None,
        place: None,
    }
}

pub fn actor() -> Value {
    json!({ "kind": "test", "name": "Test" })
}

pub fn day() -> chrono::NaiveDate {
    chrono::Utc::now().date_naive()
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
