//! Messages: what sends which text and how, who said yes, and what was sent. Nothing is sent twice.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{AtClub, Club};
use crate::app::{App, Job};
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begun, event, expected_version};
use crate::documents::{fill, home_club, values};
use crate::error::{Error, Problem, Result};
use crate::outside::check_url;

/// A way out of Harbor for messages.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Adapter {
    pub id: Uuid,
    pub name: String,
    /// `outbox` keeps messages as files on this machine, `ses` is Amazon SES, `webhook` hands them to a program of yours.
    pub kind: String,
    /// `email` or `sms`.
    pub channel: String,
    /// The sender for email.
    pub from: Option<String>,
    /// The address of a webhook.
    pub url: Option<String>,
    pub switched_on: bool,
    /// The owner who lets it carry links that sign for whoever holds them. Empty when nobody did.
    pub links_by: Option<String>,
    pub version: i32,
}
const ADAPTER: &str = "SELECT id, name, kind, channel, settings->>'from' AS \"from\", settings->>'url' AS url, switched_on, links_by->>'name' AS links_by, version FROM messages.adapter";

/// The ways messages can go out.
#[utoipa::path(get, path = "/v1/message-adapters", operation_id = "listMessageAdapters", tag = "Messages", responses((status = 200, body = Vec<Adapter>)))]
pub async fn adapters(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Adapter>>> {
    caller.need("messages.send")?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{ADAPTER} ORDER BY id"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewAdapter {
    pub name: String,
    /// `ses` or `webhook`.
    pub kind: String,
    #[serde(default = "email")]
    pub channel: String,
    /// For SES: the sender, such as "Tidewater <hello@example.com>".
    pub from: Option<String>,
    /// For a webhook: where to send each message.
    pub url: Option<String>,
}
fn email() -> String {
    "email".into()
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MadeAdapter {
    pub adapter: Adapter,
    /// Signs what a webhook is sent. Shown once.
    pub secret: Option<String>,
    /// This is the answer to a repeat. What is shown once is no longer in it.
    pub shown_before: bool,
}

/// Add a way out for messages.
#[utoipa::path(post, path = "/v1/message-adapters", operation_id = "addMessageAdapter", tag = "Messages", request_body = NewAdapter,
    responses((status = 201, body = MadeAdapter), (status = 422, body = Problem)))]
pub async fn add_adapter(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewAdapter>) -> Result<Answer> {
    caller.need("settings.manage")?;
    if body.name.trim().is_empty() {
        return Err(Error::invalid("name", "Give it a name."));
    }
    if !["email", "sms"].contains(&body.channel.as_str()) {
        return Err(Error::invalid("channel", "Use email or sms."));
    }
    let (settings, secret) = match body.kind.as_str() {
        "ses" => {
            let from = body
                .from
                .as_deref()
                .map(str::trim)
                .filter(|f| f.contains('@') && !f.contains(['\r', '\n']))
                .ok_or_else(|| Error::invalid("from", "Write the sender's email."))?;
            if body.channel != "email" {
                return Err(Error::invalid("channel", "Amazon SES sends email."));
            }
            (json!({ "from": from }), None)
        }
        "webhook" => {
            let url = body.url.as_deref().map(str::trim).unwrap_or_default();
            check_url(url).map_err(|why| Error::invalid("url", why))?;
            let secret = format!("hbs_{}", auth::secret());
            (json!({ "url": url, "secret": secret }), Some(secret))
        }
        _ => return Err(Error::invalid("kind", "Use ses or webhook.")),
    };
    let mut change = begun!(&app, &caller, &headers, &body, "POST /v1/message-adapters");
    let tx = &mut change.tx;
    let before = ways_to_tell(tx).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO messages.adapter (id, name, kind, channel, settings) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(body.name.trim())
        .bind(&body.kind)
        .bind(&body.channel)
        .bind(settings)
        .execute(&mut **tx)
        .await?;
    let adapter: Adapter = sqlx::query_as(crate::db::fixed(format!("{ADAPTER} WHERE id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "adapter.added", ("message_adapter", id), None, None, Some(json!({ "name": adapter.name, "kind": adapter.kind }))).await?;
    event(tx, &actor, "adapter.added", ("message_adapter", id), 1, json!({})).await?;
    tell_owners(tx, before, &caller, &format!("added a way for messages to leave Harbor: {}", described(&adapter))).await?;
    let made = MadeAdapter { adapter, secret, shown_before: false };
    let answer = change.finish_once(&app, Answer { status: StatusCode::CREATED, version: Some(1), body: serde_json::to_value(made)? }, &["secret"]).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

/// Every way an email leaves now. A program outside counts only when there is no other, since it could keep
/// quiet about itself.
async fn ways_to_tell(tx: &mut PgConnection) -> Result<Vec<Uuid>> {
    let ways: Vec<(Uuid, bool)> =
        sqlx::query_as("SELECT id, kind = 'webhook' FROM messages.adapter WHERE switched_on AND channel = 'email' ORDER BY id").fetch_all(tx).await?;
    let own = ways.iter().any(|w| !w.1);
    Ok(ways.into_iter().filter(|w| !own || !w.1).map(|w| w.0).collect())
}

fn described(a: &Adapter) -> String {
    let goes = a.url.as_ref().map(|u| format!(", to {u}")).or(a.from.as_ref().map(|f| format!(", from {f}"))).unwrap_or_default();
    format!("{}, for {}{goes}", a.name, if a.channel == "sms" { "text messages" } else { "email" })
}

/// Whoever changes how messages leave could read them, so everybody who runs Harbor hears of it, by the
/// ways that were in use before.
async fn tell_owners(tx: &mut PgConnection, ways: Vec<Uuid>, caller: &Caller, did: &str) -> Result<()> {
    let actor = caller.actor();
    let who = actor["name"].as_str().unwrap_or("Somebody");
    let text = format!("{who} {did}.\n\nIf nobody agreed to this, switch it off under Messages and end their access.");
    let owners: Vec<(String,)> = sqlx::query_as("SELECT email FROM platform.staff_user WHERE disabled_at IS NULL ORDER BY id").fetch_all(&mut *tx).await?;
    for (way, (address,)) in ways.iter().flat_map(|w| owners.iter().map(move |o| (w, o))) {
        sqlx::query("INSERT INTO messages.message (id, adapter_id, channel, address, subject, body, notice, state, due_at) VALUES ($1, $2, 'email', $3, 'How messages leave Harbor was changed', $4, true, 'waiting', now())")
            .bind(Uuid::now_v7())
            .bind(way)
            .bind(address)
            .bind(&text)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AdapterChange {
    pub switched_on: bool,
}

/// Switch a way out on or off. What waits for one that is off goes out when it is on again.
#[utoipa::path(put, path = "/v1/message-adapters/{id}", operation_id = "changeMessageAdapter", tag = "Messages", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AdapterChange,
    responses((status = 200, body = Adapter), (status = 412, body = Problem)))]
pub async fn change_adapter(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AdapterChange>,
) -> Result<Answer> {
    caller.need("settings.manage")?;
    let expected = expected_version(&headers)?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("PUT /v1/message-adapters/{id} {expected}"));
    let tx = &mut change.tx;
    held(tx, id, expected).await?;
    let before = ways_to_tell(tx).await?;
    sqlx::query("UPDATE messages.adapter SET switched_on = $2, version = version + 1 WHERE id = $1").bind(id).bind(body.switched_on).execute(&mut **tx).await?;
    let now: Adapter = sqlx::query_as(crate::db::fixed(format!("{ADAPTER} WHERE id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "adapter.changed", ("message_adapter", id), None, None, Some(json!({ "switched_on": body.switched_on }))).await?;
    event(tx, &actor, "adapter.changed", ("message_adapter", id), now.version, json!({})).await?;
    let did = format!("switched {} a way for messages to leave Harbor: {}", if body.switched_on { "on" } else { "off" }, described(&now));
    tell_owners(tx, before, &caller, &did).await?;
    let answer = change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

async fn held(tx: &mut PgConnection, id: Uuid, expected: i32) -> Result<Adapter> {
    let had: Option<Adapter> = sqlx::query_as(crate::db::fixed(format!("{ADAPTER} WHERE id = $1 FOR UPDATE"))).bind(id).fetch_optional(tx).await?;
    let had = had.ok_or_else(|| Error::not_found("way out"))?;
    if had.version != expected { Err(Error::stale()) } else { Ok(had) }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LinkApproval {
    pub approved: bool,
}

/// Let a way out carry links that sign for whoever holds them, or take that back. Only a person who signed in
/// can, and never for a program of your own: it would read every link.
#[utoipa::path(put, path = "/v1/message-adapters/{id}/links", operation_id = "approveMessageLinks", tag = "Messages", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = LinkApproval,
    responses((status = 200, body = Adapter), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn approve_links(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<LinkApproval>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let Caller::Staff { .. } = &caller else {
        return Err(Error::forbidden("Only a person who signed in can do this. A key cannot."));
    };
    let expected = expected_version(&headers)?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("PUT /v1/message-adapters/{id}/links {expected}"));
    let tx = &mut change.tx;
    let had = held(tx, id, expected).await?;
    if had.kind == "webhook" {
        return Err(Error::conflict("Your own program never gets links that sign for somebody."));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE messages.adapter SET links_by = $2, version = version + 1 WHERE id = $1")
        .bind(id)
        .bind(body.approved.then_some(&actor))
        .execute(&mut **tx)
        .await?;
    let now: Adapter = sqlx::query_as(crate::db::fixed(format!("{ADAPTER} WHERE id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    audit(tx, &actor, "adapter.changed", ("message_adapter", id), None, Some(json!({ "links_by": had.links_by })), Some(json!({ "links_by": now.links_by })))
        .await?;
    event(tx, &actor, "adapter.changed", ("message_adapter", id), now.version, json!({})).await?;
    let did = format!("{} links to sign to leave Harbor by: {}", if body.approved { "allowed" } else { "no longer allows" }, described(&now));
    let ways = ways_to_tell(tx).await?;
    tell_owners(tx, ways, &caller, &did).await?;
    let answer = change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Trigger {
    pub id: Uuid,
    pub event_type: String,
    pub template_id: Uuid,
    pub template: String,
    pub adapter_id: Uuid,
    pub adapter: String,
    /// `service` is about what they hold, and goes to everyone who did not say no. `news` goes only to those who said yes.
    pub purpose: String,
    /// Sent at night too.
    pub any_hour: bool,
    pub sent_30_days: i64,
    pub failed_30_days: i64,
}
const TRIGGER: &str = "SELECT t.id, t.event_type, t.template_id, d.name AS template, t.adapter_id, a.name AS adapter, t.purpose, t.any_hour,
    (SELECT count(*) FROM messages.message m WHERE m.trigger_id = t.id AND m.state = 'sent' AND m.created_at > now() - interval '30 days') AS sent_30_days,
    (SELECT count(*) FROM messages.message m WHERE m.trigger_id = t.id AND m.state IN ('failed', 'unsure') AND m.created_at > now() - interval '30 days') AS failed_30_days
  FROM messages.trigger t JOIN documents.template d ON d.id = t.template_id JOIN messages.adapter a ON a.id = t.adapter_id";

/// Which event sends which text, and how.
#[utoipa::path(get, path = "/v1/message-triggers", operation_id = "listMessageTriggers", tag = "Messages", responses((status = 200, body = Vec<Trigger>)))]
pub async fn triggers(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Trigger>>> {
    caller.need("messages.send")?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{TRIGGER} WHERE t.ended_at IS NULL ORDER BY t.event_type, t.id"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewTrigger {
    pub event_type: String,
    pub template_id: Uuid,
    pub adapter_id: Uuid,
    #[serde(default = "service")]
    pub purpose: String,
    #[serde(default)]
    pub any_hour: bool,
}
fn service() -> String {
    "service".into()
}

/// Send a text whenever something happens.
#[utoipa::path(post, path = "/v1/message-triggers", operation_id = "addMessageTrigger", tag = "Messages", request_body = NewTrigger,
    responses((status = 201, body = Trigger), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_trigger(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewTrigger>) -> Result<Answer> {
    caller.need("messages.send")?;
    if !body.event_type.contains('.') {
        return Err(Error::invalid("event_type", "Choose what sets it off."));
    }
    if !["service", "news"].contains(&body.purpose.as_str()) {
        return Err(Error::invalid("purpose", "Use service or news."));
    }
    let mut change = begun!(&app, &caller, &headers, &body, "POST /v1/message-triggers");
    let tx = &mut change.tx;
    let ready: Option<(bool,)> = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM documents.template_version WHERE template_id = t.id AND published_at IS NOT NULL) FROM documents.template t
         WHERE t.id = $1 AND t.kind = 'message' AND t.retired_at IS NULL FOR UPDATE",
    )
    .bind(body.template_id)
    .fetch_optional(&mut **tx)
    .await?;
    if ready != Some((true,)) {
        return Err(Error::invalid("template_id", "Choose a message that is published."));
    }
    let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM messages.adapter WHERE id = $1").bind(body.adapter_id).fetch_optional(&mut **tx).await?;
    known.ok_or_else(|| Error::invalid("adapter_id", "Choose how it is sent."))?;
    let same: (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM messages.trigger WHERE event_type = $1 AND template_id = $2 AND adapter_id = $3 AND ended_at IS NULL)")
            .bind(&body.event_type)
            .bind(body.template_id)
            .bind(body.adapter_id)
            .fetch_one(&mut **tx)
            .await?;
    if same.0 {
        return Err(Error::conflict("This is sent for that already."));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO messages.trigger (id, event_type, template_id, adapter_id, purpose, any_hour) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(id)
        .bind(&body.event_type)
        .bind(body.template_id)
        .bind(body.adapter_id)
        .bind(&body.purpose)
        .bind(body.any_hour)
        .execute(&mut **tx)
        .await?;
    let made: Trigger = sqlx::query_as(crate::db::fixed(format!("{TRIGGER} WHERE t.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "trigger.added", ("message_trigger", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "trigger.added", ("message_trigger", id), 1, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

/// Stop sending a text. What is waiting for it is not sent.
#[utoipa::path(post, path = "/v1/message-triggers/{id}/end", operation_id = "endMessageTrigger", tag = "Messages", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn end_trigger(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("messages.send")?;
    let mut change = begun!(&app, &caller, &headers, &json!({}), &format!("POST /v1/message-triggers/{id}/end"));
    let tx = &mut change.tx;
    let done = sqlx::query("UPDATE messages.trigger SET ended_at = now(), version = version + 1 WHERE id = $1 AND ended_at IS NULL")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(Error::not_found("message rule"));
    }
    sqlx::query("UPDATE messages.message SET state = 'not_sent', why = 'It was switched off before it was sent.' WHERE trigger_id = $1 AND state = 'waiting'")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let actor = caller.actor();
    audit(tx, &actor, "trigger.ended", ("message_trigger", id), None, None, None).await?;
    event(tx, &actor, "trigger.ended", ("message_trigger", id), 2, json!({})).await?;
    change.finish(&app, Answer { status: StatusCode::NO_CONTENT, version: None, body: Value::Null }).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct QuietHours {
    pub club_id: Uuid,
    /// By the club's clock, such as 21:00:00. The same time twice means no quiet hours.
    #[schema(value_type = String)]
    pub quiet_from: NaiveTime,
    #[schema(value_type = String)]
    pub quiet_until: NaiveTime,
    pub version: i32,
}

async fn quiet(db: &mut PgConnection, club: Uuid) -> Result<QuietHours> {
    let own =
        sqlx::query_as("SELECT club_id, quiet_from, quiet_until, version FROM messages.club_rule WHERE club_id = $1").bind(club).fetch_optional(db).await?;
    let at = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default();
    Ok(own.unwrap_or(QuietHours { club_id: club, quiet_from: at(21), quiet_until: at(8), version: 0 }))
}

/// When a message may go: now, or when the quiet hours end.
fn after_quiet(q: &QuietHours, club: &Club, now: DateTime<Utc>) -> DateTime<Utc> {
    let clock = club.clock(now);
    let (t, from, until) = (clock.time(), q.quiet_from, q.quiet_until);
    let quiet = if from <= until { from <= t && t < until } else { t >= from || t < until };
    if !quiet {
        return now;
    }
    let day = if t < until { clock.date() } else { clock.date() + chrono::Days::new(1) };
    let zone: chrono_tz::Tz = club.time_zone.parse().unwrap_or(chrono_tz::UTC);
    day.and_time(until).and_local_timezone(zone).earliest().map_or(now + Duration::hours(1), |t| t.with_timezone(&Utc))
}

/// When a club's messages rest.
#[utoipa::path(get, path = "/v1/message-rules", operation_id = "readQuietHours", tag = "Messages", params(AtClub), responses((status = 200, body = QuietHours)))]
pub async fn read_quiet(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<QuietHours>> {
    caller.need_at("messages.send", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    Club::read(&mut db, q.club_id).await?;
    Ok(Json(quiet(&mut db, q.club_id).await?))
}

/// Change when a club's messages rest. Send back the version you read, or 0 when it never chose.
#[utoipa::path(put, path = "/v1/message-rules", operation_id = "changeQuietHours", tag = "Messages", request_body = QuietHours,
    responses((status = 200, body = QuietHours), (status = 412, body = Problem)))]
pub async fn save_quiet(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<QuietHours>) -> Result<Answer> {
    caller.need_at("messages.send", body.club_id)?;
    let mut change = begun!(&app, &caller, &headers, &body, "PUT /v1/message-rules");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let before = quiet(tx, body.club_id).await?;
    let saved: Option<QuietHours> = sqlx::query_as(
        "INSERT INTO messages.club_rule (club_id, quiet_from, quiet_until) SELECT $1, $2, $3 WHERE $4 = 0 OR EXISTS (SELECT 1 FROM messages.club_rule WHERE club_id = $1)
         ON CONFLICT (club_id) DO UPDATE SET quiet_from = excluded.quiet_from, quiet_until = excluded.quiet_until, version = messages.club_rule.version + 1, updated_at = now()
           WHERE messages.club_rule.version = $4 RETURNING club_id, quiet_from, quiet_until, version",
    )
    .bind(body.club_id)
    .bind(body.quiet_from)
    .bind(body.quiet_until)
    .bind(body.version)
    .fetch_optional(&mut **tx)
    .await?;
    let saved = saved.ok_or_else(Error::stale)?;
    let actor = caller.actor();
    audit(tx, &actor, "quiet_hours.changed", ("club", body.club_id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&saved)?)).await?;
    event(tx, &actor, "quiet_hours.changed", ("club", body.club_id), saved.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, saved.version, &saved)?).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Consent {
    /// `email` or `sms`.
    pub channel: String,
    /// `service` or `news`.
    pub purpose: String,
    pub agreed: bool,
    /// How they said so, such as "Said at the desk". Empty when they were never asked.
    pub how: Option<String>,
    pub noted_by: Option<String>,
    pub noted_at: Option<DateTime<Utc>>,
}

/// What a person agreed to be sent. Asked for each way and purpose, with what counts when nobody asked them.
#[utoipa::path(get, path = "/v1/people/{id}/consents", operation_id = "listConsents", tag = "Messages", params(("id" = Uuid, Path)), responses((status = 200, body = Vec<Consent>)))]
pub async fn consents(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Consent>>> {
    caller.need("people.read")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT k.channel, k.purpose, coalesce(c.agreed, k.purpose = 'service') AS agreed, c.how, c.actor->>'name' AS noted_by, c.created_at AS noted_at
             FROM (VALUES ('email', 'service'), ('email', 'news'), ('sms', 'service'), ('sms', 'news')) k (channel, purpose)
             LEFT JOIN LATERAL (SELECT * FROM messages.consent WHERE person_id = $1 AND channel = k.channel AND purpose = k.purpose ORDER BY id DESC LIMIT 1) c ON true",
        )
        .bind(id)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewConsent {
    pub channel: String,
    pub purpose: String,
    pub agreed: bool,
    /// How they said so, such as "Said at the desk".
    pub how: String,
}

/// Write down a yes or a no. The ones before stay in the record.
#[utoipa::path(post, path = "/v1/people/{id}/consents", operation_id = "addConsent", tag = "Messages", params(("id" = Uuid, Path)), request_body = NewConsent,
    responses((status = 201, body = NewConsent), (status = 422, body = Problem)))]
pub async fn add_consent(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewConsent>) -> Result<Answer> {
    caller.need("people.write")?;
    if !["email", "sms"].contains(&body.channel.as_str()) || !["service", "news"].contains(&body.purpose.as_str()) {
        return Err(Error::invalid("channel", "Use email or sms, and service or news."));
    }
    if body.how.trim().is_empty() {
        return Err(Error::invalid("how", "Say how they told you."));
    }
    let mut change = begun!(&app, &caller, &headers, &body, &format!("POST /v1/people/{id}/consents"));
    let tx = &mut change.tx;
    let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM people.person WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    known.ok_or_else(|| Error::not_found("person"))?;
    let (consent, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(consent)
        .bind(id)
        .bind(&body.channel)
        .bind(&body.purpose)
        .bind(body.agreed)
        .bind(body.how.trim())
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "consent.noted", ("consent", consent), Some(id), None, Some(serde_json::to_value(&body)?)).await?;
    event(tx, &actor, "person.consent_noted", ("person", id), 1, json!({ "consent_id": consent })).await?;
    change.finish(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(&body)? }).await
}

/// The newest word on it. With none, what they hold may be written about and news may not.
pub async fn agreed(db: &mut PgConnection, person: Uuid, channel: &str, purpose: &str) -> Result<bool> {
    let row: Option<(bool,)> =
        sqlx::query_as("SELECT agreed FROM messages.consent WHERE person_id = $1 AND channel = $2 AND purpose = $3 ORDER BY id DESC LIMIT 1")
            .bind(person)
            .bind(channel)
            .bind(purpose)
            .fetch_optional(db)
            .await?;
    Ok(row.map_or(purpose == "service", |r| r.0))
}

/// The one who reads what is about a person: themselves, or for a child someone who may sign for them.
async fn reader(db: &mut PgConnection, person: Uuid, channel: &str, club: Option<&Club>) -> Result<(Uuid, Option<String>)> {
    let kind = if channel == "sms" { "phone" } else { "email" };
    let today = club.map_or_else(|| Utc::now().date_naive(), Club::today);
    let rows: Vec<(Uuid, bool, Option<String>)> = sqlx::query_as(
        "SELECT p.id, people.is_adult(p), (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = $2 AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1)
         FROM people.person p LEFT JOIN people.relationship r ON r.from_person_id = p.id AND r.to_person_id = $1 AND 'sign_for' = ANY(r.rights)
           AND (r.starts_on IS NULL OR r.starts_on <= $3) AND (r.ends_on IS NULL OR r.ends_on >= $3)
         WHERE p.id = $1 OR (r.id IS NOT NULL AND p.status = 'active') ORDER BY (p.id = $1) DESC, r.created_at, p.id",
    )
    .bind(person)
    .bind(kind)
    .bind(today)
    .fetch_all(db)
    .await?;
    let (own, adult, address) = rows.first().cloned().ok_or_else(|| Error::not_found("person"))?;
    if adult {
        return Ok((own, address));
    }
    let grown = rows.into_iter().skip(1).find(|r| r.2.is_some());
    Ok(grown.map_or((own, None), |r| (r.0, r.2)))
}

/// Prepares what an event sends. Looked at twice, it still sends once.
pub async fn prepare(tx: &mut PgConnection, event_id: Uuid, event_type: &str, person: Uuid, membership: Option<Uuid>, club: Option<Uuid>) -> Result<usize> {
    #[derive(FromRow)]
    struct Rule {
        id: Uuid,
        adapter_id: Uuid,
        channel: String,
        purpose: String,
        any_hour: bool,
        title: String,
        body: String,
    }
    let rules: Vec<Rule> = sqlx::query_as(
        "SELECT t.id, t.adapter_id, a.channel, t.purpose, t.any_hour, v.title, v.body FROM messages.trigger t JOIN messages.adapter a ON a.id = t.adapter_id
         JOIN LATERAL (SELECT title, body FROM documents.template_version WHERE template_id = t.template_id AND published_at IS NOT NULL ORDER BY number DESC LIMIT 1) v ON true
         WHERE t.event_type = $1 AND t.ended_at IS NULL",
    )
    .bind(event_type)
    .fetch_all(&mut *tx)
    .await?;
    let mut made = 0;
    for r in rules {
        let club = match club.or(home_club(&mut *tx, person).await?) {
            Some(id) => Some(Club::read(&mut *tx, id).await?),
            None => None,
        };
        let (to, address) = reader(&mut *tx, person, &r.channel, club.as_ref()).await?;
        let values = values(&mut *tx, person, Some(to), membership, club.as_ref()).await?;
        let why = if address.is_none() {
            Some(format!("There is no {} on record.", if r.channel == "sms" { "phone" } else { "email" }))
        } else if !agreed(&mut *tx, to, &r.channel, &r.purpose).await? {
            Some("They did not agree to it.".into())
        } else {
            None
        };
        let now = Utc::now();
        let due = match &club {
            Some(c) if !r.any_hour => after_quiet(&quiet(&mut *tx, c.id).await?, c, now),
            _ => now,
        };
        let done = sqlx::query(
            "INSERT INTO messages.message (id, person_id, about_id, trigger_id, event_id, adapter_id, channel, address, subject, body, state, why, due_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(to)
        .bind(person)
        .bind(r.id)
        .bind(event_id)
        .bind(r.adapter_id)
        .bind(&r.channel)
        .bind(address)
        .bind(fill(&r.title, &values))
        .bind(fill(&r.body, &values))
        .bind(if why.is_some() { "not_sent" } else { "waiting" })
        .bind(why)
        .bind(due)
        .execute(&mut *tx)
        .await?;
        made += done.rows_affected() as usize;
    }
    Ok(made)
}

/// Writes to one person now with a link that signs for them, and answers with the address it goes to. They are
/// waiting for it, so there are no quiet hours. It goes only by a way an owner approved for links.
pub async fn write_link(tx: &mut PgConnection, person: Uuid, about: Uuid, subject: &str, text: &str) -> Result<String> {
    let way: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT id, links_by IS NOT NULL FROM messages.adapter WHERE switched_on AND channel = 'email' ORDER BY (kind = 'outbox'), links_by IS NULL, id LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;
    let adapter = match way {
        Some((id, true)) => id,
        Some(_) => return Err(Error::conflict("Email may not carry links to sign yet. An owner can allow it under Messages, Ways to send.")),
        None => return Err(Error::conflict("No way to send email is switched on. Add one under Messages.")),
    };
    let address: Option<(String,)> = sqlx::query_as(
        "SELECT value FROM people.person_contact WHERE person_id = $1 AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1",
    )
    .bind(person)
    .fetch_optional(&mut *tx)
    .await?;
    let (address,) = address.ok_or_else(|| Error::conflict("There is no email on record to write to."))?;
    if !agreed(&mut *tx, person, "email", "service").await? {
        return Err(Error::conflict("They asked not to be sent email."));
    }
    sqlx::query("INSERT INTO messages.message (id, person_id, about_id, adapter_id, channel, address, subject, body, has_link, state, due_at) VALUES ($1, $2, $3, $4, 'email', $5, $6, $7, true, 'waiting', now())")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(about)
        .bind(adapter)
        .bind(&address)
        .bind(subject)
        .bind(text)
        .execute(tx)
        .await?;
    Ok(address)
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct MessageRow {
    pub id: Uuid,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// Who it is about, when that is someone else.
    pub about: Option<String>,
    pub channel: String,
    pub address: Option<String>,
    pub subject: String,
    pub body: String,
    pub event_type: Option<String>,
    pub adapter: String,
    pub test: bool,
    /// `waiting`, `sending`, `sent`, `failed`, `not_sent`, or `unsure` when nobody can say whether it left.
    pub state: String,
    pub why: Option<String>,
    pub due_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}
// A link to sign with is never shown again, to staff neither.
const MESSAGE: &str = "SELECT m.id, m.person_id, p.first_name || ' ' || p.last_name AS person, CASE WHEN m.about_id <> m.person_id THEN o.first_name || ' ' || o.last_name END AS about, m.channel, m.address,
    m.subject, regexp_replace(m.body, '/sign#\\S+', '/sign (the link is not shown)', 'g') AS body, t.event_type, a.name AS adapter, m.test, m.state, m.why, m.due_at, m.sent_at, m.created_at
  FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id LEFT JOIN messages.trigger t ON t.id = m.trigger_id
  LEFT JOIN people.person p ON p.id = m.person_id LEFT JOIN people.person o ON o.id = m.about_id";

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MessageFilter {
    /// Written to them, or about them.
    pub person_id: Option<Uuid>,
    pub state: Option<String>,
    /// The id of the last message you have, for more.
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct MessagePage {
    pub messages: Vec<MessageRow>,
    pub next: Option<Uuid>,
}

/// What was sent, and what was not and why. Newest first.
#[utoipa::path(get, path = "/v1/messages", operation_id = "listMessages", tag = "Messages", params(MessageFilter), responses((status = 200, body = MessagePage)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<MessageFilter>) -> Result<Json<MessagePage>> {
    caller.need("messages.send")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut messages: Vec<MessageRow> = sqlx::query_as(crate::db::fixed(format!(
        "{MESSAGE} WHERE ($1::uuid IS NULL OR m.person_id = $1 OR m.about_id = $1) AND ($2::text IS NULL OR m.state = $2) AND ($3::uuid IS NULL OR m.id < $3) ORDER BY m.id DESC LIMIT $4"
    )))
    .bind(q.person_id)
    .bind(q.state)
    .bind(q.after)
    .bind(limit + 1)
    .fetch_all(&app.pool)
    .await?;
    let next = (messages.len() as i64 > limit).then(|| messages[limit as usize - 1].id);
    messages.truncate(limit as usize);
    Ok(Json(MessagePage { messages, next }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PreviewAsk {
    pub template_id: Uuid,
    /// Whose name and plan to fill in.
    pub person_id: Uuid,
    #[serde(default = "email")]
    pub channel: String,
    #[serde(default = "service")]
    pub purpose: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Preview {
    pub subject: String,
    pub body: String,
    /// Who would read it.
    pub reader: String,
    pub address: Option<String>,
    pub would_send: bool,
    pub why_not: Option<String>,
    /// When it would go, by the quiet hours.
    pub at: DateTime<Utc>,
}

async fn preview_of(db: &mut PgConnection, ask: &PreviewAsk) -> Result<Preview> {
    // The draft, when there is one: that is what someone writing it wants to see.
    let text: Option<(String, String)> = sqlx::query_as(
        "SELECT v.title, v.body FROM documents.template_version v JOIN documents.template t ON t.id = v.template_id WHERE t.id = $1 AND t.kind = 'message' ORDER BY v.number DESC LIMIT 1",
    )
    .bind(ask.template_id)
    .fetch_optional(&mut *db)
    .await?;
    let (title, body) = text.ok_or_else(|| Error::not_found("message"))?;
    let club = match home_club(&mut *db, ask.person_id).await? {
        Some(id) => Some(Club::read(&mut *db, id).await?),
        None => None,
    };
    let (to, address) = reader(&mut *db, ask.person_id, &ask.channel, club.as_ref()).await?;
    let values = values(&mut *db, ask.person_id, Some(to), None, club.as_ref()).await?;
    let why_not = if address.is_none() {
        Some("There is nothing on record to send it to.".to_string())
    } else if !agreed(&mut *db, to, &ask.channel, &ask.purpose).await? {
        Some("They did not agree to it.".into())
    } else {
        None
    };
    let now = Utc::now();
    let at = match &club {
        Some(c) => after_quiet(&quiet(&mut *db, c.id).await?, c, now),
        None => now,
    };
    let reader = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(to).fetch_one(db).await?;
    Ok(Preview { subject: fill(&title, &values), body: fill(&body, &values), reader, address, would_send: why_not.is_none(), why_not, at })
}

/// See a message as one person would get it. Nothing is sent.
#[utoipa::path(post, path = "/v1/messages/preview", operation_id = "previewMessage", tag = "Messages", request_body = PreviewAsk,
    responses((status = 200, body = Preview), (status = 404, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Json(body): Json<PreviewAsk>) -> Result<Json<Preview>> {
    caller.need("messages.send")?;
    Ok(Json(preview_of(&mut *app.pool.acquire().await?, &body).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TestSend {
    #[serde(flatten)]
    pub ask: PreviewAsk,
    pub adapter_id: Uuid,
    /// Where to send it: your own address.
    pub address: String,
}

/// Send a message to yourself, to see how it looks. It is marked as a test in the log.
#[utoipa::path(post, path = "/v1/messages/test", operation_id = "sendTestMessage", tag = "Messages", request_body = TestSend,
    responses((status = 201, body = MessageRow), (status = 422, body = Problem)))]
pub async fn test(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<TestSend>) -> Result<Answer> {
    caller.need("messages.send")?;
    let address = body.address.trim();
    if address.len() < 5 || address.contains(char::is_whitespace) {
        return Err(Error::invalid("address", "Write your own address."));
    }
    let mut change = begun!(&app, &caller, &headers, &body, "POST /v1/messages/test");
    let tx = &mut change.tx;
    let shown = preview_of(tx, &body.ask).await?;
    let way: Option<(String,)> =
        sqlx::query_as("SELECT channel FROM messages.adapter WHERE id = $1 AND switched_on").bind(body.adapter_id).fetch_optional(&mut **tx).await?;
    let (channel,) = way.ok_or_else(|| Error::invalid("adapter_id", "Choose a way out that is switched on."))?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO messages.message (id, adapter_id, channel, address, subject, body, test, state, due_at) VALUES ($1, $2, $3, $4, $5, $6, true, 'waiting', now())")
        .bind(id)
        .bind(body.adapter_id)
        .bind(channel)
        .bind(address)
        .bind(format!("Test: {}", shown.subject))
        .bind(&shown.body)
        .execute(&mut **tx)
        .await?;
    let actor = caller.actor();
    audit(tx, &actor, "message.tested", ("message", id), None, None, None).await?;
    event(tx, &actor, "message.tested", ("message", id), 1, json!({})).await?;
    let made: MessageRow = sqlx::query_as(crate::db::fixed(format!("{MESSAGE} WHERE m.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let answer = change.finish(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(&made)? }).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_end_in_the_morning_at_the_club() {
        let club = Club { id: Uuid::nil(), name: "Tidewater".into(), time_zone: "America/New_York".into(), currency: "USD".into() };
        let t = |s: &str| s.parse::<NaiveTime>().unwrap();
        let q = |from, until| QuietHours { club_id: Uuid::nil(), quiet_from: t(from), quiet_until: t(until), version: 1 };
        let go = |q: &QuietHours, at: &str| after_quiet(q, &club, at.parse().unwrap()).to_rfc3339();
        let night = q("21:00:00", "08:00:00");
        // 15:00, 22:30 and 03:00 in New York, in winter.
        assert_eq!(go(&night, "2030-01-10T20:00:00Z"), "2030-01-10T20:00:00+00:00");
        assert_eq!(go(&night, "2030-01-11T03:30:00Z"), "2030-01-11T13:00:00+00:00");
        assert_eq!(go(&night, "2030-01-11T08:00:00Z"), "2030-01-11T13:00:00+00:00");
        assert_eq!(go(&q("12:00:00", "14:00:00"), "2030-01-10T18:00:00Z"), "2030-01-10T19:00:00+00:00");
        assert_eq!(go(&q("00:00:00", "00:00:00"), "2030-01-10T05:00:00Z"), "2030-01-10T05:00:00+00:00");
        // The night the clocks go forward there is no 02:30, and the message still goes.
        assert!(go(&q("21:00:00", "02:30:00"), "2030-03-10T06:00:00Z").starts_with("2030-03-10"));
    }
}
