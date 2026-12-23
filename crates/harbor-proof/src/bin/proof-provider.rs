//! The stand-in provider as a program of its own. It prints its address, and takes what the
//! provider's own API takes. What starts with `/bank` is for whoever runs the test.

use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use harbor_proof::bank::{Bank, Event, Notice, letter};
use harbor_proof::{Deliver, Delivered};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Bank>>);

impl Shared {
    fn bank(&self) -> MutexGuard<'_, Bank> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn answer((status, body): (u16, Value)) -> Response {
    (StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), Json(body)).into_response()
}

fn head(headers: &HeaderMap, name: &str) -> String {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

fn signed_out() -> Response {
    answer((401, json!({ "status": 401, "errorCode": "000", "message": "HTTP Status Response - Unauthorized", "errorType": "security" })))
}

async fn pay(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let who = head(&headers, "x-api-key");
    if who.is_empty() {
        return signed_out();
    }
    match s.bank().pay(&who, &head(&headers, "idempotency-key"), &body, Utc::now()) {
        Some(said) => answer(said),
        None => (StatusCode::BAD_GATEWAY, "").into_response(),
    }
}

async fn sync(State(s): State<Shared>, headers: HeaderMap, Path((merchant, device)): Path<(String, String)>, Json(body): Json<Value>) -> Response {
    let who = head(&headers, "x-api-key");
    if who.is_empty() {
        return signed_out();
    }
    s.bank().question_comes(&device, &body);
    while s.bank().holds_answers(&device, &body) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    match s.bank().sync(&who, &merchant, &device, &body, Utc::now()) {
        Some(said) => answer(said),
        None => (StatusCode::BAD_GATEWAY, "").into_response(),
    }
}

async fn refund(State(s): State<Shared>, headers: HeaderMap, Path(payment): Path<String>, Json(body): Json<Value>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    answer(s.bank().refund(&payment, &head(&headers, "idempotency-key"), &body, Utc::now()))
}

async fn cancel(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    answer(s.bank().cancel(&head(&headers, "idempotency-key"), &body, Utc::now()))
}

async fn sessions(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    answer(s.bank().session(&head(&headers, "idempotency-key"), &body, Utc::now()))
}

async fn make_page(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let who = head(&headers, "x-api-key");
    if who.is_empty() {
        return signed_out();
    }
    match s.bank().make_page(&who, &head(&headers, "idempotency-key"), &body, Utc::now()) {
        Some(said) => answer(said),
        None => (StatusCode::BAD_GATEWAY, "").into_response(),
    }
}

async fn read_page(State(s): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    answer(s.bank().read_page(&id, Utc::now()))
}

async fn close_page(State(s): State<Shared>, headers: HeaderMap, Path(id): Path<String>, Json(body): Json<Value>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    match s.bank().close_page(&id, &body, Utc::now()) {
        Some(said) => answer(said),
        None => (StatusCode::BAD_GATEWAY, "").into_response(),
    }
}

async fn stored(State(s): State<Shared>, headers: HeaderMap, Query(q): Query<std::collections::HashMap<String, String>>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    let of = |name: &str| q.get(name).cloned().unwrap_or_default();
    answer(s.bank().list(&of("merchantAccount"), &of("shopperReference")))
}

async fn book(State(s): State<Shared>) -> Response {
    Json(s.bank().book.clone()).into_response()
}

async fn questions(State(s): State<Shared>, Path(device): Path<String>) -> Response {
    Json(s.bank().questions(&device)).into_response()
}

async fn report(State(s): State<Shared>, headers: HeaderMap, Path((merchant, file)): Path<(String, String)>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    let batch = file.strip_prefix("settlement_detail_report_batch_").and_then(|f| f.strip_suffix(".csv")).and_then(|n| n.parse().ok());
    match batch.and_then(|b| s.bank().report(&merchant, b)) {
        Some(text) => ([("content-type", "text/csv")], text).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn happen(State(s): State<Shared>, Json(event): Json<Event>) -> Response {
    match s.bank().happen(event, Utc::now()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => (StatusCode::CONFLICT, why).into_response(),
    }
}

/// Sends the notices that wait. One that is not taken stays, as it would at the provider.
async fn deliver(State(s): State<Shared>, Json(to): Json<Deliver>) -> Response {
    let Ok(key) = hex::decode(&to.key) else { return (StatusCode::BAD_REQUEST, "the key is not hex").into_response() };
    let mut waiting: Vec<Notice> = std::mem::take(&mut s.bank().outbox);
    if to.backwards {
        waiting.reverse();
    }
    let http = reqwest::Client::new();
    let (mut out, mut left) = (Vec::new(), Vec::new());
    for notice in waiting {
        let mut status = 0;
        for _ in 0..to.times {
            let said = http.post(&to.url).json(&letter(&notice, &key)).send().await;
            status = said.map(|r| r.status().as_u16()).unwrap_or(0);
        }
        out.push(Delivered { event: notice.event.clone(), status });
        if !(200..300).contains(&status) {
            left.push(notice);
        }
    }
    let mut bank = s.bank();
    left.append(&mut bank.outbox);
    bank.outbox = left;
    Json(out).into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    let shared = Shared::default();
    shared.bank().address.clone_from(&address);
    let app = Router::new()
        .route("/checkout/v72/payments", post(pay))
        .route("/checkout/v72/payments/{psp}/refunds", post(refund))
        .route("/checkout/v72/cancels", post(cancel))
        .route("/checkout/v72/sessions", post(sessions))
        .route("/checkout/v72/paymentLinks", post(make_page))
        .route("/checkout/v72/paymentLinks/{id}", get(read_page).patch(close_page))
        .route("/checkout/v72/storedPaymentMethods", get(stored))
        .route("/v1/merchants/{merchant}/devices/{device}/sync", post(sync))
        .route("/reports/download/MerchantAccount/{merchant}/{file}", get(report))
        .route("/bank/book", get(book))
        .route("/bank/questions/{device}", get(questions))
        .route("/bank/happen", post(happen))
        .route("/bank/deliver", post(deliver))
        .with_state(shared);
    println!("{address}");
    std::io::stdout().flush()?;
    axum::serve(listener, app).await?;
    Ok(())
}
