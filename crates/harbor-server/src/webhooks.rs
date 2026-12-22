//! Webhooks: other programs are told what happens, signed, and tried again until they answer.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::{self, Caller};
use crate::change::{Answer, and, audit, begun, event, expected_version};
use crate::error::{Error, Problem, Result};
use crate::outside::check_url;

/// How long both secrets work after a change.
const BOTH_HOURS: i64 = 24;

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Endpoint {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    /// The events it is sent. Empty is every event.
    pub events: Vec<String>,
    /// Until when the secret before this one signs too.
    pub old_secret_until: Option<DateTime<Utc>>,
    pub switched_off_at: Option<DateTime<Utc>>,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub delivered_7_days: i64,
    pub failed_7_days: i64,
    pub waiting: i64,
    pub last_delivered_at: Option<DateTime<Utc>>,
}
const ENDPOINT: &str = "SELECT e.id, e.name, e.url, e.events, CASE WHEN e.old_secret_until > now() THEN e.old_secret_until END AS old_secret_until, e.switched_off_at, e.version, e.created_at,
    d.delivered AS delivered_7_days, d.failed AS failed_7_days, d.waiting, d.last_at AS last_delivered_at
  FROM platform.webhook_endpoint e CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE state = 'delivered' AND created_at > now() - interval '7 days') AS delivered,
    count(*) FILTER (WHERE state = 'failed' AND created_at > now() - interval '7 days') AS failed, count(*) FILTER (WHERE state IN ('waiting', 'sending')) AS waiting,
    max(finished_at) FILTER (WHERE state = 'delivered') AS last_at FROM platform.webhook_delivery WHERE endpoint_id = e.id) d";

async fn endpoint(db: &mut PgConnection, id: Uuid) -> Result<Endpoint> {
    let row = sqlx::query_as(crate::db::fixed(format!("{ENDPOINT} WHERE e.id = $1"))).bind(id).fetch_optional(db).await?;
    row.ok_or_else(|| Error::not_found("webhook"))
}

/// The programs that are told what happens.
#[utoipa::path(get, path = "/v1/webhooks", operation_id = "listWebhooks", tag = "Webhooks", responses((status = 200, body = Vec<Endpoint>)))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Endpoint>>> {
    caller.need("webhooks.manage")?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{ENDPOINT} ORDER BY e.switched_off_at DESC NULLS FIRST, e.id"))).fetch_all(&app.pool).await?))
}

/// One webhook.
#[utoipa::path(get, path = "/v1/webhooks/{id}", operation_id = "readWebhook", tag = "Webhooks", params(("id" = Uuid, Path)), responses((status = 200, body = Endpoint), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Endpoint>> {
    caller.need("webhooks.manage")?;
    Ok(Json(endpoint(&mut *app.pool.acquire().await?, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EndpointFields {
    pub name: String,
    /// An https address outside your own network.
    pub url: String,
    /// The events to send, such as `membership.started`. Empty is every event.
    #[serde(default)]
    pub events: Vec<String>,
    /// Switched on.
    #[serde(default = "on")]
    pub on: bool,
}
fn on() -> bool {
    true
}

fn checked(body: &EndpointFields) -> Result<()> {
    if body.name.trim().is_empty() {
        return Err(Error::invalid("name", "Give it a name."));
    }
    check_url(body.url.trim()).map_err(|why| Error::invalid("url", why))?;
    if body.events.iter().any(|e| !e.contains('.') || e.len() > 100) {
        return Err(Error::invalid("events", "Choose from the list of events."));
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct WithSecret {
    pub endpoint: Endpoint,
    /// Proves a call came from this Harbor. Shown once.
    pub secret: Option<String>,
    /// This is the answer to a repeat. What is shown once is no longer in it.
    pub shown_before: bool,
}

/// Tell another program what happens. The answer has the secret that signs each call.
#[utoipa::path(post, path = "/v1/webhooks", operation_id = "addWebhook", tag = "Webhooks", request_body = EndpointFields,
    responses((status = 201, body = WithSecret), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<EndpointFields>) -> Result<Answer> {
    caller.need("webhooks.manage")?;
    checked(&body)?;
    let mut change = begun!(&app, &caller, &headers, &body, "POST /v1/webhooks");
    let tx = &mut change.tx;
    let (id, secret) = (Uuid::now_v7(), format!("hbs_{}", auth::secret()));
    sqlx::query("INSERT INTO platform.webhook_endpoint (id, name, url, events, secret) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(body.name.trim())
        .bind(body.url.trim())
        .bind(&body.events)
        .bind(&secret)
        .execute(&mut **tx)
        .await?;
    let actor = caller.actor();
    audit(tx, &actor, "webhook.added", ("webhook", id), None, None, Some(line(&body, &body.url)?)).await?;
    event(tx, &actor, "webhook.added", ("webhook", id), 1, json!({})).await?;
    let made = WithSecret { endpoint: endpoint(tx, id).await?, secret: Some(secret), shown_before: false };
    change.finish_once(&app, Answer::new(StatusCode::CREATED, 1, &made)?, &["secret"]).await
}

/// A webhook in the audit log. The rest of its address may hold a key, so only where it goes is written down.
fn line(of: impl Serialize, url: &str) -> Result<Value> {
    let place = url.trim().split('/').take(3).collect::<Vec<_>>().join("/");
    and(of, json!({ "url": place.split(['?', '#']).next() }))
}

async fn locked(tx: &mut PgConnection, id: Uuid, expected: i32) -> Result<Endpoint> {
    sqlx::query("SELECT 1 FROM platform.webhook_endpoint WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    let had = endpoint(tx, id).await?;
    if had.version != expected { Err(Error::stale()) } else { Ok(had) }
}

/// Change a webhook, or switch it on or off. What happens while it is off is not sent later.
#[utoipa::path(put, path = "/v1/webhooks/{id}", operation_id = "changeWebhook", tag = "Webhooks", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = EndpointFields,
    responses((status = 200, body = Endpoint), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<EndpointFields>) -> Result<Answer> {
    caller.need("webhooks.manage")?;
    checked(&body)?;
    let expected = expected_version(&headers)?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("PUT /v1/webhooks/{id} {expected}"));
    let tx = &mut change.tx;
    let before = locked(tx, id, expected).await?;
    sqlx::query(
        "UPDATE platform.webhook_endpoint SET name = $2, url = $3, events = $4, switched_off_at = CASE WHEN $5 THEN NULL ELSE coalesce(switched_off_at, now()) END, version = version + 1 WHERE id = $1",
    )
    .bind(id)
    .bind(body.name.trim())
    .bind(body.url.trim())
    .bind(&body.events)
    .bind(body.on)
    .execute(&mut **tx)
    .await?;
    if !body.on {
        sqlx::query("UPDATE platform.webhook_delivery SET state = 'failed', finished_at = now() WHERE endpoint_id = $1 AND state = 'waiting'")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    let after = endpoint(tx, id).await?;
    let actor = caller.actor();
    let action = match (before.switched_off_at, after.switched_off_at) {
        (None, Some(_)) => "webhook.switched_off",
        (Some(_), None) => "webhook.switched_on",
        _ => "webhook.edited",
    };
    audit(tx, &actor, action, ("webhook", id), None, Some(line(&before, &before.url)?), Some(line(&after, &after.url)?)).await?;
    event(tx, &actor, "webhook.changed", ("webhook", id), after.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// Make a new secret. The old one signs too for 24 hours, so the other side can change over.
#[utoipa::path(post, path = "/v1/webhooks/{id}/secret", operation_id = "changeWebhookSecret", tag = "Webhooks", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = WithSecret), (status = 412, body = Problem)))]
pub async fn new_secret(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("webhooks.manage")?;
    let expected = expected_version(&headers)?;
    let mut change = begun!(&app, &caller, &headers, &json!({}), &format!("POST /v1/webhooks/{id}/secret {expected}"));
    let tx = &mut change.tx;
    locked(tx, id, expected).await?;
    let secret = format!("hbs_{}", auth::secret());
    sqlx::query("UPDATE platform.webhook_endpoint SET old_secret = secret, old_secret_until = $3, secret = $2, version = version + 1 WHERE id = $1")
        .bind(id)
        .bind(&secret)
        .bind(Utc::now() + Duration::hours(BOTH_HOURS))
        .execute(&mut **tx)
        .await?;
    let endpoint = endpoint(tx, id).await?;
    let (actor, version) = (caller.actor(), endpoint.version);
    audit(tx, &actor, "webhook.secret_renewed", ("webhook", id), None, None, None).await?;
    event(tx, &actor, "webhook.secret_changed", ("webhook", id), version, json!({})).await?;
    let made = WithSecret { endpoint, secret: Some(secret), shown_before: false };
    change.finish_once(&app, Answer::new(StatusCode::OK, version, &made)?, &["secret"]).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Try {
    pub number: i32,
    /// What the other side answered. Empty when it did not.
    pub status: Option<i32>,
    pub problem: Option<String>,
    pub took_ms: i32,
    pub tried_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct WebhookDelivery {
    pub id: Uuid,
    pub endpoint_id: Uuid,
    pub event_id: Uuid,
    pub event_type: String,
    /// `waiting`, `sending`, `delivered` or `failed`.
    pub state: String,
    pub tries: i32,
    /// When it is tried next, while it waits.
    pub due_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Someone sent this again.
    pub resend: bool,
    pub last_status: Option<i32>,
    pub last_problem: Option<String>,
}
const DELIVERY: &str = "SELECT d.id, d.endpoint_id, d.event_id, d.event_type, d.state, d.tries, d.due_at, d.finished_at, d.created_at, d.resend_of IS NOT NULL AS resend, t.status AS last_status, t.problem AS last_problem
  FROM platform.webhook_delivery d LEFT JOIN LATERAL (SELECT status, problem FROM platform.webhook_try WHERE delivery_id = d.id ORDER BY number DESC LIMIT 1) t ON true";

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeliveryFilter {
    pub state: Option<String>,
    /// The id of the last one you have, for more.
    pub after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct DeliveryPage {
    pub deliveries: Vec<WebhookDelivery>,
    pub next: Option<Uuid>,
}

/// What a webhook was sent, newest first.
#[utoipa::path(get, path = "/v1/webhooks/{id}/deliveries", operation_id = "listWebhookDeliveries", tag = "Webhooks", params(("id" = Uuid, Path), DeliveryFilter), responses((status = 200, body = DeliveryPage)))]
pub async fn deliveries(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<DeliveryFilter>) -> Result<Json<DeliveryPage>> {
    caller.need("webhooks.manage")?;
    const PAGE: usize = 50;
    let mut deliveries: Vec<WebhookDelivery> = sqlx::query_as(crate::db::fixed(format!(
        "{DELIVERY} WHERE d.endpoint_id = $1 AND ($2::text IS NULL OR d.state = $2) AND ($3::uuid IS NULL OR d.id < $3) ORDER BY d.id DESC LIMIT {}",
        PAGE + 1
    )))
    .bind(id)
    .bind(q.state)
    .bind(q.after)
    .fetch_all(&app.pool)
    .await?;
    let next = (deliveries.len() > PAGE).then(|| deliveries[PAGE - 1].id);
    deliveries.truncate(PAGE);
    Ok(Json(DeliveryPage { deliveries, next }))
}

#[derive(Serialize, ToSchema)]
pub struct DeliveryDetail {
    pub delivery: WebhookDelivery,
    /// Exactly what was sent.
    pub body: String,
    pub attempts: Vec<Try>,
}

/// One delivery, with every try and its answer.
#[utoipa::path(get, path = "/v1/webhook-deliveries/{id}", operation_id = "readDelivery", tag = "Webhooks", params(("id" = Uuid, Path)), responses((status = 200, body = DeliveryDetail), (status = 404, body = Problem)))]
pub async fn delivery(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<DeliveryDetail>> {
    caller.need("webhooks.manage")?;
    let delivery: Option<WebhookDelivery> = sqlx::query_as(crate::db::fixed(format!("{DELIVERY} WHERE d.id = $1"))).bind(id).fetch_optional(&app.pool).await?;
    let delivery = delivery.ok_or_else(|| Error::not_found("delivery"))?;
    let body = sqlx::query_scalar("SELECT body FROM platform.webhook_delivery WHERE id = $1").bind(id).fetch_one(&app.pool).await?;
    let attempts = sqlx::query_as("SELECT number, status, problem, took_ms, tried_at FROM platform.webhook_try WHERE delivery_id = $1 ORDER BY number DESC")
        .bind(id)
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(DeliveryDetail { delivery, body, attempts }))
}

/// Send a delivery again. The event keeps its id, so the other side can tell.
#[utoipa::path(post, path = "/v1/webhook-deliveries/{id}/resend", operation_id = "resendDelivery", tag = "Webhooks", params(("id" = Uuid, Path)),
    responses((status = 201, body = WebhookDelivery), (status = 409, body = Problem)))]
pub async fn resend(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("webhooks.manage")?;
    app.may_send()?;
    let mut change = begun!(&app, &caller, &headers, &json!({}), &format!("POST /v1/webhook-deliveries/{id}/resend"));
    let tx = &mut change.tx;
    let made = Uuid::now_v7();
    let done = sqlx::query(
        "INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body, resend_of)
         SELECT $2, d.endpoint_id, d.event_id, d.event_type, d.body, d.id FROM platform.webhook_delivery d JOIN platform.webhook_endpoint e ON e.id = d.endpoint_id WHERE d.id = $1 AND e.switched_off_at IS NULL",
    )
    .bind(id)
    .bind(made)
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict("This webhook is switched off."));
    }
    let actor = caller.actor();
    audit(tx, &actor, "webhook.sent_again", ("webhook_delivery", made), None, None, Some(json!({ "with_id": id }))).await?;
    let row: WebhookDelivery = sqlx::query_as(crate::db::fixed(format!("{DELIVERY} WHERE d.id = $1"))).bind(made).fetch_one(&mut **tx).await?;
    let answer = change.finish(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(&row)? }).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

/// Send a made up event, to see that the other side answers.
#[utoipa::path(post, path = "/v1/webhooks/{id}/test", operation_id = "testWebhook", tag = "Webhooks", params(("id" = Uuid, Path)),
    responses((status = 201, body = WebhookDelivery), (status = 409, body = Problem)))]
pub async fn test(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("webhooks.manage")?;
    app.may_send()?;
    let mut change = begun!(&app, &caller, &headers, &json!({}), &format!("POST /v1/webhooks/{id}/test"));
    let tx = &mut change.tx;
    if endpoint(tx, id).await?.switched_off_at.is_some() {
        return Err(Error::conflict("This webhook is switched off."));
    }
    let (made, event_id) = (Uuid::now_v7(), Uuid::now_v7());
    let body = json!({ "id": event_id, "type": "webhook.test", "version": 1, "occurred_at": Utc::now(), "subject": { "type": "webhook", "id": id }, "sequence": 1, "data": {} });
    sqlx::query("INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body) VALUES ($1, $2, $3, 'webhook.test', $4)")
        .bind(made)
        .bind(id)
        .bind(event_id)
        .bind(body.to_string())
        .execute(&mut **tx)
        .await?;
    let row: WebhookDelivery = sqlx::query_as(crate::db::fixed(format!("{DELIVERY} WHERE d.id = $1"))).bind(made).fetch_one(&mut **tx).await?;
    audit(tx, &caller.actor(), "webhook.tested", ("webhook", id), None, None, None).await?;
    let answer = change.finish(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(&row)? }).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

/// Lines an event up for every webhook that asked for it, once each.
pub async fn line_up(tx: &mut PgConnection, event_id: Uuid, kind: &str, body: &Value) -> Result<usize> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.webhook_endpoint WHERE switched_off_at IS NULL AND (events = '{}' OR $1 = ANY(events))")
        .bind(kind)
        .fetch_all(&mut *tx)
        .await?;
    for endpoint in &ids {
        sqlx::query("INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
            .bind(Uuid::now_v7())
            .bind(endpoint)
            .bind(event_id)
            .bind(kind)
            .bind(body.to_string())
            .execute(&mut *tx)
            .await?;
    }
    Ok(ids.len())
}
