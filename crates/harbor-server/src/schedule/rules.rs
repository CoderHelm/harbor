//! What the schedule asks of the catalog, memberships and documents: who may book, when, and what it costs.
//! No other file here reads their tables.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::bookings::Refusal;
use super::sessions::Session;
use super::time;
use crate::access::plan_opens;
use crate::documents::{self, ForClass};
use crate::error::{Error, Problem, Result};

/// The booking rule of one activity at one club.
#[derive(FromRow, Clone)]
pub struct Terms {
    pub who: String,
    pub opens_days: i32,
    pub closes_minutes: i32,
    pub cancel_minutes: i32,
    pub waitlist_cutoff_minutes: i32,
    pub late_cancel: String,
    pub no_show: String,
    pub fee_minor: Option<i64>,
}

impl Terms {
    pub fn opens(&self, starts: DateTime<Utc>) -> DateTime<Utc> {
        starts - Duration::days(self.opens_days.into())
    }
    pub fn closes(&self, starts: DateTime<Utc>) -> DateTime<Utc> {
        starts - Duration::minutes(self.closes_minutes.into())
    }
    /// Cancelling after this has a cost.
    pub fn free_until(&self, starts: DateTime<Utc>) -> DateTime<Utc> {
        starts - Duration::minutes(self.cancel_minutes.into())
    }
    /// After this nobody moves up on their own, so nobody is booked into something about to start without knowing.
    pub fn waitlist_until(&self, starts: DateTime<Utc>) -> DateTime<Utc> {
        starts - Duration::minutes(self.waitlist_cutoff_minutes.into())
    }
}

pub async fn terms(db: &mut PgConnection, activity: Uuid, club: Uuid) -> Result<Terms> {
    Ok(sqlx::query_as(
        "SELECT r.who, r.opens_days, r.closes_minutes, r.cancel_minutes, r.waitlist_cutoff_minutes, r.late_cancel, r.no_show, r.fee_minor
         FROM bookings.activity_at a JOIN bookings.booking_rule r ON r.id = a.rule_id WHERE a.id = $1 AND a.club_id = $2",
    )
    .bind(activity)
    .bind(club)
    .fetch_one(db)
    .await?)
}

/// What lets a person in.
#[derive(Clone, Debug, PartialEq)]
pub enum Cover {
    /// Nothing is needed.
    Open,
    Membership(String),
    Pack {
        id: Uuid,
        name: String,
        left: i32,
    },
}

/// The plan by which somebody is a member at the club of a session as it begins, or nothing. With `needs` it must cover that too.
/// The sentence says why the plan somebody has does not open the club.
pub async fn plan_for(db: &mut PgConnection, person: Uuid, needs: Option<&str>, s: &Session) -> Result<(Option<String>, Option<String>)> {
    let plans: Vec<(String, Uuid, bool, String)> = sqlx::query_as(
        "SELECT p.name, p.id, m.club_id = $4, c.time_zone FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = $4
         WHERE mp.person_id = $1 AND mp.starts_on <= $3 AND (mp.ends_on IS NULL OR mp.ends_on >= $3) AND m.state IN ('active', 'pending', 'frozen')
           AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on >= $3)
           -- a freeze counts on the date of the session and not on the day of booking
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= $3 AND (f.ends_on IS NULL OR f.ends_on >= $3))
           AND ($2::text IS NULL OR EXISTS (SELECT 1 FROM bookings.entitlement WHERE code = $2 AND every_plan)
             OR $2 = 'coaching' AND p.coaching)
         ORDER BY m.starts_on",
    )
    .bind(person)
    .bind(needs)
    .bind(s.on_date)
    .bind(s.club_id)
    .fetch_all(&mut *db)
    .await?;
    let mut closed = None;
    for (name, plan, own, zone) in plans {
        match plan_opens(db, &name, plan, own, time::local(time::zone(&zone)?, s.starts_at)).await? {
            None => return Ok((Some(name), None)),
            Some(why) => closed = closed.or(Some(why)),
        }
    }
    Ok((None, closed))
}

/// The membership or pack that covers a session, or nothing, and why the plan somebody has does not.
pub async fn cover(db: &mut PgConnection, person: Uuid, needs: Option<&str>, s: &Session) -> Result<(Option<Cover>, Option<String>)> {
    let Some(needs) = needs else { return Ok((Some(Cover::Open), None)) };
    let (plan, closed) = plan_for(db, person, Some(needs), s).await?;
    if let Some(name) = plan {
        return Ok((Some(Cover::Membership(name)), None));
    }
    // The pack that runs out first is used first.
    let pack: Option<(Uuid, String, i32)> = sqlx::query_as(
        "SELECT id, name, sessions - used FROM bookings.pack
         WHERE person_id = $1 AND entitlement = $2 AND used < sessions AND (expires_on IS NULL OR expires_on >= $3) ORDER BY expires_on NULLS LAST, id LIMIT 1",
    )
    .bind(person)
    .bind(needs)
    .bind(s.on_date)
    .fetch_optional(db)
    .await?;
    Ok((pack.map(|(id, name, left)| Cover::Pack { id, name, left }), closed))
}

/// Takes one session from a pack. Answers whether there was one left.
pub async fn take(db: &mut PgConnection, pack: Uuid) -> Result<bool> {
    let taken = sqlx::query("UPDATE bookings.pack SET used = used + 1 WHERE id = $1 AND used < sessions").bind(pack).execute(db).await?;
    Ok(taken.rows_affected() > 0)
}

pub async fn give_back(db: &mut PgConnection, pack: Uuid) -> Result<()> {
    sqlx::query("UPDATE bookings.pack SET used = used - 1 WHERE id = $1").bind(pack).execute(db).await?;
    Ok(())
}

/// What of the papers stands in the way of a place in a class, in words for staff.
pub async fn papers(db: &mut PgConnection, club: Uuid, person: Uuid, name: &str, class: ForClass, today: NaiveDate) -> Result<Option<(&'static str, String)>> {
    let (unsigned, nowhere) = documents::before_class(db, club, person, class, today).await?;
    if let Some(paper) = nowhere {
        return Ok(Some((
            "no_such_document",
            format!("This class asks for \"{paper}\", and there is no published document with that name. Choose another one for the class."),
        )));
    }
    let titles: Vec<String> = unsigned.into_iter().map(|p| p.title).collect();
    Ok((!titles.is_empty()).then(|| ("document", format!("{name} still needs to sign: {}.", titles.join(", ")))))
}

/// What stands in the way, as an error about the person. A program can tell when a signature is all that is missing.
pub fn refused(stop: &[&Refusal]) -> Error {
    let detail = stop.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" ");
    let kind = if stop.iter().all(|r| r.code == "document") { "sign_first" } else { "invalid" };
    Error::Told(Box::new(Problem { kind: kind.into(), status: 422, detail, field: Some("person_id".into()) }))
}

/// Whether one person holds the right to book for another.
pub async fn books_for(db: &mut PgConnection, holder: Uuid, person: Uuid) -> Result<bool> {
    if holder == person {
        return Ok(true);
    }
    let (may,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM people.relationship WHERE from_person_id = $1 AND to_person_id = $2 AND 'book_for' = ANY(rights)
           AND (starts_on IS NULL OR starts_on <= platform.today(NULL)) AND (ends_on IS NULL OR ends_on >= platform.today(NULL)))",
    )
    .bind(holder)
    .bind(person)
    .fetch_one(db)
    .await?;
    Ok(may)
}
