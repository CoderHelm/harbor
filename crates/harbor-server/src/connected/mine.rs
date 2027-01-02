//! What a member asks for themselves while the club's current system decides. They hear Harbor's words. What the other
//! system answered is for staff.

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use harbor_core::acting::Kind;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::command::{self, Command};
use super::{About, Way, classes, members, way};
use crate::app::App;
use crate::change::{Answer, Change};
use crate::developer::changing::{ORDINARY, agreed};
use crate::developer::door::Member;
use crate::developer::me::{acts_for, may};
use crate::developer::parts::{AgreedChange, Asker, CancelOption, ChangeAsk, ChangeEffect, ChangeOptions, FreezeOption, MemberBooking, Shared};
use crate::error::{Error, Problem, Result};
use crate::memberships::changes::{NewChange, Wanted};
use crate::memberships::store::{self, Row};
use crate::schedule::bookings::{self, CancelBooking, NewBooking};
use crate::schedule::full;
use crate::schedule::sessions;

const ASK_THE_CLUB: &str = "This cannot be done online. Please ask the club.";
const MAY_COST: &str = "The club may charge a fee for this. Ask the club what it costs before you go on.";
const CHECKING: &str = "We are checking whether this went through. Please do not do it again yet.";
/// Where the request is in an answer that is kept for a repeat.
const ASKED: &str = "my_request";

/// Something a member asked for that has no result yet, or how it ended.
#[derive(Serialize, ToSchema)]
pub struct MyRequest {
    pub id: Uuid,
    /// Where to ask for the result.
    #[schema(example = "/v1/me/requests/0190a000-0000-7000-8000-000000000000")]
    pub url: String,
    /// `book`, `cancel_booking`, `freeze` or `cancel_membership`.
    pub what: String,
    /// `checking`, then `done` or `refused`.
    pub state: String,
    /// Who it is for.
    pub person_id: Option<Uuid>,
    /// The class of a booking or of its cancellation.
    pub class_id: Option<Uuid>,
    /// The class or the plan, as the member knows it.
    #[schema(example = "Morning Flow")]
    pub name: Option<String>,
    /// When that class starts, and the clock of its club.
    pub starts_at: Option<DateTime<Utc>>,
    #[schema(example = "America/New_York")]
    pub time_zone: Option<String>,
    /// The booking or the membership it is about. A new booking has this id once it is done.
    pub result_id: Uuid,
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
        super::ends::NO_RIGHT => "Your membership has not ended yet. The club has your request and has to finish it.",
        "still_checking" => CHECKING,
        _ => ASK_THE_CLUB,
    }
}

pub(super) fn refused(reason: &str) -> Error {
    match reason {
        "class_full" => full(in_our_words(reason)),
        // Never 401 or 403, which would end the member's sign-in in their app.
        "not_reachable" => Error::because(503, reason, in_our_words(reason)),
        "already_booked"
        | "booking_not_open"
        | "booking_closed"
        | "plan_needed"
        | "limit_reached"
        | "overlaps"
        | "already_cancelled"
        | "too_late"
        | "still_checking"
        | super::ends::NO_RIGHT => Error::because(409, reason, in_our_words(reason)),
        _ => Error::conflict(ASK_THE_CLUB),
    }
}

/// Our words for a refusal before anything was sent.
fn told(e: Error) -> Error {
    match e {
        // Harbor's own words, with the day and the time.
        Error::Told(no) if no.kind == "booking_not_open" => Error::Told(no),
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

/// Whether Harbor sells memberships at this club, and takes money from this member. It never sells or collects for
/// another system.
pub async fn sold_here(db: &mut PgConnection, club: Uuid, member: Uuid) -> Result<()> {
    let there: bool = sqlx::query_scalar("SELECT coalesce(platform.runner($1, 'memberships', $2) = 'there', false) OR NOT platform.billed_by_harbor($1, $2)")
        .bind(club)
        .bind(member)
        .fetch_one(db)
        .await?;
    if there { Err(refused("")) } else { Ok(()) }
}

fn found<T>(read: Result<T>) -> Result<Option<T>> {
    match read {
        Ok(row) => Ok(Some(row)),
        Err(Error::Told(no)) if no.status == 404 => Ok(None),
        Err(e) => Err(e),
    }
}

/// How a membership of this member is passed on. Nothing when Harbor decides.
async fn membership(tx: &mut PgConnection, me: Uuid, id: Uuid) -> Result<Option<(Box<super::Link>, Row)>> {
    let row = store::open(tx, id).await?.row;
    match way(tx, About { club: row.club_id, area: "memberships", person: Some(me), activity: None }).await {
        Ok(Way::There(link)) => Ok(Some((link, row))),
        Ok(Way::Here) => Ok(None),
        Err(Error::Told(_)) => Err(refused("")),
        Err(broken) => Err(broken),
    }
}

/// What a member can change there by themselves: no more than the plan lets them do in Harbor.
pub async fn options(tx: &mut PgConnection, me: Uuid, id: Uuid, plan: ChangeOptions) -> Result<ChangeOptions> {
    let about = match membership(tx, me, id).await {
        Ok(None) => return Ok(plan),
        Ok(Some((link, _))) => link.connector.about(),
        Err(Error::Told(_)) => return Ok(ChangeOptions { note: Some(ASK_THE_CLUB.into()), club: plan.club, ..ChangeOptions::default() }),
        Err(broken) => return Err(broken),
    };
    let freeze = plan.freeze.filter(|_| about.passes(Kind::Freeze)).map(|f| FreezeOption { fee: None, ..f });
    // A last day is all that can be asked for there. Leaving early for a fee, and why somebody leaves, are for the club.
    let cancel = plan.cancel.filter(|c| !c.ask_desk && about.passes(Kind::CancelMembership));
    let cancel = cancel.map(|c| CancelOption { early: None, offer: Vec::new(), reasons: Vec::new(), free_for: Vec::new(), ..c });
    let note = if freeze.is_some() || cancel.is_some() { MAY_COST } else { ASK_THE_CLUB };
    Ok(ChangeOptions { freezes: freeze.clone().into_iter().collect(), freeze, cancel, note: Some(note.into()), club: plan.club, ..ChangeOptions::default() })
}

/// What the member reads before asking for it. Harbor does not know the other system's price.
pub async fn effect(tx: &mut PgConnection, me: Uuid, id: Uuid, ask: &ChangeAsk, here: ChangeEffect) -> Result<ChangeEffect> {
    Ok(match membership(tx, me, id).await? {
        Some(_) => {
            let asks = asks_for(ask, here.from).ok_or_else(|| refused(""))?;
            ChangeEffect { says: vec![asks, MAY_COST.into()], from: here.from, fee: None, sign_first: Vec::new(), seen: here.seen }
        }
        None => here,
    })
}

/// Nothing for what cannot be asked for there.
fn asks_for(ask: &ChangeAsk, day: NaiveDate) -> Option<String> {
    match ask {
        ChangeAsk::Freeze { from, until, freeze_kind } if ordinary(freeze_kind) => {
            Some(format!("This asks for a freeze from {} to {}.", from.format("%B %-d"), until.format("%B %-d")))
        }
        ChangeAsk::Cancel { .. } => Some(format!("This asks to end the membership. Its last day would be {}.", day.format("%B %-d, %Y"))),
        _ => None,
    }
}

fn ordinary(kind: &Option<String>) -> bool {
    kind.as_deref().is_none_or(|k| k == ORDINARY)
}

/// Asks for a freeze or a last day there, when the current system decides about this membership.
pub async fn change(tx: &mut PgConnection, by: &Asker<'_>, id: Uuid, body: &AgreedChange, here: &ChangeEffect) -> Result<Option<Command>> {
    let Some((link, row)) = membership(tx, by.person, id).await? else { return Ok(None) };
    let (on, change) = match &body.ask {
        ChangeAsk::Freeze { from, until, freeze_kind } if ordinary(freeze_kind) => {
            (Some(*from), Wanted::Freeze { freeze_kind: ORDINARY.into(), until: Some(*until), fee_minor: None, paper_seen: false })
        }
        ChangeAsk::Cancel { .. } => (None, Wanted::Cancel { last_day: Some(here.from) }),
        _ => return Err(refused("")),
    };
    agreed(body, here)?;
    let new = NewChange { on, reason: "The member asked for it online.".into(), reason_id: None, waive: false, change };
    own(members::change(tx, &link, &row, Some(by.person), &new, by.actor, Some(by.person)).await.map_err(told)?, by.person).map(Some)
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
    let books = ["book", "cancel_booking"].contains(&c.kind.as_str());
    let booking = match (books && state == "done" && !c.behind, super::reply::booking(&mut *db, c).await?) {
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
    let class_id: Option<Uuid> = c.asked.get("session_id").filter(|_| books).and_then(Value::as_str).and_then(|id| id.parse().ok());
    let its: Option<(String, Option<DateTime<Utc>>, String)> = sqlx::query_as(
        "SELECT coalesce(s.title, a.name), s.starts_at, c.time_zone FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id WHERE s.id = $1
         UNION ALL SELECT p.name, NULL, c.time_zone FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = m.club_id WHERE $1 IS NULL AND m.id = $2",
    )
    .bind(class_id)
    .bind(c.subject_id)
    .fetch_optional(db)
    .await?;
    let (name, starts_at, time_zone) = its.map_or((None, None, None), |(name, at, zone)| (Some(name), at, Some(zone)));
    Ok(MyRequest {
        id: c.id,
        url: format!("/v1/me/requests/{}", c.id),
        what: c.kind.clone(),
        state: state.into(),
        person_id: c.person_id,
        class_id,
        name,
        starts_at,
        time_zone,
        result_id: c.subject_id,
        asked_at: c.asked_at,
        detail: detail.into(),
        booking,
    })
}

/// Whether nothing of this member is done through Harbor yet: every club of theirs still runs classes, memberships and payments
/// in its current system, and Harbor passes nothing on to it.
pub async fn not_yet(db: &mut PgConnection, member: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(bool_and(NOT EXISTS (SELECT 1 FROM platform.connected c WHERE c.club_id = k.club_id AND cardinality(c.areas) > 0)
             AND NOT EXISTS (SELECT 1 FROM platform.run_by r WHERE r.club_id = k.club_id AND r.activity_id IS NOT NULL AND r.runner = 'here')
             AND NOT EXISTS (SELECT 1 FROM unnest(ARRAY['classes', 'memberships', 'payments']) a WHERE platform.runner(k.club_id, a, $1) IS DISTINCT FROM 'there')), false)
         FROM (SELECT home_club_id AS club_id FROM people.person WHERE id = $1 AND home_club_id IS NOT NULL
               UNION SELECT m.club_id FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id WHERE p.person_id = $1 AND m.state <> 'ended') k",
    )
    .bind(member)
    .fetch_one(db)
    .await?)
}

/// Which of these a member can follow, and the scope an app needs for it.
fn scope(kind: &str) -> Option<&'static str> {
    match kind {
        "book" | "cancel_booking" => Some("bookings"),
        "freeze" | "cancel_membership" => Some("membership"),
        _ => None,
    }
}

/// What the member asked for and nobody has answered yet, the oldest first. A page that is opened again shows by it what is still open.
#[utoipa::path(get, path = "/v1/me/requests", operation_id = "listMyRequests", tag = "Me", responses((status = 200, body = Vec<MyRequest>), (status = 401, body = Problem)))]
pub async fn all(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member) -> Result<Response> {
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "book_for").await?;
    let mut open = Vec::new();
    for c in command::open_of(&mut db, me.id).await? {
        let allowed = scope(&c.kind).is_some_and(|s| me.asks(s).is_ok());
        // A right to act for a child may have ended since.
        let theirs = scope(&c.kind) != Some("bookings") || c.person_id.is_some_and(|p| people.contains(&p));
        if allowed && theirs && me.site.shows(c.club_id).is_ok() {
            open.push(seen(&mut db, &parts, &c).await?);
        }
    }
    Ok(([(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))], Json(open)).into_response())
}

/// What came of something the member asked for. Only their own requests are here.
#[utoipa::path(get, path = "/v1/me/requests/{id}", operation_id = "readMyRequest", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = MyRequest), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn one(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Path(id): Path<Uuid>) -> Result<Response> {
    let none = || Error::not_found("request");
    let mut db = app.pool.acquire().await?;
    let command = command::read(&mut db, id).await?;
    if command.member_id != Some(me.id) {
        return Err(none());
    }
    let needs = scope(&command.kind).ok_or_else(none)?;
    me.asks(needs)?;
    me.site.shows(command.club_id).map_err(|_| none())?;
    // A right to act for a child may have ended since.
    if needs == "bookings" {
        may(&mut db, &me, command.person_id.ok_or_else(none)?, "book_for").await.map_err(|_| none())?;
    }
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
        for reason in [
            "not_reachable",
            "class_full",
            "blocked",
            "owes",
            "unsigned",
            "refused_there",
            "not_possible_there",
            "moved",
            "",
            "still_checking",
            "no_right_there",
        ] {
            let Error::Told(no) = refused(reason) else { panic!("{reason}") };
            assert!([409, 503].contains(&no.status), "{reason}: {}", no.status);
        }
        let theirs = Error::because(403, "blocked", "Account 4411 is in collections.");
        let Error::Told(no) = told(theirs) else { panic!() };
        assert_eq!((no.status, no.detail.as_str()), (409, ASK_THE_CLUB));
    }
}
