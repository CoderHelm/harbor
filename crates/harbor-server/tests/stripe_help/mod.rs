//! A stand-in for Stripe, written from its public documentation: accounts, charges and what it tells about them.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Books {
    /// The account each key belongs to.
    pub keys: HashMap<String, String>,
    /// What it tells of itself, by account and id.
    pub events: HashMap<(String, String), Value>,
    /// What was taken, as (account, Harbor's payment, amount).
    pub taken: Vec<(String, String, i64)>,
    /// How often it was asked to take money, whatever came of it.
    pub asks: usize,
}

#[derive(Clone)]
pub struct Fake {
    pub books: Arc<Mutex<Books>>,
    pub host: String,
}

type Said = (StatusCode, Json<Value>);

fn no(status: StatusCode, message: &str) -> Said {
    (status, Json(json!({ "error": { "message": message } })))
}

fn whose(books: &Books, headers: &HeaderMap) -> Result<String, Said> {
    let key = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    books.keys.get(key).cloned().ok_or_else(|| no(StatusCode::UNAUTHORIZED, "Invalid API Key provided"))
}

async fn account(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap) -> Result<Said, Said> {
    let own = whose(&books.lock().unwrap(), &headers)?;
    Ok((StatusCode::OK, Json(json!({ "id": own, "object": "account" }))))
}

async fn charge(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Result<Said, Said> {
    let mut b = books.lock().unwrap();
    let own = whose(&b, &headers)?;
    b.asks += 1;
    let (reference, amount) = (form["metadata[harbor_payment]"].clone(), form["amount"].parse::<i64>().unwrap());
    if !b.taken.iter().any(|t| t.0 == own && t.1 == reference) {
        b.taken.push((own.clone(), reference.clone(), amount));
    }
    Ok((StatusCode::OK, Json(intent(&own, &reference, amount))))
}

fn intent(own: &str, reference: &str, amount: i64) -> Value {
    let id = format!("pi_{own}_{}", reference.replace('-', ""));
    json!({ "id": id, "status": "succeeded", "amount_received": amount, "currency": "usd", "metadata": { "harbor_payment": reference } })
}

/// All that an account took.
async fn list(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap) -> Result<Said, Said> {
    let b = books.lock().unwrap();
    let own = whose(&b, &headers)?;
    let all: Vec<Value> = b.taken.iter().filter(|t| t.0 == own).map(|t| intent(&own, &t.1, t.2)).collect();
    Ok((StatusCode::OK, Json(json!({ "data": all, "has_more": false }))))
}

async fn event(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Path(id): Path<String>) -> Result<Said, Said> {
    let b = books.lock().unwrap();
    let own = whose(&b, &headers)?;
    let known = b.events.get(&(own, id)).cloned().ok_or_else(|| no(StatusCode::NOT_FOUND, "No such event"))?;
    Ok((StatusCode::OK, Json(known)))
}

async fn nothing(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap) -> Result<Said, Said> {
    whose(&books.lock().unwrap(), &headers)?;
    Ok((StatusCode::OK, Json(json!({ "data": [], "has_more": false }))))
}

impl Fake {
    pub async fn start() -> Self {
        let books = Arc::new(Mutex::new(Books::default()));
        let app = Router::new()
            .route("/account", get(account))
            .route("/payment_intents", post(charge).get(list))
            .route("/events/{id}", get(event))
            .route("/payouts", get(nothing))
            .with_state(books.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { books, host }
    }

    pub fn taken(&self) -> Vec<(String, String, i64)> {
        self.books.lock().unwrap().taken.clone()
    }
}

/// The header of a notice, signed as Stripe signs it.
pub fn sign(body: &str, secret: &str) -> String {
    let now = chrono::Utc::now().timestamp();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(format!("{now}.{body}").as_bytes());
    format!("t={now},v1={}", hex::encode(mac.finalize().into_bytes()))
}
