//! Which messages a member wants, and in which language. Written to the same record as what they tell staff.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;

use super::door::Member;
use super::me::begun;
use crate::app::App;
use crate::change::{self, Answer, Begin};
use crate::error::{Error, Problem, Result};
use crate::messages::setup::{self, PersonLanguage};
use crate::messages::{NewConsent, note_consent};

/// One kind of message by one way.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MessageChoice {
    /// `email` or `sms`.
    channel: String,
    /// `service` for what is about the membership, or `news`.
    purpose: String,
    /// Whether these are sent. News and every text need a yes first.
    agreed: bool,
    /// False for email about the membership while it is on, because a member cannot turn it off.
    may_change: bool,
    /// Who said so last: `you` here, `link` in a message, or `club` for what staff wrote down. Null when nobody was asked.
    said: Option<String>,
    said_at: Option<DateTime<Utc>>,
    /// The email or phone it goes to. Null when the club has none.
    address: Option<String>,
    /// Why nothing goes to this address: `came_back`, `complained`, or `asked` for a text that said STOP. A choice does not undo it.
    stopped: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct MessageChoices {
    /// Texts are in it only where the club sends any.
    choices: Vec<MessageChoice>,
    /// Empty is the language of the club.
    language: Option<String>,
    /// The languages there are messages in.
    languages: Vec<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewMessageChoice {
    /// `email` or `sms`.
    channel: String,
    /// `service` or `news`.
    purpose: String,
    agreed: bool,
}

/// Only adults sign in, so a child's messages are never asked about here.
async fn all(db: &mut PgConnection, me: &Member) -> Result<MessageChoices> {
    let mut choices: Vec<MessageChoice> = sqlx::query_as(
        "SELECT k.channel, k.purpose, coalesce(c.agreed, k.purpose = 'service' AND k.channel = 'email') AS agreed,
           NOT (k.purpose = 'service' AND k.channel = 'email' AND coalesce(c.agreed, true)) AS may_change,
           CASE WHEN c.id IS NULL THEN NULL WHEN c.actor ->> 'kind' = 'member' THEN 'you' WHEN c.actor ->> 'kind' = 'person' THEN 'link' ELSE 'club' END AS said, c.created_at AS said_at,
           (SELECT value FROM people.person_contact WHERE person_id = $1 AND kind = CASE k.channel WHEN 'sms' THEN 'phone' ELSE 'email' END AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS address,
           NULL::text AS stopped
         FROM (VALUES (1, 'email', 'service'), (2, 'email', 'news'), (3, 'sms', 'service'), (4, 'sms', 'news')) k (place, channel, purpose)
         LEFT JOIN LATERAL (SELECT * FROM messages.consent WHERE person_id = $1 AND channel = k.channel AND purpose = k.purpose ORDER BY id DESC LIMIT 1) c ON true
         WHERE k.channel = 'email' OR EXISTS (SELECT 1 FROM messages.adapter WHERE channel = k.channel AND switched_on) ORDER BY k.place",
    )
    .bind(me.id)
    .fetch_all(&mut *db)
    .await?;
    for c in &mut choices {
        if let Some(address) = &c.address {
            c.stopped = setup::why_stopped(&mut *db, &c.channel, address).await?;
        }
    }
    let language: Option<Option<String>> =
        sqlx::query_scalar("SELECT language FROM messages.person_language WHERE person_id = $1").bind(me.id).fetch_optional(&mut *db).await?;
    // Every text ships in English. In another language there is what the club wrote.
    let languages =
        sqlx::query_scalar("SELECT 'en' UNION SELECT language FROM messages.text_version WHERE published_at IS NOT NULL AND text IS NOT NULL ORDER BY 1")
            .fetch_all(&mut *db)
            .await?;
    Ok(MessageChoices { choices, language: language.flatten(), languages })
}

/// Which messages the member gets, and what they can choose.
#[utoipa::path(get, path = "/v1/me/message-choices", operation_id = "readMyMessageChoices", tag = "Me", responses((status = 200, body = MessageChoices), (status = 401, body = Problem)))]
pub async fn read(State(app): State<App>, me: Member) -> Result<Json<MessageChoices>> {
    me.asks("profile")?;
    let mut db = app.pool.acquire().await?;
    Ok(Json(all(&mut db, &me).await?))
}

/// Turn one kind of message on or off. Email about the membership stays on, and an address that is stopped is not opened by this.
#[utoipa::path(put, path = "/v1/me/message-choices", operation_id = "changeMyMessageChoice", tag = "Me", request_body = NewMessageChoice,
    responses((status = 200, body = MessageChoices), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<NewMessageChoice>) -> Result<Answer> {
    me.asks("profile")?;
    let mut change = begun!(app, me, headers, &body, "PUT /v1/me/message-choices");
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(me.id).execute(&mut **tx).await?;
    let now = all(tx, &me).await?;
    let one = now.choices.iter().find(|c| c.channel == body.channel && c.purpose == body.purpose);
    let one = one.ok_or_else(|| Error::invalid("channel", "The club sends no messages of this kind."))?;
    if one.agreed == body.agreed {
        return change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await;
    }
    if !one.may_change {
        return Err(Error::invalid("agreed", "We always email you about your membership, payments and cancelled classes."));
    }
    if body.agreed {
        let no = match (&one.address, one.stopped.as_deref()) {
            (None, _) if body.channel == "sms" => Some("Add a phone number to your details first."),
            (None, _) => Some("The club has no email for you. To add one, please see the front desk."),
            (_, Some("asked")) => Some("You replied STOP to a text. Reply START to it to get texts again."),
            (_, Some(_)) => Some("Messages to this address do not arrive. To change it, please see the front desk."),
            _ => None,
        };
        if let Some(no) = no {
            return Err(Error::conflict(no));
        }
    }
    let said = NewConsent { channel: body.channel, purpose: body.purpose, agreed: body.agreed, how: "Chose it on the members' pages".into() };
    note_consent(tx, me.id, &said, &me.actor()).await?;
    let now = all(tx, &me).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

/// Choose the language the club writes to the member in. A message without a text in it comes in that of the club.
#[utoipa::path(put, path = "/v1/me/language", operation_id = "changeMyLanguage", tag = "Me", request_body = PersonLanguage,
    responses((status = 200, body = MessageChoices), (status = 422, body = Problem)))]
pub async fn language(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<PersonLanguage>) -> Result<Answer> {
    me.asks("profile")?;
    let mut change = begun!(app, me, headers, &body, "PUT /v1/me/language");
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(me.id).execute(&mut **tx).await?;
    let now = all(tx, &me).await?;
    if body.language == now.language {
        return change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await;
    }
    if body.language.as_ref().is_some_and(|l| !now.languages.contains(l)) {
        return Err(Error::invalid("language", "The club has no messages in this language."));
    }
    setup::set_language(tx, me.id, &body, &me.actor()).await?;
    let now = all(tx, &me).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}
