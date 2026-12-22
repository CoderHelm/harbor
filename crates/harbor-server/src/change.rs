//! One way to change a record: once per request key, with its audit entry and event.

use axum::Json;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{Duration, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::error::{Error, Result};

/// The answer to a change, kept so a repeat gets the same one.
pub struct Answer {
    pub status: StatusCode,
    pub version: Option<i32>,
    pub body: Value,
}

impl Answer {
    pub fn new(status: StatusCode, version: i32, body: &impl Serialize) -> Result<Self> {
        Ok(Self { status, version: Some(version), body: serde_json::to_value(body)? })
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
}

pub enum Begin {
    New(Change),
    /// The same request was answered before.
    Repeat(Answer),
}

/// Begins a change. With an `Idempotency-Key`, a repeat of the same request gets
/// the first answer, and waits for it if it is still being made.
pub async fn begin(app: &App, caller: &Caller, headers: &HeaderMap, request: &impl Serialize, route: &str) -> Result<Begin> {
    begin_for(app, caller.id().to_string(), headers, request, route).await
}

/// The same for a caller who is not staff, such as a member.
pub async fn begin_for(app: &App, who: String, headers: &HeaderMap, request: &impl Serialize, route: &str) -> Result<Begin> {
    let fingerprint = auth::hash(&format!("{route}\n{}", serde_json::to_string(request)?));
    let mut tx = app.pool.begin().await?;
    let key = headers.get("idempotency-key").and_then(|v| v.to_str().ok()).filter(|k| !k.is_empty() && k.len() <= 200);
    let Some(key) = key else { return Ok(Begin::New(Change { tx, key: None })) };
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
        return Ok(Begin::New(Change { tx, key: Some((who, key.to_string())) }));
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
    Ok(Begin::Repeat(Answer { status, version, body }))
}

impl Change {
    /// The same as `finish`, for an answer with something that is shown once. What is kept for a
    /// repeat has these fields empty and says that it was shown before.
    pub async fn finish_once(mut self, app: &App, answer: Answer, once: &[&str]) -> Result<Answer> {
        let mut kept = answer.body.clone();
        for field in once {
            kept[field] = Value::Null;
        }
        kept["shown_before"] = true.into();
        self.keep(&Answer { status: answer.status, version: answer.version, body: kept }).await?;
        self.tx.commit().await?;
        app.publish().await;
        Ok(answer)
    }

    /// Saves everything, with the answer for a repeat. Dropping a change instead undoes it.
    pub async fn finish(mut self, app: &App, answer: Answer) -> Result<Answer> {
        self.keep(&answer).await?;
        self.tx.commit().await?;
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
                .bind(&answer.body)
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
    sqlx::query(
        "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, before, after)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::now_v7())
    .bind(actor)
    .bind(action)
    .bind(subject.0)
    .bind(subject.1)
    .bind(person)
    .bind(before)
    .bind(after)
    .execute(tx)
    .await?;
    Ok(())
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

pub async fn event(tx: &mut PgConnection, actor: &Value, kind: &str, subject: (&str, Uuid), sequence: i32, data: Value) -> Result<()> {
    // The actor's name stays in the audit log. An event carries ids only.
    let mut actor = actor.clone();
    if let Some(a) = actor.as_object_mut() {
        a.remove("name");
    }
    sqlx::query(
        "INSERT INTO platform.outbox_event (id, type, subject_type, subject_id, sequence, actor, data)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(kind)
    .bind(subject.0)
    .bind(subject.1)
    .bind(sequence)
    .bind(actor)
    .bind(data)
    .execute(tx)
    .await?;
    Ok(())
}

/// Begins a change, or answers with what the same request was told before.
macro_rules! begun {
    ($app:expr, $caller:expr, $headers:expr, $body:expr, $route:expr) => {
        match $crate::change::begin($app, $caller, $headers, $body, $route).await? {
            $crate::change::Begin::New(change) => change,
            $crate::change::Begin::Repeat(answer) => return Ok(answer),
        }
    };
}
pub(crate) use begun;

/// Turns a refusal by one of the database's own rules into words.
pub fn refused(constraint: &str, detail: &str) -> impl FnOnce(sqlx::Error) -> Error {
    let (constraint, detail) = (constraint.to_string(), detail.to_string());
    move |e| match e.as_database_error().and_then(|d| d.constraint()) {
        Some(c) if c == constraint => Error::conflict(detail),
        _ => e.into(),
    }
}
