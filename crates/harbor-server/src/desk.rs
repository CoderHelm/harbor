//! The front desk: a scan or a search, the person at once, and who came in.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Utc};
use futures_util::future::try_join_all;
use harbor_core::access::EntryDecision;
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{AtClub, Club, Found, at_desk, facts, may_enter, member_of, read, rule, who};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::desk::{HOLD, why_not};
use crate::billing::{debts, invoices, payments};
use crate::change::{self, Answer, Change, audit, begin_change, event};
use crate::check_in_screens::{self, NoPhoto};
use crate::connected::command;
use crate::connected::door::{self, Asked, EntrySaid, Visit};
use crate::demo_faces;
use crate::documents;
use crate::error::{Error, Problem, Result, Sent};
use crate::people::{self, age, like};
use crate::sales;
use crate::schedule::time;
use crate::stock::{self, Shelf};

/// A second scan this soon is the same visit.
const SAME_VISIT_SECONDS: i64 = 60;

/// Something to do about the person at the desk.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct Todo {
    /// `sign`, `owes`, `pay_expired`, `note`, `birthday`, `ending`, `no_guardian`, or `clock` while the clock of the club is not certain.
    pub code: String,
    pub text: String,
    /// The note or the account it is about.
    pub about_id: Option<Uuid>,
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AtHome {
    pub person_id: Uuid,
    pub name: String,
    pub age: Option<u32>,
    pub photo: Option<i32>,
    pub allowed: bool,
    /// Why, as in `decision`.
    pub reason: String,
    /// Came in today.
    pub inside: bool,
    /// When they came in today, the last time.
    pub in_at: Option<DateTime<Utc>>,
    /// Under 18, or known to be a child when there is no birth date.
    pub child: bool,
    /// Only when the first name, or the last name and the birth date, are those of somebody else here. Left out for whoever may not see it
    /// outside the desk.
    pub born: Option<NaiveDate>,
    /// The paper that is missing, when `reason` is `unsigned`.
    pub unsigned: Option<String>,
}

/// An account this person may charge to: their own, or that of someone who pays for them.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Payer {
    pub person_id: Uuid,
    pub name: String,
    pub owes_minor: i64,
    /// The most of it that can be paid at this desk, because another system bills the rest. Empty when all of it can.
    pub takes_at_most_minor: Option<i64>,
    /// Account credit they can spend at the desk. What is owed comes first, so it is not in it.
    #[sqlx(default)]
    pub credit_minor: i64,
    /// The part of it that should have been paid by yesterday. What is on its way or has a later day is not in it.
    #[sqlx(default)]
    pub overdue_minor: i64,
    /// The day the oldest of it was due.
    #[sqlx(default)]
    pub overdue_since: Option<NaiveDate>,
    #[serde(skip)]
    account_id: Option<Uuid>,
    /// The card or bank account on file that is charged first. Empty when there is none that still works.
    pub method_id: Option<Uuid>,
    pub method: Option<String>,
    /// Set when the last payment asked of them was declined.
    pub declined_on: Option<NaiveDate>,
    pub declined_why: Option<String>,
    /// Why the desk takes nothing from them for now. Empty when it may.
    #[sqlx(default)]
    pub hold: Option<String>,
    #[serde(skip)]
    #[sqlx(default)]
    declined_how: Option<String>,
}

/// Something of the club they still have.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Loan {
    pub id: Uuid,
    pub item: String,
    pub lent_at: DateTime<Utc>,
}

/// A class they are booked into today at this club.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct TodayClass {
    pub booking_id: Uuid,
    pub session_id: Uuid,
    pub name: String,
    pub space: Option<String>,
    /// The start as the clock of the club shows it, such as `2030-01-31T18:00`.
    pub starts_local: String,
    /// `booked`, `waiting` or `attended`.
    pub state: String,
}

/// Everything the desk needs about one person.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct DeskCard {
    pub person_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub goes_by: Option<String>,
    pub age: Option<u32>,
    pub home_club: Option<String>,
    pub joined_on: Option<NaiveDate>,
    /// Changes when the photo does. Empty when there is none.
    pub photo: Option<i32>,
    /// The day the photo was saved.
    pub photo_from: Option<NaiveDate>,
    /// They said no to a photo, or a parent did for a child. Staff check who they are instead.
    pub photo_declined: bool,
    /// Under 18, or known to be a child when there is no birth date.
    pub child: bool,
    /// Of a child without a photo by choice, to be asked for at each visit, and of somebody whose name another of the family has. Left out
    /// for whoever may not see it outside the desk.
    pub born: Option<NaiveDate>,
    pub decision: EntryDecision,
    /// What a restriction stops at this club today: `enter`, `book`, `buy` and `sign_in`.
    pub restricted: Vec<String>,
    /// The plans by which they pay a member's price here today. Empty when they pay the usual one.
    pub member_of: Vec<Uuid>,
    pub todos: Vec<Todo>,
    pub household: Vec<AtHome>,
    pub payers: Vec<Payer>,
    /// The last time they came in here before now.
    pub last_in: Option<DateTime<Utc>>,
    pub visits_this_month: i64,
    /// Guests they may still bring this month.
    pub guests_left: i64,
    pub phone: Option<String>,
    pub loans: Vec<Loan>,
    pub classes: Vec<TodayClass>,
}

#[derive(Serialize, Deserialize, FromRow, Clone, ToSchema)]
pub struct EntryRow {
    pub id: Uuid,
    pub happened_at: DateTime<Utc>,
    pub person_id: Option<Uuid>,
    /// The person or the guest. Empty when nobody knows who it was.
    pub name: Option<String>,
    pub photo: Option<i32>,
    pub point: Option<String>,
    pub let_in: bool,
    /// `code`, `card`, `no_card` or `guest`.
    pub how: String,
    pub reason: String,
    pub words: String,
    /// Let in though Harbor said no.
    pub overruled: bool,
    pub note: Option<String>,
    /// Whose card or name was at the desk, when it was another of the family.
    pub came_with: Option<String>,
    /// Decided by a door that had lost its link.
    pub offline: bool,
    /// Written by mistake, and no longer counted.
    pub undone: bool,
    /// Of the club, so the time can be read as its clock shows it.
    pub time_zone: String,
}

const ENTRY: &str =
    "SELECT e.id, e.happened_at, e.person_id, coalesce(p.first_name || ' ' || p.last_name, g.name) AS name, ph.version AS photo, pt.name AS point,
    e.let_in, e.how, e.reason, e.words, e.overruled, e.note, w.first_name || ' ' || w.last_name AS came_with, e.offline,
    EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id) AS undone, c.time_zone
  FROM access.entry e LEFT JOIN people.person p ON p.id = e.person_id LEFT JOIN people.person w ON w.id = e.came_with LEFT JOIN access.guest_pass g ON g.id = e.guest_pass_id
  LEFT JOIN people.person_photo ph ON ph.person_id = e.person_id LEFT JOIN access.point pt ON pt.id = e.point_id
  JOIN platform.club c ON c.id = e.club_id";

async fn entry(db: &mut PgConnection, id: Uuid) -> Result<EntryRow> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{ENTRY} WHERE e.id = $1"))).bind(id).fetch_one(db).await?)
}

pub async fn card(db: &mut PgConnection, person: Uuid, club: &Club, now: DateTime<Utc>, asked: &Asked) -> Result<DeskCard> {
    let today = club.clock(now).date();
    #[derive(FromRow)]
    struct Who {
        first_name: String,
        last_name: String,
        preferred_name: Option<String>,
        birth_date: Option<NaiveDate>,
        home_club: Option<String>,
        joined_on: Option<NaiveDate>,
        photo: Option<i32>,
        photo_at: Option<DateTime<Utc>>,
        photo_declined: bool,
        child: bool,
    }
    let who: Option<Who> = sqlx::query_as(
        "SELECT p.first_name, p.last_name, p.preferred_name, p.birth_date, c.name AS home_club, p.joined_on, ph.version AS photo, ph.updated_at AS photo_at,
           EXISTS (SELECT 1 FROM people.no_photo n WHERE n.person_id = p.id) AS photo_declined, NOT people.is_adult(p) AS child
         FROM people.person p LEFT JOIN platform.club c ON c.id = p.home_club_id LEFT JOIN people.person_photo ph ON ph.person_id = p.id WHERE p.id = $1",
    )
    .bind(person)
    .fetch_optional(&mut *db)
    .await?;
    let who = who.ok_or_else(|| Error::not_found("person"))?;

    type Home = (Uuid, String, String, Option<NaiveDate>, Option<i32>, bool, Option<DateTime<Utc>>);
    let home: Vec<Home> = sqlx::query_as(
        "SELECT DISTINCT ON (p.birth_date, p.id) p.id, p.first_name, p.last_name, p.birth_date, ph.version, NOT people.is_adult(p),
           (SELECT max(e.happened_at) FROM access.entry e WHERE e.person_id = p.id AND e.let_in AND e.club_id = $2 AND e.happened_at >= $3 AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id))
         FROM people.household_member me JOIN people.household_member o ON o.household_id = me.household_id AND o.left_on IS NULL AND o.person_id <> me.person_id
         JOIN people.person p ON p.id = o.person_id LEFT JOIN people.person_photo ph ON ph.person_id = p.id
         WHERE me.person_id = $1 AND me.left_on IS NULL AND access.at_desk(p.id, ARRAY[$2]::uuid[], ARRAY[$2]::uuid[]) ORDER BY p.birth_date NULLS LAST, p.id",
    )
    .bind(person)
    .bind(club.id)
    .bind(day_start(club, today))
    .fetch_all(&mut *db)
    .await?;
    let mut everyone: Vec<Uuid> = home.iter().map(|h| h.0).collect();
    everyone.push(person);
    let facts = facts(&mut *db, club, &everyone, now).await?;
    let (clock, faceless) = (club.clock(now), without_photo(&mut *db, club, &everyone, now).await?);
    let own = |id: Uuid| facts.get(&id).map_or(EntryDecision::no("unknown", "Not found in Harbor."), |f| harbor_core::access::decide(f, clock));
    // Of the family nobody was asked about elsewhere, so there is no yes yet that a photo could follow.
    let elsewhere = door::decides_there(&mut *db, club.id).await?;
    let photo_next = |id: Uuid, d: EntryDecision| photo_first(d, faceless.contains(&id));
    let mut names: Vec<_> = home.iter().map(|h| (h.1.to_lowercase(), h.2.to_lowercase(), h.3)).collect();
    names.push((who.first_name.to_lowercase(), who.last_name.to_lowercase(), who.birth_date));
    // Two with one first name, or twins, are not told apart by their age.
    let alike = |at: usize| {
        let me = &names[at];
        names.iter().enumerate().any(|(i, o)| i != at && (o.0 == me.0 || (o.1 == me.1 && o.2.is_some() && o.2 == me.2)))
    };
    let mistaken = alike(home.len());
    let household = home
        .into_iter()
        .enumerate()
        .map(|(at, (person_id, first, last, born, photo, child, in_at))| {
            let d = if elsewhere { own(person_id) } else { photo_next(person_id, own(person_id)) };
            let unsigned = d.reason == "unsigned";
            AtHome {
                person_id,
                name: format!("{first} {last}"),
                age: born.and_then(|b| age(b, today)),
                photo,
                allowed: d.allowed,
                reason: d.reason,
                inside: in_at.is_some(),
                in_at,
                child,
                born: born.filter(|_| alike(at)),
                unsigned: facts.get(&person_id).filter(|_| unsigned).and_then(|f| f.unsigned.first().cloned()),
            }
        })
        .collect();
    let decision = photo_next(person, asked.or(own(person)));

    let mut payers: Vec<Payer> = sqlx::query_as(
        "SELECT p.id AS person_id, own.id AS account_id, p.first_name || ' ' || p.last_name AS name, coalesce((SELECT sum(l.amount_minor) FROM billing.account a
             JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable' WHERE a.person_id = p.id AND a.club_id = $2 AND a.currency = $3), 0)::bigint AS owes_minor,
           w.id AS method_id, w.label AS method, t.on_day AS declined_on, t.code AS declined_why, t.how AS declined_how, platform.owes_here(own.id) AS takes_at_most_minor
         FROM people.person p LEFT JOIN billing.account own ON own.person_id = p.id AND own.club_id = $2 AND own.currency = $3
         LEFT JOIN LATERAL (SELECT pm.id, coalesce(pm.label, CASE pm.kind WHEN 'card' THEN 'the card on file' ELSE 'the bank account on file' END) AS label
           FROM billing.payment_method pm WHERE pm.account_id = own.id AND pm.is_default AND pm.ended_at IS NULL AND (pm.expires_on IS NULL OR pm.expires_on >= $4)) w ON true
         LEFT JOIN LATERAL (SELECT x.* FROM (SELECT platform.local(y.created_at, c.zone_moments, c.zone_offsets)::date AS on_day, y.decline_code AS code, y.how, y.state FROM billing.payment y JOIN platform.club c ON c.id = y.club_id WHERE y.account_id = own.id
           ORDER BY y.created_at DESC LIMIT 1) x WHERE x.state = 'declined') t ON true
         WHERE p.id IN (SELECT unnest(ids) FROM (SELECT desk.payers($1, $4) AS ids) x) ORDER BY (p.id = $1) DESC, p.id",
    )
    .bind(person)
    .bind(club.id)
    .bind(&club.currency)
    .bind(today)
    .fetch_all(&mut *db)
    .await?;

    let accounts: Vec<Uuid> = payers.iter().filter(|p| p.owes_minor > 0).filter_map(|p| p.account_id).collect();
    for l in debts::overdue_of(&mut *db, club.id, &accounts, today).await? {
        if let Some(p) = payers.iter_mut().find(|p| p.account_id == Some(l.account_id)) {
            (p.overdue_minor, p.overdue_since) = (l.minor, l.since);
        }
    }
    if sales::takes(&mut *db, club.id, "credit").await? {
        for p in &mut payers {
            if let Some(account) = p.account_id
                && payments::may_charge(&mut *db, account).await?
            {
                p.credit_minor = invoices::credit_to_spend(&mut *db, account).await?;
            }
        }
    }
    let held = payments::news_waits(&mut *db, &accounts).await?;
    for p in &mut payers {
        if let Some(how) = &p.declined_how {
            p.declined_why = Some(why_not(how, p.declined_why.as_deref()).into());
        }
        p.hold = p.account_id.filter(|a| held.contains(a)).map(|_| HOLD.into());
    }

    let mut todos = todos(&mut *db, person, club, today, &who.first_name, who.birth_date, &payers, &own(person)).await?;
    if facts.get(&person).is_some_and(|f| f.clock_unsure) {
        let text = format!(
            "Harbor isn't sure of the time at {}. For now, nobody is stopped because of a date, their plan's hours or a late payment. Check people in as usual. If this message is still here in an hour, tell the person who manages Harbor.",
            club.name
        );
        todos.insert(0, Todo { code: "clock".into(), text, about_id: None, amount_minor: None, currency: None });
    }
    let month = today.with_day(1).unwrap_or(today);
    let (last_in, visits): (Option<DateTime<Utc>>, i64) = sqlx::query_as(
        "SELECT max(happened_at) FILTER (WHERE happened_at < $3), count(DISTINCT platform.local(happened_at, c.zone_moments, c.zone_offsets)::date) FILTER (WHERE happened_at >= $2)
         FROM access.entry e JOIN platform.club c ON c.id = e.club_id WHERE person_id = $1 AND club_id = $4 AND let_in AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)",
    )
    .bind(person)
    .bind(day_start(club, month))
    .bind(now)
    .bind(club.id)
    .fetch_one(&mut *db)
    .await?;
    let guests_left = (i64::from(rule(&mut *db, club.id).await?.guest_passes_month) - guests_this_month(&mut *db, person, today).await?).max(0);
    let phone = sqlx::query_scalar(
        "SELECT value FROM people.person_contact WHERE person_id = $1 AND kind = 'phone' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1",
    )
    .bind(person)
    .fetch_optional(&mut *db)
    .await?;
    let loans = sqlx::query_as("SELECT id, item, lent_at FROM desk.loan WHERE person_id = $1 AND club_id = $2 AND returned_at IS NULL ORDER BY lent_at, id")
        .bind(person)
        .bind(club.id)
        .fetch_all(&mut *db)
        .await?;
    let classes = sqlx::query_as(
        "SELECT b.id AS booking_id, b.session_id, coalesce(s.title, o.name, a.name) AS name, sp.name AS space, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, b.state
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.space sp ON sp.id = s.space_id
         LEFT JOIN bookings.offering o ON o.id = s.offering_id WHERE b.person_id = $1 AND s.club_id = $2 AND s.state = 'published' AND b.state IN ('booked', 'waiting', 'attended')
           AND s.starts_at >= $3 AND s.starts_at < $4 AND s.ends_at > $5 ORDER BY s.starts_at, b.id",
    )
    .bind(person)
    .bind(club.id)
    .bind(day_start(club, today))
    .bind(day_start(club, today.succ_opt().unwrap_or(today)))
    .bind(now)
    .fetch_all(&mut *db)
    .await?;
    Ok(DeskCard {
        phone,
        loans,
        classes,
        person_id: person,
        age: who.birth_date.and_then(|b| age(b, today)),
        first_name: who.first_name,
        last_name: who.last_name,
        goes_by: who.preferred_name,
        home_club: who.home_club,
        joined_on: who.joined_on,
        photo: who.photo,
        photo_from: who.photo_at.map(|at| club.clock(at).date()),
        photo_declined: who.photo.is_none() && who.photo_declined,
        child: who.child,
        born: who.birth_date.filter(|_| mistaken || (who.child && who.photo.is_none() && who.photo_declined)),
        decision,
        restricted: restricted(&mut *db, person, club, today).await?,
        member_of: member_of(&mut *db, person, club).await?,
        todos,
        household,
        payers,
        last_in,
        visits_this_month: visits,
        guests_left,
    })
}

async fn restricted(db: &mut PgConnection, person: Uuid, club: &Club, today: NaiveDate) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT s FROM people.block b, unnest(b.scope) s WHERE b.person_id = $1 AND (b.club_id IS NULL OR b.club_id = $2) AND b.lifted_at IS NULL
           AND b.starts_on <= $3 AND (b.ends_on IS NULL OR b.ends_on >= $3) ORDER BY s",
    )
    .bind(person)
    .bind(club.id)
    .bind(today)
    .fetch_all(db)
    .await?)
}

/// Of these, who is asked for a photo at the desk before they are checked in: nobody has taken one, nobody said no to it, and they
/// have not come in at this club today. A door and a screen never ask, for nobody is there to take it. Some clubs ask nobody.
pub async fn without_photo(db: &mut PgConnection, club: &Club, people: &[Uuid], now: DateTime<Utc>) -> Result<HashSet<Uuid>> {
    if check_in_screens::of(&mut *db, club.id).await?.no_photo != NoPhoto::Ask {
        return Ok(HashSet::new());
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM unnest($1) p(id) WHERE NOT EXISTS (SELECT 1 FROM people.person_photo WHERE person_id = p.id)
           AND NOT EXISTS (SELECT 1 FROM people.no_photo WHERE person_id = p.id)
           AND NOT EXISTS (SELECT 1 FROM access.entry e WHERE e.person_id = p.id AND e.club_id = $2 AND e.let_in AND e.happened_at >= $3
             AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id))",
    )
    .bind(people)
    .bind(club.id)
    .bind(day_start(club, club.clock(now).date()))
    .fetch_all(db)
    .await?;
    Ok(ids.into_iter().collect())
}

/// The same for a list of people nobody was asked about. Where another system decides, a photo is only asked for after its yes.
async fn asked_for_photo(db: &mut PgConnection, club: &Club, people: &[Uuid], now: DateTime<Utc>) -> Result<HashSet<Uuid>> {
    if door::decides_there(&mut *db, club.id).await? { Ok(HashSet::new()) } else { without_photo(db, club, people, now).await }
}

/// Whatever else is in the way comes first. The photo is asked for when all the rest is fine.
pub fn photo_first(decision: EntryDecision, asked: bool) -> EntryDecision {
    if !(decision.allowed && asked) {
        return decision;
    }
    EntryDecision { allowed: false, reason: "photo".into(), words: "Photo needed.".into(), ..decision }
}

/// A birth date is read here only by whoever may read it on the page of that person.
async fn as_seen_by(db: &mut PgConnection, caller: &Caller, card: &mut DeskCard) -> Result<()> {
    let clubs = caller.clubs("people.read").ok();
    let dates = std::iter::once((card.person_id, &mut card.born)).chain(card.household.iter_mut().map(|h| (h.person_id, &mut h.born)));
    for (person, born) in dates.filter(|d| d.1.is_some()) {
        let sees = match &clubs {
            Some(clubs) => sqlx::query_scalar("SELECT people.at_clubs($1, $2)").bind(person).bind(clubs).fetch_one(&mut *db).await?,
            None => false,
        };
        *born = born.filter(|_| sees);
    }
    Ok(())
}

/// The moment a day began at the club.
pub fn day_start(club: &Club, day: NaiveDate) -> DateTime<Utc> {
    time::moment(Zone::of_club(&club.time_zone), day.and_time(NaiveTime::MIN))
}

#[allow(clippy::too_many_arguments)]
async fn todos(
    db: &mut PgConnection,
    person: Uuid,
    club: &Club,
    today: NaiveDate,
    first: &str,
    born: Option<NaiveDate>,
    payers: &[Payer],
    decision: &EntryDecision,
) -> Result<Vec<Todo>> {
    let mut out = Vec::new();
    let plain = |code: &str, text: String, about_id: Option<Uuid>| Todo { code: code.into(), text, about_id, amount_minor: None, currency: None };
    let notes: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, body FROM people.person_note WHERE person_id = $1 AND at_desk AND (visible_to = 'everyone' OR club_id = $2) ORDER BY written_at DESC LIMIT 5",
    )
    .bind(person)
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    for (id, body) in notes {
        out.push(plain("note", body, Some(id)));
    }
    for paper in documents::needed(&mut *db, club, &[person], None, today).await?.remove(&person).unwrap_or_default() {
        out.push(plain("sign", format!("{} is not signed.", paper.title), Some(paper.requirement_id)));
    }
    for p in payers.iter().filter(|p| p.owes_minor > 0) {
        let whose = if p.person_id == person { "Owes".into() } else { format!("{} owes", p.name) };
        let text = format!("{whose} {} {}.", harbor_core::money::format(p.owes_minor, &club.currency), club.currency);
        out.push(Todo { code: "owes".into(), text, about_id: Some(p.person_id), amount_minor: Some(p.owes_minor), currency: Some(club.currency.clone()) });
    }
    let expired: Option<(String,)> = sqlx::query_as(
        "SELECT coalesce(pm.label, 'The stored way to pay') FROM billing.account a JOIN billing.payment_method pm ON pm.account_id = a.id AND pm.is_default
         WHERE a.person_id = $1 AND a.club_id = $2 AND pm.expires_on < $3 LIMIT 1",
    )
    .bind(person)
    .bind(club.id)
    .bind(today)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((label,)) = expired {
        out.push(plain("pay_expired", format!("{label} has expired."), None));
    }
    if let (Some(plan), Some(until)) = (&decision.plan, decision.until)
        && (until - today).num_days() <= 30
    {
        out.push(plain("ending", format!("{plan} ends on {until}."), None));
    }
    let birthday = born.is_some_and(|b| {
        (b.month(), b.day()) == (today.month(), today.day())
            || ((b.month(), b.day()) == (2, 29) && !today.leap_year() && (today.month(), today.day()) == (2, 28))
    });
    if let Some(turns) = born.filter(|_| birthday).and_then(|b| age(b, today)) {
        // A grown-up's age is nobody's business at a busy desk.
        out.push(plain("birthday", if turns < 18 { format!("{first} turns {turns} today.") } else { format!("It is {first}'s birthday today.") }, None));
    }
    Ok(out)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Scan {
    pub club_id: Uuid,
    /// The desk it was scanned at.
    pub point_id: Option<Uuid>,
    /// What the scanner typed.
    pub text: String,
    /// The same was read here a moment ago and nobody was found, so it is the whole number.
    #[serde(default)]
    pub again: bool,
    /// Somebody typed the number, and no scanner read it. When nobody has it, nothing is written down.
    #[serde(default)]
    pub by_hand: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ScanAnswer {
    /// `person`, `guest`, `item` or `unknown`.
    pub kind: String,
    pub card: Option<DeskCard>,
    pub guest: Option<Guest>,
    pub item: Option<Shelf>,
    /// What was written in the entry log.
    pub entry: Option<EntryRow>,
    /// They were already scanned a moment ago, so nothing new was written.
    pub again: bool,
    /// For `unknown`: what to say. The reason in `entry` is `not_read` when the card has to be scanned again, and `unknown` when
    /// it was read whole and is nobody's.
    pub words: Option<String>,
    /// For `unknown`: the code was read whole and is nobody's, here or in the current system, so it can be given to somebody.
    pub may_give: bool,
    /// Who decided, at a club where another system still does.
    pub said: Option<EntrySaid>,
    /// They came in somewhere else in this club less than a minute ago. Compare the photo, since somebody may have sent the code on.
    pub just_in: Option<JustIn>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct JustIn {
    /// The desk or the door. Empty when the entry names none.
    pub point: Option<String>,
    pub at: DateTime<Utc>,
}

async fn just_in(db: &mut PgConnection, person: Uuid, club: Uuid, here: Option<Uuid>, now: DateTime<Utc>) -> Result<Option<JustIn>> {
    Ok(sqlx::query_as(
        "SELECT pt.name AS point, e.happened_at AS at FROM access.entry e LEFT JOIN access.point pt ON pt.id = e.point_id
         WHERE e.person_id = $1 AND e.club_id = $2 AND e.let_in AND e.point_id IS DISTINCT FROM $3 AND e.happened_at > $4 - interval '1 minute'
           AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id) ORDER BY e.happened_at DESC LIMIT 1",
    )
    .bind(person)
    .bind(club)
    .bind(here)
    .bind(now)
    .fetch_optional(db)
    .await?)
}

fn empty(kind: &str) -> ScanAnswer {
    ScanAnswer { kind: kind.into(), card: None, guest: None, item: None, entry: None, again: false, words: None, may_give: false, said: None, just_in: None }
}

struct NewEntry<'a> {
    club: Uuid,
    point: Option<Uuid>,
    person: Option<Uuid>,
    guest: Option<Uuid>,
    let_in: bool,
    how: &'a str,
    decision: &'a EntryDecision,
    overruled: bool,
    note: Option<&'a str>,
    came_with: Option<Uuid>,
    /// How old the data was, for somebody let in without an answer.
    data_as_of: Option<DateTime<Utc>>,
}

async fn record(tx: &mut PgConnection, actor: &Value, e: NewEntry<'_>) -> Result<EntryRow> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO access.entry (id, club_id, point_id, person_id, guest_pass_id, let_in, how, reason, words, overruled, note, came_with, actor, happened_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, now())",
    )
    .bind(id)
    .bind(e.club)
    .bind(e.point)
    .bind(e.person)
    .bind(e.guest)
    .bind(e.let_in)
    .bind(e.how)
    .bind(&e.decision.reason)
    .bind(&e.decision.words)
    .bind(e.overruled)
    .bind(e.note)
    .bind(e.came_with)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    let kind = if e.let_in { "entry.let_in" } else { "entry.refused" };
    event(tx, actor, kind, ("entry", id), 1, json!({ "club_id": e.club, "person_id": e.person, "reason": e.decision.reason })).await?;
    // The entry log is the record of an ordinary visit. Overruling Harbor is a change someone answers for.
    if e.let_in && !e.overruled && e.decision.reason == door::WITHOUT_ANSWER {
        door::note_without_answer(tx, actor, id, e.club, e.person, e.data_as_of).await?;
    }
    if e.overruled || e.reason_of_staff() {
        audit(
            tx,
            actor,
            if e.let_in { "door.opened_by_hand" } else { "entry.turned_away" },
            ("entry", id),
            e.person,
            None,
            Some(json!({ "reason": e.note, "was": e.decision.reason, "club_id": e.club })),
        )
        .await?;
    }
    entry(tx, id).await
}

impl NewEntry<'_> {
    fn reason_of_staff(&self) -> bool {
        !self.let_in && self.note.is_some()
    }
}

/// One at a time for each person, so two scans at once are one visit.
async fn hold(tx: &mut PgConnection, person: Uuid) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("entry {person}"))).execute(tx).await?;
    Ok(())
}

/// Locks several, always in the same order, so that two desks never wait for each other.
async fn hold_all(tx: &mut PgConnection, people: &[Uuid]) -> Result<()> {
    let mut people = people.to_vec();
    people.sort();
    people.dedup();
    for person in people {
        hold(tx, person).await?;
    }
    Ok(())
}

/// The visit of a moment ago. Asked again it is the same one.
async fn visit_just_now(tx: &mut PgConnection, person: Uuid, club: Uuid, now: DateTime<Utc>) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM access.entry e WHERE person_id = $1 AND club_id = $2 AND let_in AND happened_at > $3 AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id) ORDER BY happened_at DESC LIMIT 1",
    )
    .bind(person)
    .bind(club)
    .bind(now - chrono::Duration::seconds(SAME_VISIT_SECONDS))
    .fetch_optional(tx)
    .await?)
}

/// The id that the current system uses for this desk. Empty when nobody has given it.
async fn point_at(db: &mut PgConnection, point: Option<Uuid>, club: Uuid) -> Result<Option<String>> {
    if let Some(point) = point {
        let found: Option<(String,)> = sqlx::query_as("SELECT coalesce(id_there, '') FROM access.point WHERE id = $1 AND club_id = $2 AND closed_at IS NULL")
            .bind(point)
            .bind(club)
            .fetch_optional(db)
            .await?;
        return found.map(|p| Some(p.0)).ok_or_else(|| Error::invalid("point_id", "That desk is not at this club."));
    }
    Ok(None)
}

/// Read a code, a card, a guest pass or the barcode of an item. A member is checked in, or the answer says why not. Either way it is written down. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/scan", operation_id = "scan", tag = "Front desk", request_body = Scan, responses((status = 200, body = ScanAnswer)))]
pub async fn scan(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<Scan>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let text = body.text.trim();
    if text.is_empty() || text.len() > 400 {
        return Err(Error::invalid("text", "Scan again."));
    }
    let asked = ask_first(&app, &body).await?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/scan");
    let (mut answer, visit) = scanned(&mut change.tx, &caller.actor(), &body, asked, true).await?;
    if let Some(card) = answer.card.as_mut() {
        as_seen_by(&mut change.tx, &caller, card).await?;
    }
    finish(&app, change, Answer::unversioned(StatusCode::OK, &answer)?, visit).await
}

/// Saves the answer to a scan, and then tells the current system of the visit where it has to know.
pub async fn finish(app: &App, change: Change, answer: Answer, visit: Option<Uuid>) -> Result<Answer> {
    let answer = change.finish(app, answer).await?;
    if let Some(id) = visit {
        command::soon(app, id).await?;
    }
    Ok(answer)
}

/// What is known about a scan before anything is written.
pub struct AskedFirst {
    club: Club,
    /// The id of the desk in the current system, or empty.
    place: String,
    /// What read the code. A code from a phone is good at the desk that read it first.
    reader: Uuid,
    asked: Asked,
}

/// Another system may take a second to answer, so it is asked before anything here is held.
pub async fn ask_first(app: &App, body: &Scan) -> Result<AskedFirst> {
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, body.club_id).await?;
    let place = point_at(&mut db, body.point_id, club.id).await?.unwrap_or_default();
    drop(db);
    let reader = body.point_id.unwrap_or(club.id);
    let asked = door::scan(app, &club, door::At { reader, place: &place, gate: false }, body.text.trim()).await?;
    Ok(AskedFirst { club, place, reader, asked })
}

/// Reads what was scanned, and writes down that somebody came in or was refused. `sells` is at the desk, where the barcode of an item is looked for too, and not at a screen that stands apart.
/// The id is what the current system is told about the visit.
pub async fn scanned(tx: &mut PgConnection, actor: &Value, body: &Scan, first: AskedFirst, sells: bool) -> Result<(ScanAnswer, Option<Uuid>)> {
    let AskedFirst { club, place, reader, mut asked } = first;
    let (now, text, mut visit) = (Utc::now(), body.text.trim(), None);
    let first = match asked.found.take() {
        Some(found) => Some(found),
        None => who(tx, text, club.id, Some(reader), now).await?,
    };
    // The barcode of an item is looked for first where nobody has the number, so that it is not taken for a part of a card.
    let item = if sells && first.is_none() { stock::by_barcode(tx, text, club.id).await? } else { None };
    let found = match item {
        Some(item) => Err(item),
        None => Ok(read(tx, first, text, club.id, body.again || body.by_hand).await?),
    };
    let mut answer = match found {
        Err(item) => ScanAnswer { item: Some(item), ..empty("item") },
        Ok(Found::Person(person, how)) => {
            hold(tx, person).await?;
            let mut card = card(tx, person, &club, now, &asked).await?;
            // Nobody stands at a screen to take a photo, so it holds nobody back there.
            if !sells && card.decision.reason == "photo" {
                card.decision = asked.or(may_enter(tx, person, club.id, now).await?);
            }
            // The screen has no room to say that nobody answered, so there it is never a yes. The desk can still decide.
            if !sells && card.decision.allowed && card.decision.reason == door::WITHOUT_ANSWER {
                card.decision = EntryDecision::no("ask_desk", card.decision.words);
            }
            let just_in = just_in(tx, person, club.id, body.point_id, now).await?;
            // Whoever is blocked since then is not let in a second time, however short the while.
            let recent = visit_just_now(tx, person, club.id, now).await?.filter(|_| card.decision.reason != "blocked");
            let (entry, again) = match recent {
                Some(id) => (entry(tx, id).await?, true),
                None => {
                    let d = card.decision.clone();
                    let new = NewEntry {
                        club: club.id,
                        point: body.point_id,
                        person: Some(person),
                        guest: None,
                        let_in: d.allowed,
                        how,
                        decision: &d,
                        overruled: false,
                        note: None,
                        came_with: None,
                        data_as_of: asked.data_as_of(),
                    };
                    let made = record(tx, actor, new).await?;
                    if made.let_in {
                        visit = door::came_in(tx, actor, Visit { entry: made.id, club: club.id, person, place: &place, at: made.happened_at }).await?;
                    }
                    (made, false)
                }
            };
            if again {
                card.last_in = Some(entry.happened_at);
            }
            ScanAnswer { card: Some(card), entry: Some(entry), again, said: asked.said.clone(), just_in, ..empty("person") }
        }
        Ok(Found::Guest(id)) => {
            let guest = guest(tx, id).await?;
            match guest {
                Some(g) if g.club_id == club.id && sells => ScanAnswer { guest: Some(g), ..empty("guest") },
                // A guest is checked in by somebody at the desk, who is told that they are here.
                Some(g) if g.club_id == club.id => {
                    let decision = EntryDecision::no("guest", "Guests check in at the front desk.");
                    let new = NewEntry {
                        club: club.id,
                        point: body.point_id,
                        person: None,
                        guest: Some(id),
                        let_in: false,
                        how: "guest",
                        decision: &decision,
                        overruled: false,
                        note: None,
                        came_with: None,
                        data_as_of: None,
                    };
                    ScanAnswer { entry: Some(record(tx, actor, new).await?), guest: Some(g), ..empty("guest") }
                }
                _ => {
                    let decision = EntryDecision::no("other_club", "This guest pass is not for this club.");
                    let new = NewEntry {
                        club: club.id,
                        point: body.point_id,
                        person: None,
                        guest: None,
                        let_in: false,
                        how: "guest",
                        decision: &decision,
                        overruled: false,
                        note: None,
                        came_with: None,
                        data_as_of: None,
                    };
                    ScanAnswer { entry: Some(record(tx, actor, new).await?), words: Some(decision.words), ..empty("unknown") }
                }
            }
        }
        Ok(Found::No(None, decision)) if body.by_hand => {
            let decision = asked.or_nobody(decision);
            ScanAnswer { may_give: door::is_card(text) && decision.reason == "unknown", words: Some(decision.words), ..empty("unknown") }
        }
        Ok(Found::No(person, decision)) => {
            let decision = if person.is_none() { asked.or_nobody(decision) } else { decision };
            let new = NewEntry {
                club: club.id,
                point: body.point_id,
                person,
                guest: None,
                let_in: false,
                how: if person.is_none() && harbor_core::access::is_code(text) { "code" } else { "card" },
                decision: &decision,
                overruled: false,
                note: None,
                came_with: None,
                data_as_of: None,
            };
            let entry = record(tx, actor, new).await?;
            let card = match person {
                // The card is no good, though the person may be.
                Some(p) => Some(DeskCard { decision: decision.clone(), ..card(tx, p, &club, now, &Asked::default()).await? }),
                None => None,
            };
            ScanAnswer {
                kind: if card.is_some() { "person" } else { "unknown" }.into(),
                may_give: card.is_none() && door::is_card(text) && decision.reason == "unknown",
                card,
                entry: Some(entry),
                words: Some(decision.words),
                ..empty("unknown")
            }
        }
    };
    if let Some(card) = answer.card.as_mut() {
        card.todos.sort_by_key(|t| ["note", "sign", "owes", "pay_expired"].iter().position(|c| *c == t.code).unwrap_or(9));
    }
    Ok((answer, visit))
}

/// Of people with the same few letters no more are looked at than this.
const COUNTED: i64 = 1_000;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FindAtDesk {
    pub club_id: Uuid,
    pub text: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct FoundPerson {
    pub person_id: Uuid,
    pub name: String,
    /// Left out for whoever may not see the person outside the desk.
    pub birth_date: Option<NaiveDate>,
    /// What the text was found in: `name`, `phone`, `email` or `number`.
    pub matched: String,
    /// The text is their whole phone number or email address, so they are most likely the same person.
    pub same: bool,
    /// They came in at this club today.
    pub here_today: bool,
    pub plan: Option<String>,
    pub state: Option<String>,
    pub home_club: Option<String>,
    pub photo: Option<i32>,
    /// Whether they may come in now, and why or why not, as in `EntryDecision`.
    #[sqlx(default)]
    pub allowed: bool,
    #[sqlx(default)]
    pub reason: String,
    #[sqlx(default)]
    pub words: String,
    #[serde(skip)]
    #[schema(ignore)]
    total: i64,
    #[serde(skip)]
    #[schema(ignore)]
    more: bool,
}

#[derive(Serialize, ToSchema)]
pub struct DeskFound {
    /// The first eight: those who came in today, then members of this club, then the others.
    pub people: Vec<FoundPerson>,
    /// How many people match.
    pub total: i64,
    /// More match than that, and nobody counted on.
    pub more: bool,
    pub guests: Vec<Guest>,
    pub items: Vec<Shelf>,
}

/// People, today's guests and items that match what is being typed.
#[utoipa::path(get, path = "/v1/desk/find", operation_id = "findAtDesk", tag = "Front desk", params(FindAtDesk), responses((status = 200, body = DeskFound)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<FindAtDesk>) -> Result<Json<DeskFound>> {
    caller.need_at("desk.use", q.club_id)?;
    let text = q.text.trim().to_lowercase();
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    if text.chars().count() < 2 {
        return Ok(Json(DeskFound { people: vec![], total: 0, more: false, guests: vec![], items: vec![] }));
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let phone = (digits.len() >= 4 && text.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c))).then(|| like(&digits));
    let desks = caller.clubs("desk.use")?;
    let reads = caller.clubs("people.read").ok();
    let known = reads.clone().unwrap_or_else(|| desks.clone());
    // Two letters are in half of all names, so they count where a name begins.
    let begins = like(&text).trim_start_matches('%').to_string();
    let inside = if text.chars().count() < 3 { format!("% {begins}") } else { like(&text) };
    let mut people: Vec<FoundPerson> = sqlx::query_as(
        "WITH named AS NOT MATERIALIZED (SELECT id, home_club_id, lower(first_name || ' ' || last_name || ' ' || coalesce(preferred_name, '')) AS name FROM people.person),
         today AS (SELECT DISTINCT person_id AS id FROM access.entry e WHERE club_id = $4 AND happened_at >= $8 AND let_in AND person_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)),
         hit AS (
           SELECT n.id FROM today JOIN named n USING (id) WHERE n.name LIKE $1 OR n.name LIKE $5
           UNION (SELECT id FROM named WHERE home_club_id = $4 AND (name LIKE $1 OR name LIKE $5) LIMIT $9)
           UNION (SELECT person_id FROM people.person_contact WHERE ended_at IS NULL AND (value LIKE $10 OR (kind = 'phone' AND value LIKE $2)) LIMIT $9)
           UNION SELECT person_id FROM people.person_external_ref WHERE lower(value) = $3
           UNION (SELECT id FROM named WHERE name LIKE $1 OR name LIKE $5 LIMIT $9)),
         seen AS (SELECT p.*, p.id IN (SELECT id FROM today) AS here_today FROM people.person p JOIN hit ON hit.id = p.id
           WHERE $6::uuid[] IS NULL OR (p.home_club_id = $4 AND $4 = ANY($6)) OR access.at_desk(p.id, $6, $7)),
         page AS (
           SELECT s.*, count(*) OVER () AS total, row_number() OVER (ORDER BY here_today DESC, (status = 'active' AND home_club_id = $4) IS TRUE DESC, (status = 'active') DESC,
             (lower(first_name) LIKE $5 OR lower(last_name) LIKE $5) DESC, lower(last_name), lower(first_name), id) AS place
           FROM seen s ORDER BY place LIMIT 10)
         SELECT p.id AS person_id, p.first_name || ' ' || p.last_name AS name, p.here_today, p.total, (SELECT count(*) FROM hit) >= $9 AS more,
           CASE WHEN $11 AND people.at_clubs(p.id, $12) THEN p.birth_date END AS birth_date,
           CASE WHEN n.name LIKE $1 OR n.name LIKE $5 THEN 'name'
             ELSE coalesce((SELECT t.kind FROM people.person_contact t WHERE t.person_id = p.id AND t.ended_at IS NULL AND t.kind IN ('phone', 'email')
               AND (t.value LIKE $10 OR (t.kind = 'phone' AND t.value LIKE $2)) LIMIT 1), 'number') END AS matched,
           EXISTS (SELECT 1 FROM people.person_contact t WHERE t.person_id = p.id AND t.ended_at IS NULL
             AND ((t.kind = 'email' AND lower(t.value) = $3) OR (t.kind = 'phone' AND t.value LIKE $13))) AS same,
           m.plan, m.state, c.name AS home_club, ph.version AS photo
         FROM page p JOIN named n ON n.id = p.id LEFT JOIN platform.club c ON c.id = p.home_club_id LEFT JOIN people.person_photo ph ON ph.person_id = p.id
         LEFT JOIN LATERAL (SELECT pl.name AS plan, ms.state FROM memberships.membership_person mp JOIN memberships.membership ms ON ms.id = mp.membership_id
           JOIN catalog.plan pl ON pl.id = ms.plan_id WHERE mp.person_id = p.id
           ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], ms.state), ms.starts_on DESC LIMIT 1) m ON true
         ORDER BY p.place",
    )
    .bind(&inside)
    .bind(&phone)
    .bind(&text)
    .bind(club.id)
    .bind(&begins)
    .bind(known)
    .bind(desks)
    .bind(day_start(&club, club.today()))
    .bind(COUNTED)
    .bind((text.chars().count() > 2).then(|| like(&text)))
    .bind(reads.is_some())
    .bind(reads.flatten())
    // Typed with or without the country, and long enough to be a whole number.
    .bind(phone.is_some().then_some(&digits).filter(|d| d.len() >= 9).map(|d| format!("%{d}")))
    .fetch_all(&mut *db)
    .await?;
    let (total, more) = people.first().map_or((0, false), |p| (p.total, p.more));
    let (now, ids) = (Utc::now(), people.iter().map(|p| p.person_id).collect::<Vec<_>>());
    let (facts, faceless) = (facts(&mut db, &club, &ids, now).await?, asked_for_photo(&mut db, &club, &ids, now).await?);
    for p in &mut people {
        if let Some(f) = facts.get(&p.person_id) {
            let d = photo_first(harbor_core::access::decide(f, club.clock(now)), faceless.contains(&p.person_id));
            (p.allowed, p.reason, p.words) = (d.allowed, d.reason, d.words);
        }
    }
    let guests = sqlx::query_as(crate::db::fixed(format!(
        "{GUEST} WHERE g.club_id = $1 AND g.valid_on = $2 AND g.cancelled_at IS NULL AND lower(g.name) LIKE $3 ORDER BY g.id LIMIT 4"
    )))
    .bind(club.id)
    .bind(club.today())
    .bind(like(&text))
    .fetch_all(&mut *db)
    .await?;
    let items = stock::matching(&mut db, club.id, &like(&text), 4).await?;
    Ok(Json(DeskFound { people, total, more, guests, items }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtDesk {
    pub club_id: Uuid,
    /// The desk that asks. Some systems say who may come in only for a desk or door they know.
    pub point_id: Option<Uuid>,
}

/// One person as the desk sees them: what this club needs to serve them, and nothing of another club. Nothing is written in the entry log.
#[utoipa::path(get, path = "/v1/desk/people/{id}", operation_id = "readDeskCard", tag = "Front desk", params(("id" = Uuid, Path), AtDesk),
    responses((status = 200, body = DeskCard), (status = 404, body = Problem)))]
pub async fn read_card(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AtDesk>) -> Result<Json<DeskCard>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    let id = at_desk(&mut db, &caller, id).await?;
    let place = point_at(&mut db, q.point_id, club.id).await?.unwrap_or_default();
    drop(db);
    let asked = door::ahead(&app, &club, &place, id).await?;
    let mut db = app.pool.acquire().await?;
    let mut card = card(&mut db, id, &club, Utc::now(), &asked).await?;
    as_seen_by(&mut db, &caller, &mut card).await?;
    Ok(Json(card))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EntryFilter {
    pub club_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    /// True for check-ins only, false for those who were not checked in.
    pub let_in: Option<bool>,
    /// Only those with this reason, such as `not_read`.
    pub reason: Option<String>,
    /// The id of the last entry you have, for more.
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct EntryPage {
    pub entries: Vec<EntryRow>,
    pub next: Option<Uuid>,
    /// Different people checked in today, when a club was asked for.
    pub in_today: Option<i64>,
}

/// Who came in, newest first.
#[utoipa::path(get, path = "/v1/desk/entries", operation_id = "listEntries", tag = "Front desk", params(EntryFilter), responses((status = 200, body = EntryPage)))]
pub async fn entries(State(app): State<App>, caller: Caller, Query(q): Query<EntryFilter>) -> Result<Json<EntryPage>> {
    let clubs = caller.clubs("desk.use")?;
    let limit = q.limit.unwrap_or(30).clamp(1, 200);
    let mut db = app.pool.acquire().await?;
    let club = match q.club_id {
        Some(id) => {
            caller.need_at("desk.use", id)?;
            Some(Club::read(&mut db, id).await?)
        }
        None => None,
    };
    let mut entries: Vec<EntryRow> = sqlx::query_as(crate::db::fixed(format!(
        "{ENTRY} WHERE ($1::uuid IS NULL OR e.club_id = $1) AND ($2::uuid IS NULL OR e.person_id = $2) AND ($3::boolean IS NULL OR e.let_in = $3)
           AND ($4::uuid IS NULL OR (e.happened_at, e.id) < (SELECT happened_at, id FROM access.entry WHERE id = $4)) AND ($5::uuid[] IS NULL OR e.club_id = ANY($5))
           AND ($7::text IS NULL OR e.reason = $7)
         ORDER BY e.happened_at DESC, e.id DESC LIMIT $6"
    )))
    .bind(q.club_id)
    .bind(q.person_id)
    .bind(q.let_in)
    .bind(q.after)
    .bind(&clubs)
    .bind(limit + 1)
    .bind(&q.reason)
    .fetch_all(&mut *db)
    .await?;
    let next = (entries.len() as i64 > limit).then(|| entries[limit as usize - 1].id);
    entries.truncate(limit as usize);
    let in_today = match club.filter(|_| q.after.is_none()) {
        None => None,
        Some(club) => {
            let (n,): (i64,) = sqlx::query_as("SELECT count(DISTINCT coalesce(person_id, guest_pass_id)) FROM access.entry e WHERE club_id = $1 AND let_in AND happened_at >= $2 AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)")
                .bind(club.id)
                .bind(day_start(&club, club.today()))
                .fetch_one(&mut *db)
                .await?;
            Some(n)
        }
    };
    Ok(Json(EntryPage { entries, next, in_today }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Reading {
    pub club_id: Uuid,
    pub club: String,
    /// The desk or the door. Empty for entries that name none.
    pub point_id: Option<Uuid>,
    pub point: Option<String>,
    /// Everything that was scanned there.
    pub scans: i64,
    /// Scans that were not read completely.
    pub not_read: i64,
    /// Cards that were read whole and are nobody's.
    pub nobodys: i64,
    /// When a scan was not read the last time.
    pub last_not_read: Option<DateTime<Utc>>,
    /// The clock the club goes by.
    pub time_zone: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReadingFilter {
    pub club_id: Option<Uuid>,
    /// How many days back. 7 when left out, and 31 at most.
    pub days: Option<i32>,
}

/// How well cards are read at each desk and door, the worst first.
#[utoipa::path(get, path = "/v1/desk/readings", operation_id = "listReadings", tag = "Front desk", params(ReadingFilter), responses((status = 200, body = Vec<Reading>)))]
pub async fn readings(State(app): State<App>, caller: Caller, Query(q): Query<ReadingFilter>) -> Result<Json<Vec<Reading>>> {
    let clubs = caller.clubs("desk.use")?;
    if let Some(id) = q.club_id {
        caller.need_at("desk.use", id)?;
    }
    Ok(Json(
        sqlx::query_as(
            "SELECT s.club_id, c.name AS club, s.point_id, p.name AS point, s.scans, s.not_read, s.nobodys, s.last_not_read, c.time_zone FROM (
               SELECT e.club_id, e.point_id, count(*) AS scans, count(*) FILTER (WHERE e.reason = 'not_read') AS not_read,
                 count(*) FILTER (WHERE e.reason = 'unknown') AS nobodys, max(e.happened_at) FILTER (WHERE e.reason = 'not_read') AS last_not_read
               FROM access.entry e WHERE e.how IN ('card', 'code') AND e.happened_at > now() - make_interval(days => $1)
                 AND ($2::uuid IS NULL OR e.club_id = $2) AND ($3::uuid[] IS NULL OR e.club_id = ANY($3))
               GROUP BY e.club_id, e.point_id) s
             JOIN platform.club c ON c.id = s.club_id LEFT JOIN access.point p ON p.id = s.point_id
             ORDER BY s.not_read::float8 / s.scans DESC, s.scans DESC, c.name, p.name LIMIT 200",
        )
        .bind(q.days.unwrap_or(7).clamp(1, 31))
        .bind(q.club_id)
        .bind(&clubs)
        .fetch_all(&app.pool)
        .await?,
    ))
}

/// How somebody is checked in at the desk though Harbor has no photo of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WithoutPhoto {
    /// Not today. They are asked again on another day.
    Skipped,
    /// They do not want one, or a parent does not want one of their child. Nobody asks again, and staff check who they are.
    Declined,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewDeskEntry {
    pub club_id: Uuid,
    pub point_id: Option<Uuid>,
    /// The person, or the guest pass.
    pub person_id: Option<Uuid>,
    pub guest_pass_id: Option<Uuid>,
    /// True checks them in. False declines the check-in.
    pub let_in: bool,
    /// Needed when all that is missing is a photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<WithoutPhoto>,
    /// Why. Needed to decline a check-in, and to check someone in anyway.
    pub note: Option<String>,
}

/// Says so once, however often it is pressed.
async fn says_no_to_a_photo(tx: &mut PgConnection, actor: &Value, person: Uuid) -> Result<()> {
    let has: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.person_photo WHERE person_id = $1)").bind(person).fetch_one(&mut *tx).await?;
    if has {
        return Err(Error::conflict("There is already a photo of this member."));
    }
    // What a parent said ends at 18, and then the person says it anew.
    let new = sqlx::query(
        "INSERT INTO people.photo_refusal AS r (person_id, by_parent, actor) SELECT p.id, NOT people.is_adult(p), $2 FROM people.person p WHERE p.id = $1
         ON CONFLICT (person_id) DO UPDATE SET by_parent = excluded.by_parent, actor = excluded.actor, said_at = now() WHERE r.by_parent AND NOT excluded.by_parent",
    )
    .bind(person)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    if new.rows_affected() > 0 {
        audit(tx, actor, "photo.declined", ("person", person), Some(person), None, None).await?;
    }
    Ok(())
}

/// The answer for somebody checked in by hand. Without a word about a photo that is missing, the answer asks for it.
async fn by_hand(
    tx: &mut PgConnection,
    caller: &Caller,
    club: &Club,
    person: Uuid,
    let_in: bool,
    photo: Option<WithoutPhoto>,
    asked: &Asked,
) -> Result<EntryDecision> {
    let now = Utc::now();
    let d = may_enter(tx, person, club.id, now).await?;
    if d.reason == "unknown" {
        return Err(Error::not_found("person"));
    }
    // Whoever decides here is heard first. A photo that is put off never turns their no into a yes.
    let d = asked.or(d);
    if photo == Some(WithoutPhoto::Declined) && let_in {
        says_no_to_a_photo(tx, &caller.actor(), person).await?;
    }
    let wanted = let_in && photo.is_none() && d.allowed && without_photo(tx, club, &[person], now).await?.contains(&person);
    Ok(photo_first(d, wanted))
}

/// Let someone in without a card, let someone in though Harbor says no, or turn someone away. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/entries", operation_id = "recordEntry", tag = "Front desk", request_body = NewDeskEntry,
    responses((status = 201, body = EntryRow), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn record_entry(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewDeskEntry>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, body.club_id).await?;
    let place = point_at(&mut db, body.point_id, club.id).await?.unwrap_or_default();
    let whom = match body.person_id {
        Some(person) => Some(at_desk(&mut db, &caller, person).await?),
        None => None,
    };
    drop(db);
    let asked = match whom {
        Some(person) => door::person(&app, &club, &place, person).await?,
        None => Asked::default(),
    };
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/entries");
    let tx = &mut change.tx;
    let (decision, how) = match (body.person_id, body.guest_pass_id) {
        (Some(person), None) => {
            let person = at_desk(tx, &caller, person).await?;
            hold(tx, person).await?;
            let d = by_hand(tx, &caller, &club, person, body.let_in, body.photo, &asked).await?;
            if d.reason == "photo" {
                return Err(Error::invalid("photo", "Take a photo first, or skip it for today."));
            }
            (d, "no_card")
        }
        (None, Some(pass)) => (use_pass(tx, pass, &club, body.let_in).await?, "guest"),
        _ => return Err(Error::invalid("person_id", "Choose a person or a guest pass.")),
    };
    let overruled = body.let_in && !decision.allowed;
    if overruled && decision.reason == "blocked" {
        return Err(Error::conflict(format!("{} Someone who can edit members can remove it on the member's page.", decision.words)));
    }
    if overruled {
        caller.may_except(body.club_id)?;
    }
    if overruled && note.is_none() {
        return Err(Error::invalid("note", format!("{} Give a reason for checking them in anyway.", decision.words)));
    }
    if !body.let_in && note.is_none() {
        return Err(Error::invalid("note", "Give a reason for declining the check-in."));
    }
    let decision = if body.let_in { decision } else { EntryDecision::no("turned_away", "Check-in declined at the desk.") };
    let new = NewEntry {
        club: club.id,
        point: body.point_id,
        person: body.person_id,
        guest: body.guest_pass_id,
        let_in: body.let_in,
        how,
        decision: &decision,
        overruled,
        note,
        came_with: None,
        data_as_of: asked.data_as_of(),
    };
    let actor = caller.actor();
    let made = record(tx, &actor, new).await?;
    let visit = match whom.filter(|_| made.let_in) {
        Some(person) => door::came_in(tx, &actor, Visit { entry: made.id, club: club.id, person, place: &place, at: made.happened_at }).await?,
        None => None,
    };
    let answer = change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await?;
    if let Some(id) = visit {
        command::soon(&app, id).await?;
    }
    Ok(answer)
}

/// More than this do not stand at one desk together.
const TOGETHER: usize = 30;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct FamilyMember {
    pub person_id: Uuid,
    /// Needed when all that is missing is a photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<WithoutPhoto>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewFamilyEntries {
    pub club_id: Uuid,
    pub point_id: Option<Uuid>,
    /// The person at the desk. The others are of their household.
    pub person_id: Uuid,
    /// Who is there, up to 30. The person at the desk is checked in only when they are named here too.
    pub people: Vec<FamilyMember>,
}

/// The answer for one of them.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct FamilyEntry {
    pub person_id: Uuid,
    pub decision: EntryDecision,
    /// The visit, or the one of a moment ago when they came in already. Empty when they were not checked in, and then nothing is written down.
    pub entry: Option<EntryRow>,
}

/// Those who live with this person now, and the person.
async fn at_home(db: &mut PgConnection, person: Uuid) -> Result<HashSet<Uuid>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT o.person_id FROM people.household_member me JOIN people.household_member o ON o.household_id = me.household_id AND o.left_on IS NULL
         WHERE me.person_id = $1 AND me.left_on IS NULL",
    )
    .bind(person)
    .fetch_all(db)
    .await?;
    Ok(ids.into_iter().chain([person]).collect())
}

/// The person at the desk, when everybody named is of their household. Anybody else is not found.
async fn of_one_home(db: &mut PgConnection, caller: &Caller, person: Uuid, people: &[Uuid]) -> Result<Uuid> {
    let first = at_desk(db, caller, person).await?;
    let family = at_home(db, first).await?;
    for person in people {
        if !family.contains(person) {
            return Err(Error::not_found("person"));
        }
        at_desk(db, caller, *person).await?;
    }
    Ok(first)
}

fn changed_meanwhile() -> Error {
    Error::conflict("This was changed at the same time. Scan the card again.")
}

/// So many are asked about at the same time. After a few silences the other system is left alone for a while, so the waits never
/// add up for a large family.
const ASKED_AT_ONCE: usize = 6;

/// What the system that decides here says about each of them.
async fn ask_about_all(app: &App, club: &Club, place: &str, people: &[Uuid]) -> Result<HashMap<Uuid, Asked>> {
    let mut all = HashMap::with_capacity(people.len());
    for some in people.chunks(ASKED_AT_ONCE) {
        all.extend(some.iter().copied().zip(try_join_all(some.iter().map(|person| door::person(app, club, place, *person))).await?));
    }
    Ok(all)
}

/// Check in several of one household at once. Each of them gets an answer and a visit of their own, and one who can't be checked in holds up nobody. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/entries/family", operation_id = "checkInFamily", tag = "Front desk", request_body = NewFamilyEntries,
    responses((status = 200, body = Vec<FamilyEntry>), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn check_in_family(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewFamilyEntries>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let ids: Vec<Uuid> = body.people.iter().map(|p| p.person_id).collect();
    if ids.is_empty() || ids.len() > TOGETHER {
        return Err(Error::invalid("people", format!("Choose who is here, up to {TOGETHER} people.")));
    }
    if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err(Error::invalid("people", "Name each person once."));
    }
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, body.club_id).await?;
    let place = point_at(&mut db, body.point_id, club.id).await?.unwrap_or_default();
    of_one_home(&mut db, &caller, body.person_id, &ids).await?;
    // Asking can count as a visit there, and whoever came in already needs none.
    let mut others = Vec::with_capacity(ids.len());
    for person in &ids {
        if visit_just_now(&mut db, *person, club.id, Utc::now()).await?.is_none() {
            others.push(*person);
        }
    }
    drop(db);
    let asked = ask_about_all(&app, &club, &place, &others).await?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/entries/family");
    let tx = &mut change.tx;
    let first = of_one_home(tx, &caller, body.person_id, &ids).await?;
    hold_all(tx, &ids).await?;
    let actor = caller.actor();
    let (mut answers, mut visits) = (Vec::with_capacity(ids.len()), Vec::new());
    for one in &body.people {
        // Another desk, or their own card at a door, can have been first.
        if let Some(visit) = visit_just_now(tx, one.person_id, club.id, Utc::now()).await? {
            let entry = entry(tx, visit).await?;
            let decision = EntryDecision { allowed: true, reason: entry.reason.clone(), words: entry.words.clone(), plan: None, until: None };
            answers.push(FamilyEntry { person_id: one.person_id, decision, entry: Some(entry) });
            continue;
        }
        let asked = asked.get(&one.person_id).ok_or_else(changed_meanwhile)?;
        let decision = by_hand(tx, &caller, &club, one.person_id, true, one.photo, asked).await?;
        let entry = if decision.allowed {
            let new = NewEntry {
                club: club.id,
                point: body.point_id,
                person: Some(one.person_id),
                guest: None,
                let_in: true,
                how: "no_card",
                decision: &decision,
                overruled: false,
                note: None,
                came_with: Some(first).filter(|f| *f != one.person_id),
                data_as_of: asked.data_as_of(),
            };
            let made = record(tx, &actor, new).await?;
            let visit = Visit { entry: made.id, club: club.id, person: one.person_id, place: &place, at: made.happened_at };
            visits.extend(door::came_in(tx, &actor, visit).await?);
            Some(made)
        } else {
            None
        };
        answers.push(FamilyEntry { person_id: one.person_id, decision, entry });
    }
    let answer = change.finish(&app, Answer::unversioned(StatusCode::OK, &answers)?).await?;
    for id in visits {
        command::soon(&app, id).await?;
    }
    Ok(answer)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct InsteadOf {
    /// Who is really there.
    pub person_id: Uuid,
}

/// A visit by the card of somebody else at home.
struct Mistaken {
    club: Uuid,
    point: Option<Uuid>,
    was: Uuid,
    how: String,
    /// Who is really there.
    person: Uuid,
}

async fn mistaken(db: &mut PgConnection, caller: &Caller, entry: Uuid, right: Uuid) -> Result<Mistaken> {
    let row: Option<(Uuid, Option<Uuid>, Option<Uuid>, String, bool)> =
        sqlx::query_as("SELECT club_id, point_id, person_id, how, let_in FROM access.entry WHERE id = $1").bind(entry).fetch_optional(&mut *db).await?;
    let (club, point, was, how, came_in) = row.ok_or_else(|| Error::not_found("entry"))?;
    caller.need_of("desk.use", club, "entry")?;
    let was = was.filter(|w| came_in && *w != right).ok_or_else(|| Error::conflict("Only the visit of somebody else can be changed to this person."))?;
    let person = at_desk(db, caller, right).await?;
    if !at_home(db, was).await?.contains(&person) {
        return Err(Error::not_found("person"));
    }
    Ok(Mistaken { club, point, was, how, person })
}

/// The card was that of somebody else in the household: take back their visit and write down the right person, in one step. It works for ten minutes. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/entries/{id}/instead", operation_id = "checkInInstead", tag = "Front desk", params(("id" = Uuid, Path)), request_body = InsteadOf,
    responses((status = 200, body = EntryRow), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn check_in_instead(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<InsteadOf>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    let mut db = app.pool.acquire().await?;
    let Mistaken { club, point, was, how, person } = mistaken(&mut db, &caller, id, body.person_id).await?;
    let club = Club::read(&mut db, club).await?;
    let place = point_at(&mut db, point, club.id).await?.unwrap_or_default();
    let came = visit_just_now(&mut db, person, club.id, Utc::now()).await?.is_some();
    drop(db);
    // Asking can count as a visit there, and whoever came in already needs none.
    let asked = if came { Asked::default() } else { door::person(&app, &club, &place, person).await? };
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/desk/entries/{id}/instead"));
    let tx = &mut change.tx;
    hold_all(tx, &[was, person]).await?;
    mistaken(tx, &caller, id, body.person_id).await?;
    let actor = caller.actor();
    take_back(tx, &actor, id).await?;
    let mut visit = None;
    let made = match visit_just_now(tx, person, club.id, Utc::now()).await? {
        Some(visit) => entry(tx, visit).await?,
        None if came => return Err(changed_meanwhile()),
        None => {
            let decision = by_hand(tx, &caller, &club, person, true, None, &asked).await?;
            let new = NewEntry {
                club: club.id,
                point,
                person: Some(person),
                guest: None,
                let_in: decision.allowed,
                how: &how,
                decision: &decision,
                overruled: false,
                note: None,
                came_with: Some(was),
                data_as_of: asked.data_as_of(),
            };
            let made = record(tx, &actor, new).await?;
            if made.let_in {
                visit = door::came_in(tx, &actor, Visit { entry: made.id, club: club.id, person, place: &place, at: made.happened_at }).await?;
            }
            made
        }
    };
    let (before, after) = (json!({ "person_id": was }), json!({ "person_id": person, "club_id": club.id }));
    audit(tx, &actor, "entry.right_person", ("entry", id), Some(person), Some(before), Some(after)).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::OK, &made)?).await?;
    if let Some(id) = visit {
        command::soon(&app, id).await?;
    }
    Ok(answer)
}

/// Marks an entry of the desk as taken back, and tells it on.
async fn take_back(tx: &mut PgConnection, actor: &Value, id: Uuid) -> Result<()> {
    let (club, person, guest, fresh): (Uuid, Option<Uuid>, Option<Uuid>, bool) = sqlx::query_as(
        "SELECT club_id, person_id, guest_pass_id, machine_id IS NULL AND happened_at > now() - interval '10 minutes' FROM access.entry WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if !fresh {
        return Err(Error::conflict("Only an entry made at the desk in the last ten minutes can be undone."));
    }
    sqlx::query("INSERT INTO access.entry_undone (entry_id, actor) VALUES ($1, $2)")
        .bind(id)
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(change::refused("entry_undone_pkey", "This was already undone."))?;
    if let Some(guest) = guest {
        sqlx::query("UPDATE access.guest_pass SET used_at = NULL WHERE id = $1").bind(guest).execute(&mut *tx).await?;
    }
    event(tx, actor, "entry.undone", ("entry", id), 2, json!({ "club_id": club, "person_id": person })).await
}

/// Take back an entry written at the desk by mistake, within ten minutes. It stays in the log, marked, and counts no longer. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/entries/{id}/undo", operation_id = "undoEntry", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, body = EntryRow), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn undo_entry(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/desk/entries/{id}/undo"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT club_id, person_id FROM access.entry WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    let (club, person) = row.ok_or_else(|| Error::not_found("entry"))?;
    caller.need_of("desk.use", club, "entry")?;
    let actor = caller.actor();
    take_back(tx, &actor, id).await?;
    audit(tx, &actor, "entry.undone", ("entry", id), person, None, Some(json!({ "club_id": club }))).await?;
    let now = entry(tx, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Guest {
    pub id: Uuid,
    pub club_id: Uuid,
    pub name: String,
    pub contact: Option<String>,
    pub valid_on: NaiveDate,
    pub host_id: Option<Uuid>,
    pub host: Option<String>,
    pub used_at: Option<DateTime<Utc>>,
    pub cancelled_at: Option<DateTime<Utc>>,
}
const GUEST: &str =
    "SELECT g.id, g.club_id, g.name, g.contact, g.valid_on, g.host_person_id AS host_id, h.first_name || ' ' || h.last_name AS host, g.used_at, g.cancelled_at
  FROM access.guest_pass g LEFT JOIN people.person h ON h.id = g.host_person_id";

async fn guest(db: &mut PgConnection, id: Uuid) -> Result<Option<Guest>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{GUEST} WHERE g.id = $1"))).bind(id).fetch_optional(db).await?)
}

pub async fn guests_of(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Guest>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{GUEST} WHERE g.id = ANY($1)"))).bind(ids).fetch_all(db).await?)
}

async fn guests_this_month(db: &mut PgConnection, host: Uuid, today: NaiveDate) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM access.guest_pass WHERE host_person_id = $1 AND cancelled_at IS NULL AND date_trunc('month', valid_on) = date_trunc('month', $2::date)",
    )
    .bind(host)
    .bind(today)
    .fetch_one(db)
    .await?)
}

/// Uses a pass once.
async fn use_pass(tx: &mut PgConnection, id: Uuid, club: &Club, let_in: bool) -> Result<EntryDecision> {
    let pass: Option<(NaiveDate, bool, bool)> =
        sqlx::query_as("SELECT valid_on, used_at IS NOT NULL, cancelled_at IS NOT NULL FROM access.guest_pass WHERE id = $1 AND club_id = $2 FOR UPDATE")
            .bind(id)
            .bind(club.id)
            .fetch_optional(&mut *tx)
            .await?;
    let (day, used, cancelled) = pass.ok_or_else(|| Error::not_found("guest pass"))?;
    if cancelled {
        return Err(Error::conflict("This guest pass has been cancelled."));
    }
    if used {
        return Err(Error::conflict("This guest pass has already been used."));
    }
    if day != club.today() {
        return Err(Error::conflict(format!("This guest pass is for {day}.")));
    }
    if let_in {
        sqlx::query("UPDATE access.guest_pass SET used_at = now() WHERE id = $1").bind(id).execute(tx).await?;
    }
    Ok(EntryDecision { allowed: true, reason: "ok".into(), words: "Guest pass".into(), plan: None, until: None })
}

/// The guests expected at a club today, and those who came.
#[utoipa::path(get, path = "/v1/desk/guests", operation_id = "listGuests", tag = "Front desk", params(AtClub), responses((status = 200, body = Vec<Guest>)))]
pub async fn guests(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<Vec<Guest>>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    Ok(Json(
        sqlx::query_as(crate::db::fixed(format!(
            "{GUEST} WHERE g.club_id = $1 AND g.valid_on = $2 AND g.cancelled_at IS NULL ORDER BY g.used_at DESC NULLS FIRST, g.id"
        )))
        .bind(q.club_id)
        .bind(club.today())
        .fetch_all(&mut *db)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewGuest {
    pub club_id: Uuid,
    pub host_person_id: Option<Uuid>,
    pub name: String,
    /// An email or a phone, when they give one.
    pub contact: Option<String>,
    /// Today when empty.
    pub valid_on: Option<NaiveDate>,
    /// Needed when the member has no passes left, or there is no member.
    pub extra_reason: Option<String>,
}

/// Make a guest pass. One with a reason, beyond what a member has left, takes a person.
#[utoipa::path(post, path = "/v1/desk/guests", operation_id = "addGuest", tag = "Front desk", request_body = NewGuest,
    responses((status = 201, body = Guest), (status = 422, body = Problem)))]
pub async fn add_guest(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewGuest>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let clean = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let (name, extra) = (body.name.trim(), clean(&body.extra_reason));
    if extra.is_some() {
        // More than the member has left, or nobody who brings them.
        caller.person()?;
    }
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Enter the guest's name."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/guests");
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    let day = body.valid_on.unwrap_or_else(|| club.today());
    if day < club.today() {
        return Err(Error::invalid("valid_on", "This day has passed."));
    }
    match body.host_person_id {
        Some(host) => {
            let host = at_desk(tx, &caller, host).await?;
            // Two passes at once cannot both be the last one.
            hold(tx, host).await?;
            let most = i64::from(rule(tx, club.id).await?.guest_passes_month);
            if extra.is_none() && guests_this_month(tx, host, day).await? >= most {
                return Err(Error::invalid("extra_reason", "The member has no guest passes left this month. To add this guest anyway, give a reason."));
            }
        }
        None if extra.is_none() => return Err(Error::invalid("extra_reason", "No member is bringing this guest, so give a reason.")),
        None => {}
    }
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query(
        "INSERT INTO access.guest_pass (id, club_id, host_person_id, name, contact, valid_on, extra_reason, made_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(club.id)
    .bind(body.host_person_id)
    .bind(name)
    .bind(clean(&body.contact))
    .bind(day)
    .bind(&extra)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    audit(tx, &actor, "guest.added", ("guest_pass", id), body.host_person_id, None, Some(json!({ "valid_on": day, "reason": extra, "club_id": club.id })))
        .await?;
    event(tx, &actor, "guest.added", ("guest_pass", id), 1, json!({ "club_id": club.id, "host_id": body.host_person_id })).await?;
    let made = guest(tx, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

/// Cancel a guest pass that was not used.
#[utoipa::path(post, path = "/v1/desk/guests/{id}/cancel", operation_id = "cancelGuest", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, body = Guest), (status = 409, body = Problem)))]
pub async fn cancel_guest(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/desk/guests/{id}/cancel"));
    let tx = &mut change.tx;
    let had = guest(tx, id).await?.ok_or_else(|| Error::not_found("guest pass"))?;
    caller.need_of("desk.use", had.club_id, "guest pass")?;
    let done = sqlx::query("UPDATE access.guest_pass SET cancelled_at = now() WHERE id = $1 AND used_at IS NULL AND cancelled_at IS NULL")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict("This guest pass has already been used or cancelled."));
    }
    let actor = caller.actor();
    audit(tx, &actor, "guest.cancelled", ("guest_pass", id), had.host_id, None, Some(json!({ "club_id": had.club_id }))).await?;
    event(tx, &actor, "guest.cancelled", ("guest_pass", id), 2, json!({ "club_id": had.club_id })).await?;
    let now = guest(tx, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

/// Say a note at the desk was dealt with. It stays on the person, and stops coming up.
#[utoipa::path(post, path = "/v1/desk/notes/{id}/done", operation_id = "finishDeskNote", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn note_done(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    let clubs = caller.clubs("desk.use")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/desk/notes/{id}/done"));
    let tx = &mut change.tx;
    let note: Option<(Uuid, i32)> = sqlx::query_as(
        "UPDATE people.person_note SET at_desk = false, version = version + 1, updated_at = now()
         WHERE id = $1 AND ($2::uuid[] IS NULL OR visible_to = 'everyone' OR club_id = ANY($2)) RETURNING person_id, version",
    )
    .bind(id)
    .bind(clubs)
    .fetch_optional(&mut **tx)
    .await?;
    let (person, version) = note.ok_or_else(|| Error::not_found("note"))?;
    at_desk(tx, &caller, person).await.map_err(|e| if matches!(e, Error::Told(_)) { Error::not_found("note") } else { e })?;
    let actor = caller.actor();
    audit(tx, &actor, "note.done", ("person_note", id), Some(person), None, None).await?;
    event(tx, &actor, "person.note_done", ("person_note", id), version, json!({ "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// Set a person's photo: a JPEG, PNG or WebP of up to 2 MB. Harbor writes the picture again and keeps only what it
/// shows, not where or when it was taken.
#[utoipa::path(put, path = "/v1/people/{id}/photo", operation_id = "setPhoto", tag = "Front desk", params(("id" = Uuid, Path)),
    request_body(content = Vec<u8>, content_type = "image/jpeg"), responses((status = 204), (status = 422, body = Problem)))]
pub async fn set_photo(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, bytes: Bytes) -> Result<StatusCode> {
    let clubs = caller.clubs("desk.use")?;
    app.may_keep_files()?;
    documents::kind_of(&bytes, documents::PICTURES).ok_or_else(|| Error::invalid("photo", "Use a JPEG, PNG or WebP picture."))?;
    if bytes.len() > 2_000_000 {
        return Err(Error::invalid("photo", "This picture is larger than 2 MB."));
    }
    let id = people::known_at(&mut *app.pool.acquire().await?, id, &clubs).await?;
    let (photo, kind) = crate::content::portrait(bytes).await?;
    let key = format!("documents/photos/{}", Uuid::now_v7());
    app.files.put(&key, photo).await?;
    let mut tx = app.pool.begin().await?;
    let old: Option<(String,)> =
        sqlx::query_as("SELECT object_key FROM people.person_photo WHERE person_id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
    let (version,): (i32,) = sqlx::query_as(
        "INSERT INTO people.person_photo (person_id, object_key, content_type) VALUES ($1, $2, $3)
         ON CONFLICT (person_id) DO UPDATE SET object_key = excluded.object_key, content_type = excluded.content_type,
           version = people.person_photo.version + 1, updated_at = now() RETURNING version",
    )
    .bind(id)
    .bind(&key)
    .bind(kind)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM people.photo_refusal WHERE person_id = $1").bind(id).execute(&mut *tx).await?;
    let actor = caller.actor();
    audit(&mut tx, &actor, "photo.set", ("person", id), Some(id), None, None).await?;
    event(&mut tx, &actor, "person.photo_changed", ("person", id), version, json!({})).await?;
    tx.commit().await?;
    app.publish().await;
    if let Some((old,)) = old
        && let Err(e) = app.files.remove(&old).await
    {
        tracing::warn!(error = %format!("{e:#}"), "an old photo is still there");
    }
    Ok(StatusCode::NO_CONTENT)
}

/// What Harbor has of somebody's face, and what they said about it.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PhotoChoice {
    /// Changes when the photo does. Empty when there is none.
    pub photo: Option<i32>,
    /// They do not want a photo.
    pub declined: bool,
    /// A parent said so for a child. It ends when the child is 18.
    pub by_parent: bool,
    pub said_at: Option<DateTime<Utc>>,
    /// Who wrote it down.
    pub said_to: Option<String>,
}

async fn photo_choice(db: &mut PgConnection, person: Uuid) -> Result<PhotoChoice> {
    Ok(sqlx::query_as(
        "SELECT ph.version AS photo, n.person_id IS NOT NULL AS declined, coalesce(n.by_parent, false) AS by_parent, n.said_at, n.actor ->> 'name' AS said_to
         FROM people.person p LEFT JOIN people.person_photo ph ON ph.person_id = p.id LEFT JOIN people.no_photo n ON n.person_id = p.id AND ph.person_id IS NULL WHERE p.id = $1",
    )
    .bind(person)
    .fetch_one(db)
    .await?)
}

/// Whether there is a photo of someone, and whether they want one.
#[utoipa::path(get, path = "/v1/people/{id}/photo/choice", operation_id = "readPhotoChoice", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, body = PhotoChoice), (status = 404, body = Problem)))]
pub async fn read_photo_choice(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PhotoChoice>> {
    caller.need_any(&["desk.use", "people.read"])?;
    let mut db = app.pool.acquire().await?;
    let id = at_desk(&mut db, &caller, id).await?;
    Ok(Json(photo_choice(&mut db, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPhotoChoice {
    /// True when they do not want a photo. False asks them again at the next visit.
    pub declined: bool,
}

/// Write down that someone does not want a photo, or take that back. Only a person can do this.
#[utoipa::path(put, path = "/v1/people/{id}/photo/choice", operation_id = "savePhotoChoice", tag = "Front desk", params(("id" = Uuid, Path)), request_body = NewPhotoChoice,
    responses((status = 200, body = PhotoChoice), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn save_photo_choice(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewPhotoChoice>) -> Result<Answer> {
    let clubs = caller.clubs("desk.use")?;
    caller.person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/people/{id}/photo/choice"));
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &clubs).await?;
    let actor = caller.actor();
    if body.declined {
        says_no_to_a_photo(tx, &actor, id).await?;
    } else if sqlx::query("DELETE FROM people.photo_refusal WHERE person_id = $1").bind(id).execute(&mut **tx).await?.rows_affected() > 0 {
        audit(tx, &actor, "photo.asked_again", ("person", id), Some(id), None, None).await?;
    }
    let now = photo_choice(tx, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

/// A person's photo.
#[utoipa::path(get, path = "/v1/people/{id}/photo", operation_id = "readPhoto", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/jpeg", body = Vec<u8>), (status = 404, body = Problem)))]
pub async fn photo(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Response> {
    caller.need_any(&["desk.use", "people.read"])?;
    let id = at_desk(&mut *app.pool.acquire().await?, &caller, id).await?;
    let found: Option<(String, i32)> =
        sqlx::query_as("SELECT object_key, version FROM people.person_photo WHERE person_id = $1").bind(id).fetch_optional(&app.pool).await?;
    let (key, version) = found.ok_or_else(|| Error::not_found("photo"))?;
    let tag = change::etag(version)?;
    // The page asks with the version in the address, so a browser may keep it for the day.
    let keep = [(header::CACHE_CONTROL, "private, max-age=86400".to_string())];
    if headers.get(header::IF_NONE_MATCH) == Some(&tag) {
        return Ok((StatusCode::NOT_MODIFIED, keep).into_response());
    }
    Ok((keep, [(header::ETAG, tag)], picture(&app, &key).await?).into_response())
}

/// A person's photo by its key, for every route that shows one. How long a browser may keep it is for that route to say.
pub(crate) async fn picture(app: &App, key: &str) -> Result<Response> {
    if let Some(face) = demo_faces::drawn(key) {
        let kind = [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ];
        return Ok((kind, face).into_response());
    }
    let bytes = app.files.get(key).await?.ok_or_else(|| Error::not_found("photo"))?;
    documents::download("photo", documents::PICTURES, bytes)
}
