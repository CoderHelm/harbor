//! What a member asks for themselves while the club's current system decides. They hear Harbor's words. What the other
//! system answered is for staff.

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::command::{self, Command};
use super::{About, Way, classes, way};
use crate::app::App;
use crate::change::{Answer, Change};
use crate::developer::door::Member;
use crate::developer::me::may;
use crate::developer::parts::{Asker, MemberBooking, Shared};
use crate::error::{Error, Problem, Result};
use crate::schedule::bookings::{self, CancelBooking, NewBooking};
use crate::schedule::full;
use crate::schedule::sessions;

const ASK_THE_CLUB: &str = "This cannot be done online. Please ask the club.";
const CHECKING: &str = "We are checking whether this went through. Please do not do it again yet.";
/// Where the request is in an answer that is kept for a repeat.
const ASKED: &str = "my_request";

/// Something a member asked for that has no result yet, or how it ended.
#[derive(Debug, Serialize, ToSchema)]
pub struct MyRequest {
    pub id: Uuid,
    /// Where to ask for the result.
    #[schema(example = "/v1/me/requests/0190a000-0000-7000-8000-000000000000")]
    pub url: String,
    /// `book` or `cancel_booking`.
    pub what: String,
    /// `checking`, then `done` or `refused`.
    pub state: String,
    /// Who it is for.
    pub person_id: Option<Uuid>,
    pub asked_at: DateTime<Utc>,
    /// What to tell the member, in words.
    pub detail: String,
    /// The booking, once it is done and can be shown.
    pub booking: Option<MemberBooking>,
}

/// Staff read what the current system said. A member reads this.
fn in_our_words(reason: &str) -> &'static str {
    match reason {
        "class_full" => "This class is full.",
        "already_booked" => "This is booked already.",
        "booking_not_open" => "Booking for this class has not opened yet.",
        "booking_closed" => "Booking for this class has closed.",
        "plan_needed" => "This needs a membership or a pack that covers it.",
        "limit_reached" => "Your membership has no more bookings left for this time.",
        "overlaps" => "There is already a booking at that time.",
        "already_cancelled" => "This booking was already cancelled.",
        "too_late" => "It is too late to change this online. Please ask the club.",
        "not_reachable" => "This was not done. Please try again.",
        "still_checking" => CHECKING,
        _ => ASK_THE_CLUB,
    }
}

fn refused(reason: &str) -> Error {
    match reason {
        "class_full" => full(in_our_words(reason)),
        // Never 401 or 403, which would end the member's sign-in in their app.
        "not_reachable" => Error::because(503, reason, in_our_words(reason)),
        "already_booked" | "booking_not_open" | "booking_closed" | "plan_needed" | "limit_reached" | "overlaps" | "already_cancelled" | "too_late"
        | "still_checking" => Error::because(409, reason, in_our_words(reason)),
        _ => Error::conflict(ASK_THE_CLUB),
    }
}

/// Our words for a refusal before anything was sent.
fn told(e: Error) -> Error {
    match e {
        Error::Told(no) if no.status != 404 => refused(&no.kind),
        other => other,
    }
}

/// Where a booking goes. Nothing when Harbor decides, or when it only follows and refuses it itself.
async fn there(tx: &mut PgConnection, s: &sessions::Session, person: Uuid) -> Result<Option<Box<super::Link>>> {
    match way(tx, About { club: s.club_id, area: "classes", person: Some(person), activity: Some(s.activity_id) }).await {
        Ok(Way::There(link)) => Ok(Some(link)),
        Ok(Way::Here) | Err(Error::Told(_)) => Ok(None),
        Err(broken) => Err(broken),
    }
}

/// The open request for the same thing may be somebody else's. Then it is not for this member to follow.
fn own(made: Command, me: Uuid) -> Result<Command> {
    if made.member_id == Some(me) { Ok(made) } else { Err(refused("still_checking")) }
}

/// Asks for a place there, when the current system decides about this class.
pub async fn book(tx: &mut PgConnection, by: &Asker<'_>, person: Uuid, class: Uuid, or_wait: bool) -> Result<Option<Command>> {
    let Some(s) = found(sessions::one(tx, class).await)? else { return Ok(None) };
    let Some(link) = there(tx, &s, person).await? else { return Ok(None) };
    if s.state != "published" || s.starts_at <= Utc::now() {
        return Err(refused("booking_closed"));
    }
    let ask = NewBooking { session_id: class, person_id: person, booked_by_id: Some(by.person), spot_id: None, or_wait, reason: None };
    own(classes::book(tx, &link, &s, &ask, by.actor, Some(by.person)).await.map_err(told)?, by.person).map(Some)
}

/// Asks for a booking to be cancelled there, when the current system decides about its class.
pub async fn cancel(tx: &mut PgConnection, by: &Asker<'_>, booking: Uuid) -> Result<Option<Command>> {
    let Some(b) = found(bookings::place(tx, booking).await)? else { return Ok(None) };
    let s = sessions::one(tx, b.session_id).await?;
    let Some(link) = there(tx, &s, b.person_id).await? else { return Ok(None) };
    if b.state == "cancelled" {
        return Err(refused("already_cancelled"));
    }
    if b.enrolment_id.is_some() || s.starts_at <= Utc::now() || !["booked", "waiting"].contains(&b.state.as_str()) {
        return Err(refused("too_late"));
    }
    own(classes::cancel(tx, &link, &s, &b, &CancelBooking { waive: None }, by.actor, Some(by.person)).await.map_err(told)?, by.person).map(Some)
}

fn found<T>(read: Result<T>) -> Result<Option<T>> {
    match read {
        Ok(row) => Ok(Some(row)),
        Err(Error::Told(no)) if no.status == 404 => Ok(None),
        Err(e) => Err(e),
    }
}

/// Saves the change with its request, sends it, and answers with what came of it.
pub async fn finish(app: &App, parts: &Shared, change: Change, asked: Command) -> Result<Answer> {
    app.wake(Utc::now() + TimeDelta::seconds(15)).await?;
    change.finish(app, Answer::unversioned(StatusCode::ACCEPTED, &json!({ ASKED: asked.id }))?).await?;
    now(app, parts, asked.id).await
}

/// The kept answer to a repeat, or how its request stands now.
pub async fn again(app: &App, parts: &Shared, kept: Answer) -> Result<Answer> {
    match kept.body.get(ASKED).and_then(Value::as_str).and_then(|id| id.parse().ok()) {
        Some(id) if kept.status == StatusCode::ACCEPTED => now(app, parts, id).await,
        _ => Ok(kept),
    }
}

/// By now it is saved and may have been sent, so no failure here says that nothing was done.
async fn now(app: &App, parts: &Shared, id: Uuid) -> Result<Answer> {
    stands(app, parts, id).await.unwrap_or_else(|e| {
        tracing::error!(error = %e, request = %id, "a member could not be told how a request stands");
        Err(Error::because(503, "still_checking", CHECKING))
    })
}

async fn stands(app: &App, parts: &Shared, id: Uuid) -> Result<Result<Answer>> {
    let ended = command::settled(app, id).await?;
    if ended.state == "refused" {
        return Ok(Err(refused(ended.reason.as_deref().unwrap_or_default())));
    }
    let request = seen(&mut *app.pool.acquire().await?, parts, &ended).await?;
    Ok(Ok(match request.booking {
        Some(booking) => Answer::unversioned(if ended.kind == "book" { StatusCode::CREATED } else { StatusCode::OK }, &booking)?,
        _ => Answer::unversioned(StatusCode::ACCEPTED, &request)?,
    }))
}

async fn seen(db: &mut PgConnection, parts: &Shared, c: &Command) -> Result<MyRequest> {
    let state = if c.is_open() { "checking" } else { c.state.as_str() };
    let booking = match (state == "done" && !c.behind, super::reply::booking(&mut *db, c).await?) {
        (true, Some(id)) => Some(parts.booking(db, id).await?),
        _ => None,
    };
    let detail = match (state, &booking) {
        ("refused", _) => in_our_words(c.reason.as_deref().unwrap_or_default()),
        ("done", Some(_)) => "It is done.",
        ("done", None) => "It is done, and shows here in a little while.",
        _ if matches!(c.state.as_str(), "held" | "saved") => "Waiting to be processed. You do not need to do anything.",
        _ => CHECKING,
    };
    Ok(MyRequest {
        id: c.id,
        url: format!("/v1/me/requests/{}", c.id),
        what: c.kind.clone(),
        state: state.into(),
        person_id: c.person_id,
        asked_at: c.asked_at,
        detail: detail.into(),
        booking,
    })
}

/// What came of something the member asked for. Only their own requests are here.
#[utoipa::path(get, path = "/v1/me/requests/{id}", operation_id = "readMyRequest", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = MyRequest), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn one(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Path(id): Path<Uuid>) -> Result<Response> {
    me.asks("bookings")?;
    let none = || Error::not_found("request");
    let mut db = app.pool.acquire().await?;
    let command = command::read(&mut db, id).await?;
    if command.member_id != Some(me.id) || !["book", "cancel_booking"].contains(&command.kind.as_str()) {
        return Err(none());
    }
    me.site.shows(command.club_id).map_err(|_| none())?;
    // A right to act for a child may have ended since.
    may(&mut db, &me, command.person_id.ok_or_else(none)?, "book_for").await.map_err(|_| none())?;
    let request = seen(&mut db, &parts, &command).await?;
    if !command.is_open() {
        command::seen(&mut db, id).await?;
    }
    Ok(([(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))], Json(request)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_there_never_ends_a_sign_in_and_never_shows_its_words() {
        for reason in ["not_reachable", "class_full", "blocked", "owes", "unsigned", "refused_there", "not_possible_there", "moved", "", "still_checking"] {
            let Error::Told(no) = refused(reason) else { panic!("{reason}") };
            assert!([409, 503].contains(&no.status), "{reason}: {}", no.status);
        }
        let theirs = Error::because(403, "blocked", "Account 4411 is in collections.");
        let Error::Told(no) = told(theirs) else { panic!() };
        assert_eq!((no.status, no.detail.as_str()), (409, ASK_THE_CLUB));
    }
}
