//! Classes and bookings as a member reads them.
//!
//! What is written for staff stays with staff: notes, why somebody may not book, why a class was cancelled, and who else is in it.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::money;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::Member;
use super::me::{acts_for, may};
use super::parts::{Asker, Class, MemberBooking, When};
use super::public::club_today;
use crate::access::Club;
use crate::app::App;
use crate::content::find::{self, ClubDay};
use crate::db::{fixed, not_long};
use crate::documents::{self, ForClass};
use crate::error::{Error, Problem, Result};
use crate::schedule::By;
use crate::schedule::bookings::{self, NewBooking, Refusal};
use crate::schedule::coach_card::COACH;
use crate::schedule::rules::{self, Asks, Cover, Holds, Terms};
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
     teacher.name AS coach, CASE WHEN teacher.shown THEN teacher.member_text END AS coach_text,
     CASE WHEN teacher.shown THEN substr(teacher.photo, 8)::uuid END AS coach_photo,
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
    coach_text: Option<String>,
    coach_photo: Option<Uuid>,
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
    club_id: Uuid,
    club: String,
    time_zone: String,
    currency: String,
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
    moved_from: Option<DateTime<Utc>>,
    called_off: bool,
    #[sqlx(flatten)]
    shown: Shown,
}

/// Members read the first name of a coach and the letter their last name begins with.
pub(crate) fn coach(name: &str) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = *words.first()?;
    Some(match words.last().and_then(|w| w.chars().next()) {
        Some(letter) if words.len() > 1 => format!("{first} {}.", letter.to_uppercase()),
        _ => first.into(),
    })
}

/// A class, with the ages it is for and what a place in it can cost.
#[derive(Serialize, ToSchema)]
pub struct MemberClass {
    #[serde(flatten)]
    class: Class,
    min_age: Option<i32>,
    max_age: Option<i32>,
    /// Until when a place can be given up at no cost. Nothing when it never has one.
    free_until: Option<DateTime<Utc>>,
    late_cost: Option<String>,
    missed_cost: Option<String>,
    /// A few words of the coach, when the coach agreed and the club shows them.
    coach_text: Option<String>,
    /// The same for the photo, for `/v1/me/coach-photos/{id}`.
    coach_photo: Option<Uuid>,
}

impl ClassRow {
    /// What cancelling late and not coming cost, in words. Without knowing whose place it is, it says for whom a session is lost.
    fn costs(&self, from_pack: Option<bool>) -> (Option<String>, Option<String>) {
        let (terms, currency) = (&self.shown.terms, self.currency.as_str());
        let cost = |what: &str, act: &str| match (what, terms.fee_minor, from_pack) {
            // What another system asks is not known here.
            _ if self.shown.kept_elsewhere => None,
            ("fee", Some(fee), _) => Some(format!("{act} costs {} {currency}.", money::format(fee, currency))),
            ("lose_session", _, None) => Some(format!("{act} uses up the session if you book with a pack.")),
            ("lose_session", _, Some(true)) => Some(format!("{act} uses up a visit.")),
            _ => None,
        };
        let (late, missed) = (terms.late_cancel.as_str(), terms.no_show.as_str());
        if late == missed { (cost(late, "Cancelling late or not coming"), None) } else { (cost(late, "Cancelling late"), cost(missed, "Not coming")) }
    }

    fn seen(self, now: DateTime<Utc>) -> Result<MemberClass> {
        let (late_cost, missed_cost) = self.costs(None);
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
        let free_until = late_cost.is_some().then(|| s.terms.free_until(starts));
        let (coach_text, coach_photo) = (s.coach_text.clone(), s.coach_photo);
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
        Ok(MemberClass { class, min_age: self.min_age, max_age: self.max_age, free_until, late_cost, missed_cost, coach_text, coach_photo })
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
            // Without a pack there is nothing to lose.
            _ => None,
        };
        // Once it was given up or has begun, the old time is no news.
        let ahead = ["booked", "waiting"].contains(&self.state.as_str()) && now < self.shown.starts_at;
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
            free_until: ["fee", "lose_session"].contains(&asks).then(|| terms.free_until(self.shown.starts_at)),
            late_cost,
            can_cancel,
            moved_from: self.moved_from.filter(|_| ahead),
            cancelled_by_club: self.called_off,
            coach_text: self.shown.coach_text,
            coach_photo: self.shown.coach_photo,
            name: self.name,
            time_zone: self.time_zone,
            room: self.shown.room,
        }
    }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberClub {
    id: Uuid,
    name: String,
    time_zone: String,
}

/// The clubs whose classes a member can look at.
#[utoipa::path(get, path = "/v1/me/clubs", operation_id = "listMyClubs", tag = "Me", responses((status = 200, body = [MemberClub]), (status = 401, body = Problem)))]
pub async fn clubs(State(app): State<App>, me: Member) -> Result<Json<Vec<MemberClub>>> {
    me.asks("bookings")?;
    let clubs =
        sqlx::query_as("SELECT id, name, time_zone FROM platform.club WHERE state = 'open' AND ($1::uuid[] IS NULL OR id = ANY($1)) ORDER BY lower(name), id");
    Ok(Json(clubs.bind(&me.site.clubs).fetch_all(&app.pool).await?))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Find {
    club_id: Uuid,
    /// Leave out for today.
    from: Option<NaiveDate>,
    /// At most 30 days later. Leave out for a week.
    to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct MemberTimetable {
    from: NaiveDate,
    to: NaiveDate,
    classes: Vec<MemberClass>,
}

/// The classes of a club, from one day to another, both included.
#[utoipa::path(get, path = "/v1/me/classes", operation_id = "listMyClasses", tag = "Me", params(Find),
    responses((status = 200, body = MemberTimetable), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn list(State(app): State<App>, me: Member, Query(q): Query<Find>) -> Result<Json<MemberTimetable>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let (_, today) = club_today(&mut db, &me.site, q.club_id).await?;
    let from = q.from.unwrap_or(today);
    let to = q.to.unwrap_or(from + Days::new(6));
    if to < from || (to - from).num_days() >= MOST_DAYS {
        return Err(Error::invalid("to", format!("Choose a last day within {} days of the first.", MOST_DAYS - 1)));
    }
    let classes = between(&mut db, q.club_id, from, to).await?;
    Ok(Json(MemberTimetable { from, to, classes }))
}

async fn between(db: &mut PgConnection, club: Uuid, from: NaiveDate, to: NaiveDate) -> Result<Vec<MemberClass>> {
    let rest = "s.club_id = $1 AND s.on_date BETWEEN $2 AND $3";
    let rows: Vec<ClassRow> = sqlx::query_as(fixed(class_rows(rest))).bind(club).bind(from).bind(to).fetch_all(db).await?;
    let now = Utc::now();
    rows.into_iter().map(|r| r.seen(now)).collect()
}

/// The classes that match and that anybody may see, earliest first.
fn class_rows(rest: &str) -> String {
    let kept = sessions::kept_there();
    format!(
        "SELECT s.id, coalesce(s.title, a.name) AS name, g.name AS group_name, a.description, s.on_date, s.capacity, s.taken, s.waitlist_size, s.waiting, t.min_age, t.max_age,
           s.club_id, c.name AS club, c.time_zone, c.currency::text AS currency, {kept} AS kept_elsewhere, {SHOWN}
         FROM {FROM} {COACH} JOIN bookings.activity_group g ON g.id = a.group_id JOIN platform.club c ON c.id = s.club_id
         WHERE {rest} AND {SEEN} ORDER BY s.starts_at, lower(coalesce(s.title, a.name)), s.id"
    )
}

/// The hours and the address of a club today, as the club wrote them. Nothing stands for what it never wrote.
#[utoipa::path(get, path = "/v1/me/clubs/{id}/today", operation_id = "readMyClubToday", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = ClubDay), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn club_day(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Json<ClubDay>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let (_, today) = club_today(&mut db, &me.site, id).await?;
    Ok(Json(find::club_day(&mut db, id, today).await?))
}

/// Whether somebody could have a place in a class, however full it is.
#[derive(Serialize, ToSchema)]
pub struct ClassCover {
    person_id: Uuid,
    covered: bool,
    /// What the place goes on, for a page to show.
    #[schema(example = "Family membership")]
    by: Option<String>,
    /// What stands in the way, and what to do about it.
    why: Option<String>,
    /// What it costs this person to cancel late, by what the place goes on. Nothing when it costs them nothing.
    #[schema(example = "Cancelling late uses up a visit.")]
    late_cost: Option<String>,
    /// The same for not coming, where that is not said with it.
    missed_cost: Option<String>,
    /// The documents this member has to sign for them before the place can be booked.
    sign_first: Vec<String>,
}

/// For the member and each child they may book for: what covers one class, or why it does not. Nobody else is in it.
#[utoipa::path(get, path = "/v1/me/classes/{id}/cover", operation_id = "readMyClassCover", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = [ClassCover]), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn cover(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Json<Vec<ClassCover>>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let club = club_of(&mut db, id).await?.ok_or_else(|| Error::not_found("class"))?;
    me.site.shows(club)?;
    let s = sessions::one(&mut db, id).await?;
    let class: ClassRow = sqlx::query_as(fixed(class_rows("s.id = $1"))).bind(id).fetch_one(&mut *db).await?;
    let signs = acts_for(&mut db, &me, "sign_for").await?;
    let mut all = Vec::new();
    for person in acts_for(&mut db, &me, "book_for").await? {
        let (cover, stop) = bookings::standing(&mut db, &s, person).await?;
        let (mut why, mut sign_first) = (None, Vec::new());
        if stop.iter().any(|r| r.code != "document") {
            why = Some(refused(&stop, person == me.id).to_string());
        } else if !stop.is_empty() && signs.contains(&person) {
            let asks = ForClass { activity_id: s.activity_id, day: s.on_date };
            let today = Club::read(&mut db, club).await?.today();
            sign_first = documents::before_class(&mut db, club, person, asks, today).await?.0.into_iter().map(|p| p.title).collect();
        } else if !stop.is_empty() {
            why = Some("Somebody who may sign for them has to sign a paper first.".into());
        }
        let cover = cover.filter(|_| why.is_none());
        let (late_cost, missed_cost) = cover.as_ref().map(|c| class.costs(Some(matches!(c, Cover::Pack { .. })))).unwrap_or_default();
        let by = cover.map(|c| match c {
            Cover::Open => "Nothing to pay".into(),
            Cover::Membership(plan) if plan.to_lowercase().contains("membership") => plan,
            Cover::Membership(plan) => format!("{plan} membership"),
            Cover::Pack { name, left, .. } => format!("{name}, {left} left"),
        });
        all.push(ClassCover { person_id: person, covered: why.is_none(), by, why, late_cost, missed_cost, sign_first });
    }
    Ok(Json(all))
}

/// How many days one question about what fits may be for.
const FITS_DAYS: i64 = 14;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FitsFind {
    club_id: Uuid,
    /// The member, or a child they may book for. Leave out for the member.
    person_id: Option<Uuid>,
    /// Leave out for today.
    from: Option<NaiveDate>,
    /// At most 13 days later. Leave out for a week.
    to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct FittingClasses {
    class_ids: Vec<Uuid>,
}

#[derive(FromRow)]
struct Wants {
    id: Uuid,
    on_date: NaiveDate,
    starts_at: DateTime<Utc>,
    min_age: Option<i32>,
    max_age: Option<i32>,
    entitlement: Option<String>,
    who: String,
    /// Another system decides, and says no itself when it comes to it.
    there: bool,
}

/// The classes of some days that are for one person: of their age, and covered by what they have. A class that is full, or cannot be
/// booked yet, is among them.
#[utoipa::path(get, path = "/v1/me/classes/fits", operation_id = "listMyFittingClasses", tag = "Me", params(FitsFind),
    responses((status = 200, body = FittingClasses), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn fits(State(app): State<App>, me: Member, Query(q): Query<FitsFind>) -> Result<Json<FittingClasses>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let (_, today) = club_today(&mut db, &me.site, q.club_id).await?;
    let from = q.from.unwrap_or(today);
    let to = q.to.unwrap_or(from + Days::new(6));
    if to < from || (to - from).num_days() >= FITS_DAYS {
        return Err(Error::invalid("to", format!("Choose a last day within {} days of the first.", FITS_DAYS - 1)));
    }
    let person = q.person_id.unwrap_or(me.id);
    may(&mut db, &me, person, "book_for").await?;
    let (name, born): (String, Option<NaiveDate>) =
        sqlx::query_as("SELECT first_name, birth_date FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
    let holds = Holds::read(&mut db, person, q.club_id).await?;
    let rows: Vec<Wants> = sqlx::query_as(fixed(format!(
        "SELECT s.id, s.on_date, s.starts_at, t.min_age, t.max_age, t.entitlement, r.who,
           (EXISTS (SELECT 1 FROM platform.connected k WHERE k.club_id = s.club_id AND 'classes' = ANY(k.areas)) AND platform.runner(s.club_id, 'classes', NULL, s.activity_id) = 'there') IS TRUE AS there
         FROM {FROM} WHERE s.club_id = $1 AND s.on_date BETWEEN $2 AND $3 AND {SEEN} ORDER BY s.starts_at, s.id"
    )))
    .bind(q.club_id)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *db)
    .await?;
    let for_them = |c: &Wants| {
        let asks = Asks { who: &c.who, entitlement: c.entitlement.as_deref(), on: c.on_date, starts_at: c.starts_at };
        c.there || (c.who != "staff" && rules::other_ages(c.min_age, c.max_age, born, c.on_date, &name).is_none() && holds.cover(&asks, &name).1.is_none())
    };
    Ok(Json(FittingClasses { class_ids: rows.iter().filter(|c| for_them(c)).map(|c| c.id).collect() }))
}

/// A class the member came to again and again, and the next one of it they have not booked.
#[derive(Serialize, ToSchema)]
pub struct UsualClass {
    club_id: Uuid,
    club: String,
    time_zone: String,
    class: MemberClass,
}

/// At most this many, each of another kind.
const USUAL: usize = 4;

/// The classes the member usually takes: what they came to at least twice in ninety days on the same weekday at the same time.
/// Of each kind it is the one they came to most, with its next date in the two weeks ahead that can be booked.
#[utoipa::path(get, path = "/v1/me/usual-classes", operation_id = "listMyUsualClasses", tag = "Me", responses((status = 200, body = [UsualClass]), (status = 401, body = Problem)))]
pub async fn usual(State(app): State<App>, me: Member) -> Result<Json<Vec<UsualClass>>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let next: Vec<Uuid> = sqlx::query_scalar(
        "WITH came AS (
           SELECT s.activity_id, s.club_id, extract(isodow FROM s.on_date) AS day, platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time AS at, count(*) AS times, max(s.starts_at) AS last
           FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id
           WHERE b.person_id = $1 AND b.state = 'attended' AND s.offering_id IS NULL AND s.starts_at > now() - interval '90 days' AND c.state = 'open' AND ($2::uuid[] IS NULL OR s.club_id = ANY($2))
           GROUP BY 1, 2, 3, 4 HAVING count(*) >= 2),
         most AS (SELECT DISTINCT ON (activity_id) * FROM came ORDER BY activity_id, times DESC, last DESC)
         SELECT n.id FROM most m CROSS JOIN LATERAL (
           SELECT s.id FROM bookings.session s JOIN platform.club c ON c.id = s.club_id
           WHERE s.activity_id = m.activity_id AND s.club_id = m.club_id AND s.state = 'published' AND s.offering_id IS NULL AND s.starts_at > now() AND s.starts_at < now() + interval '14 days'
             AND extract(isodow FROM s.on_date) = m.day AND platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time = m.at
             AND NOT EXISTS (SELECT 1 FROM bookings.booking b WHERE b.session_id = s.id AND b.person_id = $1 AND b.state <> 'cancelled')
           ORDER BY s.starts_at LIMIT 1) n
         ORDER BY m.times DESC, m.last DESC",
    )
    .bind(me.id)
    .bind(&me.site.clubs)
    .fetch_all(&mut *db)
    .await?;
    let mut rows: Vec<ClassRow> = sqlx::query_as(fixed(class_rows("s.id = ANY($1)"))).bind(&next).fetch_all(&mut *db).await?;
    rows.sort_by_key(|r| next.iter().position(|id| *id == r.id));
    let now = Utc::now();
    let mut usual = Vec::new();
    for r in rows {
        let (club_id, club, time_zone) = (r.club_id, r.club.clone(), r.time_zone.clone());
        let class = r.seen(now)?;
        if usual.len() < USUAL && ["open", "waitlist"].contains(&class.class.state.as_str()) {
            usual.push(UsualClass { club_id, club, time_zone, class });
        }
    }
    Ok(Json(usual))
}

/// The same for somebody nothing is known about.
pub async fn timetable(db: &mut PgConnection, club: Uuid, from: NaiveDate, to: NaiveDate) -> Result<Vec<Class>> {
    Ok(between(db, club, from, to).await?.into_iter().map(|c| c.class).collect())
}

/// The bookings that match, in an order of their own.
fn booking_rows(rest: &str) -> String {
    let kept = sessions::kept_there();
    format!(
        "SELECT b.id, b.person_id, b.session_id, coalesce(s.title, o.name, a.name) AS name, s.club_id, c.time_zone, c.currency::text AS currency, b.state,
           l.waitlist_position::int AS in_line, l.waitlist_told_at AS in_line_at,
           b.pack_used AS from_pack, b.enrolment_id IS NOT NULL AS in_program, b.moved_from, b.called_off, {kept} AS kept_elsewhere, {SHOWN}
         FROM bookings.booking b JOIN ({FROM} {COACH}) ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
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
        "b.person_id = ANY($1) AND {ahead} ((s.ends_at > now() AND b.state <> 'cancelled') OR (b.called_off AND s.on_date >= platform.today(s.club_id)))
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

/// The club of a class, and what is asked before it is booked.
pub async fn asks_at(db: &mut PgConnection, class: Uuid) -> Result<(Uuid, ForClass)> {
    let row: Option<(Uuid, Uuid, NaiveDate)> =
        sqlx::query_as(fixed(format!("SELECT s.club_id, s.activity_id, s.on_date FROM bookings.session s WHERE s.id = $1 AND {SEEN}")))
            .bind(class)
            .fetch_optional(db)
            .await?;
    let (club, activity_id, day) = row.ok_or_else(|| Error::not_found("class"))?;
    Ok((club, ForClass { activity_id, day }))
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
    // The page offers to sign it, which only helps when nothing else stands in the way.
    if stop.iter().all(|r| r.code == "document") {
        return Error::because(409, "sign_first", "There is a paper to sign before this class.");
    }
    let mut said: Vec<&str> = Vec::new();
    for r in stop {
        let text = match r.code.as_str() {
            "planned" | "program" => return Error::not_found("class"),
            "cancelled" => return Error::conflict("This class was cancelled."),
            "over" | "too_late" => return Error::conflict("Booking for this class has closed."),
            "not_open" | "booking_not_open" => return Error::conflict("Booking for this class has not opened yet."),
            "age" => "This class is for other ages.",
            "busy" if own => "You already have a booking at that time.",
            "busy" => "They already have a booking at that time.",
            "not_covered" | "members_only" | "plan_closed" if own => "Your membership does not cover this class.",
            "not_covered" | "members_only" | "plan_closed" => "Their membership does not cover this class.",
            "document" => "There is a paper to sign first.",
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
