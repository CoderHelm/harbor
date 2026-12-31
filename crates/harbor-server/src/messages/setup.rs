//! Where messages lead, how each club writes, which addresses are left alone, and what the other side says.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::facts::tame;
use super::records::{SenderRecord, look};
use super::text::put;
use super::{CLUB_RULE, ClubRule, club_rule, prepare, prices};
use crate::access::{AtClub, Club};
use crate::app::{App, Job};
use crate::auth::{self, Caller, Someone};
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::outside::{check_url, signed_by};
use crate::people;

/// Pages a club names itself. The others are Harbor's own.
const PAGES: [&str; 5] = ["account", "book", "pay", "card", "website"];

fn is_language(code: &str) -> bool {
    let (main, land) = code.split_once('-').map_or((code, None), |(m, l)| (m, Some(l)));
    main.len() == 2 && main.bytes().all(|b| b.is_ascii_lowercase()) && land.is_none_or(|l| l.len() == 2 && l.bytes().all(|b| b.is_ascii_uppercase()))
}
pub(super) fn language(field: &str, code: &str) -> Result<()> {
    if is_language(code) { Ok(()) } else { Err(Error::invalid(field, "Use a language code such as en or es.")) }
}

#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct MessageSetup {
    /// Harbor's own address as members reach it, such as https://harbor.example.com
    pub address: Option<String>,
    /// Where buttons lead: `account`, `book`, `pay`, `card` and `website`. A button without its page is left out.
    #[sqlx(json)]
    pub links: BTreeMap<String, String>,
    pub language: String,
    pub version: i32,
}
const SETUP: &str = "SELECT address, links, language, version FROM messages.setup";

/// Messages lead to the address this Harbor was told, until somebody writes another. That of a team is always its own.
pub async fn note_address(app: &App) -> Result<()> {
    if let Some(address) = &app.address {
        sqlx::query("UPDATE messages.setup SET address = $1 WHERE address IS NULL OR ($2 AND address <> $1)")
            .bind(&**address)
            .bind(app.team.is_some())
            .execute(&app.pool)
            .await?;
    }
    Ok(())
}

/// Where the buttons in messages lead, for every club.
#[utoipa::path(get, path = "/v1/message-setup", operation_id = "readMessageSetup", tag = "Messages", responses((status = 200, body = MessageSetup)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<MessageSetup>> {
    caller.need_any(&["messages.send"])?;
    Ok(Json(sqlx::query_as(SETUP).fetch_one(&app.pool).await?))
}

/// Change where the buttons in messages lead. Send back the version you read. Only a person can do this.
#[utoipa::path(put, path = "/v1/message-setup", operation_id = "changeMessageSetup", tag = "Messages", request_body = MessageSetup,
    responses((status = 200, body = MessageSetup), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<MessageSetup>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(mut body) = body?;
    language("language", &body.language)?;
    body.address = body.address.map(|a| a.trim().trim_end_matches('/').to_string()).filter(|a| !a.is_empty());
    if let Some(a) = &body.address
        && (a.contains(['#', '?']) || !(check_url(a).is_ok() || ["http://127.0.0.1:", "http://localhost:"].iter().any(|here| a.starts_with(here))))
    {
        return Err(Error::invalid("address", "Write the whole address, such as https://harbor.example.com"));
    }
    if app.team.is_some() {
        body.address = app.address.as_deref().map(Into::into);
    }
    body.links.retain(|_, v| !v.trim().is_empty());
    for (name, to) in &mut body.links {
        if !PAGES.contains(&name.as_str()) {
            return Err(Error::invalid("links", "Harbor does not know this page."));
        }
        *to = to.trim().to_string();
        check_url(to).map_err(|why| Error::invalid(name, why))?;
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/message-setup");
    let tx = &mut change.tx;
    let before: MessageSetup = sqlx::query_as(crate::db::fixed(format!("{SETUP} FOR UPDATE"))).fetch_one(&mut **tx).await?;
    if before.version != body.version {
        return Err(Error::stale());
    }
    let saved: MessageSetup =
        sqlx::query_as("UPDATE messages.setup SET address = $1, links = $2, language = $3, version = version + 1, updated_at = now() RETURNING address, links, language, version")
            .bind(&body.address)
            .bind(sqlx::types::Json(&body.links))
            .bind(&body.language)
            .fetch_one(&mut **tx)
            .await?;
    let (actor, id) = (caller.actor(), Uuid::nil());
    audit(tx, &actor, "message_setup.set", ("message_setup", id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&saved)?)).await?;
    event(tx, &actor, "message_setup.changed", ("message_setup", id), saved.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, saved.version, &saved)?).await
}

/// How a club writes to people, and since when.
#[utoipa::path(get, path = "/v1/message-rules", operation_id = "readMessageRule", tag = "Messages", params(AtClub), responses((status = 200, body = ClubRule)))]
pub async fn read_rule(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<ClubRule>> {
    caller.need_at("messages.send", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    Club::read(&mut db, q.club_id).await?;
    Ok(Json(club_rule(&mut db, q.club_id).await?))
}

/// Change how a club writes to people. Send back the version you read, or 0 when it never chose. A club that begins
/// to send does so from now on: what happened before sets nothing off.
#[utoipa::path(put, path = "/v1/message-rules", operation_id = "changeMessageRule", tag = "Messages", request_body = ClubRule,
    responses((status = 200, body = ClubRule), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<ClubRule>) -> Result<Answer> {
    caller.need_any(&["messages.send"])?;
    let Json(body) = body?;
    caller.need_at("messages.send", body.club_id)?;
    if !(1..=50).contains(&body.most_a_day) {
        return Err(Error::invalid("most_a_day", "Choose between 1 and 50."));
    }
    if !(1..=365).contains(&body.price_days) {
        return Err(Error::invalid("price_days", "Choose between 1 and 365 days."));
    }
    if let Some(l) = &body.language {
        language("language", l)?;
    }
    let short = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(|v| v.chars().take(300).collect::<String>());
    let (postal, phone) = (short(&body.postal), short(&body.phone));
    let replies = match short(&body.replies) {
        Some(typed) => Some(harbor_core::check::email(&typed).ok_or_else(|| Error::invalid("replies", "Enter one email address, such as hello@example.com."))?),
        None => None,
    };
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/message-rules");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let before = club_rule(tx, body.club_id).await?;
    // By the clock that also stamps what happens.
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()").fetch_one(&mut **tx).await?;
    let sends_from = match (before.sends_from, body.sends_from) {
        (Some(since), Some(_)) => Some(since),
        (_, asked) => asked.map(|a| a.max(now)),
    };
    if before.sends_from.is_some() != sends_from.is_some() {
        caller.need_at("settings.manage", body.club_id)?;
        if sends_from.is_some() && prices::loading(tx).await? {
            return Err(Error::conflict("Records are being moved in right now. Start once that has finished."));
        }
    }
    if sends_from.is_some() && postal.is_none() {
        return Err(Error::invalid("postal", "Add the club's address first. It is shown at the bottom of every message."));
    }
    let mut confirmed = false;
    if before.replies != replies {
        caller.need_at("settings.manage", body.club_id)?;
        caller.person()?;
        // Members answer with private things, so a mistyped mailbox must not pass unseen.
        confirmed = replies.is_some();
        if confirmed && body.replies_read != Some(true) {
            return Err(Error::invalid("replies_read", "Confirm that someone at the club reads this mailbox."));
        }
    }
    // A club that sent before there was an address for replies keeps sending without one.
    if sends_from.is_some() && replies.is_none() && (before.sends_from.is_none() || before.replies.is_some()) {
        return Err(Error::invalid("replies", "Add the address that members reply to first. Someone at the club has to read it."));
    }
    let saved: Option<ClubRule> = sqlx::query_as(crate::db::fixed(format!(
        "INSERT INTO messages.club_rule (club_id, sends_from, quiet_from, quiet_until, most_a_day, price_days, language, postal, phone, replies)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $11 WHERE $10 = 0 OR EXISTS (SELECT 1 FROM messages.club_rule WHERE club_id = $1)
         ON CONFLICT (club_id) DO UPDATE SET sends_from = excluded.sends_from, quiet_from = excluded.quiet_from, quiet_until = excluded.quiet_until, most_a_day = excluded.most_a_day,
           price_days = excluded.price_days, language = excluded.language, postal = excluded.postal, phone = excluded.phone, replies = excluded.replies, version = messages.club_rule.version + 1, updated_at = now()
           WHERE messages.club_rule.version = $10 RETURNING {CLUB_RULE}"
    )))
    .bind(body.club_id)
    .bind(sends_from)
    .bind(body.quiet_from)
    .bind(body.quiet_until)
    .bind(body.most_a_day)
    .bind(body.price_days)
    .bind(&body.language)
    .bind(postal)
    .bind(phone)
    .bind(body.version)
    .bind(replies)
    .fetch_optional(&mut **tx)
    .await?;
    let saved = saved.ok_or_else(Error::stale)?;
    if saved.sends_from.is_none() {
        sqlx::query("UPDATE messages.message SET state = 'not_sent', why = 'The club stopped sending before it went.', html = NULL, stop_code = NULL WHERE club_id = $1 AND state IN ('waiting', 'kept')")
            .bind(body.club_id)
            .execute(&mut **tx)
            .await?;
    }
    let (actor, at) = (caller.actor(), ("club", body.club_id));
    let mut after = serde_json::to_value(&saved)?;
    if confirmed {
        after["replies_read"] = json!(true);
    }
    audit(tx, &actor, "message_rules.set", at, None, Some(serde_json::to_value(&before)?), Some(after)).await?;
    event(tx, &actor, "message_rules.changed", at, saved.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, saved.version, &saved)?).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PersonLanguage {
    /// Such as `es`. Empty is the language of the club.
    pub language: Option<String>,
}

/// The language somebody is written to in.
#[utoipa::path(get, path = "/v1/people/{id}/language", operation_id = "readLanguage", tag = "Messages", params(("id" = Uuid, Path)), responses((status = 200, body = PersonLanguage)))]
pub async fn person_language(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PersonLanguage>> {
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    let own: Option<PersonLanguage> =
        sqlx::query_as("SELECT language FROM messages.person_language WHERE person_id = $1").bind(id).fetch_optional(&mut *db).await?;
    Ok(Json(own.unwrap_or(PersonLanguage { language: None })))
}

/// Choose the language somebody is written to in.
#[utoipa::path(put, path = "/v1/people/{id}/language", operation_id = "changeLanguage", tag = "Messages", params(("id" = Uuid, Path)), request_body = PersonLanguage,
    responses((status = 200, body = PersonLanguage), (status = 422, body = Problem)))]
pub async fn save_person_language(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Sent<PersonLanguage>,
) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    if let Some(l) = &body.language {
        language("language", l)?;
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/people/{id}/language"));
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &clubs).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    sqlx::query("INSERT INTO messages.person_language (person_id, language) VALUES ($1, $2) ON CONFLICT (person_id) DO UPDATE SET language = excluded.language, updated_at = now()")
        .bind(id)
        .bind(&body.language)
        .execute(&mut **tx)
        .await?;
    let actor = caller.actor();
    audit(tx, &actor, "language.set", ("person", id), Some(id), None, Some(serde_json::to_value(&body)?)).await?;
    event(tx, &actor, "person.updated", ("person", id), 1, json!({ "changed": ["language"] })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &body)?).await
}

/// The language Harbor writes to you in.
#[utoipa::path(get, path = "/v1/session/language", operation_id = "readOwnLanguage", tag = "Session", responses((status = 200, body = PersonLanguage)))]
pub async fn own_language(State(app): State<App>, Someone(caller): Someone) -> Result<Json<PersonLanguage>> {
    let staff = caller.person()?;
    let own: Option<PersonLanguage> =
        sqlx::query_as("SELECT language FROM messages.staff_language WHERE staff_id = $1").bind(staff).fetch_optional(&app.pool).await?;
    Ok(Json(own.unwrap_or(PersonLanguage { language: None })))
}

/// Choose the language Harbor writes to you in. A message without a text in it comes in that of the club.
#[utoipa::path(put, path = "/v1/session/language", operation_id = "changeOwnLanguage", tag = "Session", request_body = PersonLanguage,
    responses((status = 200, body = PersonLanguage), (status = 422, body = Problem)))]
pub async fn save_own_language(State(app): State<App>, Someone(caller): Someone, headers: HeaderMap, body: Sent<PersonLanguage>) -> Result<Answer> {
    let staff = caller.person()?;
    let Json(body) = body?;
    if let Some(l) = &body.language {
        language("language", l)?;
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/session/language");
    let tx = &mut change.tx;
    sqlx::query("INSERT INTO messages.staff_language (staff_id, language) VALUES ($1, $2) ON CONFLICT (staff_id) DO UPDATE SET language = excluded.language, updated_at = now()")
        .bind(staff)
        .bind(&body.language)
        .execute(&mut **tx)
        .await?;
    audit(tx, &caller.actor(), "language.set", ("staff_user", staff), None, None, Some(serde_json::to_value(&body)?)).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &body)?).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct AddressStop {
    pub id: Uuid,
    pub channel: String,
    pub address: String,
    /// `came_back`, `complained`, or `asked` when they texted STOP.
    pub why: String,
    /// What the other side said.
    pub said: Option<String>,
    /// Who has it on record.
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Why nothing goes to this address, when that is so. Phones are the same when their last ten digits are.
pub(crate) async fn stopped(db: &mut PgConnection, channel: &str, address: &str) -> Result<Option<String>> {
    let why: Option<(String,)> = sqlx::query_as(
        "SELECT why FROM messages.address_stop WHERE channel = $1 AND lifted_at IS NULL
           AND (lower(address) = lower($2) OR ($1 = 'sms' AND right(regexp_replace(address, '\\D', '', 'g'), 10) = right(regexp_replace($2, '\\D', '', 'g'), 10))) LIMIT 1",
    )
    .bind(channel)
    .bind(address)
    .fetch_optional(db)
    .await?;
    Ok(why.map(|w| match w.0.as_str() {
        "came_back" => "An earlier message to this address bounced.".into(),
        "complained" => "They marked an earlier message as spam.".into(),
        _ => "They texted STOP.".into(),
    }))
}

/// Addresses nothing is sent to any more, newest first.
#[utoipa::path(get, path = "/v1/message-stops", operation_id = "listAddressStops", tag = "Messages", responses((status = 200, body = Vec<AddressStop>)))]
pub async fn stops(State(app): State<App>, caller: Caller) -> Result<Json<Vec<AddressStop>>> {
    let clubs = caller.clubs("messages.send")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT s.id, s.channel, s.address, s.why, s.said, p.id AS person_id, p.first_name || ' ' || p.last_name AS person, s.created_at FROM messages.address_stop s
             LEFT JOIN LATERAL (SELECT p.* FROM people.person_contact c JOIN people.person p ON p.id = c.person_id WHERE lower(c.value) = lower(s.address) AND c.ended_at IS NULL AND p.status = 'active' AND people.at_clubs(p.id, $1) ORDER BY c.id LIMIT 1) p ON true
             WHERE s.lifted_at IS NULL AND ($1::uuid[] IS NULL OR p.id IS NOT NULL) ORDER BY s.id DESC LIMIT 200",
        )
        .bind(clubs)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LiftStop {
    /// Such as "The mailbox works again, Ada told us".
    pub how: String,
}

/// Write to an address again. Whoever texted STOP can only take that back themselves.
#[utoipa::path(post, path = "/v1/message-stops/{id}/lift", operation_id = "liftAddressStop", tag = "Messages", params(("id" = Uuid, Path)), request_body = LiftStop,
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn lift(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<LiftStop>) -> Result<Answer> {
    let clubs = caller.clubs("messages.send")?;
    let Json(body) = body?;
    if body.how.trim().is_empty() {
        return Err(Error::invalid("how", "Say how you know."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/message-stops/{id}/lift"));
    let tx = &mut change.tx;
    let had: Option<(String,)> =
        sqlx::query_as("SELECT why FROM messages.address_stop s WHERE id = $1 AND lifted_at IS NULL AND ($2::uuid[] IS NULL OR EXISTS (SELECT 1 FROM people.person_contact c WHERE lower(c.value) = lower(s.address) AND c.ended_at IS NULL AND people.at_clubs(c.person_id, $2))) FOR UPDATE").bind(id).bind(clubs).fetch_optional(&mut **tx).await?;
    if had.ok_or_else(|| Error::not_found("address"))?.0 == "asked" {
        return Err(Error::conflict("They texted STOP. Only a text with START from the same phone takes that back."));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE messages.address_stop SET lifted_at = now(), lifted_by = $2 WHERE id = $1").bind(id).bind(&actor).execute(&mut **tx).await?;
    audit(tx, &actor, "address.allowed", ("address_stop", id), None, None, Some(json!({ "how": body.how.trim() }))).await?;
    event(tx, &actor, "address.allowed", ("address_stop", id), 2, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// The most a program can send at once when it tells what came back.
pub const MAX_WORD: usize = 64 * 1024;

/// What came back about an address.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct MessageWord {
    /// `came_back` for good, `complained`, or a text that says `stop`, `start` or `help`.
    #[serde(rename = "type")]
    pub kind: String,
    pub address: String,
    /// The message it is about, by its id here or by the reference the sender gave.
    pub message_id: Option<Uuid>,
    pub reference: Option<String>,
    pub said: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MessageWordAnswer {
    /// A text to answer with, when there is one.
    pub reply: Option<String>,
}

/// Tell Harbor that a message came back, that somebody complained, or that they texted STOP, START or HELP. Signed
/// with the secret of this way out, the same as what Harbor sends to you.
#[utoipa::path(post, path = "/v1/message-adapters/{id}/word", operation_id = "tellAboutMessage", tag = "Messages",
    params(("id" = Uuid, Path), ("Harbor-Signature" = String, Header, description = "`t=` the time in seconds, then `,v1=` the HMAC with SHA-256 of the time, a dot and the body")),
    request_body = MessageWord, responses((status = 200, body = MessageWordAnswer), (status = 401, body = Problem), (status = 422, body = Problem)))]
pub async fn word(State(app): State<App>, Path(id): Path<Uuid>, headers: HeaderMap, body: Bytes) -> Result<Json<MessageWordAnswer>> {
    let way: Option<(String, Option<String>)> = sqlx::query_as("SELECT channel, settings->>'secret' FROM messages.adapter WHERE id = $1 AND kind = 'webhook'")
        .bind(id)
        .fetch_optional(&app.pool)
        .await?;
    let signature = headers.get("harbor-signature").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let refused = || Error::Told(Box::new(Problem { kind: "signature".into(), status: 401, detail: "The signature does not fit.".into(), field: None }));
    let Some((channel, Some(secret))) = way else { return Err(refused()) };
    if !signed_by(&secret, signature, &body, Utc::now().timestamp()) {
        return Err(refused());
    }
    let Json(word) = Json::<MessageWord>::from_bytes(&body).map_err(|e| Error::invalid("body", e.body_text()))?;
    if !["came_back", "complained", "stop", "start", "help"].contains(&word.kind.as_str()) {
        return Err(Error::invalid("type", "Use came_back, complained, stop, start or help."));
    }
    if word.reference.as_ref().is_some_and(|r| r.len() > 1_000) {
        return Err(Error::invalid("reference", "Use at most 1,000 letters."));
    }
    if word.address.trim().is_empty() || word.address.len() > 320 {
        return Err(Error::invalid("address", "Say which address it is about."));
    }
    let reply = heard(&app, &channel, &word).await?;
    Ok(Json(MessageWordAnswer { reply }))
}

/// Acts on what came back. The same word twice changes nothing more.
pub async fn heard(app: &App, channel: &str, word: &MessageWord) -> Result<Option<String>> {
    let (address, actor) = (word.address.trim(), json!({ "kind": "outside", "name": "The person who got the message" }));
    let mut tx = app.pool.begin().await?;
    if word.kind == "help" {
        return help(&mut tx, address).await;
    }
    if word.kind == "start" {
        let lifted: Vec<(Uuid,)> = sqlx::query_as(
            "UPDATE messages.address_stop SET lifted_at = now(), lifted_by = $2 WHERE channel = 'sms' AND why = 'asked' AND lifted_at IS NULL
               AND right(regexp_replace(address, '\\D', '', 'g'), 10) = right(regexp_replace($1, '\\D', '', 'g'), 10) RETURNING id",
        )
        .bind(address)
        .bind(&actor)
        .fetch_all(&mut *tx)
        .await?;
        for (id,) in &lifted {
            audit(&mut tx, &actor, "address.allowed", ("address_stop", *id), None, None, None).await?;
            event(&mut tx, &actor, "address.allowed", ("address_stop", *id), 2, json!({})).await?;
        }
        tx.commit().await?;
        app.publish().await;
        return Ok((!lifted.is_empty()).then(|| "You will get texts from us again. Text STOP to opt out.".into()));
    }
    let why = if word.kind == "stop" { "asked" } else { word.kind.as_str() };
    let said = word.said.as_deref().map(|s| s.chars().take(300).collect::<String>());
    let id = Uuid::now_v7();
    let fresh = sqlx::query("INSERT INTO messages.address_stop (id, channel, address, why, said) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(channel)
        .bind(address)
        .bind(why)
        .bind(&said)
        .execute(&mut *tx)
        .await?;
    if why == "came_back" {
        sqlx::query("UPDATE messages.message SET state = 'came_back', why = coalesce($4, 'It came back.') WHERE (id = $1 OR reference = $2) AND lower(address) = lower($3) AND state IN ('sending', 'sent', 'unsure')")
            .bind(word.message_id)
            .bind(&word.reference)
            .bind(address)
            .bind(&said)
            .execute(&mut *tx)
            .await?;
    }
    if fresh.rows_affected() > 0 {
        audit(&mut tx, &actor, "address.stopped", ("address_stop", id), None, None, Some(json!({ "why": why }))).await?;
        event(&mut tx, &actor, "address.stopped", ("address_stop", id), 1, json!({ "why": why })).await?;
    }
    tx.commit().await?;
    app.publish().await;
    Ok((why == "asked").then(|| "You will not get any more texts from us. Text START to get them again.".into()))
}

/// Answers HELP in the name of the club that wrote last.
async fn help(db: &mut PgConnection, address: &str) -> Result<Option<String>> {
    let last: Option<(Option<Uuid>,)> = sqlx::query_as(
        "SELECT club_id FROM messages.message WHERE channel = 'sms' AND right(regexp_replace(address, '\\D', '', 'g'), 10) = right(regexp_replace($1, '\\D', '', 'g'), 10) AND NOT test ORDER BY id DESC LIMIT 1",
    )
    .bind(address)
    .fetch_optional(&mut *db)
    .await?;
    let around = prepare::around(db, last.and_then(|l| l.0)).await?;
    let text = prepare::text_for(db, "sms_help", around.club.as_ref().map(|c| c.id), &[around.setup.language.as_str(), "en"]).await?;
    // HELP is always answered, also when nobody wrote down a phone or no club ever wrote.
    Ok(Some(text.and_then(|t| put(&t.0.sms, &around.common())).unwrap_or_else(|| {
        let who = around.club.as_ref().map(|c| format!("This is {}. ", tame(&c.name))).unwrap_or_default();
        format!("{who}Ask at the front desk for help. Reply STOP to opt out.")
    })))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewsStop {
    pub club: Option<String>,
    /// `email` or `sms`.
    pub channel: String,
    /// They get no more news.
    pub stopped: bool,
}

type StopRow = (Uuid, String, Option<String>);
async fn stop_link(db: &mut PgConnection, code: &str) -> Result<StopRow> {
    let row: Option<StopRow> =
        sqlx::query_as("SELECT s.person_id, s.channel, c.name FROM messages.stop_link s LEFT JOIN platform.club c ON c.id = s.club_id WHERE s.code_hash = $1")
            .bind(auth::hash(code))
            .fetch_optional(db)
            .await?;
    row.ok_or_else(|| Error::not_found("message"))
}

/// What a link under news stops. It works without signing in and changes nothing.
#[utoipa::path(get, path = "/v1/unsubscribe/{code}", operation_id = "readNewsStop", tag = "Messages", security(()), params(("code" = String, Path)), responses((status = 200, body = NewsStop), (status = 404, body = Problem)))]
pub async fn read_stop(State(app): State<App>, Path(code): Path<String>) -> Result<Json<NewsStop>> {
    let mut db = app.pool.acquire().await?;
    let (person, channel, club) = stop_link(&mut db, &code).await?;
    let stopped = !super::agreed(&mut db, person, &channel, "news").await?;
    Ok(Json(NewsStop { club, channel, stopped }))
}

/// Stop news. Mailboxes call this themselves when somebody presses their own button, so it asks for nothing else.
#[utoipa::path(post, path = "/v1/unsubscribe/{code}", operation_id = "stopNews", tag = "Messages", security(()), params(("code" = String, Path)), responses((status = 200, body = NewsStop), (status = 404, body = Problem)))]
pub async fn stop_news(State(app): State<App>, Path(code): Path<String>) -> Result<Json<NewsStop>> {
    let mut tx = app.pool.begin().await?;
    let (person, channel, club) = stop_link(&mut tx, &code).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut *tx).await?;
    if super::agreed(&mut tx, person, &channel, "news").await? {
        let (id, actor) = (Uuid::now_v7(), json!({ "kind": "person", "id": person, "name": "The link in a message" }));
        sqlx::query("INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor) VALUES ($1, $2, $3, 'news', false, 'Stopped it with the link in a message', $4)")
            .bind(id)
            .bind(person)
            .bind(&channel)
            .bind(&actor)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE messages.stop_link SET used_at = now() WHERE code_hash = $1").bind(auth::hash(&code)).execute(&mut *tx).await?;
        audit(&mut tx, &actor, "consent.refused", ("consent", id), Some(person), None, Some(json!({ "channel": channel, "purpose": "news", "agreed": false })))
            .await?;
        event(&mut tx, &actor, "person.consent_noted", ("person", person), 1, json!({ "consent_id": id })).await?;
    }
    tx.commit().await?;
    app.publish().await;
    Ok(Json(NewsStop { club, channel, stopped: true }))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SenderCheck {
    pub asked_at: DateTime<Utc>,
    /// Empty while it is being looked up.
    pub read_at: Option<DateTime<Utc>>,
    #[sqlx(json(nullable))]
    pub found: Option<Vec<SenderRecord>>,
}

/// What the domain of a sender said about SPF, DKIM and DMARC when it was last read.
#[utoipa::path(get, path = "/v1/message-adapters/{id}/check", operation_id = "readSenderCheck", tag = "Messages", params(("id" = Uuid, Path)),
    responses((status = 200, body = SenderCheck), (status = 404, body = Problem)))]
pub async fn read_check(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<SenderCheck>> {
    caller.need_any(&["messages.send"])?;
    let row: Option<SenderCheck> =
        sqlx::query_as("SELECT asked_at, read_at, found FROM messages.sender_check WHERE adapter_id = $1").bind(id).fetch_optional(&app.pool).await?;
    Ok(Json(row.ok_or_else(|| Error::not_found("check"))?))
}

/// The domain a way out sends from, and the name of its key.
pub async fn sender(db: &mut PgConnection, id: Uuid) -> Result<(String, Option<String>, bool)> {
    let row: Option<(Option<String>, Option<String>, String)> =
        sqlx::query_as("SELECT settings->>'from', settings->>'dkim', kind FROM messages.adapter WHERE id = $1").bind(id).fetch_optional(db).await?;
    let (from, dkim, kind) = row.ok_or_else(|| Error::not_found("way out"))?;
    let domain = from.as_deref().and_then(|f| f.rsplit_once('@')).map(|(_, d)| d.trim_end_matches('>').trim().to_ascii_lowercase());
    Ok((domain.filter(|d| d.contains('.')).ok_or_else(|| Error::conflict("This way out has no sender of its own to check."))?, dkim, kind == "ses"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SenderAsk {
    /// The name of the key that signs your mail, as your sender gave it to you. Empty keeps the one you gave before.
    pub key_name: Option<String>,
}

/// Look the records up again. The answer is there some seconds later. Only a person can do this.
#[utoipa::path(post, path = "/v1/message-adapters/{id}/check", operation_id = "checkSender", tag = "Messages", params(("id" = Uuid, Path)), request_body = SenderAsk,
    responses((status = 202, body = SenderCheck), (status = 409, body = Problem)))]
pub async fn check(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<SenderAsk>) -> Result<(StatusCode, Json<SenderCheck>)> {
    caller.need("settings.manage")?;
    caller.person()?;
    let Json(body) = body?;
    let mut db = app.pool.acquire().await?;
    if let Some(key) = body.key_name.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        if key.len() > 63 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
            return Err(Error::invalid("key_name", "Copy only the first part of the record, before ._domainkey."));
        }
        sqlx::query("UPDATE messages.adapter SET settings = settings || jsonb_build_object('dkim', $2::text) WHERE id = $1")
            .bind(id)
            .bind(key)
            .execute(&mut *db)
            .await?;
    }
    let (_, _, ses) = sender(&mut db, id).await?;
    if ses && app.team.is_some() {
        return Err(Error::conflict("Harbor sends this from its own address, so there are no records to set up."));
    }
    let row: SenderCheck = sqlx::query_as(
        "INSERT INTO messages.sender_check (adapter_id) VALUES ($1) ON CONFLICT (adapter_id) DO UPDATE SET asked_at = now(), read_at = NULL RETURNING asked_at, read_at, found",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    drop(db);
    app.start(Job::Sender(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(row)))
}

/// Looks the records of a domain up, from a place that can call out.
pub async fn look_up(domain: String, dkim: Option<String>, ses: bool) -> Vec<SenderRecord> {
    tokio::task::spawn_blocking(move || look(&domain, dkim.as_deref(), ses)).await.unwrap_or_default()
}

pub async fn save_check(app: &App, id: Uuid, found: &[SenderRecord]) -> Result<()> {
    sqlx::query("UPDATE messages.sender_check SET read_at = now(), found = $2 WHERE adapter_id = $1")
        .bind(id)
        .bind(sqlx::types::Json(found))
        .execute(&app.pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_language;

    #[test]
    fn a_language_is_a_code() {
        assert!(["en", "es", "pt-BR"].iter().all(|c| is_language(c)));
        assert!(["", "English", "EN", "en-us", "e1", "en-"].iter().all(|c| !is_language(c)));
    }
}
