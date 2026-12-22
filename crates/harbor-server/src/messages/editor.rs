//! Every kind of message: on or off, what it says, and who changed the words. A published text is never edited.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as Db;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::kinds;
use super::prepare::{self, Live, Look};
use super::setup::language;
use super::text::{self, LINKS, Mail, MessageText, Values, Wrong};
use crate::access::need_for;
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begun, event};
use crate::error::{Error, Problem, Result};
use crate::events;

#[derive(Serialize, ToSchema)]
pub struct MessageKind {
    /// Such as `booking_made`.
    pub kind: String,
    pub group: String,
    pub name: String,
    /// When it goes, in words.
    pub when: String,
    /// What sets it off. Empty when a person or another message does.
    pub event: Option<String>,
    pub switched_on: bool,
    pub email: bool,
    pub sms: bool,
    /// Sent at night too.
    pub any_hour: bool,
    /// How far ahead a reminder goes, in `ahead_unit`.
    pub ahead: Option<i32>,
    /// `hours` or `days`.
    pub ahead_unit: Option<String>,
    /// Only to those who said yes to news.
    pub news: bool,
    pub to_staff: bool,
    /// Made here for an event of your own choice.
    pub own: bool,
    /// Why it cannot go yet, when that is so.
    pub missing: Option<String>,
    /// Somebody changed its words.
    pub changed: bool,
    pub draft: bool,
    pub sent_30_days: i64,
    pub failed_30_days: i64,
    pub version: i32,
}

fn shown(k: Live, counts: &HashMap<String, (i64, i64)>, changed: &HashSet<String>, drafts: &HashSet<String>) -> MessageKind {
    let ours = kinds::find(&k.key);
    let (sent, failed) = counts.get(&k.key).copied().unwrap_or_default();
    MessageKind {
        group: ours.map_or("Your own", |o| o.group).into(),
        when: ours.map_or("When it happens", |o| o.when).into(),
        event: Some(k.event).filter(|e| !e.is_empty()),
        switched_on: k.on,
        email: k.email,
        sms: k.sms,
        any_hour: k.any_hour,
        ahead: k.ahead,
        ahead_unit: k.ahead.map(|_| if k.key == "booking_reminder" { "hours" } else { "days" }.into()),
        news: k.news,
        to_staff: k.staff,
        own: ours.is_none(),
        missing: ours.and_then(kinds::Kind::missing).map(Into::into),
        changed: changed.contains(&k.key),
        draft: drafts.contains(&k.key),
        sent_30_days: sent,
        failed_30_days: failed,
        version: k.version,
        name: k.name,
        kind: k.key,
    }
}

/// With how many went from these clubs. None is every club.
async fn all(db: &mut PgConnection, clubs: Option<Vec<Uuid>>) -> Result<Vec<MessageKind>> {
    let counts: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT kind, count(*) FILTER (WHERE state = 'sent'), count(*) FILTER (WHERE state IN ('failed', 'unsure', 'came_back')) FROM messages.message WHERE created_at > now() - interval '30 days' AND NOT test AND ($1::uuid[] IS NULL OR club_id = ANY($1)) GROUP BY kind",
    )
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    let counts = counts.into_iter().map(|(k, s, f)| (k, (s, f))).collect();
    let texts: Vec<(String, bool)> = sqlx::query_as(
        "SELECT kind, true FROM messages.text_version WHERE published_at IS NULL UNION
         SELECT kind, false FROM (SELECT DISTINCT ON (kind, club_id, language) kind, text FROM messages.text_version WHERE published_at IS NOT NULL ORDER BY kind, club_id, language, number DESC) t WHERE text IS NOT NULL",
    )
    .fetch_all(&mut *db)
    .await?;
    let of = |draft: bool| texts.iter().filter(|t| t.1 == draft).map(|t| t.0.clone()).collect::<HashSet<_>>();
    let (drafts, changed) = (of(true), of(false));
    Ok(prepare::live(db).await?.into_iter().map(|k| shown(k, &counts, &changed, &drafts)).collect())
}

/// Every kind of message, on or off, and what is missing for it.
#[utoipa::path(get, path = "/v1/message-kinds", operation_id = "listMessageKinds", tag = "Messages", responses((status = 200, body = Vec<MessageKind>)))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<MessageKind>>> {
    let clubs = caller.clubs("messages.send")?;
    Ok(Json(all(&mut *app.pool.acquire().await?, clubs).await?))
}

async fn row(db: &mut PgConnection, key: &str) -> Result<MessageKind> {
    all(db, None).await?.into_iter().find(|k| k.kind == key).ok_or_else(|| Error::not_found("message"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct KindChoice {
    pub switched_on: bool,
    pub email: bool,
    pub sms: bool,
    pub any_hour: bool,
    pub ahead: Option<i32>,
    /// The version you read. 0 when nobody chose yet.
    pub version: i32,
}

/// Switch a kind of message on or off, and choose how it goes.
#[utoipa::path(put, path = "/v1/message-kinds/{kind}", operation_id = "changeMessageKind", tag = "Messages", params(("kind" = String, Path)), request_body = KindChoice,
    responses((status = 200, body = MessageKind), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(key): Path<String>, headers: HeaderMap, Json(body): Json<KindChoice>) -> Result<Answer> {
    caller.need("messages.send")?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("PUT /v1/message-kinds/{key}"));
    let tx = &mut change.tx;
    let before = row(tx, &key).await?;
    if body.switched_on
        && let Some(why) = &before.missing
    {
        return Err(Error::conflict(why.clone()));
    }
    if body.switched_on && !body.email && !body.sms {
        return Err(Error::invalid("email", "Choose email, text or both. To send neither, switch it off."));
    }
    if body.ahead.is_some_and(|n| before.ahead.is_none() || !(1..=120).contains(&n)) {
        return Err(Error::invalid("ahead", "Choose between 1 and 120."));
    }
    if body.sms {
        let (text, _) = prepare::text_for(tx, &key, None, &["en"]).await?.ok_or_else(|| Error::not_found("text"))?;
        if text.sms.trim().is_empty() {
            return Err(Error::invalid("sms", "This message has no words for a phone yet. Write them first."));
        }
    }
    let saved = sqlx::query(
        "INSERT INTO messages.kind_rule (kind, switched_on, email, sms, any_hour, ahead) SELECT $1, $2, $3, $4, $5, $6 WHERE $7 = 0 OR EXISTS (SELECT 1 FROM messages.kind_rule WHERE kind = $1)
         ON CONFLICT (kind) DO UPDATE SET switched_on = excluded.switched_on, email = excluded.email, sms = excluded.sms, any_hour = excluded.any_hour, ahead = excluded.ahead,
           version = messages.kind_rule.version + 1, updated_at = now() WHERE messages.kind_rule.version = $7",
    )
    .bind(&key)
    .bind(body.switched_on)
    .bind(body.email)
    .bind(body.sms)
    .bind(body.any_hour)
    .bind(body.ahead)
    .bind(body.version)
    .execute(&mut **tx)
    .await?;
    if saved.rows_affected() == 0 {
        return Err(Error::stale());
    }
    if !body.switched_on {
        no_longer(tx, &key).await?;
    }
    let (now, actor) = (row(tx, &key).await?, caller.actor());
    let subject = ("message_kind", Uuid::nil());
    audit(
        tx,
        &actor,
        match (before.switched_on, now.switched_on) {
            (false, true) => "message_kind.switched_on",
            (true, false) => "message_kind.switched_off",
            _ => "message_kind.set",
        },
        subject,
        None,
        Some(json!({ "kind": key, "switched_on": before.switched_on })),
        Some(serde_json::to_value(&now)?),
    )
    .await?;
    event(tx, &actor, "message_kind.changed", subject, now.version, json!({ "kind": key })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

/// What waits for a kind that is off does not go.
async fn no_longer(tx: &mut PgConnection, key: &str) -> Result<()> {
    sqlx::query("UPDATE messages.message SET state = 'not_sent', why = 'It was switched off before it was sent.', html = NULL, stop_code = NULL WHERE kind = $1 AND state IN ('waiting', 'kept') AND NOT test")
        .bind(key)
        .execute(tx)
        .await?;
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewMessageKind {
    pub name: String,
    /// What sets it off, from the list of events.
    pub event_type: String,
    /// Only for those who said yes, with a link that stops it.
    #[serde(default)]
    pub news: bool,
}

/// Add a message of your own for something that happens. It starts switched off, with a short text to change.
#[utoipa::path(post, path = "/v1/message-kinds", operation_id = "addMessageKind", tag = "Messages", request_body = NewMessageKind,
    responses((status = 201, body = MessageKind), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewMessageKind>) -> Result<Answer> {
    caller.need("messages.send")?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::invalid("name", "Give it a short name."));
    }
    if !events::MADE.contains(&body.event_type.as_str()) {
        return Err(Error::invalid("event_type", "Choose what sets it off from the list."));
    }
    let mut change = begun!(&app, &caller, &headers, &body, "POST /v1/message-kinds");
    let tx = &mut change.tx;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    let key = format!("own_{}", id.simple());
    sqlx::query("INSERT INTO messages.own_kind (kind, name, event_type, news) VALUES ($1, $2, $3, $4)")
        .bind(&key)
        .bind(name)
        .bind(&body.event_type)
        .bind(body.news)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO messages.kind_rule (kind, switched_on, email, sms, any_hour) VALUES ($1, false, true, false, false)")
        .bind(&key)
        .execute(&mut **tx)
        .await?;
    let first = MessageText {
        subject: name.into(),
        preview: String::new(),
        blocks: vec![text::Block::Text { text: "Hello {{first_name}},".into() }],
        sms: String::new(),
    };
    sqlx::query("INSERT INTO messages.text_version (id, kind, language, number, text, published_at, published_by) VALUES ($1, $2, 'en', 1, $3, now(), $4)")
        .bind(id)
        .bind(&key)
        .bind(Db(&first))
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let made = row(tx, &key).await?;
    audit(tx, &actor, "message_kind.added", ("message_kind", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "message_kind.added", ("message_kind", id), 1, json!({ "kind": key })).await?;
    change.finish(&app, Answer { status: StatusCode::CREATED, version: Some(1), body: serde_json::to_value(&made)? }).await
}

/// End a message of your own. What was sent stays in the log.
#[utoipa::path(post, path = "/v1/message-kinds/{kind}/end", operation_id = "endMessageKind", tag = "Messages", params(("kind" = String, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(key): Path<String>, headers: HeaderMap) -> Result<Answer> {
    caller.need("messages.send")?;
    let mut change = begun!(&app, &caller, &headers, &json!({}), &format!("POST /v1/message-kinds/{key}/end"));
    let tx = &mut change.tx;
    let done = sqlx::query("UPDATE messages.own_kind SET ended_at = now() WHERE kind = $1 AND ended_at IS NULL").bind(&key).execute(&mut **tx).await?;
    if done.rows_affected() == 0 {
        return Err(Error::not_found("message of your own"));
    }
    no_longer(tx, &key).await?;
    let (actor, subject) = (caller.actor(), ("message_kind", key.strip_prefix("own_").and_then(|k| Uuid::try_parse(k).ok()).unwrap_or_default()));
    audit(tx, &actor, "message_kind.ended", subject, None, None, None).await?;
    event(tx, &actor, "message_kind.ended", subject, 2, json!({ "kind": key })).await?;
    change.finish(&app, Answer { status: StatusCode::NO_CONTENT, version: None, body: Value::Null }).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TextOf {
    /// The text of one club. Empty is the text of every club that has none of its own.
    pub club_id: Option<Uuid>,
    /// Such as `en`.
    pub language: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct MessageWordHint {
    /// Written as `{{name}}`.
    pub name: String,
    pub label: String,
    pub example: String,
    /// The text must have it.
    pub needed: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MessageLinkHint {
    pub name: String,
    pub label: String,
    pub needed: bool,
    /// Harbor knows where it leads.
    pub known: bool,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct MessageDraft {
    #[schema(value_type = MessageText)]
    pub text: Db<MessageText>,
    pub version: i32,
    /// What keeps it from being published.
    #[sqlx(skip)]
    #[schema(value_type = Vec<Wrong>)]
    pub wrongs: Vec<Wrong>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct MessageTextVersion {
    pub number: i32,
    pub published_at: DateTime<Utc>,
    pub published_by: Option<String>,
    /// It went back to the text one step more general.
    pub back: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MessageKindText {
    pub kind: MessageKind,
    pub words: Vec<MessageWordHint>,
    pub links: Vec<MessageLinkHint>,
    /// What is sent now.
    pub text: MessageText,
    /// Whose text that is: `club`, `all` or `harbor`.
    pub from: String,
    pub draft: Option<MessageDraft>,
    /// Newest first.
    pub versions: Vec<MessageTextVersion>,
}

async fn draft_of(db: &mut PgConnection, k: &Live, club: Option<Uuid>, language: &str) -> Result<Option<MessageDraft>> {
    let draft: Option<MessageDraft> = sqlx::query_as(
        "SELECT text, version FROM messages.text_version WHERE kind = $1 AND club_id IS NOT DISTINCT FROM $2 AND language = $3 AND published_at IS NULL",
    )
    .bind(&k.key)
    .bind(club)
    .bind(language)
    .fetch_optional(db)
    .await?;
    Ok(draft.map(|mut d| {
        d.wrongs = text::wrongs(&d.text, k.about, k.needs);
        d
    }))
}

/// The words of one kind of message: what is sent now, the draft, what may be filled in, and every version before.
#[utoipa::path(get, path = "/v1/message-kinds/{kind}/text", operation_id = "readMessageText", tag = "Messages", params(("kind" = String, Path), TextOf),
    responses((status = 200, body = MessageKindText), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(key): Path<String>, Query(q): Query<TextOf>) -> Result<Json<MessageKindText>> {
    caller.need_any(&["messages.send"])?;
    if let Some(club) = q.club_id {
        caller.need_at("messages.send", club)?;
    }
    let mut db = app.pool.acquire().await?;
    let k = prepare::one(&mut db, &key).await?;
    let setup = prepare::setup(&mut db).await?;
    let asked = q.language.unwrap_or(setup.language);
    language("language", &asked)?;
    let (text, _) = prepare::text_for(&mut db, &key, q.club_id, &[asked.as_str(), "en"]).await?.ok_or_else(|| Error::not_found("text"))?;
    let own: Vec<(bool, bool)> = sqlx::query_as(
        "SELECT DISTINCT ON (club_id) club_id IS NOT NULL, text IS NOT NULL FROM messages.text_version WHERE kind = $1 AND language = $2 AND published_at IS NOT NULL AND (club_id IS NULL OR club_id = $3) ORDER BY club_id, number DESC",
    )
    .bind(&key)
    .bind(&asked)
    .bind(q.club_id)
    .fetch_all(&mut *db)
    .await?;
    let from = if own.contains(&(true, true)) {
        "club"
    } else if own.contains(&(false, true)) {
        "all"
    } else {
        "harbor"
    };
    let versions = sqlx::query_as(
        "SELECT number, published_at, published_by->>'name' AS published_by, text IS NULL AS back FROM messages.text_version
         WHERE kind = $1 AND club_id IS NOT DISTINCT FROM $2 AND language = $3 AND published_at IS NOT NULL ORDER BY number DESC LIMIT 50",
    )
    .bind(&key)
    .bind(q.club_id)
    .bind(&asked)
    .fetch_all(&mut *db)
    .await?;
    let draft = draft_of(&mut db, &k, q.club_id, &asked).await?;
    let ours: Vec<&str> =
        [("office", setup.address.is_some()), ("stop", setup.address.is_some()), ("sign", true)].iter().filter(|l| l.1).map(|l| l.0).collect();
    let words = kinds::words(k.about)
        .map(|w| MessageWordHint { name: w.name.into(), label: w.label.into(), example: w.example.into(), needed: k.needs.contains(&w.name) })
        .collect();
    let links = LINKS
        .iter()
        .filter(|(name, _)| match *name {
            "sign" => k.about == kinds::About::Paper,
            "stop" => key == "footer",
            "office" => k.staff,
            _ => !k.staff,
        })
        .map(|(name, label)| MessageLinkHint {
            name: (*name).into(),
            label: (*label).into(),
            needed: k.needs.iter().any(|n| n.strip_prefix("link:") == Some(*name)),
            known: ours.contains(name) || setup.links.contains_key(*name),
        })
        .collect();
    let kind = row(&mut db, &key).await?;
    Ok(Json(MessageKindText { kind, words, links, text, from: from.into(), draft, versions }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SaveMessageDraft {
    pub club_id: Option<Uuid>,
    pub language: String,
    pub text: MessageText,
    /// The version of the draft you read. 0 when there is none.
    pub version: i32,
}

/// Save a draft. It may be unfinished: it says what is still wrong, and nobody is sent it.
#[utoipa::path(put, path = "/v1/message-kinds/{kind}/draft", operation_id = "saveMessageDraft", tag = "Messages", params(("kind" = String, Path)), request_body = SaveMessageDraft,
    responses((status = 200, body = MessageDraft), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_draft(
    State(app): State<App>,
    caller: Caller,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SaveMessageDraft>,
) -> Result<Answer> {
    need_for(&caller, "messages.send", body.club_id)?;
    language("language", &body.language)?;
    if !text::fits(&body.text) {
        return Err(Error::invalid("blocks", "This is too long for one message."));
    }
    let mut change = begun!(&app, &caller, &headers, &body, &format!("PUT /v1/message-kinds/{key}/draft"));
    let tx = &mut change.tx;
    let k = prepare::one(tx, &key).await?;
    let number = turn(tx, &key).await?;
    let saved = if body.version == 0 {
        sqlx::query("INSERT INTO messages.text_version (id, kind, club_id, language, number, text) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING")
            .bind(Uuid::now_v7())
            .bind(&key)
            .bind(body.club_id)
            .bind(&body.language)
            .bind(number)
            .bind(Db(&body.text))
            .execute(&mut **tx)
            .await?
    } else {
        sqlx::query("UPDATE messages.text_version SET text = $4, version = version + 1 WHERE kind = $1 AND club_id IS NOT DISTINCT FROM $2 AND language = $3 AND published_at IS NULL AND version = $5")
            .bind(&key)
            .bind(body.club_id)
            .bind(&body.language)
            .bind(Db(&body.text))
            .bind(body.version)
            .execute(&mut **tx)
            .await?
    };
    if saved.rows_affected() == 0 {
        return Err(Error::stale());
    }
    let draft = draft_of(tx, &k, body.club_id, &body.language).await?.ok_or_else(Error::stale)?;
    change.finish(&app, Answer::new(StatusCode::OK, draft.version, &draft)?).await
}

/// The next number for a text. One change of a kind's words goes after the other.
async fn turn(tx: &mut PgConnection, key: &str) -> Result<i32> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("message text {key}"))).execute(&mut *tx).await?;
    Ok(sqlx::query_scalar("SELECT coalesce(max(number), 0) + 1 FROM messages.text_version WHERE kind = $1").bind(key).fetch_one(tx).await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PublishMessageText {
    pub club_id: Option<Uuid>,
    pub language: String,
    /// The version of the draft you read.
    pub version: i32,
}

/// Send the draft from now on. It is refused while a word is unknown or something it must say is missing.
#[utoipa::path(post, path = "/v1/message-kinds/{kind}/publish", operation_id = "publishMessageText", tag = "Messages", params(("kind" = String, Path)), request_body = PublishMessageText,
    responses((status = 200, body = MessageTextVersion), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn publish(
    State(app): State<App>,
    caller: Caller,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(body): Json<PublishMessageText>,
) -> Result<Answer> {
    need_for(&caller, "messages.send", body.club_id)?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("POST /v1/message-kinds/{key}/publish"));
    let tx = &mut change.tx;
    let k = prepare::one(tx, &key).await?;
    turn(tx, &key).await?;
    let draft = draft_of(tx, &k, body.club_id, &body.language).await?.filter(|d| d.version == body.version).ok_or_else(Error::stale)?;
    if let Some(w) = draft.wrongs.first() {
        return Err(Error::invalid(&w.field, w.says.clone()));
    }
    if k.sms && draft.text.sms.trim().is_empty() {
        return Err(Error::invalid("sms", "This message goes as a text too. Write one, or switch texts off for it."));
    }
    let actor = caller.actor();
    let made: MessageTextVersion = sqlx::query_as(
        "UPDATE messages.text_version SET published_at = now(), published_by = $4, version = version + 1 WHERE kind = $1 AND club_id IS NOT DISTINCT FROM $2 AND language = $3 AND published_at IS NULL
         RETURNING number, published_at, published_by->>'name' AS published_by, false AS back",
    )
    .bind(&key)
    .bind(body.club_id)
    .bind(&body.language)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await?;
    published(app, change, &actor, &key, body.club_id, &body.language, &made).await
}

async fn published(
    app: App,
    mut change: crate::change::Change,
    actor: &Value,
    key: &str,
    club: Option<Uuid>,
    language: &str,
    made: &MessageTextVersion,
) -> Result<Answer> {
    let (tx, subject) = (&mut change.tx, ("message_text", Uuid::nil()));
    audit(
        tx,
        actor,
        "message_text.published",
        subject,
        None,
        None,
        Some(json!({ "kind": key, "club_id": club, "language": language, "number": made.number, "back": made.back })),
    )
    .await?;
    event(tx, actor, "message_text.published", subject, made.number, json!({ "kind": key, "club_id": club, "language": language })).await?;
    let answer = Answer::new(StatusCode::OK, made.number, made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MessageTextBack {
    pub club_id: Option<Uuid>,
    pub language: String,
    /// The version to use again. Empty goes back to the text one step more general: from a club's own to the one for
    /// every club, and from there to the one that comes with Harbor.
    pub number: Option<i32>,
}

/// Go back to an earlier text. It becomes a new version, so nothing in the history is lost.
#[utoipa::path(post, path = "/v1/message-kinds/{kind}/back", operation_id = "bringBackMessageText", tag = "Messages", params(("kind" = String, Path)), request_body = MessageTextBack,
    responses((status = 200, body = MessageTextVersion), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn back(State(app): State<App>, caller: Caller, Path(key): Path<String>, headers: HeaderMap, Json(body): Json<MessageTextBack>) -> Result<Answer> {
    need_for(&caller, "messages.send", body.club_id)?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("POST /v1/message-kinds/{key}/back"));
    let tx = &mut change.tx;
    let k = prepare::one(tx, &key).await?;
    let number = turn(tx, &key).await?;
    let text: Option<Db<MessageText>> = match body.number {
        None if kinds::find(&key).is_none() && body.club_id.is_none() => {
            return Err(Error::conflict("This message is your own, so there is no text behind it."));
        }
        None => None,
        Some(n) => {
            let old: Option<(Option<Db<MessageText>>,)> = sqlx::query_as(
                "SELECT text FROM messages.text_version WHERE kind = $1 AND club_id IS NOT DISTINCT FROM $2 AND language = $3 AND number = $4 AND published_at IS NOT NULL",
            )
            .bind(&key)
            .bind(body.club_id)
            .bind(&body.language)
            .bind(n)
            .fetch_optional(&mut **tx)
            .await?;
            old.ok_or_else(|| Error::not_found("version"))?.0
        }
    };
    // What a message must say may have grown since that version was written.
    if let Some(w) = text.as_ref().and_then(|t| text::wrongs(t, k.about, k.needs).into_iter().next()) {
        return Err(Error::invalid(&w.field, w.says));
    }
    let actor = caller.actor();
    let made: MessageTextVersion = sqlx::query_as(
        "INSERT INTO messages.text_version (id, kind, club_id, language, number, text, published_at, published_by) VALUES ($1, $2, $3, $4, $5, $6, now(), $7)
         RETURNING number, published_at, published_by->>'name' AS published_by, text IS NULL AS back",
    )
    .bind(Uuid::now_v7())
    .bind(&key)
    .bind(body.club_id)
    .bind(&body.language)
    .bind(number)
    .bind(&text)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await?;
    published(app, change, &actor, &key, body.club_id, &body.language, &made).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PreviewAsk {
    pub club_id: Option<Uuid>,
    pub language: String,
    /// The words as they stand on the screen. Empty shows what is sent now.
    pub text: Option<MessageText>,
    /// As a mailbox shows it at night.
    #[serde(default)]
    pub dark: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MessagePreview {
    #[schema(value_type = Mail)]
    pub mail: Option<Mail>,
    pub sms: String,
    /// In how many parts a text message is sent and paid.
    pub sms_parts: usize,
    #[schema(value_type = Vec<Wrong>)]
    pub wrongs: Vec<Wrong>,
}

/// With the examples filled in. No member is looked up for it.
async fn preview_of(db: &mut PgConnection, key: &str, ask: &PreviewAsk) -> Result<MessagePreview> {
    language("language", &ask.language)?;
    let k = prepare::one(db, key).await?;
    let text = match &ask.text {
        Some(t) => t.clone(),
        None => prepare::text_for(db, key, ask.club_id, &[ask.language.as_str(), "en"]).await?.ok_or_else(|| Error::not_found("text"))?.0,
    };
    if !text::fits(&text) {
        return Err(Error::invalid("blocks", "This is too long for one message."));
    }
    let around = prepare::around(db, ask.club_id).await?;
    let mut values: Values = kinds::words(k.about).map(|w| (w.name, w.example.to_string())).collect();
    values.extend(around.common());
    values.insert("link_sign", "https://example.com/sign".into());
    // A page nobody set yet still shows its button here, so the text can be judged.
    let mut links: HashMap<String, String> = LINKS.iter().map(|l| (l.0.to_string(), "https://example.com".to_string())).collect();
    links.extend(around.links.clone());
    let news = k.news || key == "footer";
    let look = Look { text: &text, about: k.about, needs: &[], values: &values, links: &links, language: &ask.language, news, dark: Some(ask.dark) };
    let mail = around.mail(db, look).await?.ok();
    let sms = text::put(&text.sms, &values).unwrap_or_default();
    Ok(MessagePreview { mail, sms_parts: text::segments(&sms), sms, wrongs: text::wrongs(&text, k.about, k.needs) })
}

/// See a message with examples filled in, as it stands on your screen. Nothing is saved or sent.
#[utoipa::path(post, path = "/v1/message-kinds/{kind}/preview", operation_id = "previewMessage", tag = "Messages", params(("kind" = String, Path)), request_body = PreviewAsk,
    responses((status = 200, body = MessagePreview), (status = 404, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Path(key): Path<String>, Json(body): Json<PreviewAsk>) -> Result<Json<MessagePreview>> {
    caller.need_any(&["messages.send"])?;
    if let Some(club) = body.club_id {
        caller.need_at("messages.send", club)?;
    }
    Ok(Json(preview_of(&mut *app.pool.acquire().await?, &key, &body).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TestSent {
    /// Where it went: the address you sign in with.
    pub address: String,
}

/// Send it to yourself, with examples filled in. It goes only to the address you sign in with.
#[utoipa::path(post, path = "/v1/message-kinds/{kind}/test", operation_id = "sendTestMessage", tag = "Messages", params(("kind" = String, Path)), request_body = PreviewAsk,
    responses((status = 201, body = TestSent), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn test(State(app): State<App>, caller: Caller, Path(key): Path<String>, headers: HeaderMap, Json(body): Json<PreviewAsk>) -> Result<Answer> {
    caller.need_any(&["messages.send"])?;
    if let Some(club) = body.club_id {
        caller.need_at("messages.send", club)?;
    }
    let Caller::Staff { email, .. } = &caller else {
        return Err(Error::forbidden("Only a person who signed in can do this. It goes to their own address."));
    };
    app.may_send()?;
    let mut change = begun!(&app, &caller, &headers, &body, &format!("POST /v1/message-kinds/{key}/test"));
    let tx = &mut change.tx;
    let made = preview_of(tx, &key, &body).await?;
    let mail = made.mail.ok_or_else(|| Error::conflict("There is nothing to send yet. Write a subject and a text."))?;
    let way = prepare::way(tx, "email", false).await?.ok_or_else(|| Error::conflict("No way to send email is switched on. Add one under Ways to send."))?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO messages.message (id, kind, club_id, adapter_id, channel, address, subject, preview, body, html, test, state, due_at) VALUES ($1, $2, $3, $4, 'email', $5, $6, $7, $8, $9, true, 'waiting', now())")
        .bind(id)
        .bind(&key)
        .bind(body.club_id)
        .bind(way)
        .bind(email)
        .bind(format!("Test: {}", mail.subject))
        .bind(mail.preview)
        .bind(mail.text)
        .bind(mail.html)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "message.tested", ("message", id), None, None, Some(json!({ "kind": key }))).await?;
    event(tx, &actor, "message.tested", ("message", id), 1, json!({ "kind": key })).await?;
    let answer =
        change.finish(&app, Answer { status: StatusCode::CREATED, version: None, body: serde_json::to_value(TestSent { address: email.clone() })? }).await?;
    app.start(Job::Send).await?;
    Ok(answer)
}
