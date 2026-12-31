//! What the schedule asks of the catalog, memberships and documents: who may book, when, and what it costs.
//! No other file here reads their tables.

use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::sessions::Session;
use super::time;
use crate::access::plan_opens;
use crate::error::Result;

/// The booking rule of one activity at one club.
#[derive(FromRow, Clone)]
pub struct Terms {
    pub who: String,
    pub opens_days: i32,
    pub opens_hours: i32,
    pub closes_minutes: i32,
    pub cancel_minutes: i32,
    pub waitlist_cutoff_minutes: i32,
    pub late_cancel: String,
    pub no_show: String,
    pub fee_minor: Option<i64>,
    /// The clock of the club.
    pub time_zone: String,
}

impl Terms {
    /// The same time of day some days earlier on the club's clock, and from there the hours. A day on which the clock changes is
    /// still one day.
    pub fn opens(&self, starts: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let zone = time::zone(&self.time_zone)?;
        let day = time::local(zone, starts) - Days::new(self.opens_days.max(0).unsigned_abs().into());
        Ok(time::moment(zone, day) - Duration::hours(self.opens_hours.into()))
    }
    /// When booking opens, as the club's clock shows it.
    pub fn opens_words(&self, starts: DateTime<Utc>) -> Result<String> {
        let opens = time::local(time::zone(&self.time_zone)?, self.opens(starts)?);
        Ok(format!("Booking opens on {} at {}.", opens.date(), opens.format("%H:%M")))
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
        "SELECT r.who, r.opens_days, r.opens_hours, r.closes_minutes, r.cancel_minutes, r.waitlist_cutoff_minutes, r.late_cancel, r.no_show, r.fee_minor, k.time_zone
         FROM bookings.activity_at a JOIN bookings.booking_rule r ON r.id = a.rule_id JOIN platform.club k ON k.id = a.club_id WHERE a.id = $1 AND a.club_id = $2",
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

/// The membership or pack that covers a session, or nothing. A plan covers it only when it opens the club as the session begins, and
/// the sentence says why the plan somebody has does not.
pub async fn cover(db: &mut PgConnection, person: Uuid, needs: Option<&str>, s: &Session) -> Result<(Option<Cover>, Option<String>)> {
    let Some(needs) = needs else { return Ok((Some(Cover::Open), None)) };
    let date = s.on_date;
    let plans: Vec<(String, Uuid, bool, String)> = sqlx::query_as(
        "SELECT p.name, p.id, m.club_id = $4, c.time_zone FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = $4
         WHERE mp.person_id = $1 AND (mp.ends_on IS NULL OR mp.ends_on >= $3) AND m.state IN ('active', 'pending', 'frozen')
           AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on >= $3)
           -- a freeze counts on the date of the session and not on the day of booking
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= $3 AND (f.ends_on IS NULL OR f.ends_on >= $3))
           AND (EXISTS (SELECT 1 FROM bookings.entitlement WHERE code = $2 AND every_plan)
             OR EXISTS (SELECT 1 FROM bookings.plan_entitlement WHERE plan_id = m.plan_id AND entitlement = $2))
         ORDER BY m.starts_on",
    )
    .bind(person)
    .bind(needs)
    .bind(date)
    .bind(s.club_id)
    .fetch_all(&mut *db)
    .await?;
    let mut closed = None;
    for (name, plan, own, zone) in plans {
        match plan_opens(db, &name, plan, own, time::local(time::zone(&zone)?, s.starts_at)).await? {
            None => return Ok((Some(Cover::Membership(name)), None)),
            Some(why) => closed = closed.or(Some(why)),
        }
    }
    // The pack that runs out first is used first.
    let pack: Option<(Uuid, String, i32)> = sqlx::query_as(
        "SELECT id, name, sessions - used FROM bookings.pack
         WHERE person_id = $1 AND entitlement = $2 AND used < sessions AND (expires_on IS NULL OR expires_on >= $3) ORDER BY expires_on NULLS LAST, id LIMIT 1",
    )
    .bind(person)
    .bind(needs)
    .bind(date)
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

pub async fn is_member(db: &mut PgConnection, person: Uuid, date: NaiveDate) -> Result<bool> {
    let (is,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
           WHERE mp.person_id = $1 AND (mp.ends_on IS NULL OR mp.ends_on >= $2) AND m.state IN ('active', 'pending', 'frozen')
             AND m.starts_on <= $2 AND (m.ends_on IS NULL OR m.ends_on >= $2))",
    )
    .bind(person)
    .bind(date)
    .fetch_one(db)
    .await?;
    Ok(is)
}

pub async fn has_document(db: &mut PgConnection, person: Uuid, name: &str, date: NaiveDate) -> Result<bool> {
    let (has,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM bookings.document_on_file WHERE person_id = $1 AND lower(name) = lower($2) AND (expires_on IS NULL OR expires_on >= $3))",
    )
    .bind(person)
    .bind(name)
    .bind(date)
    .fetch_one(db)
    .await?;
    Ok(has)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A class at 6:30 PM in New York, and what the club's clock shows when booking opens 1 day and 1 hour before it.
    fn opens(starts: &str) -> (DateTime<Utc>, String) {
        let terms = Terms {
            who: "members".into(),
            opens_days: 1,
            opens_hours: 1,
            closes_minutes: 0,
            cancel_minutes: 60,
            waitlist_cutoff_minutes: 60,
            late_cancel: "nothing".into(),
            no_show: "nothing".into(),
            fee_minor: None,
            time_zone: "America/New_York".into(),
        };
        let starts = starts.parse().unwrap();
        (terms.opens(starts).unwrap(), terms.opens_words(starts).unwrap())
    }

    #[test]
    fn booking_opens_at_the_same_time_of_day_when_the_clock_goes_forward() {
        // The night before March 14, 2027 has one hour less.
        let (at, words) = opens("2027-03-14T22:30:00Z");
        assert_eq!(at, "2027-03-13T22:30:00Z".parse::<DateTime<Utc>>().unwrap());
        assert_eq!(words, "Booking opens on 2027-03-13 at 17:30.");
    }

    #[test]
    fn booking_opens_at_the_same_time_of_day_when_the_clock_goes_back() {
        // The night before November 7, 2027 has one hour more.
        let (at, words) = opens("2027-11-07T23:30:00Z");
        assert_eq!(at, "2027-11-06T21:30:00Z".parse::<DateTime<Utc>>().unwrap());
        assert_eq!(words, "Booking opens on 2027-11-06 at 17:30.");
    }
}
