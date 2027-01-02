//! The schedule, bookings and programs.
//!
//! Order of locks, so two changes never wait for each other in a circle: a rental, the club's schedule,
//! then an offering, then sessions by id. A booking locks only its session.

pub mod bookings;
pub mod coach_card;
pub mod cover;
pub mod demo;
pub mod floors;
pub mod holds;
pub mod instructor_find;
pub mod instructors;
pub mod joining;
pub mod minutes;
pub mod outside;
pub mod patterns;
pub mod programs;
pub mod publish;
pub mod rental_find;
pub mod rentals;
pub mod rules;
pub mod sessions;
pub mod setup;
pub mod teams;
pub mod time;
pub mod uncovered;

use std::time::Instant;

use axum::http::StatusCode;
use chrono::NaiveDate;
use harbor_core::zone::Zone;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};
use crate::messages::together;

/// Begins a change, or answers a repeat of one with its first answer.
macro_rules! begin {
    ($app:expr, $caller:expr, $headers:expr, $body:expr, $route:expr) => {
        match crate::change::begin($app, $caller, $headers, $body, $route).await? {
            crate::change::Begin::New(change) => change,
            crate::change::Begin::Repeat(answer) => return Ok(answer),
        }
    };
}
pub(crate) use begin;

pub fn routes() -> OpenApiRouter<App> {
    setup_routes().merge(class_routes()).merge(rental_routes()).merge(instructor_routes()).merge(booking_routes()).merge(program_routes())
}

fn setup_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(setup::read))
        .routes(routes!(setup::add_group))
        .routes(routes!(setup::change_group))
        .routes(routes!(setup::add_activity))
        .routes(routes!(setup::change_activity))
        .routes(routes!(setup::set_activity_club))
        .routes(routes!(setup::add_space))
        .routes(routes!(setup::change_space))
        .routes(routes!(floors::divide))
        .routes(routes!(minutes::read))
        .routes(routes!(setup::add_rule))
        .routes(routes!(setup::change_rule))
        .routes(routes!(setup::add_qualification))
        .routes(routes!(setup::add_level))
}

fn class_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(sessions::timetable))
        .routes(routes!(sessions::create))
        .routes(routes!(sessions::read, sessions::update))
        .routes(routes!(sessions::cancel))
        .routes(routes!(publish::publish))
        .routes(routes!(patterns::list, patterns::create))
        .routes(routes!(patterns::update))
        .routes(routes!(patterns::end))
        .routes(routes!(holds::create))
        .routes(routes!(holds::remove))
        .routes(routes!(holds::rentals, holds::ask_rental))
        .routes(routes!(holds::answer_rental))
}

fn rental_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(rental_find::page))
        .routes(routes!(rental_find::marks))
        .routes(routes!(rentals::preview))
        .routes(routes!(rentals::create))
        .routes(routes!(rentals::read))
        .routes(routes!(rentals::confirm))
        .routes(routes!(rentals::hold))
        .routes(routes!(rentals::contact))
        .routes(routes!(rentals::cancel))
        .routes(routes!(rentals::move_date))
        .routes(routes!(rentals::cancel_date))
}

fn instructor_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(instructors::list, instructors::create))
        .routes(routes!(instructor_find::page))
        .routes(routes!(instructor_find::marks))
        .routes(routes!(instructor_find::find))
        .routes(routes!(instructors::read, instructors::update))
        .routes(routes!(instructors::photo, instructors::set_photo))
        .routes(routes!(instructors::add_qualification))
        .routes(routes!(instructors::end_qualification))
        .routes(routes!(instructors::set_hours))
        .routes(routes!(instructors::add_away))
        .routes(routes!(instructors::end_away))
        .routes(routes!(uncovered::preview))
        .routes(routes!(uncovered::list, uncovered::settle))
        .routes(routes!(instructors::add_rate))
        .routes(routes!(instructors::my_day))
        .routes(routes!(instructors::exceptions))
        .routes(routes!(instructors::payroll))
        .routes(routes!(instructors::payroll_file))
        .routes(routes!(cover::list))
        .routes(routes!(cover::ask))
        .routes(routes!(cover::take))
        .routes(routes!(cover::withdraw))
}

fn booking_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(bookings::check))
        .routes(routes!(bookings::create))
        .routes(routes!(bookings::cancel))
        .routes(routes!(bookings::promote_one))
        .routes(routes!(bookings::choose_spot))
        .routes(routes!(bookings::attendance))
        .routes(routes!(bookings::of_person))
        .routes(routes!(bookings::openings))
        .routes(routes!(bookings::book_appointment))
}

fn program_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(programs::seasons, programs::add_season))
        .routes(routes!(programs::change_season))
        .routes(routes!(programs::roll))
        .routes(routes!(programs::add_offering))
        .routes(routes!(programs::read_offering, programs::change_offering))
        .routes(routes!(programs::add_part))
        .routes(routes!(programs::enrol))
        .routes(routes!(programs::cancel_enrolment))
        .routes(routes!(programs::pass_level))
        .routes(routes!(teams::add_team))
        .routes(routes!(teams::invite))
        .routes(routes!(teams::answer_invite))
        .routes(routes!(teams::add_game))
        .routes(routes!(teams::set_score))
}

/// Who makes a change. A quiet one copies what already happened in another system:
/// nobody is told, nothing is charged and nobody is moved up.
#[derive(Clone)]
pub struct By {
    actor: Value,
    pub quiet: bool,
    /// Whether people hear of it. When they do not, every event says `"tell": false`, and no message goes out for it.
    pub tells: bool,
    /// The clubs where whoever asks may read the schedule, and so hears what is in the way. None is every club.
    reads: Option<Vec<Uuid>>,
    /// Holds what is done to several classes at once together, so that each member gets one message about all of it.
    pub together: Option<Uuid>,
}

impl By {
    pub fn quietly(actor: Value) -> Self {
        Self { quiet: true, tells: false, ..Self::from(actor) }
    }

    /// The same person, doing something to several classes at once. `bookings::tell_together` ends it.
    pub fn at_once(self, set: Uuid) -> Self {
        Self { together: Some(set), ..self }
    }

    /// The same person, telling others of what they do or not.
    pub fn telling(actor: Value, tells: bool) -> Self {
        Self { tells, ..Self::from(actor) }
    }

    /// Somebody at work here. What is in the way of them is named where they may read the schedule.
    pub fn of(caller: &Caller) -> Self {
        Self { reads: caller.clubs_or_none("schedule.read"), ..Self::from(caller.actor()) }
    }

    /// Harbor itself. What it notes is read only by those who may read the schedule.
    pub fn harbor() -> Self {
        Self { reads: None, ..Self::from(json!({ "kind": "system", "name": "Harbor" })) }
    }

    pub fn reads(&self, club: Uuid) -> bool {
        self.reads.as_ref().is_none_or(|at| at.contains(&club))
    }
}
impl From<Value> for By {
    fn from(actor: Value) -> Self {
        Self { actor, quiet: false, tells: true, together: None, reads: Some(vec![]) }
    }
}
impl std::ops::Deref for By {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.actor
    }
}

pub async fn event(tx: &mut PgConnection, by: &By, kind: &str, subject: (&str, Uuid), sequence: i32, mut data: Value) -> Result<()> {
    if by.quiet {
        return Ok(());
    }
    if !by.tells {
        data["tell"] = json!(false);
    }
    if let Some(set) = by.together.filter(|_| together::HELD.contains(&kind)) {
        data["together"] = json!(set);
    }
    crate::change::event(tx, by, kind, subject, sequence, data).await
}

/// A club, as the schedule needs it.
#[derive(Clone)]
pub struct Site {
    pub id: Uuid,
    pub name: String,
    pub zone: Zone,
    pub currency: String,
}

pub async fn site(db: &mut PgConnection, club: Uuid) -> Result<Site> {
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT name, time_zone, currency::text FROM platform.club WHERE id = $1").bind(club).fetch_optional(db).await?;
    let (name, zone, currency) = row.ok_or_else(|| Error::not_found("club"))?;
    Ok(Site { id: club, name, zone: time::zone(&zone)?, currency })
}

/// For one session: someone who may do this at its club, or whoever teaches it.
pub async fn need_session(db: &mut PgConnection, caller: &Caller, permission: &str, club: Uuid, session: Uuid) -> Result<()> {
    let Err(refused) = caller.need_of(permission, club, "session") else { return Ok(()) };
    let (teaches,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id
         WHERE st.session_id = $1 AND st.removed_at IS NULL AND i.staff_user_id = $2 AND i.state = 'active')",
    )
    .bind(session)
    .bind(caller.id())
    .fetch_one(db)
    .await?;
    if teaches && caller.need_any(&["schedule.own"]).is_ok() { Ok(()) } else { Err(refused) }
}

/// Changes to one club's schedule happen one after another, so what is in the way can always be named.
pub async fn lock_schedule(tx: &mut PgConnection, club: Uuid) -> Result<()> {
    take_schedule(tx, club, None).await
}

/// The same for whoever already holds the rental `changing`. A space whose hold has ended is free for the next one from here on.
pub async fn take_schedule(tx: &mut PgConnection, club: Uuid, changing: Option<Uuid>) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("schedule {club}"))).execute(&mut *tx).await?;
    rentals::let_ended_go(tx, club, changing).await
}

/// An instructor may teach at several clubs, so their time has a lock of its own.
pub async fn lock_instructors(tx: &mut PgConnection, ids: &[Uuid]) -> Result<()> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids.dedup();
    for id in ids {
        sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("instructor {id}"))).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Puts what the database refused into words. The checks before it say more. This is for a race they cannot see.
pub trait Said<T> {
    fn said(self) -> Result<T>;
}

impl<T> Said<T> for Result<T, sqlx::Error> {
    fn said(self) -> Result<T> {
        self.map_err(|e| {
            let Some(db) = e.as_database_error() else { return e.into() };
            let words = match (db.constraint().unwrap_or_default(), db.code().as_deref()) {
                ("space_in_one_use", _) => "That room was taken a moment ago. Load the schedule again and choose another time or room.",
                ("instructor_in_one_place", _) => "That instructor was put somewhere else a moment ago. Load the schedule again and choose someone else.",
                ("session_not_oversold" | "offering_not_oversold" | "part_not_oversold", _) => return full("The last place has just gone."),
                ("session_waitlist_full" | "offering_waitlist_full", _) => return full("The waitlist is full."),
                ("booking_once", _) => "They are already booked, or on the waitlist.",
                ("booking_spot_once", _) => "That spot has just been taken. Choose another.",
                ("enrolment_once", _) => "They already have a place, or are on the waitlist.",
                ("pack_not_overdrawn", _) => "The last session in that pack has just been used.",
                ("part_of_club" | "part_of_one_floor" | "part_of_another", _) => {
                    return Error::invalid("parts", "A part is a space of the same club. It belongs to one floor and has no parts of its own.");
                }
                ("space_name", _) => return Error::invalid("name", "This club already has a space with that name."),
                ("activity_group_name" | "qualification_kind_name" | "team_name", _) => return Error::invalid("name", "That name is already in use."),
                ("team_member_one_team", _) => "They already play for another team in this league.",
                (_, Some("40P01")) => "Someone else was changing the same thing. Try again.",
                _ => return e.into(),
            };
            Error::conflict(words)
        })
    }
}

/// There is no place left. Its own kind, so a caller can offer the waitlist.
pub fn full(detail: &str) -> Error {
    Error::Told(Box::new(Problem { kind: "full".into(), status: StatusCode::CONFLICT.as_u16(), detail: detail.into(), field: None, blocked_by: None }))
}

/// A text someone must fill in, without the spaces around it.
pub fn filled(field: &str, value: &str) -> Result<String> {
    let value = value.trim();
    match value.chars().count() {
        0 => Err(Error::invalid(field, "This is needed.")),
        n if n > 500 => Err(Error::invalid(field, "This is longer than 500 characters.")),
        _ => Ok(value.into()),
    }
}

/// A text that may be left out.
pub fn optional(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(Into::into)
}

/// What a field becomes: left alone when it is not sent, cleared when it is sent empty.
pub fn changed(new: &Option<String>, old: &Option<String>) -> Option<String> {
    match new {
        None => old.clone(),
        Some(_) => optional(new),
    }
}

/// The same for an id.
pub fn changed_id(field: &str, new: &Option<String>, old: Option<Uuid>) -> Result<Option<Uuid>> {
    match new.as_deref().map(str::trim) {
        None => Ok(old),
        Some("") => Ok(None),
        Some(v) => v.parse().map(Some).map_err(|_| Error::invalid(field, "This is not an id.")),
    }
}

pub fn within(field: &str, value: i32, from: i32, to: i32) -> Result<()> {
    if (from..=to).contains(&value) { Ok(()) } else { Err(Error::invalid(field, format!("Choose a number from {from} to {to}."))) }
}

/// The fields that differ, before and after, for the audit log.
pub fn differences(before: &impl Serialize, after: &impl Serialize) -> Result<(Value, Value)> {
    let (Value::Object(mut a), Value::Object(mut b)) = (serde_json::to_value(before)?, serde_json::to_value(after)?) else {
        return Ok((json!({}), json!({})));
    };
    let same: Vec<String> = a.iter().filter(|(k, v)| *k == "version" || b.get(*k) == Some(v)).map(|(k, _)| k.clone()).collect();
    for k in same {
        a.remove(&k);
        b.remove(&k);
    }
    Ok((a.into(), b.into()))
}

/// What keeps the schedule going each day: patterns make their next sessions, and qualifications
/// about to run out are announced. Each pattern is saved on its own, so a stop loses nothing.
/// Answers whether it got to the end.
pub async fn upkeep(app: &App, deadline: Option<Instant>) -> Result<bool> {
    instructors::warn_of_expiry(app).await?;
    // Before new classes are made, which could stand where others belong.
    if !crate::zones::put_right(&app.pool, deadline).await? {
        return Ok(false);
    }
    patterns::extend_all(app, deadline).await
}

/// A day in words that every screen can read back in its own way.
pub fn day(date: NaiveDate) -> String {
    date.to_string()
}
