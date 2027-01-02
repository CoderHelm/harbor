//! Messages: what sends which text and how, who said yes, and what was sent. Nothing is sent twice.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveTime, Utc};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::Club;
use crate::app::{App, Job};
use crate::auth::{self, Caller};
use crate::change::{Answer, Secret, audit, begin_change, event, expected_version};
use crate::error::{Error, Problem, Result, Sent};
use crate::outside::check_url;
use crate::people;
use crate::schedule::time;

pub mod coaches;
pub mod editor;
pub mod facts;
pub mod kinds;
pub mod prepare;
pub mod prices;
pub mod records;
pub mod remind;
pub mod setup;
pub mod text;
pub mod together;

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
    caller.need_any(&["messages.send"])?;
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
    pub secret: Option<Secret>,
}

/// Add a way out for messages. Only a person can do this.
#[utoipa::path(post, path = "/v1/message-adapters", operation_id = "addMessageAdapter", tag = "Messages", request_body = NewAdapter,
    responses((status = 201, body = MadeAdapter), (status = 422, body = Problem)))]
pub async fn add_adapter(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewAdapter>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(body) = body?;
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
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/message-adapters");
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
    let made = MadeAdapter { adapter, secret: secret.map(Secret) };
    let answer = change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await?;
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
    let text = format!("{who} {did}.\n\nIf no one approved this, switch it off under Messages and remove their access.");
    let owners: Vec<(String,)> =
        sqlx::query_as("SELECT email FROM platform.staff_user WHERE id IN (SELECT platform.staff_who_may('settings.manage', NULL)) ORDER BY id")
            .fetch_all(&mut *tx)
            .await?;
    for way in &ways {
        for (address,) in &owners {
            sqlx::query("INSERT INTO messages.message (id, kind, adapter_id, channel, address, subject, body, notice, state, due_at) VALUES ($1, 'way_changed', $2, 'email', $3, 'How messages leave Harbor was changed', $4, true, 'waiting', now())")
                .bind(Uuid::now_v7())
                .bind(way)
                .bind(address)
                .bind(&text)
                .execute(&mut *tx)
                .await?;
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AdapterChange {
    pub switched_on: bool,
}

/// Switch a way out on or off. What waits for one that is off goes out when it is on again. Only a person can do this.
#[utoipa::path(put, path = "/v1/message-adapters/{id}", operation_id = "changeMessageAdapter", tag = "Messages", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AdapterChange,
    responses((status = 200, body = Adapter), (status = 412, body = Problem)))]
pub async fn change_adapter(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AdapterChange>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/message-adapters/{id} {expected}"));
    let tx = &mut change.tx;
    held(tx, id, expected).await?;
    let before = ways_to_tell(tx).await?;
    sqlx::query("UPDATE messages.adapter SET switched_on = $2, version = version + 1 WHERE id = $1").bind(id).bind(body.switched_on).execute(&mut **tx).await?;
    let now: Adapter = sqlx::query_as(crate::db::fixed(format!("{ADAPTER} WHERE id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(
        tx,
        &actor,
        if body.switched_on { "adapter.switched_on" } else { "adapter.switched_off" },
        ("message_adapter", id),
        None,
        None,
        Some(json!({ "name": now.name })),
    )
    .await?;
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
pub async fn approve_links(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<LinkApproval>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/message-adapters/{id}/links {expected}"));
    let tx = &mut change.tx;
    let had = held(tx, id, expected).await?;
    if had.kind == "webhook" {
        return Err(Error::conflict("Your own program never gets signing links."));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE messages.adapter SET links_by = $2, version = version + 1 WHERE id = $1")
        .bind(id)
        .bind(body.approved.then_some(&actor))
        .execute(&mut **tx)
        .await?;
    let now: Adapter = sqlx::query_as(crate::db::fixed(format!("{ADAPTER} WHERE id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    audit(
        tx,
        &actor,
        if body.approved { "adapter.links_allowed" } else { "adapter.links_stopped" },
        ("message_adapter", id),
        None,
        None,
        Some(json!({ "name": now.name })),
    )
    .await?;
    event(tx, &actor, "adapter.changed", ("message_adapter", id), now.version, json!({})).await?;
    let did = format!("{} signing links to be sent with: {}", if body.approved { "allowed" } else { "no longer allows" }, described(&now));
    let ways = ways_to_tell(tx).await?;
    tell_owners(tx, ways, &caller, &did).await?;
    let answer = change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}

/// How a club writes to people.
#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
#[schema(as = MessageRule)]
pub struct ClubRule {
    pub club_id: Uuid,
    /// From when on this club writes to people. Empty sends nothing to anybody.
    pub sends_from: Option<DateTime<Utc>>,
    /// By the club's clock, such as 21:00:00. The same time twice means no quiet hours.
    #[schema(value_type = String)]
    pub quiet_from: NaiveTime,
    #[schema(value_type = String)]
    pub quiet_until: NaiveTime,
    /// What can wait beyond this many in a day goes into one message the next morning.
    pub most_a_day: i32,
    /// Days ahead that a new price is written about.
    pub price_days: i32,
    /// Such as `en`. Empty is the language of all clubs.
    pub language: Option<String>,
    /// The address as it stands under every message.
    pub postal: Option<String>,
    pub phone: Option<String>,
    pub version: i32,
}
const CLUB_RULE: &str = "club_id, sends_from, quiet_from, quiet_until, most_a_day, price_days, language, postal, phone, version";

pub async fn club_rule(db: &mut PgConnection, club: Uuid) -> Result<ClubRule> {
    let own = sqlx::query_as(crate::db::fixed(format!("SELECT {CLUB_RULE} FROM messages.club_rule WHERE club_id = $1"))).bind(club).fetch_optional(db).await?;
    let at = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default();
    Ok(own.unwrap_or(ClubRule {
        club_id: club,
        sends_from: None,
        quiet_from: at(21),
        quiet_until: at(8),
        most_a_day: 4,
        price_days: 30,
        language: None,
        postal: None,
        phone: None,
        version: 0,
    }))
}

/// When a message may go: now, or when the quiet hours end.
fn after_quiet(q: &ClubRule, club: &Club, now: DateTime<Utc>) -> DateTime<Utc> {
    let clock = club.clock(now);
    let (t, from, until) = (clock.time(), q.quiet_from, q.quiet_until);
    let quiet = if from <= until { from <= t && t < until } else { t >= from || t < until };
    if !quiet {
        return now;
    }
    let day = if t < until { clock.date() } else { clock.date() + chrono::Days::new(1) };
    time::moment(Zone::of_club(&club.time_zone), day.and_time(until))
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
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    Ok(Json(
        sqlx::query_as(
            "SELECT k.channel, k.purpose, coalesce(c.agreed, k.purpose = 'service' AND k.channel = 'email') AS agreed, c.how, c.actor->>'name' AS noted_by, c.created_at AS noted_at
             FROM (VALUES ('email', 'service'), ('email', 'news'), ('sms', 'service'), ('sms', 'news')) k (channel, purpose)
             LEFT JOIN LATERAL (SELECT * FROM messages.consent WHERE person_id = $1 AND channel = k.channel AND purpose = k.purpose ORDER BY id DESC LIMIT 1) c ON true",
        )
        .bind(id)
        .fetch_all(&mut *db)
        .await?,
    ))
}

/// Who reads what is about a person, and so whose yes or no counts.
#[derive(Serialize, ToSchema)]
pub struct MessageReader {
    /// True for an adult, who reads and decides for themselves.
    pub themselves: bool,
    /// For a child, who gets the email. Null when nobody who may sign for them has one.
    pub email: Option<ReaderOf>,
    /// The same for texts.
    pub sms: Option<ReaderOf>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ReaderOf {
    /// Null for somebody of a club you do not see. So is the name.
    pub person_id: Option<Uuid>,
    pub name: Option<String>,
}

async fn is_child(db: &mut PgConnection, person: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT NOT people.is_adult(p) FROM people.person p WHERE id = $1").bind(person).fetch_one(db).await?)
}

/// Who gets the messages about somebody. What is about a child goes to one adult who may sign for them, and that adult's choices count.
#[utoipa::path(get, path = "/v1/people/{id}/message-reader", operation_id = "readMessageReader", tag = "Messages", params(("id" = Uuid, Path)), responses((status = 200, body = MessageReader)))]
pub async fn message_reader(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<MessageReader>> {
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    if !is_child(&mut db, id).await? {
        return Ok(Json(MessageReader { themselves: true, email: None, sms: None }));
    }
    let club: Option<Uuid> = sqlx::query_scalar("SELECT home_club_id FROM people.person WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    let club = match club {
        Some(c) => Some(Club::read(&mut db, c).await?),
        None => None,
    };
    let mut found: Vec<Option<ReaderOf>> = Vec::new();
    for channel in ["email", "sms"] {
        let (who, address) = reader(&mut db, id, channel, club.as_ref()).await?;
        found.push(match address {
            Some(_) => {
                sqlx::query_as(
                    "SELECT CASE WHEN s.seen THEN p.id END AS person_id, CASE WHEN s.seen THEN p.first_name || ' ' || p.last_name END AS name
                 FROM people.person p CROSS JOIN LATERAL (SELECT people.at_clubs(p.id, $2) AS seen) s WHERE p.id = $1",
                )
                .bind(who)
                .bind(&clubs)
                .fetch_optional(&mut *db)
                .await?
            }
            None => None,
        });
    }
    let sms = found.pop().flatten();
    Ok(Json(MessageReader { themselves: false, email: found.pop().flatten(), sms }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewConsent {
    pub channel: String,
    pub purpose: String,
    pub agreed: bool,
    /// How they said so, such as "Said at the desk".
    pub how: String,
}

/// Write down a yes or a no. The ones before stay in the record. None is taken for a child, because the adult who reads the messages decides.
#[utoipa::path(post, path = "/v1/people/{id}/consents", operation_id = "addConsent", tag = "Messages", params(("id" = Uuid, Path)), request_body = NewConsent,
    responses((status = 201, body = NewConsent), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_consent(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewConsent>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    if !["email", "sms"].contains(&body.channel.as_str()) || !["service", "news"].contains(&body.purpose.as_str()) {
        return Err(Error::invalid("channel", "Use email or sms, and service or news."));
    }
    if body.how.trim().is_empty() {
        return Err(Error::invalid("how", "Say how they told you."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/consents"));
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &clubs).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    if is_child(tx, id).await? {
        return Err(Error::conflict(
            "Messages about a child go to the parent or guardian who may sign for them. Write down what that adult said on their own page.",
        ));
    }
    note_consent(tx, id, &body, &caller.actor()).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &body)?).await
}

/// Writes down what somebody said, whoever wrote it down. The person is held by whoever calls this.
pub(crate) async fn note_consent(tx: &mut PgConnection, person: Uuid, said: &NewConsent, actor: &Value) -> Result<()> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(id)
        .bind(person)
        .bind(&said.channel)
        .bind(&said.purpose)
        .bind(said.agreed)
        .bind(said.how.trim())
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    audit(tx, actor, if said.agreed { "consent.given" } else { "consent.refused" }, ("consent", id), Some(person), None, Some(serde_json::to_value(said)?))
        .await?;
    event(tx, actor, "person.consent_noted", ("person", person), 1, json!({ "consent_id": id })).await
}

/// The newest word on it. With none, what they hold may be written about by email. News and every text message need a yes.
pub async fn agreed(db: &mut PgConnection, person: Uuid, channel: &str, purpose: &str) -> Result<bool> {
    let row: Option<(bool,)> =
        sqlx::query_as("SELECT agreed FROM messages.consent WHERE person_id = $1 AND channel = $2 AND purpose = $3 ORDER BY id DESC LIMIT 1")
            .bind(person)
            .bind(channel)
            .bind(purpose)
            .fetch_optional(db)
            .await?;
    Ok(row.map_or(purpose == "service" && channel == "email", |r| r.0))
}

/// The one who reads what is about a person: themselves, or for a child someone who may sign for them.
pub async fn reader(db: &mut PgConnection, person: Uuid, channel: &str, club: Option<&Club>) -> Result<(Uuid, Option<String>)> {
    let kind = if channel == "sms" { "phone" } else { "email" };
    let today = match club {
        Some(club) => club.today(),
        None => crate::db::today(&mut *db, None).await?,
    };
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
    /// Such as `booking_made`.
    pub kind: String,
    /// The way it goes. Empty when there was none.
    pub adapter: Option<String>,
    pub test: bool,
    /// `waiting`, `sending`, `sent`, `failed`, `not_sent`, `unsure` when nobody can say whether it left, `came_back`,
    /// `kept` for the next morning, `gathered` when it went in one message with others, or `would_send` in a copy of
    /// the demo, where nothing goes out.
    pub state: String,
    pub why: Option<String>,
    pub due_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// The clock of the club it is from. Empty when no club sent it.
    pub time_zone: Option<String>,
}
// A link that does something for whoever holds it is never shown again, to staff neither. Nor is a code.
const MESSAGE: &str = "SELECT m.id, m.person_id, p.first_name || ' ' || p.last_name AS person, CASE WHEN m.about_id <> m.person_id THEN o.first_name || ' ' || o.last_name END AS about, m.channel, m.address,
    m.subject, CASE WHEN m.kind IN ('sign_code', 'sign_in_code') THEN 'The code is not shown.' ELSE regexp_replace(m.body, '(/[a-z]+)#\\S+', '\\1 (the link is not shown)', 'g') END AS body, m.kind, a.name AS adapter, m.test, m.state, m.why, m.due_at, m.sent_at, m.created_at, z.time_zone
  FROM messages.message m LEFT JOIN messages.adapter a ON a.id = m.adapter_id LEFT JOIN platform.club z ON z.id = m.club_id
  LEFT JOIN people.person p ON p.id = m.person_id LEFT JOIN people.person o ON o.id = m.about_id";

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MessageFilter {
    /// Written to them, or about them.
    pub person_id: Option<Uuid>,
    pub state: Option<String>,
    /// Such as `booking_made`.
    pub kind: Option<String>,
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
    let clubs = caller.clubs("messages.send")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut messages: Vec<MessageRow> = sqlx::query_as(crate::db::fixed(format!(
        "{MESSAGE} WHERE ($1::uuid IS NULL OR m.person_id = $1 OR m.about_id = $1) AND ($2::text IS NULL OR m.state = $2) AND ($3::uuid IS NULL OR m.id < $3) AND ($5::text IS NULL OR m.kind = $5) AND ($6::uuid[] IS NULL OR m.club_id = ANY($6)) ORDER BY m.id DESC LIMIT $4"
    )))
    .bind(q.person_id)
    .bind(q.state)
    .bind(q.after)
    .bind(limit + 1)
    .bind(q.kind)
    .bind(clubs)
    .fetch_all(&app.pool)
    .await?;
    let next = (messages.len() as i64 > limit).then(|| messages[limit as usize - 1].id);
    messages.truncate(limit as usize);
    Ok(Json(MessagePage { messages, next }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_end_in_the_morning_at_the_club() {
        let club = Club { id: Uuid::nil(), name: "Tidewater".into(), time_zone: "America/New_York".into(), currency: "USD".into() };
        let t = |s: &str| s.parse::<NaiveTime>().unwrap();
        let q = |from, until| ClubRule {
            club_id: Uuid::nil(),
            sends_from: None,
            quiet_from: t(from),
            quiet_until: t(until),
            most_a_day: 4,
            price_days: 30,
            language: None,
            postal: None,
            phone: None,
            version: 1,
        };
        let go = |q: &ClubRule, at: &str| after_quiet(q, &club, at.parse().unwrap()).to_rfc3339();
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
