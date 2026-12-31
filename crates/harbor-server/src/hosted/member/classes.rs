//! Classes and bookings as a member reads them.
//!
//! What is written for staff stays with staff: notes, why somebody may not book, why a class was cancelled, and who else is in it.

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::money;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::app::App;
use crate::db::{fixed, not_long};
use crate::developer::door::Member;
use crate::developer::parts::{Asker, Class, MemberBooking, When};
use crate::developer::public::club_today;
use crate::error::{Error, Result};
use crate::schedule::By;
use crate::schedule::bookings::{self, NewBooking, Refusal};
use crate::schedule::rules::{self, Terms};
use crate::schedule::sessions::{self, Session};

const ASK_THE_CLUB: &str = "This can't be booked online. Please see the front desk.";
const ASK_TO_CANCEL: &str = "This can't be cancelled online. Please see the front desk.";
/// How many days of classes one request reads.
const MOST_DAYS: i64 = 31;

/// A class anybody may see: published, in no program, and not an instructor's own time. One that was cancelled stays,
/// but not the ones that went with a pattern that ended.
const SEEN: &str = "s.offering_id IS NULL AND EXISTS (SELECT 1 FROM bookings.activity x JOIN bookings.activity_kind k ON k.code = x.kind WHERE x.id = s.activity_id AND k.books = 'place')
     AND (s.state = 'published' OR (s.state = 'cancelled' AND s.published_at IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM bookings.pattern p WHERE p.id = s.pattern_id AND p.ends_on < s.on_date)))";

/// What a class and a booking both show.
const SHOWN: &str = "s.starts_at, s.ends_at, s.state AS session_state, sp.name AS room,
     (SELECT i.name FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id
       WHERE st.session_id = s.id AND st.removed_at IS NULL AND st.role <> 'assistant' ORDER BY st.created_at, st.id LIMIT 1) AS coach,
     r.who, r.opens_days, r.opens_hours, r.closes_minutes, r.cancel_minutes, r.waitlist_cutoff_minutes, r.late_cancel, r.no_show, r.fee_minor,
     (SELECT k.opens_by_rules FROM platform.connected k WHERE k.club_id = s.club_id AND 'classes' = ANY(k.areas)
       AND platform.runner(s.club_id, 'classes', NULL, s.activity_id) = 'there') AS asks_there";
const FROM: &str = "bookings.session s JOIN bookings.activity a ON a.id = s.activity_id
     JOIN bookings.activity_at t ON t.id = s.activity_id AND t.club_id = s.club_id JOIN bookings.booking_rule r ON r.id = t.rule_id
     LEFT JOIN bookings.space sp ON sp.id = s.space_id";

#[derive(FromRow)]
struct Shown {
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    session_state: String,
    room: Option<String>,
    coach: Option<String>,
    /// The class is changed in another system, and Harbor only follows.
    kept_elsewhere: bool,
    /// Harbor asks that system for a place and gives it back there. True when the booking rules here say when booking opens.
    asks_there: Option<bool>,
    #[sqlx(flatten)]
    terms: Terms,
}

#[derive(FromRow)]
struct ClassRow {
    id: Uuid,
    name: String,
    group_name: String,
    description: Option<String>,
    on_date: NaiveDate,
    capacity: i32,
    taken: i32,
    waitlist_size: i32,
    waiting: i32,
    min_age: Option<i32>,
    max_age: Option<i32>,
    #[sqlx(flatten)]
    shown: Shown,
}

#[derive(FromRow)]
struct BookingRow {
    id: Uuid,
    person_id: Uuid,
    session_id: Uuid,
    name: String,
    club_id: Uuid,
    time_zone: String,
    currency: String,
    state: String,
    in_line: Option<i32>,
    in_line_at: Option<DateTime<Utc>>,
    from_pack: bool,
    in_program: bool,
    #[sqlx(flatten)]
    shown: Shown,
}

/// Members read the first name of a coach and the letter their last name begins with.
fn coach(name: &str) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = *words.first()?;
    Some(match words.last().and_then(|w| w.chars().next()) {
        Some(letter) if words.len() > 1 => format!("{first} {}.", letter.to_uppercase()),
        _ => first.into(),
    })
}

/// A class, with the ages it is for.
#[derive(Serialize)]
pub struct ForAges {
    #[serde(flatten)]
    class: Class,
    min_age: Option<i32>,
    max_age: Option<i32>,
}

impl ClassRow {
    fn seen(self, now: DateTime<Utc>) -> Result<ForAges> {
        let (s, starts) = (&self.shown, self.shown.starts_at);
        let opens = s.terms.opens(starts)?;
        let state = match () {
            () if s.session_state == "cancelled" => "cancelled",
            () if now >= starts => "closed",
            // The other rules are kept there, and it says no itself when it comes to it.
            () if s.asks_there == Some(true) && now < opens => "not_yet",
            () if s.asks_there.is_some() && self.taken < self.capacity => "open",
            () if s.asks_there.is_some() && self.waiting < self.waitlist_size => "waitlist",
            () if s.asks_there.is_some() => "full",
            () if s.kept_elsewhere || s.terms.who == "staff" || now > s.terms.closes(starts) => "closed",
            () if now < opens => "not_yet",
            () if self.taken < self.capacity => "open",
            () if self.waiting < self.waitlist_size && now <= s.terms.waitlist_until(starts) => "waitlist",
            () => "full",
        };
        let class = Class {
            id: self.id,
            group: self.group_name,
            description: self.description,
            date: self.on_date,
            starts_at: starts,
            ends_at: s.ends_at,
            coach: s.coach.as_deref().and_then(coach),
            places: self.capacity,
            places_left: (self.capacity - self.taken).max(0),
            state: state.into(),
            opens_at: (state == "not_yet").then_some(opens),
            name: self.name,
            room: self.shown.room,
        };
        Ok(ForAges { class, min_age: self.min_age, max_age: self.max_age })
    }
}

impl BookingRow {
    /// Why the member cannot give it up by themselves, or nothing.
    fn stays(&self, now: DateTime<Utc>) -> Option<&'static str> {
        match () {
            () if self.state == "cancelled" => Some("This booking was already cancelled."),
            () if self.in_program => Some("This class is part of a program. To change it, please see the front desk."),
            () if self.shown.kept_elsewhere && self.shown.asks_there.is_none() => Some(ASK_TO_CANCEL),
            () if now >= self.shown.starts_at || !["booked", "waiting"].contains(&self.state.as_str()) => Some("This class has already started."),
            () => None,
        }
    }

    fn seen(self, now: DateTime<Utc>) -> MemberBooking {
        let can_cancel = self.shown.session_state == "published" && self.stays(now).is_none();
        let terms = &self.shown.terms;
        // Leaving the waitlist never costs anything, and what another system asks is not known here.
        let asks = if self.state != "booked" || self.in_program || self.shown.kept_elsewhere { "none" } else { terms.late_cancel.as_str() };
        let late_cost = match (asks, terms.fee_minor) {
            ("fee", Some(fee)) => Some(format!("Cancelling late costs {} {}.", money::format(fee, &self.currency), self.currency)),
            ("lose_session", _) if self.from_pack => Some("The session does not go back to your pack.".into()),
            ("lose_session", _) => Some("This counts as a late cancellation.".into()),
            _ => None,
        };
        MemberBooking {
            id: self.id,
            person_id: self.person_id,
            class_id: self.session_id,
            club_id: self.club_id,
            starts_at: self.shown.starts_at,
            ends_at: self.shown.ends_at,
            coach: self.shown.coach.as_deref().and_then(coach),
            state: if self.state == "no_show" { "missed".into() } else { self.state },
            in_line: self.in_line,
            in_line_at: self.in_line_at,
            free_until: late_cost.is_some().then(|| terms.free_until(self.shown.starts_at)),
            late_cost,
            can_cancel,
            name: self.name,
            time_zone: self.time_zone,
            room: self.shown.room,
        }
    }
}

#[derive(Serialize, FromRow)]
pub struct AClub {
    id: Uuid,
    name: String,
    time_zone: String,
}

/// The clubs whose classes a member can look at.
pub async fn clubs(State(app): State<App>, me: Member) -> Result<Json<Vec<AClub>>> {
    me.asks("bookings")?;
    Ok(Json(sqlx::query_as("SELECT id, name, time_zone FROM platform.club WHERE state = 'open' ORDER BY lower(name), id").fetch_all(&app.pool).await?))
}

#[derive(Deserialize)]
pub struct Find {
    club_id: Uuid,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
}

#[derive(Serialize)]
pub struct Timetable {
    from: NaiveDate,
    to: NaiveDate,
    classes: Vec<ForAges>,
}

/// The classes of a club, from one day to another, both included.
pub async fn list(State(app): State<App>, me: Member, Query(q): Query<Find>) -> Result<Json<Timetable>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let (_, today) = club_today(&mut db, &me.site, q.club_id).await?;
    let from = q.from.unwrap_or(today);
    let to = q.to.unwrap_or(from + Days::new(6));
    if to < from || (to - from).num_days() >= MOST_DAYS {
        return Err(Error::invalid("to", format!("Choose a last day within {} days of the first.", MOST_DAYS - 1)));
    }
    let kept = sessions::kept_there();
    let rows: Vec<ClassRow> = sqlx::query_as(fixed(format!(
        "SELECT s.id, coalesce(s.title, a.name) AS name, g.name AS group_name, a.description, s.on_date, c.time_zone, s.capacity, s.taken, s.waitlist_size, s.waiting, t.min_age, t.max_age, {kept} AS kept_elsewhere, {SHOWN}
         FROM {FROM} JOIN bookings.activity_group g ON g.id = a.group_id JOIN platform.club c ON c.id = s.club_id
         WHERE s.club_id = $1 AND s.on_date BETWEEN $2 AND $3 AND {SEEN} ORDER BY s.starts_at, lower(coalesce(s.title, a.name)), s.id"
    )))
    .bind(q.club_id)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *db)
    .await?;
    let now = Utc::now();
    Ok(Json(Timetable { from, to, classes: rows.into_iter().map(|r| r.seen(now)).collect::<Result<_>>()? }))
}

/// The bookings that match, in an order of their own.
fn booking_rows(rest: &str) -> String {
    let kept = sessions::kept_there();
    format!(
        "SELECT b.id, b.person_id, b.session_id, coalesce(s.title, o.name, a.name) AS name, s.club_id, c.time_zone, c.currency::text AS currency, b.state,
           l.waitlist_position::int AS in_line, l.waitlist_told_at AS in_line_at,
           b.pack_used AS from_pack, b.enrolment_id IS NOT NULL AS in_program, {kept} AS kept_elsewhere, {SHOWN}
         FROM bookings.booking b JOIN ({FROM}) ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
           LEFT JOIN LATERAL bookings.place_in_line(b.id) l ON true
         WHERE s.state <> 'planned' AND {rest}"
    )
}

async fn booking(db: &mut PgConnection, id: Uuid) -> Result<BookingRow> {
    sqlx::query_as(fixed(booking_rows("b.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("booking"))
}

pub async fn of(db: &mut PgConnection, people: &[Uuid], when: When, after: Option<Uuid>, limit: i64) -> Result<Vec<MemberBooking>> {
    let (ahead, past, order) = match when {
        When::Upcoming => ("", ">", "s.starts_at, b.id"),
        When::Past => ("NOT", "<", "s.starts_at DESC, b.id DESC"),
    };
    // The one to go on from has to be theirs too, or it would tell when somebody else's is.
    let rest = format!(
        "b.person_id = ANY($1) AND {ahead} (s.ends_at > now() AND b.state <> 'cancelled')
           AND ($2::uuid IS NULL OR (s.starts_at, b.id) {past} (SELECT s2.starts_at, b2.id FROM bookings.booking b2 JOIN bookings.session s2 ON s2.id = b2.session_id
             WHERE b2.id = $2 AND b2.person_id = ANY($1))) ORDER BY {order} LIMIT $3"
    );
    let rows: Vec<BookingRow> = sqlx::query_as(fixed(booking_rows(&rest))).bind(people).bind(after).bind(limit).fetch_all(db).await?;
    let now = Utc::now();
    Ok(rows.into_iter().map(|r| r.seen(now)).collect())
}

pub async fn club_of(db: &mut PgConnection, class: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(fixed(format!("SELECT s.club_id FROM bookings.session s WHERE s.id = $1 AND {SEEN}"))).bind(class).fetch_optional(db).await?)
}

/// Holds the class. Where else it may be kept is for staff to know.
async fn hold(tx: &mut PgConnection, by: &By, id: Uuid, otherwise: &str) -> Result<Session> {
    not_long(tx).await?;
    sessions::held(tx, by, id).await.map_err(|e| match &e {
        Error::Told(p) if p.status == 409 => Error::conflict(otherwise),
        _ => e,
    })
}

/// What stands in the way, for the member to read. Staff read more.
fn refused(stop: &[Refusal], own: bool) -> Error {
    let mut said: Vec<&str> = Vec::new();
    for r in stop {
        let text = match r.code.as_str() {
            "planned" | "program" => return Error::not_found("class"),
            "cancelled" => return Error::conflict("This class was cancelled."),
            "over" | "too_late" => return Error::conflict("Booking for this class has closed."),
            "not_open" => return Error::conflict("Booking for this class has not opened yet."),
            "age" => "This class is for other ages.",
            "busy" if own => "You already have a booking at that time.",
            "busy" => "They already have a booking at that time.",
            "not_covered" | "members_only" | "plan_closed" if own => "Your membership does not cover this class.",
            "not_covered" | "members_only" | "plan_closed" => "Their membership does not cover this class.",
            "document" => "There is a paper to sign first. You can find it under Papers.",
            _ => ASK_THE_CLUB,
        };
        if !said.contains(&text) {
            said.push(text);
        }
    }
    Error::conflict(said.join(" "))
}

pub async fn book(tx: &mut PgConnection, by: Asker<'_>, person: Uuid, class: Uuid, or_wait: bool) -> Result<MemberBooking> {
    let actor = By::from(by.actor.clone());
    let s = hold(tx, &actor, class, ASK_THE_CLUB).await?;
    let has: Option<String> = sqlx::query_scalar("SELECT state FROM bookings.booking WHERE session_id = $1 AND person_id = $2 AND state <> 'cancelled'")
        .bind(class)
        .bind(person)
        .fetch_optional(&mut *tx)
        .await?;
    match has.as_deref() {
        None => {}
        Some("waiting") => return Err(Error::conflict("You are already on the waitlist for this class.")),
        Some(_) => return Err(Error::conflict("This class is already booked.")),
    }
    // Never a reason: that is how staff let somebody in against the rules.
    let ask = NewBooking { session_id: class, person_id: person, booked_by_id: Some(by.person), spot_id: None, or_wait, reason: None };
    let id = bookings::book_alone(tx, &actor, &s, &ask).await?.map_err(|stop| refused(&stop, by.person == person))?;
    Ok(booking(tx, id).await?.seen(Utc::now()))
}

/// One booking, as its member sees it.
pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<MemberBooking> {
    Ok(booking(db, id).await?.seen(Utc::now()))
}

pub async fn person_of(db: &mut PgConnection, booking: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT person_id FROM bookings.booking WHERE id = $1").bind(booking).fetch_optional(db).await?)
}

pub async fn cancel(tx: &mut PgConnection, by: Asker<'_>, id: Uuid) -> Result<MemberBooking> {
    let actor = By::from(by.actor.clone());
    let class = booking(tx, id).await?.session_id;
    let s = hold(tx, &actor, class, ASK_TO_CANCEL).await?;
    // Read again now that nobody else can change it.
    let b = booking(tx, id).await?;
    if !rules::books_for(tx, by.person, b.person_id).await? {
        return Err(Error::not_found("booking"));
    }
    if let Some(why) = b.stays(Utc::now()) {
        return Err(Error::conflict(why));
    }
    bookings::give_up(tx, &actor, &s, id, None).await?;
    Ok(booking(tx, id).await?.seen(Utc::now()))
}

#[cfg(test)]
mod tests {
    use super::coach;

    #[test]
    fn a_member_reads_the_first_name_of_a_coach_and_a_letter() {
        assert_eq!(coach("Ana Maria de Brandt").as_deref(), Some("Ana B."));
        assert_eq!(coach("Lena").as_deref(), Some("Lena"));
        assert_eq!(coach(""), None);
    }
}
