//! What the routes of a member ask of the rest of Harbor, answered by the modules that hold it.

use axum::Json;
use axum::extract::{Query, State};
use axum::response::Response;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{bills, classes, papers, size, unkept};
use crate::access;
use crate::app::App;
use crate::developer::changing;
use crate::developer::door::Member;
use crate::developer::parts::*;
use crate::error::Result;

pub struct Mine;

/// Joining a plan is left out, so asking for it answers that it is not there.
impl Parts for Mine {
    fn bookings<'a>(&'a self, db: &'a mut PgConnection, people: &'a [Uuid], when: When, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<MemberBooking>> {
        Box::pin(classes::of(db, people, when, after, limit))
    }
    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(classes::club_of(db, class))
    }
    fn book<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Uuid, or_wait: bool) -> Later<'a, MemberBooking> {
        Box::pin(classes::book(tx, by, person, class, or_wait))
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
    fn sign_link<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid) -> Later<'a, Page> {
        Box::pin(papers::link(tx, by, person))
    }
    fn sign_for_plan<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, plan: Uuid) -> Later<'a, Page> {
        Box::pin(papers::link_for_plan(tx, by, membership, plan))
    }

    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<Receipt>> {
        Box::pin(bills::receipts(db, payer, after, limit))
    }
}

/// The member's own code for the door. It is good for a short while, so the page asks again before it ends.
pub async fn entry_code(State(app): State<App>, me: Member) -> Result<Response> {
    me.asks("profile")?;
    Ok(unkept(access::code_of(&mut *app.pool.acquire().await?, me.id).await?))
}

#[derive(Serialize, FromRow)]
pub struct Message {
    id: Uuid,
    channel: String,
    subject: String,
    /// Null when it held a link that signs or pays. That link is only in the message itself.
    body: Option<String>,
    sent_at: DateTime<Utc>,
    club: Option<String>,
}

#[derive(Deserialize)]
pub struct Find {
    limit: Option<i64>,
    after: Option<Uuid>,
}

#[derive(Serialize)]
pub struct Messages {
    messages: Vec<Message>,
    /// Send it as `after` for more. Null at the end.
    next: Option<Uuid>,
}

/// What the club wrote to the member, newest first. Nothing leaves the demo, so what would have gone is here as well.
pub async fn messages(State(app): State<App>, me: Member, Query(q): Query<Find>) -> Result<Json<Messages>> {
    me.asks("profile")?;
    let size = size(q.limit);
    let mut messages: Vec<Message> = sqlx::query_as(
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
    Ok(Json(Messages { messages, next }))
}
