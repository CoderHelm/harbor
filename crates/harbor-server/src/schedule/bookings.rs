//! Bookings: who may have a place, who gets the last one, and what happens when one comes free.
//!
//! Every change to a session's places first holds the session's row, so they happen one after another.
//! The database counts the places itself and refuses one too many, whatever this code does.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::rules::{self, Cover};
use super::sessions::{self, Assign, Make, Session};
use super::{By, Said, begin, day, event, full, instructors, lock_instructors, lock_schedule, optional, site, time};
use crate::access::blocked;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::connected::command::SentRequest;
use crate::connected::rehearsal::Would;
use crate::connected::{self, About, Way, classes, reply};
use crate::db::{fixed, not_long};
use crate::error::{Error, Problem, Result, Sent};
use crate::messages::together;
use crate::people;

/// Someone's place in a session, or on its waitlist.
#[derive(Serialize, FromRow, ToSchema, Clone, Debug)]
pub struct Place {
    pub id: Uuid,
    pub session_id: Uuid,
    pub person_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub birth_date: Option<NaiveDate>,
    /// Who booked it for them, when it was not themselves or staff.
    pub booked_by: Option<String>,
    pub enrolment_id: Option<Uuid>,
    /// `booked`, `waiting`, `attended`, `no_show` or `cancelled`.
    pub state: String,
    pub spot_id: Option<Uuid>,
    pub spot: Option<String>,
    /// `membership`, `pack`, `enrolment`, `staff` or `open`.
    pub covered_by: Option<String>,
    pub late: bool,
    /// What cancelling late or not coming cost: `lose_session` or `fee`.
    pub penalty: Option<String>,
    pub fee_minor: Option<i64>,
    pub reason: Option<String>,
    pub promoted_at: Option<DateTime<Utc>>,
    /// Their place in the waitlist, from 1. Empty when another system keeps the line and did not say it in the last day.
    pub waitlist_position: Option<i64>,
    /// When another system said that place. Empty when Harbor keeps the line.
    pub waitlist_told_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
}

const PLACE: &str = "SELECT b.id, b.session_id, b.person_id, p.first_name, p.last_name, p.birth_date,
     (SELECT first_name || ' ' || last_name FROM people.person WHERE id = b.booked_by_id) AS booked_by, b.enrolment_id, b.state, b.spot_id,
     (SELECT label FROM bookings.spot WHERE id = b.spot_id) AS spot, b.covered_by, b.late, b.penalty, b.fee_minor, b.reason, b.promoted_at, l.waitlist_position, l.waitlist_told_at, b.created_at, b.version
   FROM bookings.booking b JOIN people.person p ON p.id = b.person_id LEFT JOIN LATERAL bookings.place_in_line(b.id) l ON true";

pub async fn place(db: &mut PgConnection, id: Uuid) -> Result<Place> {
    sqlx::query_as(fixed(format!("{PLACE} WHERE b.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("booking"))
}

/// The roster by name, and the waitlist in its order.
pub async fn places(db: &mut PgConnection, s: &Session) -> Result<(Vec<Place>, Vec<Place>)> {
    let sql = |rest: &str| fixed(format!("{PLACE} WHERE b.session_id = $1 AND {rest}"));
    let roster = sqlx::query_as(sql("b.state IN ('booked', 'attended', 'no_show') ORDER BY lower(p.last_name), lower(p.first_name), b.id"))
        .bind(s.id)
        .fetch_all(&mut *db)
        .await?;
    let waitlist = sqlx::query_as(sql("b.state = 'waiting' ORDER BY b.waiting_since, b.id")).bind(s.id).fetch_all(db).await?;
    Ok((roster, waitlist))
}

/// Who has a place now, with the version of the session.
pub async fn roster(db: &mut PgConnection, session: Uuid) -> Result<(i32, Vec<Place>)> {
    let s = sessions::one(db, session).await?;
    Ok((s.version, places(db, &s).await?.0))
}

/// Something that stands between a person and a place.
#[derive(Serialize, ToSchema, Clone, Debug)]
pub struct Refusal {
    pub code: String,
    pub text: String,
    /// Whether staff may let them in anyway, with a reason.
    pub staff_may: bool,
}

/// Their plan covers the class and does not open the club for it.
const PLAN_CLOSED: &str = "plan_closed";

struct Asked {
    refusals: Vec<Refusal>,
    cover: Option<Cover>,
}

/// Everything that stands in the way of this person and this session, not counting how full it is.
/// `window` is left out for someone moving up from the waitlist: they asked in time.
async fn ask(db: &mut PgConnection, s: &Session, person: Uuid, window: bool) -> Result<Asked> {
    let mut refusals = Vec::new();
    let mut no = |code: &str, staff_may: bool, text: String| refusals.push(Refusal { code: code.into(), text, staff_may });
    let now = Utc::now();
    let who: Option<(String, Option<NaiveDate>, String)> =
        sqlx::query_as("SELECT first_name, birth_date, status FROM people.person WHERE id = $1").bind(person).fetch_optional(&mut *db).await?;
    let (name, born, status) = who.ok_or_else(|| Error::not_found("person"))?;
    type Needs = (Option<i32>, Option<i32>, Option<String>, Option<String>);
    let (min_age, max_age, entitlement, document): Needs =
        sqlx::query_as("SELECT min_age, max_age, entitlement, document_needed FROM bookings.activity_at WHERE id = $1 AND club_id = $2")
            .bind(s.activity_id)
            .bind(s.club_id)
            .fetch_one(&mut *db)
            .await?;
    let terms = rules::terms(db, s.activity_id, s.club_id).await?;
    let date = s.on_date;
    if s.state == "cancelled" {
        no("cancelled", false, "This session was cancelled.".into());
    }
    if s.state == "planned" {
        no("planned", false, "This session is still planned. Publish it first.".into());
    }
    if s.ends_at <= now {
        no("over", false, "This session has already taken place.".into());
    }
    if s.offering_id.is_some() {
        no("program", false, format!("{} is part of a program. Enroll them there.", s.name));
    }
    if status == "closed" {
        no("closed", true, format!("The record of {name} is closed."));
    }
    if window && s.ends_at > now {
        if now < terms.opens(s.starts_at)? {
            no("not_open", true, terms.opens_words(s.starts_at)?);
        }
        if now > terms.closes(s.starts_at) {
            no("too_late", true, "Booking for this session has closed.".into());
        }
    }
    match (min_age, max_age, born) {
        (None, None, _) => {}
        (_, _, None) => no("no_birth_date", true, format!("This session is for certain ages, and no birth date is recorded for {name}.")),
        (min, max, Some(born)) => {
            let age = date.years_since(born).unwrap_or(0) as i32;
            if min.is_some_and(|m| age < m) || max.is_some_and(|m| age > m) {
                let range = match (min, max) {
                    (Some(a), Some(b)) => format!("ages {a} to {b}"),
                    (Some(a), None) => format!("ages {a} and up"),
                    (_, Some(b)) => format!("ages up to {b}"),
                    _ => String::new(),
                };
                no("age", true, format!("This session is for {range}. {name} will be {age}."));
            }
        }
    }
    for (_, reason) in blocked(db, s.club_id, &[person], "book", date).await? {
        no("blocked", false, format!("{name} may not book: {reason}"));
    }
    if let Some(document) = document
        && !rules::has_document(db, person, &document, date).await?
    {
        no("document", true, format!("{name} still needs to hand in: {document}."));
    }
    let clash: Option<(String, String)> = sqlx::query_as(
        "SELECT coalesce(o.title, a.name), to_char(o.starts_at AT TIME ZONE c.time_zone, 'HH24:MI') FROM bookings.booking b
         JOIN bookings.session o ON o.id = b.session_id JOIN bookings.activity a ON a.id = o.activity_id JOIN platform.club c ON c.id = o.club_id
         WHERE b.person_id = $1 AND b.state = 'booked' AND o.id <> $2 AND o.state <> 'cancelled' AND o.starts_at < $4 AND o.ends_at > $3 LIMIT 1",
    )
    .bind(person)
    .bind(s.id)
    .bind(s.starts_at)
    .bind(s.ends_at)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((what, at)) = clash {
        no("busy", true, format!("{name} is already booked into {what} at {at} that day."));
    }
    let (cover, mut closed) = rules::cover(db, person, entitlement.as_deref(), s).await?;
    let mut stranger = false;
    // Whoever has a membership or pack that covers the class was asked already.
    if terms.who == "members" && cover == Some(Cover::Open) {
        let (plan, why) = rules::plan_for(db, person, None, s).await?;
        (stranger, closed) = (plan.is_none(), why);
    }
    if let (true, Some(why)) = (stranger || cover.is_none(), closed) {
        no(PLAN_CLOSED, true, why);
    } else if cover.is_none() {
        no("not_covered", true, format!("{name} has no membership or pack that covers this on {}.", day(date)));
    } else if stranger {
        no("members_only", true, format!("This is for members, and {name} has no active membership on {}.", day(date)));
    }
    if window && terms.who == "staff" {
        no("staff_only", true, "Only staff can book this.".into());
    }
    Ok(Asked { refusals, cover })
}

/// What would cover this person in this session, and what stands in the way. How full it is does not count.
pub(crate) async fn standing(db: &mut PgConnection, s: &Session, person: Uuid) -> Result<(Option<Cover>, Vec<Refusal>)> {
    let asked = ask_either(db, s, person).await?;
    Ok((asked.cover, asked.refusals))
}

/// The same, also for a class that another system decides about. That has the rules, and says no itself when it comes to it.
async fn ask_either(db: &mut PgConnection, s: &Session, person: Uuid) -> Result<Asked> {
    let asked = ask(db, s, person, true).await?;
    let Ok(Way::There(link)) = connected::way_now(db, about(s, person)).await else { return Ok(asked) };
    let not_open = classes::not_open(db, &link, s).await?;
    let refusals = not_open.map(|text| Refusal { code: "booking_not_open".into(), text, staff_may: false }).into_iter().collect();
    Ok(Asked { refusals, cover: None })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CheckFind {
    pub session_id: Uuid,
    pub person_id: Uuid,
}

/// Whether a person can have a place, before asking for one.
#[derive(Serialize, ToSchema)]
pub struct Standing {
    pub refusals: Vec<Refusal>,
    /// What would cover it, in words.
    pub covered_by: Option<String>,
    pub places_left: i32,
    pub waitlist_left: i32,
    /// The place they already have.
    pub already: Option<String>,
}

/// What stands in the way of a booking, if anything.
#[utoipa::path(get, path = "/v1/bookings/check", operation_id = "checkBooking", tag = "Bookings", params(CheckFind),
    responses((status = 200, body = Standing), (status = 404, body = Problem)))]
pub async fn check(State(app): State<App>, caller: Caller, Query(q): Query<CheckFind>) -> Result<Json<Standing>> {
    caller.need_any(&["schedule.read"])?;
    let mut db = app.pool.acquire().await?;
    let s = sessions::one(&mut db, q.session_id).await?;
    caller.need_of("schedule.read", s.club_id, "session")?;
    let person = people::seen(&mut db, &caller, "schedule.read", q.person_id).await?;
    let asked = ask_either(&mut db, &s, person).await?;
    let covered_by = asked.cover.map(|c| match c {
        Cover::Open => "Nothing needed".into(),
        Cover::Membership(plan) => plan,
        Cover::Pack { name, left, .. } => format!("{name}, {left} left"),
    });
    let already: Option<(String,)> = sqlx::query_as("SELECT state FROM bookings.booking WHERE session_id = $1 AND person_id = $2 AND state <> 'cancelled'")
        .bind(s.id)
        .bind(q.person_id)
        .fetch_optional(&mut *db)
        .await?;
    Ok(Json(Standing {
        refusals: asked.refusals,
        covered_by,
        places_left: s.capacity - s.taken,
        waitlist_left: s.waitlist_size - s.waiting,
        already: already.map(|a| a.0),
    }))
}

#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct NewBooking {
    pub session_id: Uuid,
    pub person_id: Uuid,
    /// The person booking, for themselves or for someone they hold the right to book for. Left out when staff book.
    pub booked_by_id: Option<Uuid>,
    /// The seat, bike or mat they want. The first free one when it is left out.
    pub spot_id: Option<Uuid>,
    /// Join the waitlist when it is full.
    #[serde(default)]
    pub or_wait: bool,
    /// Why staff let them in when the rules would not. Staff only.
    pub reason: Option<String>,
}

/// Whether somebody has the spot that is asked for. Whoever joins the waitlist gets one only later.
async fn taken(tx: &mut PgConnection, s: &Session, wanted: Option<Uuid>) -> Result<bool> {
    let Some(spot) = wanted.filter(|_| s.taken < s.capacity) else { return Ok(false) };
    let sql = "SELECT EXISTS (SELECT 1 FROM bookings.booking WHERE session_id = $1 AND spot_id = $2 AND state <> 'cancelled')";
    Ok(sqlx::query_scalar(sql).bind(s.id).bind(spot).fetch_one(tx).await?)
}

/// Gives the spot asked for, or the first free one.
async fn spot(tx: &mut PgConnection, s: &Session, wanted: Option<Uuid>) -> Result<Option<Uuid>> {
    let Some(space) = s.space_id else { return Ok(None) };
    let (picks,): (bool,) = sqlx::query_as("SELECT picks_spot FROM bookings.activity WHERE id = $1").bind(s.activity_id).fetch_one(&mut *tx).await?;
    if !picks {
        return Ok(None);
    }
    let free: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM bookings.spot p WHERE space_id = $1 AND open
           AND NOT EXISTS (SELECT 1 FROM bookings.booking WHERE session_id = $2 AND spot_id = p.id AND state <> 'cancelled') ORDER BY row_no, col_no, label",
    )
    .bind(space)
    .bind(s.id)
    .fetch_all(tx)
    .await?;
    match wanted {
        Some(id) if free.iter().any(|f| f.0 == id) => Ok(Some(id)),
        Some(_) => Err(Error::conflict("That spot has just been taken. Choose another.")),
        None => Ok(free.first().map(|f| f.0)),
    }
}

/// Marks a booking as holding a place, and takes what pays for it.
async fn seat(tx: &mut PgConnection, booking: Uuid, s: &Session, cover: Option<Cover>, wanted: Option<Uuid>) -> Result<()> {
    let spot = spot(tx, s, wanted).await?;
    let (by, pack) = match cover {
        Some(Cover::Open) => ("open", None),
        Some(Cover::Membership(_)) => ("membership", None),
        Some(Cover::Pack { id, .. }) => {
            if !rules::take(tx, id).await? {
                return Err(Error::conflict("The last session in that pack has just been used."));
            }
            ("pack", Some(id))
        }
        None => ("staff", None),
    };
    sqlx::query("UPDATE bookings.booking SET state = 'booked', spot_id = $2, covered_by = $3, pack_id = $4, pack_used = $4::uuid IS NOT NULL, updated_at = now() WHERE id = $1")
        .bind(booking)
        .bind(spot)
        .bind(by)
        .bind(pack)
        .execute(tx)
        .await
        .said()?;
    Ok(())
}

/// Whether nobody can get what is asked for, by the numbers of this session alone.
fn gone(s: &Session, b: &NewBooking) -> bool {
    s.taken >= s.capacity && (!b.or_wait || s.waiting >= s.waitlist_size)
}

fn about(s: &Session, person: Uuid) -> About {
    About { club: s.club_id, area: "classes", person: Some(person), activity: Some(s.activity_id) }
}

/// The words for somebody who has a place in this session, or waits for one.
async fn already(db: &mut PgConnection, s: &Session, person: Uuid) -> Result<Option<&'static str>> {
    let state: Option<String> = sqlx::query_scalar("SELECT state FROM bookings.booking WHERE session_id = $1 AND person_id = $2 AND state <> 'cancelled'")
        .bind(s.id)
        .bind(person)
        .fetch_optional(db)
        .await?;
    Ok(state.map(|state| if state == "waiting" { "They are already on the waitlist." } else { "They are already booked." }))
}

/// What Harbor would say to this if it decided. It changes nothing.
pub(crate) async fn would(db: &mut PgConnection, s: &Session, b: &NewBooking) -> Result<Would> {
    let no = |words: String| Would { says: "refused", words: Some(words), minor: None };
    if let Some(words) = already(db, s, b.person_id).await? {
        return Ok(no(words.into()));
    }
    let asked = ask(db, s, b.person_id, true).await?;
    if !asked.refusals.is_empty() {
        return Ok(no(asked.refusals.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" ")));
    }
    if s.taken < s.capacity {
        return Ok(Would { says: "booked", words: None, minor: None });
    }
    let open = Utc::now() <= rules::terms(db, s.activity_id, s.club_id).await?.waitlist_until(s.starts_at);
    if b.or_wait && s.waiting < s.waitlist_size && open {
        return Ok(Would { says: "waiting", words: None, minor: None });
    }
    Ok(no(format!("{} is full.", s.name)))
}

/// What Harbor would charge for giving this place up now, or for not having come. It changes nothing.
pub(crate) async fn would_cost(db: &mut PgConnection, s: &Session, b: &Place, missed: bool) -> Result<Would> {
    let terms = rules::terms(db, s.activity_id, s.club_id).await?;
    let late = b.state == "booked" && Utc::now() > terms.free_until(s.starts_at);
    let cost = match (missed, b.enrolment_id) {
        (true, None) => terms.no_show.as_str(),
        (false, _) if late => terms.late_cancel.as_str(),
        _ => "none",
    };
    Ok(match cost {
        "fee" => Would { says: "fee", words: None, minor: terms.fee_minor },
        "lose_session" => Would { says: "lose_session", words: None, minor: None },
        _ => Would { says: "free", words: None, minor: None },
    })
}

/// Refuses somebody who may not have a place, or for whom none is left. Answers what covers them, and why staff let them in.
async fn may(tx: &mut PgConnection, by: Option<&Caller>, s: &Session, b: &NewBooking) -> Result<(Option<Cover>, Option<String>)> {
    let reason = optional(&b.reason);
    if let Some(holder) = b.booked_by_id {
        if reason.is_some() {
            return Err(Error::forbidden("Only staff can let someone in with a reason."));
        }
        if !rules::books_for(tx, holder, b.person_id).await? {
            return Err(Error::forbidden("They do not hold the right to book for this person."));
        }
    }
    if let Some(words) = already(tx, s, b.person_id).await? {
        return Err(Error::conflict(words));
    }
    let asked = ask(tx, s, b.person_id, true).await?;
    let stop: Vec<&Refusal> = asked.refusals.iter().filter(|r| !(r.staff_may && reason.is_some())).collect();
    // Only staff give a reason, so nobody else gets past what stands in the way.
    if stop.is_empty() && asked.refusals.iter().any(|r| r.code == PLAN_CLOSED) {
        by.ok_or_else(|| Error::forbidden("Only somebody who is signed in can book past a closed plan."))?.person()?;
    }
    if !stop.is_empty() {
        let text = stop.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" ");
        return Err(Error::invalid("person_id", text));
    }
    if s.taken >= s.capacity {
        let terms = rules::terms(tx, s.activity_id, s.club_id).await?;
        if !b.or_wait || s.waitlist_size == 0 {
            return Err(full(&format!("{} is full.", s.name)));
        }
        if s.waiting >= s.waitlist_size {
            return Err(full(&format!("{} is full, and so is its waitlist.", s.name)));
        }
        if Utc::now() > terms.waitlist_until(s.starts_at) {
            return Err(full(&format!("{} is full, and its waitlist has closed.", s.name)));
        }
    }
    Ok((asked.cover, reason))
}

/// Books a place under this id, or joins the waitlist. The caller holds the session. `by` is empty for what was asked for
/// earlier and is done now, when nobody is signed in.
pub(crate) async fn book(tx: &mut PgConnection, by: Option<&Caller>, actor: &By, s: &Session, b: &NewBooking, id: Uuid) -> Result<()> {
    let (cover, reason) = may(tx, by, s, b).await?;
    let has_place = s.taken < s.capacity;
    // Everyone starts out waiting. Whoever finds a place is seated in the same change.
    sqlx::query(
        "INSERT INTO bookings.booking (id, session_id, person_id, booked_by_id, state, reason, waiting_since, covered_by)
         VALUES ($1, $2, $3, $4, CASE WHEN $6 THEN 'booked' ELSE 'waiting' END, $5, clock_timestamp(), NULL)",
    )
    .bind(id)
    .bind(s.id)
    .bind(b.person_id)
    .bind(b.booked_by_id.filter(|h| *h != b.person_id))
    .bind(&reason)
    .bind(has_place)
    .execute(&mut *tx)
    .await
    .said()?;
    if has_place {
        // Someone let in without cover owes nothing from a pack.
        seat(tx, id, s, cover, b.spot_id).await?;
    }
    let kind = if has_place { "booking.made" } else { "booking.waiting" };
    event(tx, actor, kind, ("booking", id), 1, json!({ "session_id": s.id, "person_id": b.person_id })).await?;
    let made = place(tx, id).await?;
    let about = json!({ "name": s.name, "starts_local": s.starts_local, "state": made.state, "reason": made.reason });
    audit(tx, actor, "booking.made", ("booking", id), Some(b.person_id), None, Some(about)).await
}

/// Books a place for somebody who asked for it themselves. What stands in the way comes back by its code, because its words
/// are written for staff. The caller holds the session.
pub(crate) async fn book_alone(tx: &mut PgConnection, actor: &By, s: &Session, b: &NewBooking) -> Result<std::result::Result<Uuid, Vec<Refusal>>> {
    let refusals = ask(tx, s, b.person_id, true).await?.refusals;
    if !refusals.is_empty() {
        return Ok(Err(refusals));
    }
    let id = Uuid::now_v7();
    book(tx, None, actor, s, b, id).await?;
    Ok(Ok(id))
}

/// Book a place for a person.
#[utoipa::path(post, path = "/v1/bookings", operation_id = "addBooking", tag = "Bookings", request_body = NewBooking,
    responses((status = 201, body = Place), (status = 202, description = "The club's current system was asked, and its answer is not here yet", body = SentRequest),
        (status = 403, body = Problem), (status = 409, description = "Full, or already booked", body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewBooking>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    let mut change = reply::begin!(&app, &caller, &headers, &body, "POST /v1/bookings");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let now = sessions::one(tx, body.session_id).await?;
    caller.need_of("bookings.write", now.club_id, "session")?;
    body.person_id = people::seen(tx, &caller, "bookings.write", body.person_id).await?;
    if let Some(holder) = body.booked_by_id {
        body.booked_by_id = Some(people::seen(tx, &caller, "bookings.write", holder).await?);
    }
    if let Way::There(link) = connected::way(tx, about(&now, body.person_id)).await? {
        let asked = classes::book(tx, &link, &now, &body, &actor, None).await?;
        return reply::finish(&app, change, &[asked]).await;
    }
    // In a rush nearly everybody comes for what is gone already. They hear it at once, and only who may still get
    // a place waits for the others.
    if gone(&now, &body) || taken(tx, &now, body.spot_id).await? {
        let now = sessions::changeable(tx, &actor, body.session_id).await?;
        may(tx, Some(&caller), &now, &body).await?;
        if now.taken < now.capacity {
            spot(tx, &now, body.spot_id).await?;
        }
    }
    not_long(tx).await?;
    let s = sessions::held(tx, &actor, body.session_id).await?;
    let id = Uuid::now_v7();
    book(tx, Some(&caller), &actor, &s, &body, id).await?;
    let made = place(tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

/// Moves people up from the waitlist while there are places, in the order they joined.
/// Someone who may no longer book is passed over and keeps their place in line. The caller holds the session.
pub async fn promote(tx: &mut PgConnection, actor: &By, session: Uuid) -> Result<usize> {
    if actor.quiet {
        return Ok(0);
    }
    let mut s = sessions::one(tx, session).await?;
    let terms = rules::terms(tx, s.activity_id, s.club_id).await?;
    if s.state != "published" || s.taken >= s.capacity || s.waiting == 0 || Utc::now() > terms.waitlist_until(s.starts_at) {
        return Ok(0);
    }
    let (_, waiting) = places(tx, &s).await?;
    let mut moved = 0;
    for w in waiting {
        if s.taken >= s.capacity {
            break;
        }
        let asked = ask(tx, &s, w.person_id, false).await?;
        if asked.refusals.iter().any(|r| !(r.staff_may && w.reason.is_some())) {
            continue;
        }
        move_up(tx, actor, &s, &w, asked.cover).await?;
        s.taken += 1;
        moved += 1;
    }
    Ok(moved)
}

async fn move_up(tx: &mut PgConnection, actor: &By, s: &Session, w: &Place, cover: Option<Cover>) -> Result<()> {
    seat(tx, w.id, s, cover, None).await?;
    sqlx::query("UPDATE bookings.booking SET promoted_at = now(), version = version + 1 WHERE id = $1").bind(w.id).execute(&mut *tx).await?;
    event(tx, actor, "booking.promoted", ("booking", w.id), w.version + 1, json!({ "session_id": s.id, "person_id": w.person_id })).await
}

/// Gives a waiting person a place now, when there is one. For staff, also after the waitlist has closed.
#[utoipa::path(post, path = "/v1/bookings/{id}/promote", operation_id = "promoteBooking", tag = "Bookings", params(("id" = Uuid, Path)),
    responses((status = 200, body = Place), (status = 409, body = Problem)))]
pub async fn promote_one(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let mut change = begin!(&app, &caller, &headers, &id, "POST /v1/bookings/{id}/promote");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let session = place(tx, id).await?.session_id;
    caller.need_of("bookings.write", sessions::one(tx, session).await?.club_id, "booking")?;
    let s = sessions::held(tx, &actor, session).await?;
    let w = place(tx, id).await?;
    if w.state != "waiting" {
        return Err(Error::conflict("They are not on the waitlist any more."));
    }
    if s.taken >= s.capacity {
        return Err(full(&format!("{} is full.", s.name)));
    }
    let asked = ask(tx, &s, w.person_id, false).await?;
    if let Some(stop) = asked.refusals.iter().find(|r| !r.staff_may) {
        return Err(Error::conflict(stop.text.clone()));
    }
    if w.reason.is_none() && asked.refusals.iter().any(|r| r.code == PLAN_CLOSED) {
        caller.person()?;
    }
    move_up(tx, &actor, &s, &w, asked.cover).await?;
    let after = place(tx, id).await?;
    let about = json!({ "name": s.name, "starts_local": s.starts_local });
    audit(tx, &actor, "booking.promoted", ("booking", id), Some(w.person_id), None, Some(about)).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Gives a session back to the pack it came from, once.
pub(super) async fn refund(tx: &mut PgConnection, booking: Uuid) -> Result<()> {
    let pack: Option<(Uuid,)> = sqlx::query_as("UPDATE bookings.booking SET pack_used = false WHERE id = $1 AND pack_used RETURNING pack_id")
        .bind(booking)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some((pack,)) = pack {
        rules::give_back(tx, pack).await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CancelBooking {
    /// Why staff let a late cancel go without its cost. Only a person can.
    pub waive: Option<String>,
}

/// Cancel a booking, or leave the waitlist. Cancelling late costs what the booking rule says, unless staff let it go.
#[utoipa::path(post, path = "/v1/bookings/{id}/cancel", operation_id = "cancelBooking", tag = "Bookings", params(("id" = Uuid, Path)), request_body = CancelBooking,
    responses((status = 200, body = Place), (status = 202, description = "The club's current system was asked, and its answer is not here yet", body = SentRequest),
        (status = 409, body = Problem)))]
pub async fn cancel(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CancelBooking>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    if optional(&body.waive).is_some() {
        caller.person()?;
    }
    let mut change = reply::begin!(&app, &caller, &headers, &body, &format!("POST /v1/bookings/{id}/cancel"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let b = place(tx, id).await?;
    let s = sessions::one(tx, b.session_id).await?;
    caller.need_of("bookings.write", s.club_id, "booking")?;
    if let Way::There(link) = connected::way(tx, about(&s, b.person_id)).await? {
        let asked = classes::cancel(tx, &link, &s, &b, &body, &actor, None).await?;
        return reply::finish(&app, change, &[asked]).await;
    }
    let s = sessions::held(tx, &actor, b.session_id).await?;
    let after = give_up(tx, &actor, &s, id, optional(&body.waive)).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Cancels a booking by the club's rules, and gives the place to the next in line. The caller holds the session.
pub(crate) async fn give_up(tx: &mut PgConnection, actor: &By, s: &Session, id: Uuid, waive: Option<String>) -> Result<Place> {
    let b = place(tx, id).await?;
    if b.state == "cancelled" {
        return Err(Error::conflict("This booking was already cancelled."));
    }
    if b.enrolment_id.is_some() {
        return Err(Error::conflict("This place comes with a program. Cancel the enrollment, or mark them as not there."));
    }
    if s.ends_at <= Utc::now() || b.state == "attended" || b.state == "no_show" {
        return Err(Error::conflict("This session has been checked in. Change whether they were there instead."));
    }
    let terms = rules::terms(tx, s.activity_id, s.club_id).await?;
    let late = b.state == "booked" && Utc::now() > terms.free_until(s.starts_at);
    let cost = if late && waive.is_none() { terms.late_cancel.as_str() } else { "none" };
    if cost != "lose_session" {
        refund(tx, id).await?;
    }
    sqlx::query(
        "UPDATE bookings.booking SET state = 'cancelled', cancelled_at = now(), late = $2, penalty = $3, fee_minor = $4, reason = coalesce($5, reason),
           version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(late)
    .bind(Some(cost).filter(|c| *c != "none"))
    .bind(terms.fee_minor.filter(|_| cost == "fee"))
    .bind(&waive)
    .execute(&mut *tx)
    .await?;
    let after = place(tx, id).await?;
    let data = json!({ "session_id": s.id, "person_id": b.person_id, "late": late, "penalty": after.penalty, "fee_minor": after.fee_minor });
    event(tx, actor, "booking.cancelled", ("booking", id), after.version, data).await?;
    let about = json!({ "name": s.name, "starts_local": s.starts_local, "late": late, "penalty": after.penalty, "reason": waive });
    audit(tx, actor, "booking.cancelled", ("booking", id), Some(b.person_id), None, Some(about)).await?;
    promote(tx, actor, s.id).await?;
    Ok(after)
}

/// Cancels everyone in a session the club called off. Nobody pays for that. Answers how many were told.
pub async fn release(tx: &mut PgConnection, actor: &By, session: Uuid) -> Result<usize> {
    let all: Vec<(Uuid, Uuid, i32)> =
        sqlx::query_as("SELECT id, person_id, version FROM bookings.booking WHERE session_id = $1 AND state <> 'cancelled' ORDER BY id")
            .bind(session)
            .fetch_all(&mut *tx)
            .await?;
    for (id, ..) in &all {
        refund(tx, *id).await?;
    }
    sqlx::query(
        "UPDATE bookings.booking SET state = 'cancelled', called_off = true, cancelled_at = now(), version = version + 1, updated_at = now()
         WHERE session_id = $1 AND state <> 'cancelled'",
    )
    .bind(session)
    .execute(&mut *tx)
    .await?;
    for (id, person, version) in &all {
        event(tx, actor, "booking.cancelled", ("booking", *id), version + 1, json!({ "session_id": session, "person_id": person, "by_club": true })).await?;
    }
    Ok(all.len())
}

/// One event for each person booked or waiting. Of a class that moves again, each is told the start they booked, which a move before
/// may have left, and no room: the one it had last was never at that start. Back at that start, they are told where it was last.
pub async fn tell(tx: &mut PgConnection, actor: &By, session: Uuid, kind: &str, data: Value) -> Result<()> {
    let all: Vec<(Uuid, Uuid, i32, bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "UPDATE bookings.booking SET version = version + 1, updated_at = now() WHERE session_id = $1 AND state IN ('booked', 'waiting')
         RETURNING id, person_id, version, state = 'waiting', moved_from",
    )
    .bind(session)
    .fetch_all(&mut *tx)
    .await?;
    let last = data["was"]["starts_at"].as_str().and_then(|t| t.parse::<DateTime<Utc>>().ok());
    for (id, person, version, waiting, booked) in all {
        let mut data = data.clone();
        if let Some(booked) = booked.filter(|b| last.is_some_and(|last| last != *b)) {
            data["was"] = json!({ "starts_at": booked });
        }
        data["waiting"] = json!(waiting);
        data["session_id"] = json!(session);
        data["person_id"] = json!(person);
        event(tx, actor, kind, ("booking", id), version, data).await?;
    }
    Ok(())
}

/// Keeps the start they booked, however often the class moves. Back at that start, nothing has changed for them.
pub async fn moved(tx: &mut PgConnection, session: Uuid, was: DateTime<Utc>, now: DateTime<Utc>) -> Result<()> {
    sqlx::query("UPDATE bookings.booking SET moved_from = nullif(coalesce(moved_from, $2), $3) WHERE session_id = $1 AND state IN ('booked', 'waiting')")
        .bind(session)
        .bind(was)
        .bind(now)
        .execute(tx)
        .await?;
    Ok(())
}

/// Ends what was done to several classes at once: one event for each person, with all that happened to their bookings.
/// `weekly` says that the classes are weeks of the same weekly classes.
pub async fn tell_together(tx: &mut PgConnection, actor: &By, weekly: bool) -> Result<()> {
    let Some(set) = actor.together.filter(|_| actor.tells && !actor.quiet) else { return Ok(()) };
    let all: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
        "SELECT (data ->> 'person_id')::uuid, array_agg(id ORDER BY id) FROM platform.outbox_event WHERE id > $1 AND data ->> 'together' = $2 AND type = ANY($3)
           AND data -> 'tell' IS DISTINCT FROM 'false' GROUP BY 1 ORDER BY 1",
    )
    .bind(set)
    .bind(set.to_string())
    .bind(&together::HELD[..])
    .fetch_all(&mut *tx)
    .await?;
    for (person, events) in all {
        event(tx, actor, together::ENDED, ("person", person), 1, json!({ "events": events, "weekly": weekly })).await?;
    }
    Ok(())
}

/// After a change of room the old spots mean nothing, so everyone gets one in the new room, in the order they booked.
pub async fn reseat(tx: &mut PgConnection, session: Uuid) -> Result<()> {
    let all: Vec<(Uuid,)> =
        sqlx::query_as("UPDATE bookings.booking SET spot_id = NULL WHERE session_id = $1 AND state <> 'cancelled' AND spot_id IS NOT NULL RETURNING id")
            .bind(session)
            .fetch_all(&mut *tx)
            .await?;
    let s = sessions::one(tx, session).await?;
    let mut ids: Vec<Uuid> = all.into_iter().map(|r| r.0).collect();
    ids.sort();
    for id in ids {
        let spot = spot(tx, &s, None).await?;
        sqlx::query("UPDATE bookings.booking SET spot_id = $2 WHERE id = $1").bind(id).bind(spot).execute(&mut *tx).await.said()?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SpotChoice {
    pub spot_id: Uuid,
}

/// Move someone to another seat, bike or mat.
#[utoipa::path(post, path = "/v1/bookings/{id}/spot", operation_id = "chooseSpot", tag = "Bookings", params(("id" = Uuid, Path)), request_body = SpotChoice,
    responses((status = 200, body = Place), (status = 409, body = Problem)))]
pub async fn choose_spot(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SpotChoice>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/bookings/{id}/spot"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let session = place(tx, id).await?.session_id;
    caller.need_of("bookings.write", sessions::one(tx, session).await?.club_id, "booking")?;
    let s = sessions::held(tx, &actor, session).await?;
    let b = place(tx, id).await?;
    if b.state != "booked" && b.state != "attended" {
        return Err(Error::conflict("They have no place in this session."));
    }
    if b.spot_id != Some(body.spot_id) {
        let to = spot(tx, &s, Some(body.spot_id)).await?;
        sqlx::query("UPDATE bookings.booking SET spot_id = $2, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(to)
            .execute(&mut **tx)
            .await
            .said()?;
        let about = json!({ "name": s.name, "starts_local": s.starts_local });
        audit(tx, &actor, "booking.spot_changed", ("booking", id), Some(b.person_id), None, Some(about)).await?;
        event(tx, &actor, "booking.spot_changed", ("booking", id), b.version + 1, json!({ "session_id": s.id, "person_id": b.person_id })).await?;
    }
    let after = place(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Mark {
    pub booking_id: Uuid,
    /// `attended`, `no_show`, or `booked` to undo either.
    pub state: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Marks {
    pub marks: Vec<Mark>,
}

/// Check people in, or mark them as not there.
#[utoipa::path(post, path = "/v1/schedule/sessions/{id}/attendance", operation_id = "markAttendance", tag = "Bookings", params(("id" = Uuid, Path)), request_body = Marks,
    responses((status = 200, body = [Place]), (status = 202, description = "The club's current system was asked, and an answer is not here yet", body = [SentRequest]),
        (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn attendance(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Marks>) -> Result<Answer> {
    caller.need_any(&["bookings.write", "schedule.own"])?;
    let Json(body) = body?;
    let mut change = reply::begin!(&app, &caller, &headers, &body, &format!("POST /v1/schedule/sessions/{id}/attendance"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let s = sessions::one(tx, id).await?;
    super::need_session(tx, &caller, "bookings.write", s.club_id, id).await?;
    if let Some(m) = body.marks.iter().find(|m| !["attended", "no_show", "booked"].contains(&m.state.as_str())) {
        return Err(Error::invalid("state", format!("Mark them as attended, no_show or booked, not as {}.", m.state)));
    }
    let club = About { person: None, ..about(&s, id) };
    if !body.marks.is_empty()
        && let Way::There(link) = connected::way(tx, club).await?
    {
        let mut asked = Vec::new();
        for m in &body.marks {
            let b = place(tx, m.booking_id).await?;
            if b.session_id != id {
                return Err(Error::conflict(format!("{} {} has no place in this session.", b.first_name, b.last_name)));
            }
            if b.state != m.state {
                asked.push(classes::came(tx, &link, &s, &b, m, &actor).await?);
            }
        }
        if !asked.is_empty() {
            return reply::finish(&app, change, &asked).await;
        }
        let (roster, _) = places(tx, &s).await?;
        return change.finish(&app, Answer::new(StatusCode::OK, s.version, &roster)?).await;
    }
    let s = sessions::held(tx, &actor, id).await?;
    for m in &body.marks {
        mark(tx, &actor, &s, m).await?;
    }
    let (roster, _) = places(tx, &s).await?;
    let answer = Answer::new(StatusCode::OK, s.version, &roster)?;
    change.finish(&app, answer).await
}

/// Notes that somebody came or did not, with what the club's rules make of it. The caller holds the session.
pub(crate) async fn mark(tx: &mut PgConnection, actor: &By, s: &Session, m: &Mark) -> Result<()> {
    if s.state != "published" {
        return Err(Error::conflict("Only a published session can be checked in."));
    }
    let terms = rules::terms(tx, s.activity_id, s.club_id).await?;
    let b = place(tx, m.booking_id).await?;
    if b.session_id != s.id || !["attended", "no_show", "booked"].contains(&b.state.as_str()) {
        return Err(Error::conflict(format!("{} {} has no place in this session.", b.first_name, b.last_name)));
    }
    if b.state == m.state {
        return Ok(());
    }
    if m.state == "no_show" && Utc::now() < s.starts_at {
        return Err(Error::conflict("The session has not started, so nobody has missed it yet."));
    }
    let cost = if m.state == "no_show" && b.enrolment_id.is_none() { terms.no_show.as_str() } else { "none" };
    if m.state == "no_show" && cost != "lose_session" {
        refund(tx, b.id).await?;
    } else {
        // Taken again when it had been given back for a missed session.
        let again: Option<(Uuid,)> = sqlx::query_as("SELECT pack_id FROM bookings.booking WHERE id = $1 AND pack_id IS NOT NULL AND NOT pack_used")
            .bind(b.id)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some((pack,)) = again
            && rules::take(tx, pack).await?
        {
            sqlx::query("UPDATE bookings.booking SET pack_used = true WHERE id = $1").bind(b.id).execute(&mut *tx).await?;
        }
    }
    sqlx::query("UPDATE bookings.booking SET state = $2, penalty = $3, fee_minor = $4, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(b.id)
        .bind(&m.state)
        .bind(Some(cost).filter(|c| *c != "none"))
        .bind(terms.fee_minor.filter(|_| cost == "fee"))
        .execute(&mut *tx)
        .await?;
    let kind = match m.state.as_str() {
        "attended" => "booking.attended",
        "no_show" => "booking.missed",
        _ => "booking.attendance_undone",
    };
    let data = json!({ "session_id": s.id, "person_id": b.person_id, "penalty": Some(cost).filter(|c| *c != "none") });
    event(tx, actor, kind, ("booking", b.id), b.version + 1, data).await?;
    audit(tx, actor, kind, ("booking", b.id), Some(b.person_id), None, Some(json!({ "name": s.name, "starts_local": s.starts_local }))).await?;
    Ok(())
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PersonBooking {
    pub id: Uuid,
    pub session_id: Uuid,
    pub name: String,
    pub group_id: Uuid,
    pub club: String,
    pub space: Option<String>,
    pub instructor: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub starts_local: String,
    pub minutes: i32,
    pub state: String,
    pub spot: Option<String>,
    pub enrolment_id: Option<Uuid>,
    /// Their place in the waitlist, from 1. Empty when another system keeps the line and did not say it in the last day.
    pub waitlist_position: Option<i64>,
    /// When another system said that place. Empty when Harbor keeps the line.
    pub waitlist_told_at: Option<DateTime<Utc>>,
    pub late: bool,
    pub penalty: Option<String>,
    /// Cancelling after this has a cost.
    pub free_until: DateTime<Utc>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PackLeft {
    pub id: Uuid,
    pub name: String,
    pub sessions: i32,
    pub used: i32,
    pub expires_on: Option<NaiveDate>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LevelPassed {
    pub name: String,
    pub group: String,
    pub passed_on: NaiveDate,
    pub recorded_by: String,
}

#[derive(Serialize, ToSchema)]
pub struct PersonBookings {
    pub upcoming: Vec<PersonBooking>,
    /// The last twenty, newest first.
    pub past: Vec<PersonBooking>,
    pub packs: Vec<PackLeft>,
    pub levels: Vec<LevelPassed>,
}

/// What a person has booked, and what they came to.
#[utoipa::path(get, path = "/v1/people/{id}/bookings", operation_id = "listPersonBookings", tag = "Bookings", params(("id" = Uuid, Path)),
    responses((status = 200, body = PersonBookings)))]
pub async fn of_person(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PersonBookings>> {
    let clubs = caller.clubs("schedule.read")?;
    // The few to show are chosen first, from this person's bookings alone. Joined all at once, the database reads every session of every club.
    let rows = |which: &str, order: &str, limit: u8| {
        fixed(format!(
            "WITH few AS MATERIALIZED (SELECT b.id FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
         WHERE b.person_id = $1 AND ($2::uuid[] IS NULL OR s.club_id = ANY($2)) AND {which} ORDER BY {order} LIMIT {limit})
       SELECT b.id, b.session_id, coalesce(s.title, o.name, a.name) AS name, a.group_id, c.name AS club, sp.name AS space,
         (SELECT i.name FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id
          WHERE st.session_id = s.id AND st.removed_at IS NULL ORDER BY st.role = 'assistant', st.created_at LIMIT 1) AS instructor,
         s.starts_at, to_char(s.starts_at AT TIME ZONE c.time_zone, 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, (extract(epoch FROM s.ends_at - s.starts_at) / 60)::int AS minutes,
         b.state, (SELECT label FROM bookings.spot WHERE id = b.spot_id) AS spot, b.enrolment_id,
         l.waitlist_position, l.waitlist_told_at,
         b.late, b.penalty, s.starts_at - make_interval(mins => r.cancel_minutes) AS free_until
       FROM few JOIN bookings.booking b ON b.id = few.id JOIN bookings.session s ON s.id = b.session_id
       JOIN bookings.activity_at a ON a.id = s.activity_id AND a.club_id = s.club_id
       JOIN bookings.booking_rule r ON r.id = a.rule_id JOIN platform.club c ON c.id = s.club_id
       LEFT JOIN bookings.space sp ON sp.id = s.space_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
       LEFT JOIN LATERAL bookings.place_in_line(b.id) l ON true
       ORDER BY {order}"
        ))
    };
    let mut db = app.pool.acquire().await?;
    let id = people::seen(&mut db, &caller, "schedule.read", id).await?;
    let upcoming =
        sqlx::query_as(rows("s.ends_at > now() AND b.state <> 'cancelled'", "s.starts_at, b.id", 50)).bind(id).bind(&clubs).fetch_all(&mut *db).await?;
    let past = sqlx::query_as(rows("(s.ends_at <= now() OR (b.state = 'cancelled' AND b.late))", "s.starts_at DESC, b.id", 20))
        .bind(id)
        .bind(&clubs)
        .fetch_all(&mut *db)
        .await?;
    let packs = sqlx::query_as(
        "SELECT id, name, sessions, used, expires_on FROM bookings.pack WHERE person_id = $1 AND used < sessions AND (expires_on IS NULL OR expires_on >= platform.today(NULL)) ORDER BY expires_on NULLS LAST, id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let levels = sqlx::query_as(
        "SELECT l.name, g.name AS \"group\", p.passed_on, p.recorded_by FROM bookings.person_level p JOIN bookings.level l ON l.id = p.level_id
         JOIN bookings.activity_group g ON g.id = l.group_id WHERE p.person_id = $1 ORDER BY g.name, l.rank DESC",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(PersonBookings { upcoming, past, packs, levels }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OpeningFind {
    pub activity_id: Uuid,
    pub club_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub instructor_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct Opening {
    pub instructor_id: Uuid,
    pub instructor: String,
    pub starts_local: String,
    pub starts_at: DateTime<Utc>,
}

/// How far apart the starts on offer are.
const STEP: i64 = 30;

/// When an appointment can be booked: inside an instructor's bookable hours, while they are free and qualified. 14 days at most.
#[utoipa::path(get, path = "/v1/appointments/openings", operation_id = "listOpenings", tag = "Bookings", params(OpeningFind),
    responses((status = 200, body = [Opening]), (status = 422, body = Problem)))]
pub async fn openings(State(app): State<App>, caller: Caller, Query(q): Query<OpeningFind>) -> Result<Json<Vec<Opening>>> {
    caller.need_at("schedule.read", q.club_id)?;
    if q.to < q.from || (q.to - q.from).num_days() > 14 {
        return Err(Error::invalid("to", "Ask for 1 to 14 days at a time."));
    }
    let mut db = app.pool.acquire().await?;
    let site = site(&mut db, q.club_id).await?;
    let minutes = appointment(&mut db, q.activity_id, q.club_id).await?;
    let hours: Vec<(Uuid, String, i32, NaiveTime, NaiveTime)> = sqlx::query_as(
        "SELECT i.id, i.name, h.weekday, h.from_time, h.to_time FROM bookings.instructor_hours h JOIN bookings.instructor i ON i.id = h.instructor_id
         WHERE h.club_id = $1 AND h.ended_at IS NULL AND i.state = 'active' AND ($2::uuid IS NULL OR i.id = $2) ORDER BY i.name, i.id, h.from_time",
    )
    .bind(q.club_id)
    .bind(q.instructor_id)
    .fetch_all(&mut *db)
    .await?;
    let (from, to) = time::span(site.zone, q.from, q.to);
    let busy: Vec<(Uuid, DateTime<Utc>, DateTime<Utc>)> =
        sqlx::query_as("SELECT instructor_id, lower(during), upper(during) FROM bookings.instructor_use WHERE live AND during && tstzrange($1, $2)")
            .bind(from)
            .bind(to)
            .fetch_all(&mut *db)
            .await?;
    let mut out = Vec::new();
    for date in q.from.iter_days().take_while(|d| *d <= q.to) {
        for (id, name, weekday, opens, closes) in &hours {
            if *weekday != time::weekday(date) || instructors::not_qualified(&mut db, *id, q.activity_id, q.club_id, date).await?.is_some() {
                continue;
            }
            let (mut at, last) = (date.and_time(*opens), date.and_time(*closes) - Duration::minutes(minutes.into()));
            while at <= last {
                let starts = time::moment(site.zone, at);
                let ends = starts + Duration::minutes(minutes.into());
                if starts > Utc::now() && !busy.iter().any(|(who, a, b)| who == id && *a < ends && *b > starts) {
                    out.push(Opening { instructor_id: *id, instructor: name.clone(), starts_local: time::write(site.zone, starts), starts_at: starts });
                }
                at += Duration::minutes(STEP);
            }
        }
    }
    out.sort_by(|a, b| (a.starts_at, &a.instructor).cmp(&(b.starts_at, &b.instructor)));
    Ok(Json(out))
}

/// The length of an appointment, once it is sure this is one.
async fn appointment(db: &mut PgConnection, activity: Uuid, club: Uuid) -> Result<i32> {
    let row: Option<(i32, String, bool)> = sqlx::query_as("SELECT minutes, books, offered FROM bookings.activity_at WHERE id = $1 AND club_id = $2")
        .bind(activity)
        .bind(club)
        .fetch_optional(db)
        .await?;
    match row {
        Some((minutes, books, true)) if books == "time" => Ok(minutes),
        Some(_) => Err(Error::invalid("activity_id", "This is not booked by appointment here.")),
        None => Err(Error::invalid("activity_id", "There is no such activity.")),
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewAppointment {
    pub activity_id: Uuid,
    pub club_id: Uuid,
    pub instructor_id: Uuid,
    pub person_id: Uuid,
    pub booked_by_id: Option<Uuid>,
    pub starts_local: String,
    pub space_id: Option<Uuid>,
    /// Lets staff book outside the bookable hours, or someone the rules would refuse.
    pub reason: Option<String>,
}

/// Book an instructor's time.
#[utoipa::path(post, path = "/v1/appointments", operation_id = "bookAppointment", tag = "Bookings", request_body = NewAppointment,
    responses((status = 201, body = Place), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn book_appointment(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewAppointment>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    caller.need_at("bookings.write", body.club_id)?;
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/appointments");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    body.person_id = people::seen(tx, &caller, "bookings.write", body.person_id).await?;
    if let Some(holder) = body.booked_by_id {
        body.booked_by_id = Some(people::seen(tx, &caller, "bookings.write", holder).await?);
    }
    lock_schedule(tx, body.club_id).await?;
    lock_instructors(tx, &[body.instructor_id]).await?;
    let site = site(tx, body.club_id).await?;
    let minutes = appointment(tx, body.activity_id, body.club_id).await?;
    let local = time::read("starts_local", &body.starts_local)?;
    let starts = time::moment(site.zone, local);
    if starts <= Utc::now() {
        return Err(Error::invalid("starts_local", "This time has passed."));
    }
    let reason = optional(&body.reason);
    let ends = local + Duration::minutes(minutes.into());
    let (open,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM bookings.instructor_hours WHERE instructor_id = $1 AND club_id = $2 AND ended_at IS NULL AND weekday = $3 AND from_time <= $4 AND to_time >= $5)",
    )
    .bind(body.instructor_id)
    .bind(body.club_id)
    .bind(time::weekday(local.date()))
    .bind(local.time())
    .bind(ends.time())
    .fetch_one(&mut **tx)
    .await?;
    if (!open || ends.date() != local.date()) && reason.is_none() {
        return Err(Error::invalid("starts_local", "This is outside the hours they can be booked."));
    }
    let staff = vec![Assign { instructor_id: body.instructor_id, role: None, reason: None }];
    let make = Make { space_id: body.space_id, staff, publish: true, ..Make::new(body.activity_id, starts) };
    let session = sessions::make(tx, &actor, &site, &make).await?;
    let s = sessions::held(tx, &actor, session).await?;
    let ask = NewBooking { session_id: session, person_id: body.person_id, booked_by_id: body.booked_by_id, spot_id: None, or_wait: false, reason };
    let id = Uuid::now_v7();
    book(tx, Some(&caller), &actor, &s, &ask, id).await?;
    let made = place(tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}
