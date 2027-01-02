//! What the schedule asks of the catalog, memberships and documents: who may book, when, and what it costs.
//! No other file here reads their tables.

use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use harbor_core::zone::Zone;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::bookings::Refusal;
use super::{day, time};
use crate::access::{Opens, opens, plan_opens};
use crate::documents::{self, ForClass};
use crate::error::{Error, Problem, Result};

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

/// A membership somebody is on, for the days both it and their place on it last.
struct Held {
    plan: String,
    plan_id: Uuid,
    /// Sold for the club that is asked about.
    own: bool,
    coaching: bool,
    from: NaiveDate,
    to: Option<NaiveDate>,
    freezes: Vec<(NaiveDate, Option<NaiveDate>)>,
}

#[derive(FromRow)]
struct Pack {
    id: Uuid,
    name: String,
    entitlement: String,
    left: i32,
    expires_on: Option<NaiveDate>,
}

/// What one person could book with at one club, read once for any number of classes.
pub struct Holds {
    plans: Vec<Held>,
    packs: Vec<Pack>,
    every_plan: Vec<String>,
    opens: Opens,
    zone: Zone,
}

/// What a class asks of whoever books it.
pub struct Asks<'a> {
    pub who: &'a str,
    pub entitlement: Option<&'a str>,
    pub on: NaiveDate,
    pub starts_at: DateTime<Utc>,
}

/// What covers a class, or the code and the sentence that say why nothing does.
pub type Covers = (Option<Cover>, Option<(&'static str, String)>);

impl Holds {
    pub async fn read(db: &mut PgConnection, person: Uuid, club: Uuid) -> Result<Self> {
        type Row = (Uuid, String, Uuid, bool, bool, NaiveDate, Option<NaiveDate>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT m.id, p.name, p.id, m.club_id = $2, p.coaching, greatest(m.starts_on, mp.starts_on), least(m.ends_on, mp.ends_on)
             FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan p ON p.id = m.plan_id
             WHERE mp.person_id = $1 AND m.state IN ('active', 'pending', 'frozen') ORDER BY m.starts_on, m.id",
        )
        .bind(person)
        .bind(club)
        .fetch_all(&mut *db)
        .await?;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
        let freezes: Vec<(Uuid, NaiveDate, Option<NaiveDate>)> =
            sqlx::query_as("SELECT membership_id, starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = ANY($1)")
                .bind(&ids)
                .fetch_all(&mut *db)
                .await?;
        let plans = rows
            .into_iter()
            .map(|(id, plan, plan_id, own, coaching, from, to)| Held {
                freezes: freezes.iter().filter(|f| f.0 == id).map(|f| (f.1, f.2)).collect(),
                plan,
                plan_id,
                own,
                coaching,
                from,
                to,
            })
            .collect();
        // The pack that runs out first is used first.
        let packs = sqlx::query_as(
            "SELECT id, name, entitlement, sessions - used AS left, expires_on FROM bookings.pack WHERE person_id = $1 AND used < sessions ORDER BY expires_on NULLS LAST, id",
        )
        .bind(person)
        .fetch_all(&mut *db)
        .await?;
        let every_plan = sqlx::query_scalar("SELECT code FROM bookings.entitlement WHERE every_plan").fetch_all(&mut *db).await?;
        let zone: String = sqlx::query_scalar("SELECT time_zone FROM platform.club WHERE id = $1").bind(club).fetch_one(&mut *db).await?;
        Ok(Self { plans, packs, every_plan, opens: opens(db).await?, zone: time::zone(&zone)? })
    }

    /// The plan by which they are a member as a class begins, or nothing. With `needs` it must cover that too.
    /// The sentence says why the plan they have does not open the club.
    fn plan(&self, needs: Option<&str>, on: NaiveDate, starts_at: DateTime<Utc>) -> (Option<&str>, Option<String>) {
        let mut closed = None;
        for p in &self.plans {
            // A freeze counts on the date of the class and not on the day of booking.
            let frozen = p.freezes.iter().any(|(from, to)| *from <= on && to.is_none_or(|to| to >= on));
            let covers = needs.is_none_or(|n| self.every_plan.iter().any(|e| e == n) || (n == "coaching" && p.coaching));
            if p.from > on || p.to.is_some_and(|to| to < on) || frozen || !covers {
                continue;
            }
            match plan_opens(&self.opens, &p.plan, p.plan_id, p.own, time::local(self.zone, starts_at)) {
                None => return (Some(&p.plan), None),
                Some(why) => closed = closed.or(Some(why)),
            }
        }
        (None, closed)
    }

    /// The membership or pack that covers a class. `name` is theirs, for the sentence that says why none does.
    pub fn cover(&self, asks: &Asks<'_>, name: &str) -> Covers {
        let Asks { who, entitlement, on, starts_at } = *asks;
        let Some(needs) = entitlement else {
            // Whoever has a membership or pack that covers the class was asked already.
            if who != "members" {
                return (Some(Cover::Open), None);
            }
            return match self.plan(None, on, starts_at) {
                (Some(_), _) => (Some(Cover::Open), None),
                (None, Some(why)) => (Some(Cover::Open), Some((PLAN_CLOSED, why))),
                (None, None) => {
                    (Some(Cover::Open), Some(("members_only", format!("This is for members, and {name} has no active membership on {}.", day(on)))))
                }
            };
        };
        let (plan, closed) = self.plan(Some(needs), on, starts_at);
        if let Some(plan) = plan {
            return (Some(Cover::Membership(plan.into())), None);
        }
        if let Some(p) = self.packs.iter().find(|p| p.entitlement == needs && p.expires_on.is_none_or(|e| e >= on)) {
            return (Some(Cover::Pack { id: p.id, name: p.name.clone(), left: p.left }), None);
        }
        (
            None,
            Some(match closed {
                Some(why) => (PLAN_CLOSED, why),
                None => ("not_covered", format!("{name} has no membership or pack that covers this on {}.", day(on))),
            }),
        )
    }
}

/// Their plan covers the class and does not open the club for it.
pub const PLAN_CLOSED: &str = "plan_closed";

/// Why somebody is too young or too old for a class on its day, as a code and a sentence.
pub fn other_ages(min: Option<i32>, max: Option<i32>, born: Option<NaiveDate>, on: NaiveDate, name: &str) -> Option<(&'static str, String)> {
    let range = match (min, max) {
        (None, None) => return None,
        (Some(a), Some(b)) => format!("ages {a} to {b}"),
        (Some(a), None) => format!("ages {a} and up"),
        (None, Some(b)) => format!("ages up to {b}"),
    };
    let Some(born) = born else {
        return Some(("no_birth_date", format!("This session is for certain ages, and no birth date is recorded for {name}.")));
    };
    let age = on.years_since(born).unwrap_or(0) as i32;
    let other = min.is_some_and(|m| age < m) || max.is_some_and(|m| age > m);
    other.then(|| ("age", format!("This session is for {range}. {name} will be {age}.")))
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
    Error::Told(Box::new(Problem { kind: kind.into(), status: 422, detail, field: Some("person_id".into()), blocked_by: None }))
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
