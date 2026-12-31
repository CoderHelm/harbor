//! Bookings that the club's current system decides about: what Harbor asks for there, and what it writes here once it
//! is done. Who gets the last place is decided there, and Harbor never counts places for it.

use chrono::{NaiveDateTime, Utc};
use harbor_core::acting::{Act, Made};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::command::{Command, New, open};
use super::rehearsal::Would;
use super::{About, Link, link, not_there, rehearsal, their_id};
use crate::error::{Error, Result};
use crate::imports;
use crate::schedule::bookings::{self, CancelBooking, Mark, NewBooking, Place};
use crate::schedule::outside::{self, OutsideBooking, Ref};
use crate::schedule::sessions::{self, Session};
use crate::schedule::{By, optional, rules};

/// The ids of a class and a person there.
async fn both(db: &mut PgConnection, link: &Link, s: &Session, person: Uuid) -> Result<(String, String)> {
    let session = their_id(db, &link.source, "class_sessions", s.id).await?;
    let person = their_id(db, &link.source, "people", person).await?;
    match (session, person) {
        (Some(session), Some(person)) => Ok((session, person)),
        (None, _) => Err(not_there("Your current system does not have this class. Book it there once it does.")),
        (_, None) => Err(not_there("Your current system does not know this person yet. Add them there first.")),
    }
}

async fn booking_there(db: &mut PgConnection, link: &Link, booking: Uuid) -> Result<String> {
    let found = their_id(db, &link.source, "class_bookings", booking).await?;
    found.ok_or_else(|| not_there("Harbor does not know this booking by its id in your current system. Change it there."))
}

/// Two requests about one person in one class are never open at once, whatever they are.
fn key(s: &Session, person: Uuid) -> String {
    format!("booking {} {person}", s.id)
}

fn about(s: &Session, person: Uuid) -> About {
    About { club: s.club_id, area: "classes", person: Some(person), activity: Some(s.activity_id) }
}

/// Works out on the facts of now what Harbor would say. Should it fail, the request goes on without it.
async fn compared(tx: &mut PgConnection, command: Uuid, would: impl AsyncFnOnce(&mut PgConnection) -> Result<Would>) -> Result<()> {
    sqlx::query("SAVEPOINT would").execute(&mut *tx).await?;
    match would(&mut *tx).await {
        Ok(would) => rehearsal::keep(tx, command, &would).await,
        Err(e) => {
            tracing::warn!(%command, error = %e, "what Harbor would say could not be worked out");
            sqlx::query("ROLLBACK TO SAVEPOINT would").execute(tx).await?;
            Ok(())
        }
    }
}

/// The other system says that a class is not open yet only when somebody tries to book it. A club can let the booking rules in
/// Harbor say when it opens. The refusal has the last word all the same: it counts for the class until the next full hour on the
/// club's clock, so that it is not asked at each look. Gives the words for it.
pub async fn not_open(db: &mut PgConnection, link: &Link, s: &Session) -> Result<Option<String>> {
    if link.opens_by_rules {
        let terms = rules::terms(db, s.activity_id, s.club_id).await?;
        if Utc::now() < terms.opens(s.starts_at)? {
            return terms.opens_words(s.starts_at).map(Some);
        }
    }
    let again: Option<NaiveDateTime> = sqlx::query_scalar(
        "SELECT date_trunc('hour', x.now) + interval '1 hour' FROM platform.club k
         CROSS JOIN LATERAL (SELECT c.reason, c.decided_at FROM platform.command c
           WHERE c.kind = 'book' AND c.asked ->> 'session_id' = $2::text AND c.club_id = k.id AND c.decided_at > now() - interval '1 hour' ORDER BY c.decided_at DESC LIMIT 1) c
         CROSS JOIN LATERAL (SELECT platform.local(now(), k.zone_moments, k.zone_offsets) AS now, platform.local(c.decided_at, k.zone_moments, k.zone_offsets) AS said) x
         WHERE k.id = $1 AND c.reason = 'booking_not_open' AND x.said >= date_trunc('hour', x.now)",
    )
    .bind(s.club_id)
    .bind(s.id)
    .fetch_optional(db)
    .await?;
    Ok(again.map(|at| format!("Booking for this class is not open yet. Try again after {}.", at.format("%H:%M"))))
}

/// Asks for a place. The other system's rules and prices count, not Harbor's.
pub async fn book(tx: &mut PgConnection, link: &Link, s: &Session, b: &NewBooking, actor: &Value, member: Option<Uuid>) -> Result<Command> {
    if let Some(holder) = b.booked_by_id
        && !rules::books_for(tx, holder, b.person_id).await?
    {
        return Err(Error::forbidden("They do not hold the right to book for this person."));
    }
    if b.reason.as_deref().is_some_and(|r| !r.trim().is_empty()) {
        return Err(not_there("Harbor cannot override the booking rules of your current system. Make this booking there."));
    }
    if b.spot_id.is_some() {
        return Err(not_there("Harbor cannot choose the spot in your current system. Choose it there."));
    }
    let (session, person) = both(tx, link, s, b.person_id).await?;
    if let Some(words) = not_open(tx, link, s).await? {
        return Err(Error::because(409, "booking_not_open", words));
    }
    let act = Act::Book { person, session, or_wait: b.or_wait };
    let new = New {
        about: about(s, b.person_id),
        key: key(s, b.person_id),
        subject: Uuid::now_v7(),
        act,
        asked: serde_json::to_value(b)?,
        actor,
        payer: None,
        member,
    };
    let made = open(tx, link, new).await?;
    compared(tx, made.id, async |tx| bookings::would(tx, s, b).await).await?;
    Ok(made)
}

/// What Harbor needs to do it itself in the end, and to show it.
#[derive(serde::Serialize, Deserialize)]
struct AskedOf {
    session_id: Uuid,
    booking_id: Uuid,
    #[serde(default)]
    waive: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

/// Asks for a booking to be cancelled. What a late one costs is decided there.
pub async fn cancel(tx: &mut PgConnection, link: &Link, s: &Session, b: &Place, body: &CancelBooking, actor: &Value, member: Option<Uuid>) -> Result<Command> {
    if b.state == "cancelled" {
        return Err(Error::conflict("This booking was already cancelled."));
    }
    if body.waive.as_deref().is_some_and(|w| !w.trim().is_empty()) {
        return Err(not_there("Your current system sets the late cancellation fee. Waive it there."));
    }
    let booking = booking_there(tx, link, b.id).await?;
    let (session, person) = both(tx, link, s, b.person_id).await?;
    let act = Act::CancelBooking { booking, person, session };
    let asked = json!(AskedOf { session_id: s.id, booking_id: b.id, waive: None, state: None });
    let made = open(tx, link, New { about: about(s, b.person_id), key: key(s, b.person_id), subject: b.id, act, asked, actor, payer: None, member }).await?;
    compared(tx, made.id, async |tx| bookings::would_cost(tx, s, b, false).await).await?;
    Ok(made)
}

/// Says there that somebody came or did not.
pub async fn came(tx: &mut PgConnection, link: &Link, s: &Session, b: &Place, m: &Mark, actor: &Value) -> Result<Command> {
    let came = match m.state.as_str() {
        "attended" => true,
        "no_show" => false,
        _ => return Err(not_there("Harbor cannot take this back in your current system. Change it there.")),
    };
    if !["booked", "attended", "no_show"].contains(&b.state.as_str()) {
        return Err(Error::conflict(format!("{} {} has no place in this session.", b.first_name, b.last_name)));
    }
    if !came && Utc::now() < s.starts_at {
        return Err(Error::conflict("The session has not started, so nobody can be marked as missing yet."));
    }
    let booking = booking_there(tx, link, b.id).await?;
    let (session, person) = both(tx, link, s, b.person_id).await?;
    let act = Act::ShowUp { booking, person, session, came };
    let asked = json!(AskedOf { session_id: s.id, booking_id: b.id, waive: None, state: Some(m.state.clone()) });
    let made =
        open(tx, link, New { about: about(s, b.person_id), key: key(s, b.person_id), subject: b.id, act, asked, actor, payer: None, member: None }).await?;
    if !came {
        compared(tx, made.id, async |tx| bookings::would_cost(tx, s, b, true).await).await?;
    }
    Ok(made)
}

/// Writes what was done there into the copy, under the id Harbor gave it when it was asked.
pub async fn done(tx: &mut PgConnection, command: &Command, made: &Made) -> Result<()> {
    let later = || Error::conflict("It is done in the other system, and shows here after the next update.");
    let source = link(tx, command.club_id).await?.ok_or_else(later)?.source;
    let quiet = By::quietly(command.actor.clone());
    let (theirs, session, person, state, at) = match &command.act.0 {
        Act::Book { .. } => {
            let b: NewBooking = serde_json::from_value(command.asked.clone())?;
            let theirs = made.id.clone().ok_or_else(later)?;
            (theirs, b.session_id, b.person_id, if made.waiting { "waiting" } else { "booked" }, command.asked_at)
        }
        Act::CancelBooking { booking, .. } | Act::ShowUp { booking, .. } => {
            let old = bookings::place(tx, command.subject_id).await?;
            let state = match &command.act.0 {
                Act::ShowUp { came: true, .. } => "attended",
                Act::ShowUp { .. } => "no_show",
                _ => "cancelled",
            };
            (booking.clone(), old.session_id, old.person_id, state, old.created_at)
        }
        _ => return Err(later()),
    };
    let r = Ref { system: &source, value: &theirs };
    if outside::find(tx, "booking", r).await?.is_none() {
        outside::link(tx, "booking", r, command.subject_id).await?;
    }
    let copy = OutsideBooking { session_id: session, person_id: person, booked_by_id: None, state: state.into(), late: false, made_at: at };
    let id = outside::put_booking(tx, &quiet, r, &copy).await?;
    imports::made_there(tx, &source, "class_bookings", &theirs, id, command.id).await
}

/// Does in Harbor, by Harbor's own rules, what a switch held back.
pub async fn here(tx: &mut PgConnection, command: &Command) -> Result<()> {
    let actor = By::from(command.actor.clone());
    if command.kind == "book" {
        let b: NewBooking = serde_json::from_value(command.asked.clone())?;
        let s = sessions::held(tx, &actor, b.session_id).await?;
        return bookings::book(tx, None, &actor, &s, &b, command.subject_id).await;
    }
    let asked: AskedOf = serde_json::from_value(command.asked.clone())?;
    let s = sessions::held(tx, &actor, asked.session_id).await?;
    match asked.state {
        Some(state) => bookings::mark(tx, &actor, &s, &Mark { booking_id: asked.booking_id, state }).await,
        None => bookings::give_up(tx, &actor, &s, asked.booking_id, optional(&asked.waive)).await.map(drop),
    }
}
