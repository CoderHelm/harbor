//! What the routes of a member ask of the rest of Harbor, answered by the modules that hold it.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderName;
use axum::http::header::CACHE_CONTROL;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::Member;
use super::me::{acts_for, size};
use super::parts::*;
use super::{bills, changing, classes, papers, shelf};
use crate::access::{self, EntryCode};
use crate::app::App;
use crate::change::looked;
use crate::connected::door;
use crate::error::{Error, Problem, Result};

pub struct Mine;

/// Joining a plan and the provider's own page are left out, so asking for them answers that they are not there.
impl Parts for Mine {
    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        Box::pin(shelf::shown(db, club, on))
    }
    fn timetable<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, from: NaiveDate, to: NaiveDate) -> Later<'a, Vec<Class>> {
        Box::pin(classes::timetable(db, club, from, to))
    }
    fn bookings<'a>(&'a self, db: &'a mut PgConnection, people: &'a [Uuid], when: When, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<MemberBooking>> {
        Box::pin(classes::of(db, people, when, after, limit))
    }
    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(classes::club_of(db, class))
    }
    fn book<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Uuid, or_wait: bool) -> Later<'a, MemberBooking> {
        Box::pin(classes::book(tx, by, person, class, or_wait))
    }
    fn booking<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, MemberBooking> {
        Box::pin(classes::one(db, booking))
    }
    fn booking_of<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(classes::person_of(db, booking))
    }
    fn cancel_booking<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, booking: Uuid) -> Later<'a, MemberBooking> {
        Box::pin(classes::cancel(tx, by, booking))
    }

    fn options<'a>(&'a self, db: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, on: Option<NaiveDate>) -> Later<'a, ChangeOptions> {
        Box::pin(changing::options(db, by.person, membership, on))
    }
    fn preview_change<'a>(&'a self, db: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        Box::pin(changing::preview(db, by, membership, ask))
    }
    fn change<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, ask: &'a AgreedChange) -> Later<'a, ChangeEffect> {
        Box::pin(changing::make(tx, by, membership, ask))
    }

    fn papers<'a>(&'a self, db: &'a mut PgConnection, signer: Uuid, people: &'a [Uuid]) -> Later<'a, Vec<Paper>> {
        Box::pin(papers::open(db, signer, people))
    }
    fn sign_link<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Option<Uuid>) -> Later<'a, Page> {
        Box::pin(papers::link(tx, by, person, class))
    }
    fn sign_for_plan<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, plan: Uuid) -> Later<'a, Page> {
        Box::pin(papers::link_for_plan(tx, by, membership, plan))
    }

    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<Receipt>> {
        Box::pin(bills::receipts(db, payer, after, limit))
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Whose {
    /// A child under 18 the member may book for. Leave out for the member's own.
    person_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct MyEntryCode {
    /// Who it lets in.
    person_id: Uuid,
    #[serde(flatten)]
    code: EntryCode,
    /// Everybody whose code this member can show: the member first, then the children.
    people: Vec<Uuid>,
}

/// The code for a door of Harbor: the member's own, or that of a child of theirs. It is good for a short while, so the page asks again
/// before it ends. A child is let in by the same rules as with a code of their own.
#[utoipa::path(get, path = "/v1/me/entry-code", operation_id = "readMyEntryCode", tag = "Me", params(Whose),
    responses((status = 200, body = MyEntryCode), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn entry_code(State(app): State<App>, me: Member, Query(q): Query<Whose>) -> Result<([(HeaderName, &'static str); 1], Json<MyEntryCode>)> {
    me.asks("entry")?;
    let mut tx = app.pool.begin().await?;
    let mut people = Vec::new();
    for person in acts_for(&mut tx, &me, "book_for").await? {
        if person == me.id || door::takes_codes_for(&mut tx, person).await? {
            people.push(person);
        }
    }
    let person = q.person_id.unwrap_or(me.id);
    // Somebody who is not there and somebody whose code is not theirs to show read the same.
    if !people.contains(&person) {
        return Err(Error::not_found("person"));
    }
    if person != me.id {
        looked(&mut tx, &me.actor(), "entry_code.shown", ("person", person), person, json!({})).await?;
    }
    let code = access::code_of(&mut tx, person).await?;
    tx.commit().await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(MyEntryCode { person_id: person, code, people })))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberMessage {
    id: Uuid,
    channel: String,
    subject: String,
    /// Null when it held a link that signs or pays. That link is only in the message itself.
    body: Option<String>,
    sent_at: DateTime<Utc>,
    club: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Find {
    /// 1 to 100. Leave out for 25.
    limit: Option<i64>,
    /// The `next` of the page before.
    after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct MemberMessages {
    messages: Vec<MemberMessage>,
    /// Send it as `after` for more. Null at the end.
    next: Option<Uuid>,
}

/// What the club wrote to the member, newest first. What would have gone is here as well where Harbor may send nothing.
#[utoipa::path(get, path = "/v1/me/messages", operation_id = "listMyMessages", tag = "Me", params(Find), responses((status = 200, body = MemberMessages), (status = 401, body = Problem)))]
pub async fn messages(State(app): State<App>, me: Member, Query(q): Query<Find>) -> Result<Json<MemberMessages>> {
    me.asks("profile")?;
    let size = size(q.limit);
    let mut messages: Vec<MemberMessage> = sqlx::query_as(
        "SELECT m.id, m.channel, m.subject, CASE WHEN NOT m.has_link THEN regexp_replace(m.body, '(/[a-z]+)#\\S+', '\\1', 'g') END AS body, coalesce(m.sent_at, m.created_at) AS sent_at, c.name AS club
         FROM messages.message m LEFT JOIN platform.club c ON c.id = m.club_id
         WHERE m.person_id = $1 AND NOT m.test AND m.kind NOT IN ('sign_code', 'sign_in_code') AND m.state IN ('sent', 'would_send')
           AND ($2::uuid IS NULL OR m.id < (SELECT id FROM messages.message WHERE id = $2 AND person_id = $1)) ORDER BY m.id DESC LIMIT $3",
    )
    .bind(me.id)
    .bind(q.after)
    .bind(size as i64 + 1)
    .fetch_all(&app.pool)
    .await?;
    let next = (messages.len() > size).then(|| messages[size - 1].id);
    messages.truncate(size);
    Ok(Json(MemberMessages { messages, next }))
}
