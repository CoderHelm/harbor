//! A stand-in for Adyen, written from its public documentation and never held against the real
//! thing, and a club that comes to it from another system.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::{HashMap, HashSet};
use std::panic::Location;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use chrono::{Days, Months};
use harbor::app::{App, Job};
use harbor::billing::runs;
use harbor::imports::{Import, run_folder};
use harbor::moving_payments::proving;
use harbor_core::check::Folder;
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::{Notify, Semaphore};
use uuid::Uuid;

use crate::billing_help::{EVERYTHING, month, send};
use crate::common::{Client, Reply, actor, folder, with_person};

pub const ACCOUNT: &str = "TidewaterCards";
/// A merchant account of another company, which knows nothing of the keys of requests at the first.
pub const OTHER_ACCOUNT: &str = "TidewaterNew";
pub const OTHER_KEY: &str = "other-company";
pub const NOTICE_KEY: &str = "44782def547aaa06c910c43932b1eb0c71fc68d9d0c057550c48ec2acf6ba056";

/// One charge the bank really made.
#[derive(Clone, Debug, PartialEq)]
pub struct Taken {
    pub reference: String,
    pub psp: String,
    pub account: String,
    pub payer: String,
    pub token: String,
    pub amount: i64,
}

pub struct Page {
    pub asked: Value,
    /// `active`, `paymentPending`, `completed` or `expired`.
    pub status: String,
    /// Whether closing it does anything.
    pub closes: bool,
    pub patched: usize,
}

#[derive(Default)]
pub struct Books {
    /// Stored methods by merchant account and payer.
    pub stored: HashMap<(String, String), Vec<Value>>,
    pub taken: Vec<Taken>,
    /// Answers by key, as Adyen repeats them.
    answers: HashMap<String, Value>,
    /// Payers whose first answer gets lost after the money was taken.
    pub lose: HashSet<String>,
    pub refunds: Vec<(String, i64)>,
    pub cancels: Vec<String>,
    pub sessions: Vec<Value>,
    pub pages: Vec<Page>,
    pub looks: HashMap<String, usize>,
    pub report: String,
    pub down: bool,
    /// The next charge or refund says that it arrived, and waits here before any money moves.
    pub wait: Option<Arc<(Notify, Notify)>>,
    /// The next thing asked for is done, says so, and its answer waits here.
    pub late: Option<Arc<(Notify, Notify)>>,
    /// Everything asked for is done, and each answer waits until this is closed.
    pub all_late: Option<Arc<Semaphore>>,
    /// How often a charge or refund was asked for.
    pub asks: usize,
    /// No charge or refund gets an answer, and none is made.
    pub mute: bool,
    pub terminal: HashMap<String, Value>,
    pub terminal_silent: bool,
    /// The reader answers nothing at all, whatever it did.
    pub terminal_away: bool,
    /// Somebody is still at the reader.
    pub terminal_busy: bool,
}

#[derive(Clone)]
pub struct Fake {
    pub books: Arc<Mutex<Books>>,
    pub host: String,
}

type Said = (StatusCode, Json<Value>);

fn no(status: StatusCode, code: &str, message: &str) -> Said {
    (status, Json(json!({ "status": status.as_u16(), "errorCode": code, "message": message, "errorType": "validation" })))
}

fn may(headers: &HeaderMap) -> Result<(), Said> {
    if headers.get("x-api-key").is_some_and(|k| k == "test-key") {
        Ok(())
    } else {
        Err(no(StatusCode::UNAUTHORIZED, "000", "HTTP Status Response - Unauthorized"))
    }
}

/// The key of another company opens its own merchant account and no other.
fn may_at(headers: &HeaderMap, account: &Value) -> Result<(), Said> {
    let account = account.as_str().unwrap();
    if headers.get("x-api-key").is_some_and(|k| k == OTHER_KEY) {
        return if account == OTHER_ACCOUNT { Ok(()) } else { Err(no(StatusCode::FORBIDDEN, "901", "Invalid Merchant Account")) };
    }
    may(headers)
}

async fn waits(books: &Mutex<Books>) {
    let wait = books.lock().unwrap().wait.take();
    if let Some(wait) = wait {
        wait.0.notify_one();
        wait.1.notified().await;
    }
}

async fn answers_late(State(books): State<Arc<Mutex<Books>>>, request: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let (does, path) = (request.method() == axum::http::Method::POST, request.uri().path());
    if does && (path.ends_with("/payments") || path.ends_with("/refunds")) {
        books.lock().unwrap().asks += 1;
    }
    let said = next.run(request).await;
    let late = if does { books.lock().unwrap().late.take() } else { None };
    if let Some(late) = late {
        late.0.notify_one();
        late.1.notified().await;
    }
    let all_late = if does { books.lock().unwrap().all_late.clone() } else { None };
    if let Some(all_late) = all_late {
        assert!(all_late.acquire().await.is_err(), "it only ever closes");
    }
    said
}

async fn payments(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Json(body): Json<Value>) -> Result<Said, Said> {
    waits(&books).await;
    may_at(&headers, &body["merchantAccount"])?;
    let key = headers["idempotency-key"].to_str().unwrap();
    assert!(key.len() <= 64);
    let key = format!("{} {key}", body["merchantAccount"]);
    let mut b = books.lock().unwrap();
    if let Some(said) = b.answers.get(&key) {
        return Ok((StatusCode::OK, Json(said.clone())));
    }
    if b.mute {
        return Err((StatusCode::BAD_GATEWAY, Json(Value::Null)));
    }
    let (account, payer) = (body["merchantAccount"].as_str().unwrap().to_string(), body["shopperReference"].as_str().unwrap_or_default().to_string());
    let token = body["paymentMethod"]["storedPaymentMethodId"].as_str().unwrap().to_string();
    let amount = body["amount"]["value"].as_i64().unwrap();
    assert_eq!((body["shopperInteraction"].as_str(), body["recurringProcessingModel"].as_str().is_some()), (Some("ContAuth"), true));
    let there = b.stored.get(&(account.clone(), payer.clone())).is_some_and(|l| l.iter().any(|m| m["id"] == token.as_str()));
    if !there {
        return Err(no(StatusCode::UNPROCESSABLE_ENTITY, "800", "Contract not found"));
    }
    let psp = format!("PSP{:013}", b.answers.len() + 1);
    let said = if token.contains("poor") {
        json!({ "pspReference": psp, "resultCode": "Refused", "refusalReason": "Not enough balance", "refusalReasonCode": "12", "merchantReference": body["reference"] })
    } else {
        b.taken.push(Taken {
            reference: body["reference"].as_str().unwrap().into(),
            psp: psp.clone(),
            account: account.clone(),
            payer: payer.clone(),
            token,
            amount,
        });
        json!({ "pspReference": psp, "resultCode": "Authorised", "amount": body["amount"], "merchantReference": body["reference"] })
    };
    b.answers.insert(key, said.clone());
    if b.lose.remove(&payer) {
        return Err((StatusCode::BAD_GATEWAY, Json(Value::Null)));
    }
    Ok((StatusCode::OK, Json(said)))
}

async fn stored(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Result<Said, Said> {
    may(&headers)?;
    let mut b = books.lock().unwrap();
    if b.down {
        return Err(no(StatusCode::SERVICE_UNAVAILABLE, "905", "Down for a moment"));
    }
    let (account, payer) = (q["merchantAccount"].clone(), q["shopperReference"].clone());
    if !account.starts_with("Tidewater") {
        return Err(no(StatusCode::FORBIDDEN, "901", "Invalid Merchant Account"));
    }
    *b.looks.entry(payer.clone()).or_default() += 1;
    let list = b.stored.get(&(account.clone(), payer.clone())).cloned().unwrap_or_default();
    Ok((StatusCode::OK, Json(json!({ "merchantAccount": account, "shopperReference": payer, "storedPaymentMethods": list }))))
}

async fn refund(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Path(psp): Path<String>, Json(body): Json<Value>) -> Result<Said, Said> {
    waits(&books).await;
    may_at(&headers, &body["merchantAccount"])?;
    let mut b = books.lock().unwrap();
    let key = format!("{} {}", body["merchantAccount"], headers["idempotency-key"].to_str().unwrap());
    if let Some(said) = b.answers.get(&key) {
        return Ok((StatusCode::CREATED, Json(said.clone())));
    }
    if b.mute {
        return Err((StatusCode::BAD_GATEWAY, Json(Value::Null)));
    }
    if b.taken.iter().any(|t| t.psp == psp && body["merchantAccount"] != t.account.as_str()) {
        return Err(no(StatusCode::UNPROCESSABLE_ENTITY, "167", "Original pspReference required for this operation"));
    }
    b.refunds.push((psp.clone(), body["amount"]["value"].as_i64().unwrap()));
    let said =
        json!({ "paymentPspReference": psp, "pspReference": format!("REF{:013}", b.answers.len() + 1), "status": "received", "reference": body["reference"] });
    b.answers.insert(key, said.clone());
    Ok((StatusCode::CREATED, Json(said)))
}

async fn cancel(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Json(body): Json<Value>) -> Result<Said, Said> {
    may_at(&headers, &body["merchantAccount"])?;
    assert_eq!(body["merchantAccount"], ACCOUNT);
    books.lock().unwrap().cancels.push(body["paymentReference"].as_str().unwrap().into());
    Ok((StatusCode::CREATED, Json(json!({ "pspReference": "CAN1", "status": "received", "paymentReference": body["paymentReference"] }))))
}

async fn session(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Json(body): Json<Value>) -> Result<Said, Said> {
    may(&headers)?;
    let mut b = books.lock().unwrap();
    let key = headers["idempotency-key"].to_str().unwrap().to_string();
    if let Some(said) = b.answers.get(&key) {
        return Ok((StatusCode::CREATED, Json(said.clone())));
    }
    b.sessions.push(body.clone());
    let n = b.sessions.len();
    let said = json!({ "id": format!("CS{n}"), "url": format!("https://test.adyen.link/PL{n}"), "mode": "hosted", "reference": body["reference"] });
    b.answers.insert(key, said.clone());
    Ok((StatusCode::CREATED, Json(said)))
}

/// A page to pay on. It says `active` until a test says something else.
async fn pay_link(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Json(body): Json<Value>) -> Result<Said, Said> {
    may(&headers)?;
    let mut b = books.lock().unwrap();
    if b.down {
        return Err(no(StatusCode::SERVICE_UNAVAILABLE, "905", "Down for a moment"));
    }
    let key = headers["idempotency-key"].to_str().unwrap().to_string();
    if let Some(said) = b.answers.get(&key) {
        return Ok((StatusCode::CREATED, Json(said.clone())));
    }
    let id = format!("PLINK{}", b.pages.len() + 1);
    let said = json!({ "id": id, "url": format!("https://test.adyen.link/{id}"), "status": "active", "reference": body["reference"] });
    b.pages.push(Page { asked: body, status: "active".into(), closes: true, patched: 0 });
    b.answers.insert(key, said.clone());
    Ok((StatusCode::CREATED, Json(said)))
}

async fn link_state(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Path(id): Path<String>) -> Result<Said, Said> {
    may(&headers)?;
    let b = books.lock().unwrap();
    if b.down {
        return Err(no(StatusCode::SERVICE_UNAVAILABLE, "905", "Down for a moment"));
    }
    let n: usize = id.trim_start_matches("PLINK").parse().unwrap();
    Ok((StatusCode::OK, Json(json!({ "id": id, "status": b.pages[n - 1].status }))))
}

async fn close_link(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap, Path(id): Path<String>, Json(body): Json<Value>) -> Result<Said, Said> {
    may(&headers)?;
    assert_eq!(body, json!({ "status": "expired" }));
    let mut b = books.lock().unwrap();
    if b.down {
        return Err(no(StatusCode::SERVICE_UNAVAILABLE, "905", "Down for a moment"));
    }
    let n: usize = id.trim_start_matches("PLINK").parse().unwrap();
    let page = &mut b.pages[n - 1];
    page.patched += 1;
    if page.closes && page.status == "active" {
        page.status = "expired".into();
    }
    // It always says that it closed the page, which is not to be relied on.
    Ok((StatusCode::OK, Json(json!({ "id": id, "status": "expired" }))))
}

async fn device(
    State(books): State<Arc<Mutex<Books>>>,
    headers: HeaderMap,
    Path((_, device)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Said, Said> {
    may(&headers)?;
    let ask = &body["SaleToPOIRequest"];
    let head = &ask["MessageHeader"];
    assert!(head["ServiceID"].as_str().unwrap().len() <= 10);
    assert_eq!(head["POIID"], device.as_str());
    let mut b = books.lock().unwrap();
    let said = match head["MessageCategory"].as_str().unwrap() {
        "Payment" => {
            let sale = &ask["PaymentRequest"]["SaleData"]["SaleTransactionID"]["TransactionID"];
            let said = json!({
                "Response": { "Result": "Success" },
                "POIData": { "POITransactionID": { "TransactionID": format!("oLkO001.TERM{}", b.terminal.len() + 1) } },
                "PaymentResult": { "AmountsResp": { "AuthorizedAmount": ask["PaymentRequest"]["PaymentTransaction"]["AmountsReq"]["RequestedAmount"] } },
                "SaleData": { "SaleTransactionID": { "TransactionID": sale } },
            });
            b.terminal.insert(head["ServiceID"].as_str().unwrap().into(), said.clone());
            if b.terminal_silent || b.terminal_away {
                return Err((StatusCode::GATEWAY_TIMEOUT, Json(Value::Null)));
            }
            json!({ "MessageHeader": head, "PaymentResponse": said })
        }
        "TransactionStatus" => {
            if b.terminal_away {
                return Err((StatusCode::GATEWAY_TIMEOUT, Json(Value::Null)));
            }
            if b.terminal_busy {
                let said = json!({ "TransactionStatusResponse": { "Response": { "Result": "Failure", "ErrorCondition": "InProgress" } } });
                return Ok((StatusCode::OK, Json(json!({ "SaleToPOIResponse": said }))));
            }
            let of = ask["TransactionStatusRequest"]["MessageReference"]["ServiceID"].as_str().unwrap();
            match b.terminal.get(of) {
                Some(said) => {
                    json!({ "TransactionStatusResponse": { "Response": { "Result": "Success" }, "RepeatedMessageResponse": { "RepeatedResponseMessageBody": { "PaymentResponse": said } } } })
                }
                None => json!({ "TransactionStatusResponse": { "Response": { "Result": "Failure", "ErrorCondition": "NotFound" } } }),
            }
        }
        other => panic!("{other}"),
    };
    Ok((StatusCode::OK, Json(json!({ "SaleToPOIResponse": said }))))
}

async fn report(State(books): State<Arc<Mutex<Books>>>, headers: HeaderMap) -> Result<String, Said> {
    may(&headers)?;
    Ok(books.lock().unwrap().report.clone())
}

impl Fake {
    pub async fn start() -> Self {
        let books = Arc::new(Mutex::new(Books::default()));
        let app = Router::new()
            .route("/checkout/v72/payments", post(payments))
            .route("/checkout/v72/storedPaymentMethods", get(stored))
            .route("/checkout/v72/payments/{psp}/refunds", post(refund))
            .route("/checkout/v72/cancels", post(cancel))
            .route("/checkout/v72/sessions", post(session))
            .route("/checkout/v72/paymentLinks", post(pay_link))
            .route("/checkout/v72/paymentLinks/{id}", get(link_state).patch(close_link))
            .route("/v1/merchants/{account}/devices/{device}/sync", post(device))
            .route("/reports/download/MerchantAccount/{account}/{file}", get(report))
            .layer(axum::middleware::from_fn_with_state(books.clone(), answers_late))
            .with_state(books.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { books, host }
    }

    pub fn holds(&self, account: &str, payer: &str, token: &str, four: &str) {
        let year = month().0.format("%Y").to_string().parse::<i32>().unwrap() + 3;
        self.holds_until(account, payer, token, four, year);
    }

    pub fn holds_until(&self, account: &str, payer: &str, token: &str, four: &str, year: i32) {
        let method = json!({ "id": token, "type": "scheme", "brand": "visa", "name": "VISA", "lastFour": four, "expiryMonth": "01", "expiryYear": year.to_string(),
            "supportedRecurringProcessingModels": ["CardOnFile", "Subscription", "UnscheduledCardOnFile"], "networkTxReference": "NET1" });
        self.books.lock().unwrap().stored.entry((account.into(), payer.into())).or_default().push(method);
    }

    pub fn taken(&self) -> Vec<Taken> {
        self.books.lock().unwrap().taken.clone()
    }

    pub async fn switch_on(&self, pool: &PgPool, club: Uuid, account: &str, kinds: &[&str]) -> Uuid {
        let id = Uuid::now_v7();
        let settings = json!({ "merchant_account": account, "environment": "test", "per_second": 10_000, "test_host": self.host, "test_keys": { "api_key": "test-key", "notice_secret": NOTICE_KEY } });
        sqlx::query(
            "INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'adyen', $3, 'pretend', $4, 'on')",
        )
        .bind(id)
        .bind(club)
        .bind(kinds)
        .bind(settings)
        .execute(pool)
        .await
        .unwrap();
        // The old system's payments are heard of, and the notices leave nothing out.
        sqlx::query("INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, lacks) VALUES ($1, 'before', 'AUTHORISATION', 'history', 'nothing')")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        id
    }
}

/// One item of a standard notice, signed as Adyen signs it.
pub fn item(event: &str, psp: &str, original: &str, reference: &str, amount: i64, success: bool, more: Value) -> Value {
    let currency = more["currency"].as_str().unwrap_or("USD").to_string();
    let over = format!("{psp}:{original}:{ACCOUNT}:{reference}:{amount}:{currency}:{event}:{success}");
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&hex::decode(NOTICE_KEY).unwrap()).unwrap();
    mac.update(over.as_bytes());
    let signature = base64::prelude::BASE64_STANDARD.encode(mac.finalize().into_bytes());
    let mut item = json!({
        "additionalData": { "hmacSignature": signature }, "pspReference": psp, "originalReference": original, "merchantAccountCode": ACCOUNT, "merchantReference": reference,
        "amount": { "value": amount, "currency": currency }, "eventCode": event, "success": success.to_string(), "eventDate": chrono::Utc::now().to_rfc3339(), "paymentMethod": "visa",
    });
    for (k, v) in more.as_object().into_iter().flatten() {
        if k == "additionalData" {
            for (k, v) in v.as_object().unwrap() {
                item["additionalData"][k] = v.clone();
            }
        } else {
            item[k] = v.clone();
        }
    }
    item
}

pub struct Mover {
    pub app: App,
    pub pool: PgPool,
    pub fake: Fake,
    pub desk: Client,
    /// Somebody else, who approves.
    pub boss: Client,
    /// Who moves the club.
    pub lead: Client,
    pub club: Uuid,
    pub provider: Uuid,
}

/// The files of a club with one member for each entry: what the old system calls the card, and what Adyen does.
pub fn files(people: usize) -> Vec<(&'static str, String)> {
    let (first, _) = month();
    let (before, last) = (first - Days::new(1), first - Months::new(1));
    let joined = first - Months::new(7);
    let mut all = vec![
        ("people", String::from("id,first_name,last_name,birth_date\n")),
        ("plans", String::from("id,name,billing_cadence\nL1,One Club,monthly\n")),
        ("memberships", String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency,payment_method_id\n")),
        ("membership_people", String::from("id,membership_id,person_id\n")),
        ("payment_methods", String::from("id,payer_person_id,club_id,provider,token_ref,payer_ref,kind,label,last_four,is_default,merchant_account\n")),
        (
            "payments",
            String::from(
                "id,payer_person_id,club_id,membership_id,paid_on,period_from,period_to,kind,cause,result,amount,currency,payment_method_id,provider,payment_ref\n",
            ),
        ),
    ];
    for n in 1..=people {
        all[0].1 += &format!("P{n},Ada{n},Moss,1980-02-03\n");
        all[2].1 += &format!("M{n},L1,C1,P{n},active,{joined},{before},129.00,USD,\n");
        all[3].1 += &format!("MP{n},M{n},P{n}\n");
        all[4].1 += &format!("T{n},P{n},C1,adyen,TOK{n},SHOP{n},card,Visa ending 100{n},100{n},true,{ACCOUNT}\n");
        all[5].1 += &format!("Y{n},P{n},C1,M{n},{last},{last},{before},card,recurring,paid,129.00,USD,T{n},adyen,OLD{n}\n");
    }
    all
}

pub fn into_folder(files: &[(&'static str, String)]) -> Folder {
    let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    folder(&files)
}

/// Brings the files in, switches Adyen on, and has it hold what the files say.
pub async fn moved(app: App, files: Vec<(&'static str, String)>, holds: usize) -> Mover {
    let done = bring(&app, &files).await;
    assert_eq!((done.state.as_str(), done.reconcile.as_ref().map(|r| r.agrees)), ("done", Some(true)), "{:?}", done.failure);
    let pool = app.pool.clone();
    let club: Uuid =
        sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE file = 'clubs' AND source_key = 'C1'").fetch_one(&pool).await.unwrap();
    let fake = Fake::start().await;
    for n in 1..=holds {
        fake.holds(ACCOUNT, &format!("SHOP{n}"), &format!("TOK{n}"), &format!("100{n}"));
    }
    let provider = fake.switch_on(&pool, club, ACCOUNT, &["card", "bank"]).await;
    let (desk, boss) = (with_person(&app, EVERYTHING).await, with_person(&app, EVERYTHING).await);
    let lead = with_person(&app, &["imports.run", "people.read", "settings.manage", "billing.read", "billing.write"]).await;
    Mover { app, pool, fake, desk, boss, lead, club, provider }
}

pub async fn bring(app: &App, files: &[(&'static str, String)]) -> Import {
    run_folder(app, &into_folder(files), "old", false, &actor()).await.unwrap()
}

impl Mover {
    pub async fn ask(&self, method: &str, path: &str, body: Value) -> Reply {
        send(&self.desk, method, path, body, None).await
    }

    /// The address stays out of a failure, since it can name an account. The place of the call says enough.
    #[track_caller]
    pub fn done<'a>(&'a self, method: &'a str, path: &'a str, body: Value) -> impl Future<Output = Value> + 'a {
        let at = Location::caller();
        async move {
            let r = self.ask(method, path, body).await;
            assert!(r.status.is_success(), "{method} at {at}: {} {}", r.status, r.body);
            r.body
        }
    }

    #[track_caller]
    pub fn get<'a>(&'a self, path: &'a str) -> impl Future<Output = Value> + 'a {
        let at = Location::caller();
        async move {
            let r = self.desk.get(path).await;
            assert!(r.status.is_success(), "GET at {at}: {} {}", r.status, r.body);
            r.body
        }
    }

    pub fn at(&self, path: &str) -> String {
        format!("/v1/clubs/{}/{path}", self.club)
    }

    /// Looks everything up. What was found, by finding.
    pub async fn proved(&self) -> Vec<(String, i64)> {
        self.done("POST", &self.at("proving"), json!({ "action": "start" })).await;
        let run: Uuid = sqlx::query_scalar("SELECT id FROM billing.proof_run WHERE state = 'running'").fetch_one(&self.pool).await.unwrap();
        assert!(proving::go_on(&crate::common::program(&self.app).await, run, None).await.unwrap());
        self.findings().await
    }

    pub async fn findings(&self) -> Vec<(String, i64)> {
        let mut found: Vec<(String, i64)> = self.get(&self.at("proving")).await["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["finding"].as_str().unwrap().into(), f["count"].as_i64().unwrap()))
            .collect();
        found.sort();
        found
    }

    /// What still stands in the way, as (problem, how many, how many of them accepted).
    pub async fn blockers(&self) -> Vec<(String, i64, i64)> {
        let ready = self.get(&self.at("moving/ready")).await;
        let mut out: Vec<(String, i64, i64)> = ready["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| (b["problem"].as_str().unwrap().into(), b["count"].as_i64().unwrap(), b["accepted"].as_i64().unwrap()))
            .collect();
        out.sort();
        assert_eq!(ready["ready"], out.iter().all(|b| b.1 == b.2));
        out
    }

    #[track_caller]
    fn leads<'a>(&'a self, method: &'a str, path: &'a str, body: Value) -> impl Future<Output = Value> + 'a {
        let at = Location::caller();
        async move {
            let r = send(&self.lead, method, path, body, None).await;
            assert!(r.status.is_success(), "{method} at {at}: {} {}", r.status, r.body);
            r.body
        }
    }

    /// The guided move of the club.
    pub async fn the_move(&self) -> String {
        let known: Option<Uuid> = sqlx::query_scalar("SELECT id FROM platform.move").fetch_optional(&self.pool).await.unwrap();
        if let Some(id) = known {
            return format!("/v1/moves/{id}");
        }
        let on = month().1 + Days::new(20);
        let body =
            json!({ "name": "Tidewater North", "club_id": self.club, "source": "old", "size": "small", "switch_on": on, "billing_day": 1, "lead": "Rosa" });
        format!("/v1/moves/{}", self.leads("POST", "/v1/moves", body).await["id"].as_str().unwrap())
    }

    /// Says that nobody shares a bill, when no file does.
    async fn nobody_shares(&self) {
        let last: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM platform.import_batch WHERE source = 'old' AND state = 'done' AND whole AND platform.shares_open('old') = 'not_said' ORDER BY finished_at DESC, id DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
        .unwrap();
        if let Some(last) = last {
            self.leads("POST", &format!("/v1/imports/{last}/nobody-shares"), json!({ "name": "Rosa Hale" })).await;
        }
    }

    /// Switches a club or some people. Nobody is charged by it.
    pub async fn turn(&self, body: Value) -> String {
        let path = self.the_move().await;
        self.nobody_shares().await;
        if body["what"] == "club" {
            for gate in ["data", "billing", "payments", "staff", "back"] {
                self.leads("PUT", &format!("{path}/gates/{gate}/pass"), json!({ "reason": "This is only a test club." })).await;
            }
        }
        let turn: Uuid = self.leads("POST", &format!("{path}/turns"), body).await["id"].as_str().unwrap().parse().unwrap();
        crate::common::program(&self.app).await.run(Job::Turn(turn), None).await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM platform.move_turn WHERE id = $1").bind(turn).fetch_one(&self.pool).await.unwrap();
        assert_eq!(state, "switched");
        format!("{path}/turns/{turn}")
    }

    /// Confirms that the old system stopped, and that Harbor bills what fell due since.
    pub async fn confirm(&self, turn: &str) -> Reply {
        let due = self.lead.get(&format!("{turn}/unbilled")).await.body;
        let open: Vec<&Value> = due.as_array().unwrap().iter().filter(|d| d["reason"].is_null()).map(|d| &d["membership_id"]).collect();
        if !open.is_empty() {
            self.leads("PUT", &format!("{turn}/unbilled"), json!({ "memberships": open, "reason": "They stopped before the first" })).await;
        }
        let payers = json!({ "payers": self.lead.get(&format!("{turn}/payers")).await.body.as_array().unwrap().len() });
        self.leads("POST", &format!("{turn}/off"), payers.clone()).await;
        // As if the last complete export was made after that.
        sqlx::query("UPDATE platform.import_batch SET taken_at = clock_timestamp(), created_at = clock_timestamp() WHERE state = 'done' AND whole")
            .execute(&self.pool)
            .await
            .unwrap();
        send(&self.lead, "POST", &format!("{turn}/confirm"), payers, None).await
    }

    /// Goes through the switch of the whole club as far as it lets us.
    pub async fn take_over(&self) -> Reply {
        let known: Option<(Uuid, Uuid)> =
            sqlx::query_as("SELECT move_id, id FROM platform.move_turn WHERE what = 'club' AND state = 'switched'").fetch_optional(&self.pool).await.unwrap();
        let turn = match known {
            Some((id, turn)) => format!("/v1/moves/{id}/turns/{turn}"),
            None => self.turn(json!({ "what": "club" })).await,
        };
        self.confirm(&turn).await
    }

    pub async fn back(&self, turn: &str) {
        self.leads("POST", &format!("{turn}/back"), json!({ "reason": "The new reader does not work" })).await;
        crate::common::program(&self.app).await.run(Job::Turn(turn.rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();
    }

    /// Bills this month in the two steps of a first run.
    pub async fn first_run(&self) -> Uuid {
        let run = self.looked().await;
        assert_eq!(self.act(&self.boss, run, json!({ "action": "approve" })).await.status, StatusCode::OK);
        assert_eq!(self.act(&self.desk, run, json!({ "action": "start", "first": 1 })).await.status, StatusCode::OK);
        self.bill(run).await;
        let state: String = sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1").bind(run).fetch_one(&self.pool).await.unwrap();
        if state == "paused" {
            assert_eq!(self.act(&self.desk, run, json!({ "action": "resume" })).await.status, StatusCode::OK);
            self.bill(run).await;
        }
        run
    }

    /// Who may be charged by Harbor, as `person at club`.
    pub async fn chargeable(&self) -> Vec<String> {
        self.texts(
            "SELECT p.source_key || ' at ' || c.source_key FROM billing.account a JOIN platform.import_record p ON p.target_id = a.person_id AND p.file = 'people'
             JOIN platform.import_record c ON c.target_id = a.club_id AND c.file = 'clubs' WHERE platform.may_charge(a.club_id, a.person_id) ORDER BY 1",
        )
        .await
    }

    /// Works this month out.
    pub async fn looked(&self) -> Uuid {
        let run = self.done("POST", "/v1/billing/runs", json!({ "club_id": self.club, "month": month().0 })).await;
        let id = run["id"].as_str().unwrap().parse().unwrap();
        runs::preview(&crate::common::program(&self.app).await, id).await.unwrap();
        id
    }

    pub async fn act(&self, who: &Client, run: Uuid, body: Value) -> Reply {
        let path = format!("/v1/billing/runs/{run}");
        let version = self.get(&path).await["version"].as_i64();
        send(who, "POST", &path, body, version).await
    }

    /// Bills whatever a run has left to do.
    pub async fn bill(&self, run: Uuid) {
        assert!(runs::bill(&crate::common::program(&self.app).await, run, None).await.unwrap());
    }

    pub async fn notice(&self, items: &[Value]) -> StatusCode {
        use tower::ServiceExt;
        let items: Vec<Value> = items.iter().map(|i| json!({ "NotificationRequestItem": i })).collect();
        let body = json!({ "live": "false", "notificationItems": items }).to_string();
        let r = axum::http::Request::post(format!("/v1/payments/notices/{}", self.provider)).body(axum::body::Body::from(body)).unwrap();
        harbor::app::router(crate::common::program(&self.app).await).oneshot(r).await.unwrap().status()
    }

    /// A notice about a stored method, signed over the whole body as Adyen signs those.
    pub async fn token_notice(&self, body: Value) -> StatusCode {
        use tower::ServiceExt;
        let body = body.to_string();
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&hex::decode(NOTICE_KEY).unwrap()).unwrap();
        mac.update(body.as_bytes());
        let signature = base64::prelude::BASE64_STANDARD.encode(mac.finalize().into_bytes());
        let r = axum::http::Request::post(format!("/v1/payments/notices/{}", self.provider))
            .header("hmacsignature", signature)
            .body(axum::body::Body::from(body))
            .unwrap();
        harbor::app::router(crate::common::program(&self.app).await).oneshot(r).await.unwrap().status()
    }

    pub async fn number(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    pub async fn texts(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql).fetch_all(&self.pool).await.unwrap()
    }

    pub async fn account(&self, n: usize) -> Uuid {
        sqlx::query_scalar("SELECT a.id FROM billing.account a JOIN people.person p ON p.id = a.person_id WHERE p.first_name = $1")
            .bind(format!("Ada{n}"))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}
