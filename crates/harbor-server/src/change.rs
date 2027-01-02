//! One way to change a record: once per request key, with its audit entry and event.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Json;
use axum::body::{Body, HttpBody};
use axum::extract::{FromRequestParts, MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use sqlx::{PgConnection, Postgres, Transaction};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::developer::door::Member;
use crate::error::{Error, OldPlan, Result};
use crate::history::{refused, words};

/// Routes that move money or change what somebody owes. They refuse to run without an `Idempotency-Key`, because a program that
/// repeats one after a timeout would otherwise do it twice.
pub const NEEDS_KEY: &[(&str, &str)] = &[
    ("POST", "/v1/imports/{id}/balances/{balance}"),
    ("PATCH", "/v1/billing/accounts/{id}"),
    ("POST", "/v1/billing/accounts/{id}/credit"),
    ("POST", "/v1/billing/accounts/{id}/gift-card"),
    ("POST", "/v1/billing/credits/{id}"),
    ("POST", "/v1/billing/debts/{id}/charge"),
    ("POST", "/v1/billing/debts/{id}/write-off"),
    ("POST", "/v1/billing/deposits"),
    ("POST", "/v1/billing/deposits/{id}/match"),
    ("POST", "/v1/billing/failures/{id}"),
    ("POST", "/v1/billing/gift-cards"),
    ("POST", "/v1/billing/payout-lines/{id}/settle"),
    ("POST", "/v1/billing/shared-lines/{id}/club"),
    ("POST", "/v1/billing/shared-fees/{id}"),
    ("POST", "/v1/billing/runs/{id}"),
    ("POST", "/v1/billing/runs/{id}/items/{item}/confirm"),
    ("POST", "/v1/billing/runs/{id}/prices"),
    ("POST", "/v1/billing/splits"),
    ("POST", "/v1/billing/splits/{id}"),
    ("POST", "/v1/billing/splits/{id}/end"),
    ("POST", "/v1/billing/unbilled/{membership_id}/{month}/bill"),
    ("POST", "/v1/billing/unbilled/{membership_id}/{month}/let-go"),
    ("POST", "/v1/billing/write-offs/{id}"),
    ("POST", "/v1/bookings/{id}/bill-fee"),
    ("POST", "/v1/bookings/{id}/waive-fee"),
    ("PATCH", "/v1/clubs/{id}/billing"),
    ("POST", "/v1/clubs/{id}/billing"),
    ("PUT", "/v1/clubs/{id}/billing/by-itself"),
    ("POST", "/v1/clubs/{id}/billing/by-itself"),
    ("POST", "/v1/billing/by-itself"),
    ("POST", "/v1/clubs/{id}/billing/works-again"),
    ("PUT", "/v1/companies/{id}/billing"),
    ("PATCH", "/v1/company-agreements/{id}"),
    ("POST", "/v1/company-people/{id}/leave"),
    ("POST", "/v1/desk/charges"),
    ("POST", "/v1/desk/drawers/{id}/count"),
    ("POST", "/v1/desk/payments"),
    ("POST", "/v1/desk/sales"),
    ("POST", "/v1/desk/sales/ended"),
    ("POST", "/v1/desk/sales/{id}/returns"),
    ("POST", "/v1/invoices"),
    ("POST", "/v1/invoices/{id}/credit"),
    ("POST", "/v1/invoices/{id}/installments"),
    ("POST", "/v1/invoices/{id}/keep"),
    ("POST", "/v1/me/memberships"),
    ("POST", "/v1/me/memberships/{id}/changes"),
    ("POST", "/v1/me/payment-pages"),
    ("POST", "/v1/membership-changes/{id}/undo"),
    ("POST", "/v1/memberships"),
    ("POST", "/v1/membership-exceptions/{id}/answer"),
    ("POST", "/v1/memberships/{id}/changes"),
    ("POST", "/v1/moves/{id}/parts/{part}/bill"),
    ("POST", "/v1/moves/{id}/turns"),
    ("POST", "/v1/moves/{id}/turns/{turn}/back"),
    ("POST", "/v1/moves/{id}/turns/{turn}/confirm"),
    ("POST", "/v1/moves/{id}/turns/{turn}/go-on"),
    ("POST", "/v1/moves/{id}/turns/{turn}/off"),
    ("POST", "/v1/old-payments/{id}/take-on"),
    ("POST", "/v1/old-payments/{id}/what-for"),
    ("POST", "/v1/switch-exceptions/{id}/settle"),
    ("POST", "/v1/payments"),
    ("POST", "/v1/payments/{id}/cancel"),
    ("POST", "/v1/payments/{id}/refunds"),
    ("POST", "/v1/people/{id}/merge"),
    ("POST", "/v1/price-increases/{id}/commit"),
    ("POST", "/v1/price-increases/{id}/drop"),
    ("POST", "/v1/price-increases/{id}/members"),
    ("POST", "/v1/terminals/{id}/payments"),
];

/// The key a caller sent, when it can be used.
fn sent_key(headers: &HeaderMap) -> Option<&str> {
    headers.get("idempotency-key").and_then(|v| v.to_str().ok()).filter(|k| !k.is_empty() && k.len() <= 200)
}

/// Stands before every route and turns back a request that needs a key and has none.
pub async fn needs_key(State(app): State<App>, path: MatchedPath, request: Request, next: Next) -> Response {
    if sent_key(request.headers()).is_some() || !NEEDS_KEY.contains(&(request.method().as_str(), path.as_str())) {
        return next.run(request).await;
    }
    // Whoever is not signed in hears that first.
    let of_member = path.as_str().starts_with("/v1/me/");
    let (mut parts, _) = request.into_parts();
    let known =
        if of_member { Member::from_request_parts(&mut parts, &app).await.map(|_| ()) } else { Caller::from_request_parts(&mut parts, &app).await.map(|_| ()) };
    known.err().unwrap_or_else(Error::needs_key).into_response()
}

tokio::task_local! {
    /// Whether this request has asked a provider for something.
    static LEFT: Arc<AtomicBool>;
}

/// Says that something was asked outside, so that this request is not done a second time.
pub(crate) fn something_left() {
    let _ = LEFT.try_with(|left| left.store(true, Ordering::Relaxed));
}

/// Larger ones are files.
const BODY_KEPT: usize = 256 * 1024;

/// Does a request again, once, that met a connection from before a change of the database. Only one that reads, or one of
/// [`NEEDS_KEY`], which are known by their key when what they did was saved. Never after something was asked outside.
pub async fn once_more(path: MatchedPath, request: Request, next: Next) -> Response {
    let small = request.body().size_hint().upper().is_some_and(|size| size <= BODY_KEPT as u64);
    if !small || (request.method() != Method::GET && !NEEDS_KEY.contains(&(request.method().as_str(), path.as_str()))) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(body) = axum::body::to_bytes(body, BODY_KEPT).await else {
        return Error::invalid("body", "This request did not arrive whole. Send it again.").into_response();
    };
    let again = Request::from_parts(parts.clone(), Body::from(body.clone()));
    let left = Arc::new(AtomicBool::new(false));
    let answer = LEFT.scope(left.clone(), next.clone().run(Request::from_parts(parts, Body::from(body)))).await;
    if answer.extensions().get::<OldPlan>().is_none() || left.load(Ordering::Relaxed) {
        return answer;
    }
    LEFT.scope(left, next.run(again)).await
}

thread_local! {
    /// Set while an answer is written down to be kept. True once a secret was left out of it.
    static KEEPING: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Given out in the first answer only. A repeat of the request gets `null` here and `shown_once`, because it is not kept.
#[derive(Clone, PartialEq, Deserialize, sqlx::Type, ToSchema)]
#[sqlx(transparent)]
pub struct Secret(pub String);

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        if KEEPING.get().is_some() {
            KEEPING.set(Some(true));
            return to.serialize_none();
        }
        to.serialize_str(&self.0)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// An answer as it is kept for a repeat, without its secrets.
fn without_secrets(body: &impl Serialize) -> Result<Value> {
    KEEPING.set(Some(false));
    let kept = serde_json::to_value(body);
    let left_out = KEEPING.take() == Some(true);
    let mut kept = kept?;
    if left_out && let Some(all) = kept.as_object_mut() {
        all.insert("shown_once".into(), true.into());
    }
    Ok(kept)
}

/// The answer to a change, kept so a repeat gets the same one.
pub struct Answer {
    pub status: StatusCode,
    pub version: Option<i32>,
    pub body: Value,
    /// What a repeat of the request gets.
    kept: Value,
}

impl Answer {
    pub fn new(status: StatusCode, version: i32, body: &impl Serialize) -> Result<Self> {
        Ok(Self { status, version: Some(version), body: serde_json::to_value(body)?, kept: without_secrets(body)? })
    }

    /// For what has no version of its own to change next.
    pub fn unversioned(status: StatusCode, body: &impl Serialize) -> Result<Self> {
        Ok(Self { version: None, ..Self::new(status, 0, body)? })
    }
}

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.body)).into_response();
        if let Some(tag) = self.version.and_then(|v| etag(v).ok()) {
            response.headers_mut().insert(header::ETAG, tag);
        }
        response
    }
}

pub fn etag(version: i32) -> Result<HeaderValue> {
    HeaderValue::from_str(&format!("\"{version}\"")).map_err(|e| Error::Broken(e.into()))
}

/// The version the caller read, from `If-Match`.
pub fn expected_version(headers: &HeaderMap) -> Result<i32> {
    headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().trim_matches('"').parse().ok()).ok_or_else(Error::needs_version)
}

/// A change being made, in one transaction.
pub struct Change {
    pub tx: Transaction<'static, Postgres>,
    /// The caller and the key they sent, when they sent one.
    key: Option<(String, String)>,
    /// Whether open charges were looked at already for what this changes.
    looked: bool,
    undone: Undone,
}

/// What a change that is dropped has told others is undone with it, so it needs no line either.
#[derive(Default)]
struct Undone {
    saved: bool,
}

impl Drop for Undone {
    fn drop(&mut self) {
        if !self.saved {
            refused::event_undone();
        }
    }
}

pub enum Begin {
    New(Change),
    /// The same request was answered before.
    Repeat(Answer),
}

/// Begins a change. With an `Idempotency-Key`, a repeat of the same request gets
/// the first answer without its secrets, and waits for it if it is still being made.
pub async fn begin(app: &App, caller: &Caller, headers: &HeaderMap, request: &impl Serialize, route: &str) -> Result<Begin> {
    caller.may_change()?;
    begin_for(app, caller.id().to_string(), headers, request, route).await
}

/// The same for a caller who is not staff, such as a member.
pub async fn begin_for(app: &App, who: String, headers: &HeaderMap, request: &impl Serialize, route: &str) -> Result<Begin> {
    let fingerprint = auth::hash(&format!("{route}\n{}", serde_json::to_string(request)?));
    let mut tx = app.pool.begin().await.map_err(Error::no_connection)?;
    let Some(key) = sent_key(headers) else { return Ok(Begin::New(Change { tx, key: None, looked: false, undone: Undone::default() })) };
    // The insert waits here while another request holds the same key.
    let fresh = sqlx::query(
        "INSERT INTO platform.request_key (caller, key, request_hash, expires_at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (caller, key) DO UPDATE SET request_hash = excluded.request_hash, expires_at = excluded.expires_at,
           status_code = NULL, etag = NULL, response = NULL
         WHERE platform.request_key.expires_at < now()",
    )
    .bind(&who)
    .bind(key)
    .bind(&fingerprint)
    .bind(Utc::now() + Duration::hours(24))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if fresh > 0 {
        return Ok(Begin::New(Change { tx, key: Some((who, key.to_string())), looked: false, undone: Undone::default() }));
    }
    let (hash, status, version, body): (String, i32, Option<i32>, Value) =
        sqlx::query_as("SELECT request_hash, status_code, etag, response FROM platform.request_key WHERE caller = $1 AND key = $2")
            .bind(&who)
            .bind(key)
            .fetch_one(&mut *tx)
            .await?;
    if hash != fingerprint {
        return Err(Error::key_reused());
    }
    let status = StatusCode::from_u16(status as u16).unwrap_or(StatusCode::OK);
    Ok(Begin::Repeat(Answer { status, version, body, kept: Value::Null }))
}

/// Stands for a request that somebody asked about before it came.
const TOO_LATE: &str = "too late";

/// What the request with this key was answered, waiting for it if it is still being made. When there was none, the key is
/// used up, so the request does nothing should it still arrive.
pub async fn ended(app: &App, caller: &Caller, headers: &HeaderMap) -> Result<Option<Value>> {
    let key = sent_key(headers).ok_or_else(Error::needs_key)?;
    let mut tx = app.pool.begin().await.map_err(Error::no_connection)?;
    sqlx::query(
        "INSERT INTO platform.request_key (caller, key, request_hash, status_code, response, expires_at) VALUES ($1, $2, $3, 409, 'null', $4) ON CONFLICT (caller, key) DO NOTHING",
    )
    .bind(caller.id().to_string())
    .bind(key)
    .bind(TOO_LATE)
    .bind(Utc::now() + Duration::hours(24))
    .execute(&mut *tx)
    .await?;
    let answer: Value = sqlx::query_scalar("SELECT response FROM platform.request_key WHERE caller = $1 AND key = $2")
        .bind(caller.id().to_string())
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(answer).filter(|a| !a.is_null()))
}

/// Begins a change, or answers with what the same request got before.
macro_rules! begin_change {
    ($app:expr, $caller:expr, $headers:expr, $body:expr, $route:expr) => {
        match $crate::change::begin(&$app, &$caller, &$headers, &$body, $route).await? {
            $crate::change::Begin::New(change) => change,
            $crate::change::Begin::Repeat(answer) => return Ok(answer),
        }
    };
}
pub(crate) use begin_change;

impl Change {
    /// Stops the charges that are wrong because of this change, before it is saved. While one of them is being asked for
    /// nothing is saved. Nothing more may be posted after it.
    pub async fn stop_what_is_wrong(&mut self, app: &App) -> Result<()> {
        self.looked = true;
        crate::billing::payments::stop_or_refuse(app, &mut self.tx, None).await
    }

    /// Saves everything, with the answer for a repeat. Dropping a change instead undoes it.
    pub async fn finish(mut self, app: &App, answer: Answer) -> Result<Answer> {
        if !self.looked {
            self.stop_what_is_wrong(app).await?;
        }
        self.keep(&answer).await?;
        self.tx.commit().await?;
        self.undone.saved = true;
        app.publish().await;
        Ok(answer)
    }

    async fn keep(&mut self, answer: &Answer) -> Result<()> {
        if let Some((who, key)) = &self.key {
            sqlx::query("UPDATE platform.request_key SET status_code = $3, etag = $4, response = $5 WHERE caller = $1 AND key = $2")
                .bind(who)
                .bind(key)
                .bind(i32::from(answer.status.as_u16()))
                .bind(answer.version)
                .bind(&answer.kept)
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(())
    }
}

pub async fn audit(
    tx: &mut PgConnection,
    actor: &Value,
    action: &str,
    subject: (&str, Uuid),
    person: Option<Uuid>,
    before: Option<Value>,
    after: Option<Value>,
) -> Result<()> {
    line(tx, actor, action, subject, person, before, after).await.map(|_| ())
}

/// A line that cannot be read as a sentence is found here, and not by whoever needs it later.
fn reads_well(action: &str, before: Option<&Value>, after: Option<&Value>) -> Result<()> {
    if cfg!(debug_assertions)
        && let Some(why) = words::lacks(action, before, after)
    {
        return Err(Error::Broken(anyhow::anyhow!(why)));
    }
    Ok(())
}

/// Writes a line of the audit log and gives its id.
pub(crate) async fn line(
    tx: &mut PgConnection,
    actor: &Value,
    action: &str,
    subject: (&str, Uuid),
    person: Option<Uuid>,
    before: Option<Value>,
    after: Option<Value>,
) -> Result<Uuid> {
    reads_well(action, before.as_ref(), after.as_ref())?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, before, after)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(actor)
    .bind(action)
    .bind(subject.0)
    .bind(subject.1)
    .bind(person)
    .bind(before)
    .bind(after)
    .execute(tx)
    .await?;
    refused::line_written();
    Ok(id)
}

/// Says in the activity list that somebody downloaded a file about people of this club. It is written before they get it.
pub async fn fetched(app: &App, caller: &Caller, what: &str, club: Uuid, mut about: Value) -> Result<()> {
    let mut db = app.pool.acquire().await?;
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(club).fetch_optional(&mut *db).await?;
    about["name"] = name.ok_or_else(|| Error::not_found("club"))?.into();
    audit(&mut db, &caller.actor(), what, ("club", club), None, None, Some(about)).await
}

/// Somebody looked at something that is not for everybody, or was refused. The same again within the hour adds no line.
/// Call it inside a transaction.
pub async fn looked(tx: &mut PgConnection, actor: &Value, action: &str, subject: (&str, Uuid), person: Uuid, after: Value) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(crate::db::lock_key(&format!("looked {action} {} {}", subject.1, actor["id"])))
        .execute(&mut *tx)
        .await?;
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.audit_log WHERE person_id = $1 AND occurred_at > now() - interval '1 hour' AND action = $2 AND subject_id = $3
           AND actor->>'kind' = $4->>'kind' AND actor->>'id' IS NOT DISTINCT FROM $4->>'id')",
    )
    .bind(person)
    .bind(action)
    .bind(subject.1)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await?;
    if known { Ok(()) } else { audit(tx, actor, action, subject, Some(person), None, Some(after)).await }
}

/// A line's fields, with these beside them.
pub fn and(line: impl serde::Serialize, more: Value) -> Result<Value> {
    let mut line = serde_json::to_value(line)?;
    if let (Some(line), Value::Object(more)) = (line.as_object_mut(), more) {
        line.extend(more);
    }
    Ok(line)
}

/// The names of the actor and of whoever made its key stay in the audit log. An event carries ids only.
fn nameless(actor: &Value) -> Value {
    let mut actor = actor.clone();
    if let Some(a) = actor.as_object_mut() {
        a.remove("name");
        if let Some(by) = a.get_mut("made_by").and_then(Value::as_object_mut) {
            by.remove("name");
        }
    }
    actor
}

pub async fn event(tx: &mut PgConnection, actor: &Value, kind: &str, subject: (&str, Uuid), sequence: i32, data: Value) -> Result<()> {
    sqlx::query(
        "INSERT INTO platform.outbox_event (id, type, subject_type, subject_id, sequence, actor, data)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(kind)
    .bind(subject.0)
    .bind(subject.1)
    .bind(sequence)
    .bind(nameless(actor))
    .bind(data)
    .execute(tx)
    .await?;
    refused::event_written(kind);
    Ok(())
}

/// What happened to one of many things that were changed at once.
pub struct Done {
    pub what: &'static str,
    pub subject: Uuid,
    pub version: i32,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

/// A line in the audit log and an event for each of them, with one statement for all lines and one for all events.
pub async fn all_done(tx: &mut PgConnection, actor: &Value, subject_type: &str, done: Vec<Done>) -> Result<()> {
    for d in &done {
        reads_well(d.what, d.before.as_ref(), d.after.as_ref())?;
    }
    let ids = || done.iter().map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    let what: Vec<&str> = done.iter().map(|d| d.what).collect();
    let subjects: Vec<Uuid> = done.iter().map(|d| d.subject).collect();
    sqlx::query(
        "INSERT INTO platform.outbox_event (id, type, subject_type, subject_id, sequence, actor, data)
         SELECT id, what, $5, subject, version, $6, '{}'::jsonb FROM unnest($1::uuid[], $2::text[], $3::uuid[], $4::int[]) x (id, what, subject, version)",
    )
    .bind(ids())
    .bind(&what)
    .bind(&subjects)
    .bind(done.iter().map(|d| d.version).collect::<Vec<_>>())
    .bind(subject_type)
    .bind(nameless(actor))
    .execute(&mut *tx)
    .await?;
    let ids = ids();
    let (before, after): (Vec<_>, Vec<_>) = done.into_iter().map(|d| (d.before, d.after)).unzip();
    sqlx::query(
        "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, before, after)
         SELECT id, $6, what, $7, subject, before, after FROM unnest($1::uuid[], $2::text[], $3::uuid[], $4::jsonb[], $5::jsonb[]) x (id, what, subject, before, after)",
    )
    .bind(ids)
    .bind(what)
    .bind(subjects)
    .bind(before)
    .bind(after)
    .bind(actor)
    .bind(subject_type)
    .execute(tx)
    .await?;
    refused::line_written();
    Ok(())
}

/// Turns a refusal by one of the database's own rules into words.
pub fn refused(constraint: &str, detail: &str) -> impl FnOnce(sqlx::Error) -> Error {
    let (constraint, detail) = (constraint.to_string(), detail.to_string());
    move |e| match e.as_database_error().and_then(|d| d.constraint()) {
        Some(c) if c == constraint => Error::conflict(detail),
        _ => e.into(),
    }
}
