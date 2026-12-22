//! Invented classes, prices and bills, for trying the elements before the real modules answer.
//! `harbor serve --sample-parts` uses it, and so do the tests of who may do what. Bookings live
//! in memory and are gone after a stop.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Datelike, Days, Duration, Months, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use super::parts::*;
use crate::change::{audit, event};
use crate::error::{Error, Result};

/// Time, minutes, name, group, coach, room, places, and how many others are booked.
type Slot = (&'static str, i64, &'static str, &'static str, &'static str, &'static str, i32, i32);
const DAY: &[Slot] = &[
    ("06:00", 45, "Ride 45", "Cycling", "Ana B.", "Studio 1", 20, 20),
    ("07:15", 60, "Yoga flow", "Mind and body", "Lena", "Hall", 16, 14),
    ("09:30", 50, "Barre", "Strength", "Petra", "Studio 2", 14, 10),
    ("12:00", 30, "Ride 30", "Cycling", "Mateo", "Studio 1", 20, 16),
    ("17:15", 45, "Kids swim", "Aquatics", "Ines", "Pool", 8, 7),
    ("18:00", 45, "Ride 45", "Cycling", "Ana B.", "Studio 1", 20, 20),
    ("18:30", 45, "Row 45", "Strength", "Omar", "Studio 2", 12, 4),
    ("19:30", 60, "Swim technique", "Aquatics", "Ines", "Pool", 10, 9),
    ("20:30", 45, "Lane swim", "Aquatics", "Lena", "Pool", 12, 3),
];
/// The class whose booking is not decided at once, and how long that takes.
const SLOW: usize = 8;
const SLOW_FOR: Duration = Duration::seconds(4);
const PAPER: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);

#[derive(Clone)]
struct Held {
    id: Uuid,
    person: Uuid,
    class: Uuid,
    state: &'static str,
}

/// One booking that was asked for and not answered at once.
#[derive(Clone)]
struct Asked {
    member: Uuid,
    booking: Uuid,
    at: DateTime<Utc>,
}

struct Phone {
    pass: Uuid,
    key: String,
    session: Uuid,
}

#[derive(Default)]
pub struct Sample {
    held: Mutex<HashMap<Uuid, Held>>,
    signed: Mutex<Vec<Uuid>>,
    asked: Mutex<HashMap<Uuid, Asked>>,
    /// By the holder and the person it opens for.
    phones: Mutex<HashMap<(Uuid, Uuid), Phone>>,
}

fn open<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An id that says which day and slot it is, so nothing has to be stored.
fn class_id(club: Uuid, day: NaiveDate, slot: usize) -> Uuid {
    let mark = Sha256::digest(club.as_bytes());
    let mut b = [0u8; 16];
    b[..4].copy_from_slice(&day.num_days_from_ce().to_be_bytes());
    b[4] = slot as u8;
    b[9..].copy_from_slice(&mark[..7]);
    uuid::Builder::from_custom_bytes(b).into_uuid()
}

fn read_id(id: Uuid) -> Option<(NaiveDate, usize)> {
    let b = id.as_bytes();
    let day = NaiveDate::from_num_days_from_ce_opt(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))?;
    (usize::from(b[4]) < DAY.len()).then_some((day, usize::from(b[4])))
}

/// Six of the eight on weekdays, four at the weekend, so days differ.
fn runs(day: NaiveDate, slot: usize) -> bool {
    let n = day.weekday().number_from_monday() as usize;
    if n > 5 { slot % 2 == 1 } else { slot != n && slot != (n + 3) % 8 }
}

struct Where {
    id: Uuid,
    zone: Tz,
    zone_name: String,
}

async fn club(db: &mut PgConnection, id: Uuid) -> Result<Where> {
    let zone_name: String = sqlx::query_scalar("SELECT time_zone FROM platform.club WHERE id = $1").bind(id).fetch_one(db).await?;
    let zone = zone_name.parse().map_err(|_| Error::Broken(anyhow::anyhow!("a club has an unknown time zone")))?;
    Ok(Where { id, zone, zone_name })
}

async fn club_of(db: &mut PgConnection, class: Uuid) -> Result<Option<Where>> {
    let Some((day, slot)) = read_id(class) else { return Ok(None) };
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club WHERE state = 'open'").fetch_all(&mut *db).await?;
    match clubs.into_iter().find(|c| class_id(*c, day, slot) == class && runs(day, slot)) {
        Some(id) => Ok(Some(club(db, id).await?)),
        None => Ok(None),
    }
}

impl Asked {
    fn shown(&self, id: Uuid) -> MyRequest {
        let decided = self.at + SLOW_FOR;
        let done = decided <= Utc::now();
        MyRequest {
            id,
            what: RequestKind::Book,
            state: if done { RequestState::Done } else { RequestState::Checking },
            asked_at: self.at,
            decided_at: done.then_some(decided),
            result_id: Some(self.booking),
            pay_url: None,
            reason: None,
            detail: None,
        }
    }
}

impl Sample {
    /// Decides every request that has waited long enough.
    fn settle(&self) {
        let asked = open(&self.asked);
        let mut held = open(&self.held);
        for a in asked.values().filter(|a| a.at + SLOW_FOR <= Utc::now()) {
            if let Some(h) = held.get_mut(&a.booking).filter(|h| h.state == "checking") {
                h.state = "booked";
            }
        }
    }

    fn class(&self, at: &Where, day: NaiveDate, slot: usize) -> Class {
        let (time, minutes, name, group, coach, room, places, others) = DAY[slot];
        let id = class_id(at.id, day, slot);
        let local = day.and_time(NaiveTime::parse_from_str(time, "%H:%M").unwrap_or_default());
        let starts_at = at.zone.from_local_datetime(&local).earliest().map_or_else(|| local.and_utc(), |t| t.with_timezone(&Utc));
        let mine = open(&self.held).values().filter(|h| h.class == id && (h.state == "booked" || h.state == "checking")).count() as i32;
        let left = (places - others - mine).max(0);
        let opens = starts_at - Duration::days(14);
        let state = match () {
            () if starts_at <= Utc::now() => "closed",
            () if Utc::now() < opens => "not_yet",
            () if left > 0 => "open",
            () => "waitlist",
        };
        Class {
            id,
            name: name.into(),
            group: group.into(),
            description: None,
            date: day,
            starts_at,
            ends_at: starts_at + Duration::minutes(minutes),
            coach: Some(coach.into()),
            room: Some(room.into()),
            places,
            places_left: left,
            state: state.into(),
            opens_at: (state == "not_yet").then_some(opens),
        }
    }

    fn shown(&self, at: &Where, h: &Held) -> Result<MemberBooking> {
        let (day, slot) = read_id(h.class).ok_or_else(|| Error::not_found("class"))?;
        let c = self.class(at, day, slot);
        let ahead = c.starts_at > Utc::now();
        Ok(MemberBooking {
            id: h.id,
            person_id: h.person,
            class_id: h.class,
            name: c.name,
            club_id: at.id,
            time_zone: at.zone_name.clone(),
            starts_at: c.starts_at,
            ends_at: c.ends_at,
            coach: c.coach,
            room: c.room,
            state: if h.state == "booked" && !ahead { "attended".into() } else { h.state.into() },
            in_line: (h.state == "waiting").then_some(1),
            free_until: Some(c.starts_at - Duration::hours(12)),
            late_cost: Some("You lose the session.".into()),
            can_cancel: ahead && h.state != "cancelled" && h.state != "checking",
        })
    }
}

type Terms = (String, String, Option<i32>, Option<i32>, i32, i64, String);

/// A plan as it is, at the price most people pay for it.
async fn plan(db: &mut PgConnection, id: Uuid) -> Result<Terms> {
    sqlx::query_as(
        "SELECT p.name, p.billing_cadence, p.commitment_months, p.notice_days, p.people_covered, l.amount_minor, l.currency::text FROM catalog.plan p
         JOIN memberships.membership m ON m.plan_id = p.id JOIN memberships.membership_price_line l ON l.membership_id = m.id
         WHERE p.id = $1 GROUP BY p.id, l.amount_minor, l.currency ORDER BY count(*) DESC, l.amount_minor DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::not_found("plan"))
}

async fn today(db: &mut PgConnection, club: Uuid) -> Result<NaiveDate> {
    Ok(sqlx::query_scalar("SELECT (now() AT TIME ZONE time_zone)::date FROM platform.club WHERE id = $1").bind(club).fetch_one(db).await?)
}

fn day(d: NaiveDate) -> String {
    d.format("%B %-d").to_string()
}

async fn standing(db: &mut PgConnection, membership: Uuid) -> Result<(Uuid, String, i32, NaiveDate)> {
    let (club, state, notice): (Uuid, String, i32) = sqlx::query_as(
        "SELECT m.club_id, m.state, coalesce(p.notice_days, 0) FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.id = $1 AND m.ends_on IS NULL
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND (f.ends_on IS NULL OR f.ends_on >= current_date))",
    )
    .bind(membership)
    .fetch_optional(&mut *db)
    .await?
    .ok_or_else(|| Error::conflict("This membership already has a freeze or a last day. Ask the club to change it."))?;
    let now = today(db, club).await?;
    Ok((club, state, notice, now))
}

async fn effect(db: &mut PgConnection, membership: Uuid, ask: &ChangeAsk) -> Result<ChangeEffect> {
    let (_, _, notice, now) = standing(db, membership).await?;
    match ask {
        ChangeAsk::Freeze { from, until } => {
            let days = (*until - *from).num_days() + 1;
            if *from <= now {
                return Err(Error::invalid("from", "Choose a day from tomorrow on."));
            }
            if !(14..=90).contains(&days) {
                return Err(Error::invalid("until", "A freeze lasts 14 to 90 days."));
            }
            Ok(ChangeEffect {
                says: vec![format!("Frozen from {} to {}.", day(*from), day(*until)), "You pay nothing for those days.".into()],
                from: *from,
                fee: None,
            })
        }
        ChangeAsk::Cancel { last_day } => {
            let first = now + Days::new(notice as u64);
            let last = last_day.unwrap_or(first);
            if last < first {
                return Err(Error::invalid("last_day", format!("With {notice} days of notice the first last day is {}.", day(first))));
            }
            Ok(ChangeEffect { says: vec![format!("Your last day is {}.", day(last)), "You can use the club until then.".into()], from: last, fee: None })
        }
    }
}

/// There is no provider here, so the member comes straight back.
fn paid(return_url: &str) -> String {
    let join = if return_url.contains('?') { '&' } else { '?' };
    format!("{return_url}{join}payment=done")
}

impl Parts for Sample {
    fn plans<'a>(&'a self, db: &'a mut PgConnection, _club: Uuid, _on: NaiveDate) -> Later<'a, Read<Vec<PublicPlan>>> {
        Box::pin(async move {
            let rows: Vec<(Uuid, Option<String>)> = sqlx::query_as(
                "SELECT id, description FROM catalog.plan p WHERE EXISTS (SELECT 1 FROM memberships.membership WHERE plan_id = p.id) ORDER BY created_at, id",
            )
            .fetch_all(&mut *db)
            .await?;
            let mut all = Vec::new();
            for (id, description) in rows {
                let (name, billing_cadence, commitment_months, notice_days, people_covered, amount_minor, currency) = plan(db, id).await?;
                let price = Some(Money { amount_minor, currency });
                all.push(PublicPlan {
                    id,
                    name,
                    description,
                    billing_cadence,
                    people_covered,
                    commitment_months,
                    notice_days,
                    price,
                    includes: vec![],
                    can_join: true,
                });
            }
            Ok(Read::now(all))
        })
    }

    fn quote<'a>(&'a self, db: &'a mut PgConnection, _member: Uuid, ask: &'a JoinAsk) -> Later<'a, JoinQuote> {
        Box::pin(async move {
            let (plan, billing_cadence, commitment, notice, covers, amount_minor, currency) = plan(db, ask.plan_id).await?;
            if ask.children.len() as i32 >= covers.max(1) && !ask.children.is_empty() {
                return Err(Error::invalid("children", format!("{plan} covers up to {covers} people.")));
            }
            let now = today(db, ask.club_id).await?;
            let starts_on = ask.starts_on.unwrap_or(now);
            let price = Money { amount_minor, currency };
            Ok(JoinQuote {
                plan,
                starts_on,
                due_now: price.clone(),
                then: price,
                billing_cadence,
                commitment_ends_on: commitment.filter(|c| *c > 0).map(|c| starts_on + Months::new(c as u32)),
                notice_days: notice.unwrap_or(0),
                cool_off_until: Some(now + Days::new(3)),
            })
        })
    }

    fn join<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, ask: &'a JoinAsk, return_url: &'a str) -> Later<'a, Outcome<JoinedPlan>> {
        Box::pin(async move {
            let q = self.quote(&mut *tx, by.person, ask).await?;
            let account: Uuid = sqlx::query_scalar(
                "INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (person_id, club_id, currency) DO UPDATE SET currency = excluded.currency RETURNING id",
            )
            .bind(Uuid::now_v7())
            .bind(by.person)
            .bind(ask.club_id)
            .bind(&q.then.currency)
            .fetch_one(&mut *tx)
            .await?;
            let id = Uuid::now_v7();
            let state = if q.starts_on > today(tx, ask.club_id).await? { "pending" } else { "active" };
            sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, commitment_ends_on) VALUES ($1, $2, $3, $4, $5, $6, $7)")
                .bind(id)
                .bind(account)
                .bind(ask.plan_id)
                .bind(ask.club_id)
                .bind(state)
                .bind(q.starts_on)
                .bind(q.commitment_ends_on)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) VALUES ($1, $2, $3, $4, 'list_price', $5)")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(q.then.amount_minor)
                .bind(&q.then.currency)
                .bind(q.starts_on)
                .execute(&mut *tx)
                .await?;
            for (n, person) in std::iter::once(&by.person).chain(&ask.children).enumerate() {
                sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on) VALUES ($1, $2, $3, $4, $5)")
                    .bind(Uuid::now_v7())
                    .bind(id)
                    .bind(person)
                    .bind(if n == 0 { "holder" } else { "covered" })
                    .bind(q.starts_on)
                    .execute(&mut *tx)
                    .await?;
            }
            audit(tx, by.actor, "membership.joined", ("membership", id), Some(by.person), None, Some(json!({ "plan": q.plan, "on": q.starts_on }))).await?;
            event(tx, by.actor, "membership.joined", ("membership", id), 1, json!({ "club_id": ask.club_id, "plan_id": ask.plan_id })).await?;
            Ok(Outcome::Done(JoinedPlan { membership_id: id, state: state.into(), starts_on: q.starts_on, pay_url: Some(paid(return_url)) }))
        })
    }

    fn timetable<'a>(&'a self, db: &'a mut PgConnection, club_id: Uuid, from: NaiveDate, to: NaiveDate) -> Later<'a, Read<Vec<Class>>> {
        Box::pin(async move {
            let at = club(db, club_id).await?;
            let days = from.iter_days().take_while(|d| *d <= to);
            let all = days.flat_map(|d| (0..DAY.len()).filter(move |s| runs(d, *s)).map(move |s| (d, s))).map(|(d, s)| self.class(&at, d, s)).collect();
            Ok(Read::now(all))
        })
    }

    fn bookings<'a>(
        &'a self,
        db: &'a mut PgConnection,
        people: &'a [Uuid],
        when: When,
        after: Option<Uuid>,
        limit: i64,
    ) -> Later<'a, Read<Vec<MemberBooking>>> {
        Box::pin(async move {
            self.settle();
            let held: Vec<Held> = open(&self.held).values().filter(|h| people.contains(&h.person)).cloned().collect();
            let mut all = Vec::new();
            for h in held {
                if let Some(at) = club_of(db, h.class).await? {
                    all.push(self.shown(&at, &h)?);
                }
            }
            all.retain(|b| (when == When::Upcoming) == (b.ends_at > Utc::now() && b.state != "cancelled"));
            all.sort_by_key(|b| (b.starts_at, b.id));
            if when == When::Past {
                all.reverse();
            }
            let skip = after.and_then(|a| all.iter().position(|b| b.id == a)).map_or(0, |p| p + 1);
            Ok(Read::now(all.into_iter().skip(skip).take(limit as usize).collect()))
        })
    }

    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(async move { Ok(club_of(db, class).await?.map(|c| c.id)) })
    }

    fn book<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Uuid, or_wait: bool) -> Later<'a, Outcome<MemberBooking>> {
        Box::pin(async move {
            let at = club_of(tx, class).await?.ok_or_else(|| Error::not_found("class"))?;
            let (day, slot) = read_id(class).ok_or_else(|| Error::not_found("class"))?;
            let c = self.class(&at, day, slot);
            if open(&self.held).values().any(|h| h.class == class && h.person == person && h.state != "cancelled") {
                return Err(Error::because(409, "already_booked", "This is booked already."));
            }
            let state = match c.state.as_str() {
                "open" if slot == SLOW => "checking",
                "open" => "booked",
                "waitlist" if or_wait => "waiting",
                "waitlist" => return Err(Error::because(409, "class_full", format!("{} is full.", c.name))),
                "not_yet" => return Err(Error::because(409, "booking_not_open", "Booking for this class has not opened yet.")),
                _ => return Err(Error::because(409, "booking_closed", "Booking for this class has closed.")),
            };
            let h = Held { id: Uuid::now_v7(), person, class, state };
            open(&self.held).insert(h.id, h.clone());
            audit(tx, by.actor, "booking.made", ("booking", h.id), Some(person), None, Some(json!({ "name": c.name, "state": state }))).await?;
            event(tx, by.actor, "booking.made", ("booking", h.id), 1, json!({ "session_id": class, "person_id": person })).await?;
            if state == "checking" {
                let id = Uuid::now_v7();
                open(&self.asked).insert(id, Asked { member: by.person, booking: h.id, at: Utc::now() });
                return Ok(Outcome::Checking(id));
            }
            Ok(Outcome::Done(self.shown(&at, &h)?))
        })
    }

    fn booking_of<'a>(&'a self, _db: &'a mut PgConnection, booking: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(async move { Ok(open(&self.held).get(&booking).map(|h| h.person)) })
    }

    fn cancel_booking<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, booking: Uuid) -> Later<'a, Outcome<MemberBooking>> {
        Box::pin(async move {
            let h = {
                let mut all = open(&self.held);
                let h = all.get_mut(&booking).ok_or_else(|| Error::not_found("booking"))?;
                if h.state == "cancelled" {
                    return Err(Error::because(409, "already_cancelled", "This booking was already cancelled."));
                }
                h.state = "cancelled";
                h.clone()
            };
            audit(tx, by.actor, "booking.cancelled", ("booking", booking), Some(h.person), None, None).await?;
            event(tx, by.actor, "booking.cancelled", ("booking", booking), 2, json!({ "session_id": h.class, "person_id": h.person })).await?;
            let at = club_of(tx, h.class).await?.ok_or_else(|| Error::not_found("class"))?;
            Ok(Outcome::Done(self.shown(&at, &h)?))
        })
    }

    fn options<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid) -> Later<'a, Read<ChangeOptions>> {
        Box::pin(async move {
            let Ok((_, state, notice_days, now)) = standing(db, membership).await else {
                return Ok(Read::now(ChangeOptions { note: Some("Ask the club to change this membership.".into()), ..Default::default() }));
            };
            let freeze = (state == "active").then(|| FreezeOption { first_day: now + Days::new(1), least_days: 14, most_days: 90, fee: None });
            let cancel = Some(CancelOption { first_last_day: now + Days::new(notice_days as u64), notice_days });
            Ok(Read::now(ChangeOptions { freeze, cancel, note: None }))
        })
    }

    fn preview_change<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        Box::pin(effect(db, membership, ask))
    }

    fn change<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, Outcome<ChangeEffect>> {
        Box::pin(async move {
            let done = effect(tx, membership, ask).await?;
            let version: i32 = match ask {
                ChangeAsk::Freeze { from, until } => {
                    sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) VALUES ($1, $2, $3, $4)")
                        .bind(Uuid::now_v7())
                        .bind(membership)
                        .bind(from)
                        .bind(until)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query_scalar("UPDATE memberships.membership SET version = version + 1 WHERE id = $1 RETURNING version")
                        .bind(membership)
                        .fetch_one(&mut *tx)
                        .await?
                }
                ChangeAsk::Cancel { .. } => {
                    sqlx::query_scalar("UPDATE memberships.membership SET ends_on = $2, version = version + 1 WHERE id = $1 RETURNING version")
                        .bind(membership)
                        .bind(done.from)
                        .fetch_one(&mut *tx)
                        .await?
                }
            };
            audit(tx, by.actor, "membership.changed", ("membership", membership), Some(by.person), None, Some(serde_json::to_value(ask)?)).await?;
            event(tx, by.actor, "membership.changed", ("membership", membership), version, json!({})).await?;
            Ok(Outcome::Done(done))
        })
    }

    fn papers<'a>(&'a self, _db: &'a mut PgConnection, _signer: Uuid, people: &'a [Uuid]) -> Later<'a, Read<Vec<Paper>>> {
        Box::pin(async move {
            let signed = open(&self.signed).clone();
            let due = people.iter().filter(|p| !signed.contains(p));
            Ok(Read::now(due.map(|p| Paper { id: PAPER, title: "Liability waiver".into(), person_id: *p }).collect()))
        })
    }

    fn sign_link<'a>(&'a self, _tx: &'a mut PgConnection, _by: Asker<'a>, person: Uuid) -> Later<'a, Page> {
        Box::pin(async move {
            open(&self.signed).push(person);
            Ok(Page { url: "https://harbor.example.com/sign#sample".into() })
        })
    }

    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Read<Vec<Receipt>>> {
        Box::pin(async move {
            type Pays = (Uuid, Uuid, String, i64, String, NaiveDate);
            let row: Option<Pays> = sqlx::query_as(
                "SELECT m.id, m.club_id, p.name, l.amount_minor, l.currency::text, m.starts_on FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
                 JOIN catalog.plan p ON p.id = m.plan_id JOIN memberships.membership_price_line l ON l.membership_id = m.id
                 WHERE a.person_id = $1 AND p.billing_cadence = 'monthly' ORDER BY m.starts_on, m.id LIMIT 1",
            )
            .bind(payer)
            .fetch_optional(db)
            .await?;
            let Some((id, club_id, plan, amount_minor, currency, since)) = row else { return Ok(Read::now(vec![])) };
            let first = Utc::now().date_naive().with_day(1).unwrap_or(since);
            let all: Vec<Receipt> = (0..24u32)
                .filter_map(|n| first.checked_sub_months(Months::new(n)))
                .take_while(|d| *d >= since)
                .map(|date| Receipt {
                    id: Uuid::from_u128(id.as_u128() ^ u128::from(date.num_days_from_ce() as u32)),
                    number: format!("S{}", date.format("%y%m")),
                    date,
                    club_id,
                    what: format!("{plan}, {}", date.format("%B")),
                    total: Money { amount_minor, currency: currency.clone() },
                    state: "paid".into(),
                })
                .collect();
            let skip = after.and_then(|a| all.iter().position(|r| r.id == a)).map_or(0, |p| p + 1);
            Ok(Read::now(all.into_iter().skip(skip).take(limit as usize).collect()))
        })
    }

    fn payment_page<'a>(
        &'a self,
        _tx: &'a mut PgConnection,
        _by: Asker<'a>,
        _club: Uuid,
        _purpose: PaymentPurpose,
        return_url: &'a str,
    ) -> Later<'a, Outcome<Page>> {
        Box::pin(async move { Ok(Outcome::Done(Page { url: paid(return_url) })) })
    }

    fn request<'a>(&'a self, _db: &'a mut PgConnection, member: Uuid, id: Uuid) -> Later<'a, Option<MyRequest>> {
        Box::pin(async move {
            self.settle();
            Ok(open(&self.asked).get(&id).filter(|a| a.member == member).map(|a| a.shown(id)))
        })
    }

    fn requests<'a>(&'a self, _db: &'a mut PgConnection, member: Uuid) -> Later<'a, Vec<MyRequest>> {
        Box::pin(async move {
            self.settle();
            let mut all: Vec<MyRequest> = open(&self.asked).iter().filter(|a| a.1.member == member).map(|(id, a)| a.shown(*id)).collect();
            all.retain(|r| r.state == RequestState::Checking);
            all.sort_by_key(|r| r.asked_at);
            Ok(all)
        })
    }

    fn pass<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, session: Uuid, people: &'a [Uuid], ask: &'a PassAsk) -> Later<'a, Pass> {
        Box::pin(async move {
            let names: Vec<(Uuid, String)> = sqlx::query_as(
                "SELECT id, coalesce(nullif(preferred_name, ''), first_name) || ' ' || last_name FROM people.person WHERE id = ANY($1) ORDER BY array_position($1, id)",
            )
            .bind(people)
            .fetch_all(tx)
            .await?;
            let key = ask.phone_key.clone().unwrap_or_else(|| session.to_string());
            let mut phones = open(&self.phones);
            let other = phones.iter().any(|(who, p)| who.0 == by.person && p.key != key);
            if other && !ask.moves {
                return Err(Error::because(409, "pass_elsewhere", "Your entry code is on another phone."));
            }
            if other {
                phones.retain(|who, _| who.0 != by.person);
            }
            let mut all = Vec::new();
            for (person_id, name) in names {
                let new = || Phone { pass: Uuid::now_v7(), key: key.clone(), session };
                let phone = phones.entry((by.person, person_id)).or_insert_with(new);
                phone.session = session;
                all.push(PassPerson { person_id, name, code: PassCode::Made { pass_id: phone.pass } });
            }
            let now = Utc::now();
            Ok(Pass { now, good_until: now + Duration::days(30), code_seconds: 30, people: all })
        })
    }

    fn end_pass<'a>(&'a self, _tx: &'a mut PgConnection, _by: Asker<'a>, session: Uuid) -> Later<'a, ()> {
        Box::pin(async move {
            open(&self.phones).retain(|_, p| p.session != session);
            Ok(())
        })
    }
}
