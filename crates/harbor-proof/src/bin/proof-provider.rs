//! The stand-in provider as a program of its own. It prints its address, and takes what the
//! provider's own API takes. What starts with `/bank` is for whoever runs the test.
//!
//! Harbor reaches Stripe under one address that nobody can change. So a program that is told to go
//! through the proxy here meets this one when it asks for that address, with a certificate that only
//! this run trusts.

use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use chrono::Utc;
use harbor_proof::bank::{self, Bank, Event, LIVE, Notice, letter, token_letter};
use harbor_proof::payouts::List;
use harbor_proof::{Deliver, Delivered, stripe};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Bank>>);

impl Shared {
    fn bank(&self) -> MutexGuard<'_, Bank> {
        let mut bank = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // Without a key it is the first company, whoever asked before.
        bank.is_asked_by("");
        bank
    }

    /// The provider as whoever holds this key finds it, for one request. None when the key opens nothing.
    fn bank_for(&self, key: &str) -> Option<MutexGuard<'_, Bank>> {
        let mut bank = self.bank();
        (!key.is_empty() && bank.is_asked_by(key)).then_some(bank)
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

/// Holds an answer back for as long as somebody wants it to wait.
async fn once_let_go(s: &Shared, said: (u16, Value)) -> Response {
    let refusal = s.bank().answer_comes(said.0);
    while s.bank().holds_an_answer(refusal) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    answer(said)
}

/// Keeps the answer to a charge back for as long as a story wants all of them to wait.
async fn once_answers_go(s: &Shared) {
    while s.bank().answers_wait {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Lets the seconds go by that the provider takes to answer. The charge is made already.
async fn once_ready(takes: Option<u64>) {
    match takes {
        Some(seconds) => tokio::time::sleep(Duration::from_secs(seconds)).await,
        None => std::future::pending().await,
    }
}

/// Lets a request stand at the door for as long as a story wants it to. Nothing is taken until then.
async fn once_let_in(s: &Shared, token: &str) {
    if !s.bank().stands_at_the_door(token) {
        return;
    }
    s.bank().comes_to_the_door(token);
    while s.bank().stands_at_the_door(token) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn pay(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let who = head(&headers, "x-api-key");
    let token = body.pointer("/paymentMethod/storedPaymentMethodId").and_then(Value::as_str).unwrap_or_default();
    once_let_in(&s, token).await;
    let said = s.bank_for(&who).map(|mut b| (b.takes(token), b.pay(&who, &head(&headers, "idempotency-key"), &body, Utc::now())));
    let Some((takes, said)) = said else { return signed_out() };
    once_ready(takes).await;
    once_answers_go(&s).await;
    match said {
        Some(said) => once_let_go(&s, said).await,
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
    let asked = s.bank_for(&head(&headers, "x-api-key")).map(|mut b| {
        let (arrives, answered) = b.refund_comes();
        let said = arrives.then(|| b.refund(&payment, &head(&headers, "idempotency-key"), &body, Utc::now()));
        said.filter(|_| answered)
    });
    match asked {
        None => signed_out(),
        Some(None) => (StatusCode::BAD_GATEWAY, "").into_response(),
        Some(Some(said)) => once_let_go(&s, said).await,
    }
}

async fn cancel(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let said = s.bank_for(&head(&headers, "x-api-key")).map(|mut b| b.cancel(&head(&headers, "idempotency-key"), &body, Utc::now()));
    said.map_or_else(signed_out, answer)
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
    once_let_in(&s, bank::LISTS).await;
    let of = |name: &str| q.get(name).cloned().unwrap_or_default();
    answer(s.bank().list(&of("merchantAccount"), &of("shopperReference")))
}

/// Who asks, by the key in their request.
fn bearer(headers: &HeaderMap) -> Option<String> {
    head(headers, "authorization").strip_prefix("Bearer ").filter(|k| !k.is_empty()).map(Into::into)
}

fn or_lost(said: bank::Said) -> Response {
    said.map_or_else(|| (StatusCode::BAD_GATEWAY, "").into_response(), answer)
}

async fn stripe_charge(State(s): State<Shared>, headers: HeaderMap, Form(form): Form<stripe::Form>) -> Response {
    let Some(who) = bearer(&headers) else { return signed_out() };
    let token = form.get("payment_method").cloned().unwrap_or_default();
    once_let_in(&s, &token).await;
    let said = s.bank_for(&who).map(|mut b| (b.takes(&token), b.stripe_charge(&who, &head(&headers, "idempotency-key"), &form, Utc::now())));
    let Some((takes, said)) = said else { return signed_out() };
    once_ready(takes).await;
    once_answers_go(&s).await;
    or_lost(said)
}

async fn stripe_charges(State(s): State<Shared>, headers: HeaderMap, Query(asked): Query<stripe::Form>) -> Response {
    s.bank_for(&bearer(&headers).unwrap_or_default()).map(|b| b.stripe_charges(&asked)).map_or_else(signed_out, or_lost)
}

async fn stripe_refund(State(s): State<Shared>, headers: HeaderMap, Form(form): Form<stripe::Form>) -> Response {
    let asked = s.bank_for(&bearer(&headers).unwrap_or_default()).map(|mut b| {
        let (arrives, answered) = b.refund_comes();
        let said = arrives.then(|| b.stripe_refund(&head(&headers, "idempotency-key"), &form, Utc::now()));
        said.filter(|_| answered)
    });
    asked.map_or_else(signed_out, or_lost)
}

async fn stripe_refunds(State(s): State<Shared>, headers: HeaderMap, Query(asked): Query<stripe::Form>) -> Response {
    s.bank_for(&bearer(&headers).unwrap_or_default()).map(|b| b.stripe_refunds(&asked)).map_or_else(signed_out, answer)
}

/// `GET /account`: which account a key belongs to.
async fn stripe_account(State(s): State<Shared>, headers: HeaderMap) -> Response {
    let id = s.bank_for(&bearer(&headers).unwrap_or_default()).map(|b| b.own_merchant().unwrap_or_else(|| "First".into()));
    id.map_or_else(signed_out, |id| answer((200, json!({ "object": "account", "id": format!("acct_{id}") }))))
}

async fn stripe_page(State(s): State<Shared>, headers: HeaderMap, Form(form): Form<stripe::Form>) -> Response {
    let Some(who) = bearer(&headers) else { return signed_out() };
    or_lost(s.bank().stripe_page(&who, &head(&headers, "idempotency-key"), &form, Utc::now()))
}

async fn stripe_page_now(State(s): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if bearer(&headers).is_none() { signed_out() } else { answer(s.bank().stripe_page_now(&id, Utc::now())) }
}

async fn stripe_close_page(State(s): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if bearer(&headers).is_none() { signed_out() } else { or_lost(s.bank().stripe_close_page(&id, Utc::now())) }
}

async fn stripe_stored(State(s): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if bearer(&headers).is_none() { signed_out() } else { answer(s.bank().stripe_stored(&id)) }
}

/// One of the lists of what was told. The last word of the address says which.
async fn stripe_told(State(s): State<Shared>, headers: HeaderMap, uri: axum::http::Uri, Query(asked): Query<Vec<(String, String)>>) -> Response {
    let what = uri.path().rsplit('/').next().unwrap_or_default();
    s.bank_for(&bearer(&headers).unwrap_or_default()).map(|b| b.stripe_told(what, &asked, Utc::now())).map_or_else(signed_out, answer)
}

async fn stripe_thing(State(s): State<Shared>, headers: HeaderMap, uri: axum::http::Uri, Path(id): Path<String>) -> Response {
    let what = uri.path().rsplit('/').nth(1).unwrap_or_default();
    s.bank_for(&bearer(&headers).unwrap_or_default()).map(|b| b.stripe_thing(what, &id, Utc::now())).map_or_else(signed_out, answer)
}

async fn stripe_payouts(State(s): State<Shared>, headers: HeaderMap, Query(asked): Query<Vec<(String, String)>>) -> Response {
    stripe_page_of(&s, &headers, List::Payouts, &asked).await
}

async fn stripe_lines(State(s): State<Shared>, headers: HeaderMap, Query(asked): Query<Vec<(String, String)>>) -> Response {
    stripe_page_of(&s, &headers, List::Lines, &asked).await
}

/// The answer is made when it is asked for, also when it has to wait.
async fn stripe_page_of(s: &Shared, headers: &HeaderMap, list: List, asked: &[(String, String)]) -> Response {
    let Some(told) = s.bank_for(&bearer(headers).unwrap_or_default()).map(|mut b| b.stripe_page_of(list, asked)) else { return signed_out() };
    while told.waits_after.is_some_and(|n| s.bank().lets_go() == n) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    or_lost(told.said)
}

async fn stripe_payout(State(s): State<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    s.bank_for(&bearer(&headers).unwrap_or_default()).map(|b| b.stripe_payout(&id)).map_or_else(signed_out, answer)
}

/// Each page of a list of payouts, or of what is in one, that was asked for.
async fn pages_asked(State(s): State<Shared>) -> Response {
    Json(s.bank().paying.asked.clone()).into_response()
}

async fn book(State(s): State<Shared>) -> Response {
    Json(s.bank().book.clone()).into_response()
}

async fn answers_ready(State(s): State<Shared>) -> Response {
    Json(s.bank().answers_ready()).into_response()
}

/// How many requests to charge each method came.
async fn at_the_door(State(s): State<Shared>) -> Response {
    Json(s.bank().at_the_door()).into_response()
}

async fn asked(State(s): State<Shared>) -> Response {
    Json(s.bank().asked.clone()).into_response()
}

async fn refuses(State(s): State<Shared>) -> Response {
    Json(s.bank().refuses_keys().is_some()).into_response()
}

async fn questions(State(s): State<Shared>, Path(device): Path<String>) -> Response {
    Json(s.bank().questions(&device)).into_response()
}

async fn report(State(s): State<Shared>, headers: HeaderMap, Path((merchant, file)): Path<(String, String)>) -> Response {
    if head(&headers, "x-api-key").is_empty() {
        return signed_out();
    }
    let batch = bank::number_in(&file);
    let disputes = s.bank().dispute_report(&merchant, &file);
    match disputes.or_else(|| batch.and_then(|b| s.bank().report(&merchant, b))) {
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

/// Sends one notice as often as Harbor is to get it, and says what the last answer was.
async fn send(s: Shared, http: reqwest::Client, to: Arc<Deliver>, key: Arc<Vec<u8>>, notice: Notice) -> (Notice, u16) {
    let mut status = 0;
    for _ in 0..to.times {
        let ask = http.post(&to.url).header("content-type", "application/json");
        let said = if to.stripe {
            let body = s.bank().stripe_letter(&notice).to_string();
            ask.header("stripe-signature", stripe::sign(&body, &to.key, Utc::now())).body(body)
        } else if let Some((body, signature)) = token_letter(&notice, &key) {
            ask.header("hmacsignature", signature).body(body)
        } else {
            ask.body(letter(&notice, &key).to_string())
        };
        let said = said.send().await;
        status = said.map(|r| r.status().as_u16()).unwrap_or(0);
    }
    (notice, status)
}

/// Sends the notices that wait. One that is not taken stays, as it would at the provider.
async fn deliver(State(s): State<Shared>, Json(to): Json<Deliver>) -> Response {
    let key = if to.stripe { Vec::new() } else { hex::decode(&to.key).unwrap_or_default() };
    if key.is_empty() && !to.stripe {
        return (StatusCode::BAD_REQUEST, "the key is not hex").into_response();
    }
    let mut waiting: Vec<Notice> = {
        let mut bank = s.bank();
        let goes = |n: &Notice| {
            to.only.as_ref().is_none_or(|only| n.event == *only) && to.of.as_ref().is_none_or(|of| n.merchant == *of) && !to.not_of.contains(&n.merchant)
        };
        let (sent, others) = std::mem::take(&mut bank.outbox).into_iter().partition(goes);
        bank.outbox = others;
        sent
    };
    if to.backwards {
        waiting.reverse();
    }
    let http = reqwest::Client::new();
    let (mut out, mut left) = (Vec::new(), Vec::new());
    let (together, to, key) = (to.together, Arc::new(to), Arc::new(key));
    let sending = waiting.into_iter().map(|notice| send(s.clone(), http.clone(), to.clone(), key.clone(), notice));
    let mut sent = Vec::new();
    if together {
        for one in sending.map(tokio::spawn).collect::<Vec<_>>() {
            match one.await {
                Ok(one) => sent.push(one),
                Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("a notice was not sent: {e}")).into_response(),
            }
        }
    } else {
        for one in sending {
            sent.push(one.await);
        }
    }
    for (notice, status) in sent {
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

/// What this program shows whoever comes through the proxy.
fn certificate() -> anyhow::Result<Option<TlsAcceptor>> {
    let (Ok(cert), Ok(key)) = (std::env::var("PROOF_STRIPE_CERT"), std::env::var("PROOF_STRIPE_KEY")) else { return Ok(None) };
    let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, PrivateKeyDer::from_pem_file(key)?)?;
    Ok(Some(TlsAcceptor::from(Arc::new(config))))
}

/// One connection through the proxy. It leads here, or nowhere.
async fn through(mut from: TcpStream, tls: TlsAcceptor, here: std::net::SocketAddr) -> anyhow::Result<()> {
    let mut asked = Vec::new();
    while !asked.ends_with(b"\r\n\r\n") {
        anyhow::ensure!(asked.len() < 8192, "this is no request for a proxy");
        asked.push(from.read_u8().await?);
    }
    if !asked.starts_with(b"CONNECT api.stripe.com:443 ") {
        eprintln!("somebody wanted to go to another place: {}", String::from_utf8_lossy(&asked).lines().next().unwrap_or_default());
        return Ok(from.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await?);
    }
    from.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
    let mut from = tls.accept(from).await?;
    let mut to = TcpStream::connect(here).await?;
    // Harbor closes it when it likes, or is stopped in the middle.
    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
    Ok(())
}

/// Opens the proxy, when there is a certificate for it, and gives its address.
async fn proxy(here: std::net::SocketAddr) -> anyhow::Result<Option<String>> {
    let Some(tls) = certificate()? else { return Ok(None) };
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        while let Ok((from, _)) = listener.accept().await {
            let tls = tls.clone();
            tokio::spawn(async move {
                if let Err(e) = through(from, tls, here).await {
                    eprintln!("nobody came through the proxy: {e}");
                }
            });
        }
    });
    Ok(Some(address))
}

/// At the address where money is real, a key is another one than the same letters elsewhere.
async fn where_money_is_real(mut request: Request, then: middleware::Next) -> Response {
    let key = format!("{LIVE}{}", head(request.headers(), "x-api-key"));
    if let Ok(key) = HeaderValue::from_str(&key) {
        request.headers_mut().insert("x-api-key", key);
    }
    then.run(request).await
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let here = listener.local_addr()?;
    let address = format!("http://{here}");
    let proxy = proxy(here).await?;
    let shared = Shared::default();
    shared.bank().address.clone_from(&address);
    let api = Router::new()
        .route("/checkout/v72/payments", post(pay))
        .route("/checkout/v72/payments/{psp}/refunds", post(refund))
        .route("/checkout/v72/cancels", post(cancel))
        .route("/checkout/v72/sessions", post(sessions))
        .route("/checkout/v72/paymentLinks", post(make_page))
        .route("/checkout/v72/paymentLinks/{id}", get(read_page).patch(close_page))
        .route("/checkout/v72/storedPaymentMethods", get(stored))
        .route("/v1/merchants/{merchant}/devices/{device}/sync", post(sync))
        .route("/reports/download/MerchantAccount/{merchant}/{file}", get(report));
    let app = Router::new()
        .nest("/live", api.clone().layer(middleware::from_fn(where_money_is_real)))
        .merge(api)
        .route("/v1/account", get(stripe_account))
        .route("/v1/payment_intents", get(stripe_charges).post(stripe_charge))
        .route("/v1/refunds", get(stripe_refunds).post(stripe_refund))
        .route("/v1/checkout/sessions", post(stripe_page))
        .route("/v1/checkout/sessions/{id}", get(stripe_page_now))
        .route("/v1/checkout/sessions/{id}/expire", post(stripe_close_page))
        .route("/v1/setup_intents/{id}", get(stripe_stored))
        .route("/v1/events", get(stripe_told))
        .route("/v1/disputes", get(stripe_told))
        .route("/v1/radar/early_fraud_warnings", get(stripe_told))
        .route("/v1/disputes/{id}", get(stripe_thing))
        .route("/v1/radar/early_fraud_warnings/{id}", get(stripe_thing))
        .route("/v1/refunds/{id}", get(stripe_thing))
        .route("/v1/payouts", get(stripe_payouts))
        .route("/v1/payouts/{id}", get(stripe_payout))
        .route("/v1/balance_transactions", get(stripe_lines))
        .route("/bank/pages", get(pages_asked))
        .route("/bank/proxy", get(move || async move { Json(proxy) }))
        .route("/bank/book", get(book))
        .route("/bank/asked", get(asked))
        .route("/bank/refuses", get(refuses))
        .route("/bank/door", get(at_the_door))
        .route("/bank/questions/{device}", get(questions))
        .route("/bank/answers", get(answers_ready))
        .route("/bank/happen", post(happen))
        .route("/bank/deliver", post(deliver))
        .with_state(shared);
    println!("{address}");
    std::io::stdout().flush()?;
    axum::serve(listener, app).await?;
    Ok(())
}
