//! Who may come in: plans, freezes, balances and papers, and the codes and cards people carry.
//! The decision itself is in harbor-core, so a door without its link decides the same way.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use harbor_core::access::{self as rules, EntryDecision, Facts, Hold, Hours, Place};
use harbor_core::zone::Zone;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::billing::covered::{self, Share};
use crate::billing::debts::{self, Overdue};
use crate::change::{Answer, audit, begin_change, event, expected_version, refused};
use crate::db::fixed;
use crate::documents;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;
use crate::schedule::time;
use crate::zones;

/// A club, and the clock its business dates are read from.
#[derive(Clone, FromRow)]
pub struct Club {
    pub id: Uuid,
    pub name: String,
    pub time_zone: String,
    pub currency: String,
}

impl Club {
    pub async fn read(db: &mut PgConnection, id: Uuid) -> Result<Self> {
        sqlx::query_as("SELECT id, name, time_zone, currency::text AS currency FROM platform.club WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?
            .ok_or_else(|| Error::not_found("club"))
    }
    pub fn clock(&self, when: DateTime<Utc>) -> chrono::NaiveDateTime {
        time::local(Zone::of_club(&self.time_zone), when)
    }
    pub fn today(&self) -> NaiveDate {
        self.clock(Utc::now()).date()
    }
}

#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct EntryRule {
    pub club_id: Uuid,
    /// More than this overdue stops someone, once the club's days of grace are over. With 0 it is any sum. Empty never stops anyone.
    pub owes_limit_minor: Option<i64>,
    /// How long a code on a phone lasts.
    pub code_seconds: i32,
    /// How long doors work without a link.
    pub allow_list_hours: i32,
    /// Guests each member may bring in a month.
    pub guest_passes_month: i32,
    /// How many letters and digits a card of this club has, such as 8. More than one when there are several kinds.
    /// With it Harbor can tell a card that was not read completely from one that nobody has.
    #[serde(default)]
    pub card_lengths: Vec<i32>,
    pub version: i32,
}

pub async fn rule(db: &mut PgConnection, club: Uuid) -> Result<EntryRule> {
    let found = sqlx::query_as(
        "SELECT club_id, owes_limit_minor, code_seconds, allow_list_hours, guest_passes_month, card_lengths, version FROM access.club_rule WHERE club_id = $1",
    )
    .bind(club)
    .fetch_optional(db)
    .await?;
    Ok(found.unwrap_or(EntryRule {
        club_id: club,
        owes_limit_minor: None,
        code_seconds: 30,
        allow_list_hours: 24,
        guest_passes_month: 2,
        card_lengths: vec![],
        version: 0,
    }))
}

/// Whether this person may come in to this club at this moment, and why.
pub async fn may_enter(db: &mut PgConnection, person: Uuid, club: Uuid, when: DateTime<Utc>) -> Result<EntryDecision> {
    let club = Club::read(db, club).await?;
    let facts = facts(db, &club, &[person], when).await?;
    Ok(facts.get(&person).map_or(EntryDecision::no("unknown", "Not found in Harbor."), |f| rules::decide(f, club.clock(when))))
}

/// What the decision rests on, for many people at once.
pub async fn facts_before(db: &mut PgConnection, club: &Club, people: &[Uuid], when: DateTime<Utc>) -> Result<HashMap<Uuid, Facts>> {
    let today = club.clock(when).date();
    let clock_unsure = clock_unsure(&mut *db, club.id).await?;
    let mut out: HashMap<Uuid, Facts> = sqlx::query_as("SELECT id, status = 'closed' FROM people.person WHERE id = ANY($1)")
        .bind(people)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .map(|(id, closed)| (id, Facts { closed, clock_unsure, ..Default::default() }))
        .collect();
    for (person, why) in blocked(&mut *db, club.id, people, "enter", today).await? {
        if let Some(f) = out.get_mut(&person) {
            f.blocked = Some(why);
        }
    }

    #[derive(FromRow)]
    struct Covered {
        person_id: Uuid,
        membership_id: Uuid,
        plan_id: Uuid,
        plan: String,
        club_id: Uuid,
        state: String,
        from_day: NaiveDate,
        to_day: Option<NaiveDate>,
    }
    let covered: Vec<Covered> = sqlx::query_as(
        "SELECT mp.person_id, m.id AS membership_id, m.plan_id, pl.name AS plan, m.club_id, m.state,
           greatest(m.starts_on, mp.starts_on) AS from_day, least(m.ends_on, mp.ends_on) AS to_day
         FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
         WHERE mp.person_id = ANY($1) ORDER BY m.starts_on, m.id",
    )
    .bind(people)
    .fetch_all(&mut *db)
    .await?;
    let ids: Vec<Uuid> = covered.iter().map(|c| c.membership_id).collect();
    let mut freezes: HashMap<Uuid, Vec<(NaiveDate, Option<NaiveDate>)>> = HashMap::new();
    let rows: Vec<(Uuid, NaiveDate, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT membership_id, starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = ANY($1) AND coalesce(ends_on, $2) >= $2",
    )
    .bind(&ids)
    .bind(today)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to) in rows {
        freezes.entry(id).or_default().push((from, to));
    }
    let opens = opens(&mut *db).await?;
    for c in covered {
        let hours = hours_at(&opens, c.plan_id, c.club_id == club.id);
        let yesterday = today - Days::new(1);
        // The state wins over a date that has not caught up with it.
        let to = if c.state == "ended" { Some(c.to_day.map_or(yesterday, |t| t.min(yesterday))) } else { c.to_day };
        let from = if c.state == "pending" { c.from_day.max(today + Days::new(1)) } else { c.from_day };
        let own = freezes.get(&c.membership_id).cloned().unwrap_or_default();
        let covers_today = own.iter().any(|(f, t)| *f <= today && t.is_none_or(|t| t >= today));
        if let Some(f) = out.get_mut(&c.person_id) {
            f.holds.push(Hold { plan: c.plan, from, to, frozen: c.state == "frozen" && !covers_today, freezes: own, hours });
        }
    }

    // While the clock of the club is not certain, a class within a day of now may be on now.
    for (person, place) in places(&mut *db, club, Some(people), when - Duration::hours(25), when + Duration::hours(25)).await? {
        if let Some(f) = out.get_mut(&person) {
            f.places.push(place);
        }
    }

    // Their own account at this club, and the one that pays for a plan that covers them. What is owed elsewhere is not said here.
    // Only what is late after the days of grace counts: over the club's limit, or any of it once the steps for a debt came to the
    // door, for as long as the club has that step.
    let limit = rule(&mut *db, club.id).await?.owes_limit_minor;
    let rows: Vec<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT who.person_id, who.account_id, min(l.currency)::text,
             bool_or(a.blocked_since IS NOT NULL) AND EXISTS (SELECT 1 FROM billing.debt_step WHERE club_id = $2 AND action = 'block' AND ended_at IS NULL)
           FROM (
             SELECT person_id, id AS account_id FROM billing.account WHERE person_id = ANY($1)
             UNION SELECT mp.person_id, m.account_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
               WHERE mp.person_id = ANY($1) AND m.state <> 'ended') who
           JOIN billing.account a ON a.id = who.account_id AND a.club_id = $2 JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable'
           GROUP BY who.person_id, who.account_id HAVING sum(l.amount_minor) > 0",
    )
    .bind(people)
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    // A club without a limit asks only about those whose steps came to the door.
    // Whether something is late depends on the day, so nobody is asked while that is not certain.
    let accounts: Vec<Uuid> = rows.iter().filter(|r| !clock_unsure && (r.3 || limit.is_some())).map(|r| r.1).collect();
    let overdue: HashMap<Uuid, Overdue> = debts::overdue_of(&mut *db, club.id, &accounts, today).await?.into_iter().map(|l| (l.account_id, l)).collect();
    let mut most: HashMap<Uuid, i64> = HashMap::new();
    for (person, account, currency, asked) in rows {
        let Some(l) = overdue.get(&account).filter(|l| (asked && l.late_minor > 0) || limit.is_some_and(|m| l.late_minor > m)) else { continue };
        if let Some(f) = out.get_mut(&person)
            && most.get(&person).is_none_or(|m| l.minor > *m)
        {
            most.insert(person, l.minor);
            let since = l.since.map(|d| format!(" since {d}")).unwrap_or_default();
            f.owes = Some(format!("Overdue: {} {currency}{since}.", harbor_core::money::format(l.minor, &currency)));
        }
    }
    for (person, papers) in documents::needed(&mut *db, club, people, None, today).await? {
        if let Some(f) = out.get_mut(&person) {
            let counts = |why: &str| !clock_unsure || matches!(why, "never" | "taken_back");
            f.unsigned = papers.into_iter().filter(|p| p.stops_entry && counts(&p.why)).map(|p| p.title).collect();
        }
    }
    Ok(out)
}

/// What the decision rests on, for many people at once.
pub async fn facts(db: &mut PgConnection, club: &Club, people: &[Uuid], when: DateTime<Utc>) -> Result<HashMap<Uuid, Facts>> {
    let today = club.clock(when).date();
    let clock_unsure = clock_unsure(&mut *db, club.id).await?;
    let mut out: HashMap<Uuid, Facts> = sqlx::query_as("SELECT id, status = 'closed' FROM people.person WHERE id = ANY($1)")
        .bind(people)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .map(|(id, closed)| (id, Facts { closed, clock_unsure, ..Default::default() }))
        .collect();
    for (person, why) in blocked(&mut *db, club.id, people, "enter", today).await? {
        if let Some(f) = out.get_mut(&person) {
            f.blocked = Some(why);
        }
    }

    #[derive(FromRow)]
    struct Covered {
        person_id: Uuid,
        membership_id: Uuid,
        plan_id: Uuid,
        plan: String,
        club_id: Uuid,
        state: String,
        from_day: NaiveDate,
        to_day: Option<NaiveDate>,
    }
    let covered: Vec<Covered> = sqlx::query_as(
        "SELECT mp.person_id, m.id AS membership_id, m.plan_id, pl.name AS plan, m.club_id, m.state,
           greatest(m.starts_on, mp.starts_on) AS from_day, least(m.ends_on, mp.ends_on) AS to_day
         FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
         WHERE mp.person_id = ANY($1) ORDER BY m.starts_on, m.id",
    )
    .bind(people)
    .fetch_all(&mut *db)
    .await?;
    let ids: Vec<Uuid> = covered.iter().map(|c| c.membership_id).collect();
    let mut freezes: HashMap<Uuid, Vec<(NaiveDate, Option<NaiveDate>)>> = HashMap::new();
    let rows: Vec<(Uuid, NaiveDate, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT membership_id, starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = ANY($1) AND coalesce(ends_on, $2) >= $2",
    )
    .bind(&ids)
    .bind(today)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to) in rows {
        freezes.entry(id).or_default().push((from, to));
    }
    let opens = opens(&mut *db).await?;
    // The memberships somebody can come in on today, as far as they are paid.
    let mut usable: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for c in covered {
        let hours = hours_at(&opens, c.plan_id, c.club_id == club.id);
        let yesterday = today - Days::new(1);
        // The state wins over a date that has not caught up with it.
        let to = if c.state == "ended" { Some(c.to_day.map_or(yesterday, |t| t.min(yesterday))) } else { c.to_day };
        let from = if c.state == "pending" { c.from_day.max(today + Days::new(1)) } else { c.from_day };
        let own = freezes.get(&c.membership_id).cloned().unwrap_or_default();
        let covers_today = own.iter().any(|(f, t)| *f <= today && t.is_none_or(|t| t >= today));
        if from <= today && to.is_none_or(|t| t >= today) && c.state != "frozen" && !covers_today && !hours.is_empty() {
            usable.entry(c.person_id).or_default().push(c.membership_id);
        }
        if let Some(f) = out.get_mut(&c.person_id) {
            f.holds.push(Hold { plan: c.plan, from, to, frozen: c.state == "frozen" && !covers_today, freezes: own, hours });
        }
    }

    // While the clock of the club is not certain, a class within a day of now may be on now.
    for (person, place) in places(&mut *db, club, Some(people), when - Duration::hours(25), when + Duration::hours(25)).await? {
        if let Some(f) = out.get_mut(&person) {
            f.places.push(place);
        }
    }

    // Their own account at this club, and the one that pays for a plan that covers them. What is owed elsewhere is not said here.
    // Only what is late after the days of grace counts: over the club's limit, or any of it once the steps for a debt came to the
    // door, for as long as the club has that step.
    let limit = rule(&mut *db, club.id).await?.owes_limit_minor;
    #[derive(FromRow)]
    struct Owing {
        person_id: Uuid,
        account_id: Uuid,
        currency: String,
        /// The steps for a debt came to the door.
        asked: bool,
        pays: bool,
        /// The memberships of this payer that cover them.
        memberships: Vec<Uuid>,
    }
    let mut rows: Vec<Owing> = sqlx::query_as(
        "WITH who AS MATERIALIZED (
             SELECT person_id, id AS account_id, NULL::uuid AS membership_id FROM billing.account WHERE person_id = ANY($1) AND club_id = $2
             UNION SELECT mp.person_id, m.account_id, m.id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
               WHERE mp.person_id = ANY($1) AND m.state <> 'ended'),
           owing AS (SELECT a.id, a.person_id, a.blocked_since IS NOT NULL AS blocked, min(l.currency)::text AS currency
             FROM billing.account a JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable'
             WHERE a.club_id = $2 AND a.id IN (SELECT account_id FROM who) GROUP BY a.id HAVING sum(l.amount_minor) > 0)
         SELECT who.person_id, o.id AS account_id, o.currency,
             o.blocked AND EXISTS (SELECT 1 FROM billing.debt_step WHERE club_id = $2 AND action = 'block' AND ended_at IS NULL) AS asked,
             who.person_id IS NOT DISTINCT FROM o.person_id AS pays, array_remove(array_agg(who.membership_id), NULL) AS memberships
           FROM who JOIN owing o ON o.id = who.account_id GROUP BY who.person_id, o.id, o.currency, o.blocked, o.person_id",
    )
    .bind(people)
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    // A club without a limit asks only about those whose steps came to the door.
    // Whether something is late depends on the day, so nobody is asked while that is not certain.
    rows.retain(|r| !clock_unsure && (r.asked || limit.is_some()));
    let accounts: Vec<Uuid> = rows.iter().map(|r| r.account_id).collect();
    let overdue: HashMap<Uuid, Overdue> = debts::overdue_of(&mut *db, club.id, &accounts, today).await?.into_iter().map(|l| (l.account_id, l)).collect();
    // The payer answers for all of it. Whoever is covered answers for the membership and for the classes they booked.
    let split: Vec<Uuid> = rows.iter().filter(|r| !r.pays && overdue.get(&r.account_id).is_some_and(|l| l.late_minor > 0)).map(|r| r.account_id).collect();
    let shares = covered::shares_of(&mut *db, club.id, &split, today).await?;
    let stops = |asked: bool, late: i64| (asked && late > 0) || limit.is_some_and(|m| late > m);
    let late_for = |r: &Owing, m: Uuid| shares.get(&r.account_id).into_iter().flatten().filter(|s| s.membership == Some(m)).map(|s| s.late_minor).sum::<i64>();
    let unpaid: std::collections::HashSet<(Uuid, Uuid)> = rows
        .iter()
        .filter(|r| !r.pays)
        .flat_map(|r| r.memberships.iter().map(move |m| (r, *m)))
        .filter(|(r, m)| stops(r.asked, late_for(r, *m)))
        .map(|(r, m)| (r.person_id, m))
        .collect();
    let mut most: HashMap<Uuid, i64> = HashMap::new();
    for r in &rows {
        let Some(l) = overdue.get(&r.account_id) else { continue };
        let (minor, late, since) = if r.pays {
            (l.minor, l.late_minor, l.since)
        } else {
            // One membership that is paid is enough to come in on.
            let paid = usable.get(&r.person_id).is_some_and(|all| all.iter().any(|m| !unpaid.contains(&(r.person_id, *m))));
            let theirs = |s: &&Share| s.booked_by == Some(r.person_id) || (!paid && s.membership.is_some_and(|m| r.memberships.contains(&m)));
            let own: Vec<&Share> = shares.get(&r.account_id).into_iter().flatten().filter(theirs).collect();
            // While the payer has nothing to do about it, neither has anybody else.
            let late = own.iter().map(|s| s.late_minor).sum::<i64>().min(l.late_minor);
            (own.iter().map(|s| s.minor).sum::<i64>().min(l.minor), late, own.iter().map(|s| s.due_on).min())
        };
        if !stops(r.asked, late) || most.get(&r.person_id).is_some_and(|m| minor <= *m) {
            continue;
        }
        if let Some(f) = out.get_mut(&r.person_id) {
            most.insert(r.person_id, minor);
            let since = since.map(|d| format!(" since {d}")).unwrap_or_default();
            f.owes = Some(format!("Overdue: {} {}{since}.", harbor_core::money::format(minor, &r.currency), r.currency));
        }
    }
    for (person, papers) in documents::needed(&mut *db, club, people, None, today).await? {
        if let Some(f) = out.get_mut(&person) {
            let counts = |why: &str| !clock_unsure || matches!(why, "never" | "taken_back");
            f.unsigned = papers.into_iter().filter(|p| p.stops_entry && counts(&p.why)).map(|p| p.title).collect();
        }
    }
    Ok(out)
}

/// The plans by which somebody is a member here today, so they pay a member's price. Not while a membership is frozen, and a plan of
/// another club counts where it opens the door.
pub async fn member_of(db: &mut PgConnection, person: Uuid, club: &Club) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT m.plan_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN people.person p ON p.id = mp.person_id
         WHERE mp.person_id = $1 AND p.status <> 'closed' AND m.state = 'active' AND greatest(m.starts_on, mp.starts_on) <= $3 AND coalesce(least(m.ends_on, mp.ends_on), $3) >= $3
           AND (m.club_id = $2 OR EXISTS (SELECT 1 FROM access.plan_access a WHERE a.plan_id = m.plan_id AND a.every_club))
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= $3 AND coalesce(f.ends_on, $3) >= $3)
         ORDER BY m.plan_id",
    )
    .bind(person)
    .bind(club.id)
    .bind(club.today())
    .fetch_all(db)
    .await?)
}

/// Whether the program and the database disagree about the clock of this club.
async fn clock_unsure(db: &mut PgConnection, club: Uuid) -> Result<bool> {
    match zones::certain(db, club).await {
        Ok(()) => Ok(false),
        Err(Error::Told(p)) if p.kind == zones::UNSURE => Ok(true),
        Err(e) => Err(e),
    }
}

/// Who is stopped from this at the club on this day, and why.
pub async fn blocked(db: &mut PgConnection, club: Uuid, people: &[Uuid], from: &str, day: NaiveDate) -> Result<Vec<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (person_id) person_id, reason FROM people.block WHERE person_id = ANY($1) AND (club_id IS NULL OR club_id = $2) AND $3 = ANY(scope)
           AND lifted_at IS NULL AND starts_on <= $4 AND (ends_on IS NULL OR ends_on >= $4) ORDER BY person_id, id",
    )
    .bind(people)
    .bind(club)
    .bind(from)
    .bind(day)
    .fetch_all(db)
    .await?)
}

/// The places held in classes of this club between two moments, for these people or for everybody. The wait list holds none. A place a
/// membership paid for ends with it.
pub async fn places(db: &mut PgConnection, club: &Club, people: Option<&[Uuid]>, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<(Uuid, Place)>> {
    let whose = if people.is_some() { "b.person_id = ANY($4)" } else { "$4::uuid[] IS NULL" };
    let rows: Vec<(Uuid, String, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(fixed(format!(
        "SELECT b.person_id, coalesce(s.title, o.name, a.name), s.starts_at, s.ends_at
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
         WHERE {whose} AND s.club_id = $1 AND s.state = 'published' AND b.state IN ('booked', 'attended') AND s.starts_at < $3 AND s.ends_at > $2
           AND (b.covered_by IS DISTINCT FROM 'membership' OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE mp.person_id = b.person_id AND m.state IN ('active', 'pending', 'frozen') AND greatest(m.starts_on, mp.starts_on) <= s.on_date
               AND coalesce(least(m.ends_on, mp.ends_on), s.on_date) >= s.on_date
               AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= s.on_date AND coalesce(f.ends_on, s.on_date) >= s.on_date)))
         ORDER BY s.starts_at, b.id"
    )))
    .bind(club.id)
    .bind(from)
    .bind(to)
    .bind(people)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(person, class, starts, ends)| (person, Place { class, starts: club.clock(starts), ends: club.clock(ends) })).collect())
}

/// When a plan opens a club: `own` is the club the membership was sold for. Empty when it does not. A plan that says nothing opens its own at any hour.
fn hours_at(opens: &HashMap<Uuid, Vec<(bool, Hours)>>, plan: Uuid, own: bool) -> Vec<Hours> {
    match opens.get(&plan) {
        Some(rows) => rows.iter().filter(|(every, _)| *every || own).map(|(_, h)| h.clone()).collect(),
        None if own => vec![Hours { days: (1..=7).collect(), opens: 0, closes: 1440 }],
        None => vec![],
    }
}

/// Whether a plan opens a club at this moment of its clock, or the sentence that says why not.
pub async fn plan_opens(db: &mut PgConnection, name: &str, plan: Uuid, own: bool, at: chrono::NaiveDateTime) -> Result<Option<String>> {
    let hold = Hold { plan: name.into(), from: at.date(), to: None, frozen: false, freezes: vec![], hours: hours_at(&opens(db).await?, plan, own) };
    let said = rules::decide(&Facts { holds: vec![hold], ..Default::default() }, at);
    Ok((!said.allowed).then(|| said.words.strip_suffix(" today.").map_or(said.words.clone(), |w| format!("{w} that day."))))
}

/// Where and when each plan opens the door. True is every club.
async fn opens(db: &mut PgConnection) -> Result<HashMap<Uuid, Vec<(bool, Hours)>>> {
    let rows: Vec<(Uuid, bool, Vec<i32>, i32, i32)> =
        sqlx::query_as("SELECT plan_id, every_club, days, opens, closes FROM access.plan_access ORDER BY opens").fetch_all(db).await?;
    let mut out: HashMap<Uuid, Vec<(bool, Hours)>> = HashMap::new();
    for (plan, every, days, opens, closes) in rows {
        out.entry(plan).or_default().push((every, Hours { days: days.into_iter().map(|d| d as u32).collect(), opens: opens as u32, closes: closes as u32 }));
    }
    Ok(out)
}

/// The key that signs codes and lists, and every key whose codes are still good.
pub struct Signing {
    pub pair: Ed25519KeyPair,
    pub public_keys: Vec<Vec<u8>>,
}

pub async fn signing(db: &mut PgConnection) -> Result<Signing> {
    for _ in 0..2 {
        let rows: Vec<(Vec<u8>, Vec<u8>)> =
            sqlx::query_as("SELECT secret, public_key FROM access.signing_key WHERE retired_at IS NULL OR retired_at > now() - interval '10 minutes' ORDER BY retired_at DESC NULLS FIRST")
                .fetch_all(&mut *db)
                .await?;
        if let Some((secret, _)) = rows.first() {
            let pair = Ed25519KeyPair::from_pkcs8(secret).map_err(|_| anyhow::anyhow!("the signing key cannot be read"))?;
            return Ok(Signing { pair, public_keys: rows.iter().map(|r| r.1.clone()).collect() });
        }
        let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| anyhow::anyhow!("no random numbers"))?;
        let pair = Ed25519KeyPair::from_pkcs8(made.as_ref()).map_err(|_| anyhow::anyhow!("the signing key cannot be read"))?;
        // Two first requests at once: one key is kept, and both use it.
        sqlx::query("INSERT INTO access.signing_key (id, secret, public_key) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(Uuid::now_v7())
            .bind(made.as_ref())
            .bind(pair.public_key().as_ref())
            .execute(&mut *db)
            .await?;
    }
    Err(anyhow::anyhow!("no signing key").into())
}

#[derive(Serialize, ToSchema)]
pub struct EntryCode {
    pub code: String,
    /// The same as a square to scan, as an SVG picture.
    pub picture: String,
    pub good_until: DateTime<Utc>,
}

pub fn picture(text: &str) -> Result<String> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(code.render::<qrcode::render::svg::Color>().min_dimensions(320, 320).build())
}

/// The code a member shows at the door. It changes every short while, so ask again before it ends. Only a person can do this.
#[utoipa::path(get, path = "/v1/people/{id}/entry-code", operation_id = "readEntryCode", tag = "Access", params(("id" = Uuid, Path)),
    responses((status = 200, body = EntryCode), (status = 404, body = Problem)))]
pub async fn entry_code(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<EntryCode>> {
    let clubs = caller.clubs("desk.use")?;
    caller.person()?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    let home: Option<(Option<Uuid>,)> = sqlx::query_as("SELECT home_club_id FROM people.person WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let (home,) = home.ok_or_else(|| Error::not_found("person"))?;
    let seconds = rule(&mut db, home.unwrap_or_default()).await?.code_seconds;
    let now = Utc::now();
    let code = rules::write_code(&signing(&mut db).await?.pair, id, now);
    Ok(Json(EntryCode { picture: picture(&code)?, code, good_until: now + chrono::Duration::seconds(seconds.into()) }))
}

/// For what is one club's own, or every club's when none is named.
pub fn need_for(caller: &Caller, permission: &str, club: Option<Uuid>) -> Result<()> {
    club.map_or_else(|| caller.need(permission), |club| caller.need_at(permission, club))
}

/// The id this person has now, for somebody at a desk. A desk knows the people of its own club, whoever was there in the
/// last day, and those whose plan opens every club. Anybody else is as good as not there.
pub async fn at_desk(db: &mut PgConnection, caller: &Caller, person: Uuid) -> Result<Uuid> {
    let desks = caller.clubs("desk.use").or_else(|_| caller.clubs("people.read").map(|_| Some(vec![])))?;
    let known = caller.clubs("people.read").or_else(|_| caller.clubs("desk.use"))?;
    let id = people::now(&mut *db, person).await?;
    let there: bool = sqlx::query_scalar("SELECT access.at_desk($1, $2, $3)").bind(id).bind(known).bind(desks).fetch_one(db).await?;
    if there { Ok(id) } else { Err(Error::not_found("person")) }
}

/// What a scanner or a person typed, and who that is.
pub enum Found {
    Person(Uuid, &'static str),
    Guest(Uuid),
    No(Option<Uuid>, EntryDecision),
}

/// Whether this is the beginning or the end of a card somebody carries.
async fn part_of_a_card(db: &mut PgConnection, text: &str) -> Result<bool> {
    // The highest letter there is, so that everything that begins with the text lies between the two.
    Ok(sqlx::query_scalar(
        "WITH t AS (SELECT lower($1) AS a, lower($1) || U&'\\+10FFFF' AS z, reverse(lower($1)) AS ra, reverse(lower($1)) || U&'\\+10FFFF' AS rz)
         SELECT EXISTS (SELECT 1 FROM access.entry_credential c, t WHERE ended_at IS NULL AND lower(c.value) ~>~ t.a AND lower(c.value) ~<~ t.z)
             OR EXISTS (SELECT 1 FROM access.entry_credential c, t WHERE ended_at IS NULL AND reverse(lower(c.value)) ~>~ t.ra AND reverse(lower(c.value)) ~<~ t.rz)
             OR EXISTS (SELECT 1 FROM people.person_external_ref r, t WHERE lower(r.value) ~>~ t.a AND lower(r.value) ~<~ t.z
                  AND r.system IN (SELECT system FROM access.card_system))
             OR EXISTS (SELECT 1 FROM people.person_external_ref r, t WHERE reverse(lower(r.value)) ~>~ t.ra AND reverse(lower(r.value)) ~<~ t.rz
                  AND r.system IN (SELECT system FROM access.card_system))",
    )
    .bind(text)
    .fetch_one(db)
    .await?)
}

/// Who a scan belongs to, when it may have been cut short on its way. A part of one card can be the whole of another, and must
/// not let that person in. `sure` is a number that came the same way twice, or was typed by hand. Nothing found is always said
/// as what it is: a card nobody has, or one that was not read completely.
pub async fn read(db: &mut PgConnection, text: &str, club: Uuid, now: DateTime<Utc>, sure: bool) -> Result<Found> {
    let (text, lengths) = (text.trim(), rule(&mut *db, club).await?.card_lengths);
    let whole = sure || lengths.contains(&(text.chars().count() as i32));
    match who(&mut *db, text, club, now).await? {
        Some(Found::Person(_, "card")) if !whole && part_of_a_card(&mut *db, text).await? => Ok(Found::No(None, rules::cut_short())),
        Some(found) => Ok(found),
        None if rules::is_part(text, if sure { &[] } else { &lengths }) => Ok(Found::No(None, rules::cut_short())),
        None if whole || !lengths.is_empty() => Ok(Found::No(None, EntryDecision::no("unknown", "Card not recognized."))),
        None if part_of_a_card(db, text).await? => Ok(Found::No(None, rules::cut_short())),
        None => Ok(Found::No(None, EntryDecision::no("not_read", "The card may not have scanned completely. Please scan it again, slowly."))),
    }
}

pub async fn who(db: &mut PgConnection, text: &str, club: Uuid, now: DateTime<Utc>) -> Result<Option<Found>> {
    let text = text.trim();
    if rules::is_code(text) {
        let seconds = rule(&mut *db, club).await?.code_seconds;
        let keys = signing(&mut *db).await?.public_keys;
        return Ok(Some(match rules::read_code(&keys, text, seconds.into(), now) {
            Ok(person) => Found::Person(person, "code"),
            Err(no) => Found::No(None, no),
        }));
    }
    if let Some(id) = text.get(..2).filter(|p| p.eq_ignore_ascii_case("GP")).and_then(|_| Uuid::try_parse(&text[2..]).ok()) {
        return Ok(Some(Found::Guest(id)));
    }
    let own: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT person_id, ended_at IS NULL FROM access.entry_credential WHERE lower(value) = lower($1) ORDER BY ended_at DESC NULLS FIRST LIMIT 1",
    )
    .bind(text)
    .fetch_optional(&mut *db)
    .await?;
    match own {
        Some((person, true)) => return Ok(Some(Found::Person(person, "card"))),
        Some((person, false)) => return Ok(Some(Found::No(Some(person), EntryDecision::no("card_ended", "This card was switched off.")))),
        None => {}
    }
    let old: Option<(Uuid,)> = sqlx::query_as(
        "SELECT person_id FROM people.person_external_ref WHERE lower(value) = lower($1) AND system IN (SELECT system FROM access.card_system) LIMIT 1",
    )
    .bind(text)
    .fetch_optional(db)
    .await?;
    Ok(old.map(|(person,)| Found::Person(person, "card")))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Card {
    /// Empty for a card that came from an old system.
    pub id: Option<Uuid>,
    pub kind: String,
    pub value: String,
    pub ended_at: Option<DateTime<Utc>>,
    pub ended_why: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The cards a person carries, newest first.
#[utoipa::path(get, path = "/v1/people/{id}/cards", operation_id = "listCards", tag = "Access", params(("id" = Uuid, Path)), responses((status = 200, body = Vec<Card>)))]
pub async fn cards(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Card>>> {
    let clubs = caller.clubs("desk.use")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    Ok(Json(
        sqlx::query_as(
            "SELECT id, kind, value, ended_at, ended_why, created_at FROM access.entry_credential WHERE person_id = $1
             UNION ALL SELECT NULL, 'card', r.value, NULL, NULL, r.created_at FROM people.person_external_ref r
               WHERE r.person_id = $1 AND r.system IN (SELECT system FROM access.card_system)
                 AND NOT EXISTS (SELECT 1 FROM access.entry_credential c WHERE lower(c.value) = lower(r.value))
             ORDER BY 4 DESC NULLS FIRST, 6 DESC",
        )
        .bind(id)
        .fetch_all(&mut *db)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewCard {
    pub value: String,
    /// `card`, `band` or `barcode`.
    #[serde(default = "card")]
    pub kind: String,
}
fn card() -> String {
    "card".into()
}

/// Give a person a card. Only a person can do this.
#[utoipa::path(post, path = "/v1/people/{id}/cards", operation_id = "addCard", tag = "Access", params(("id" = Uuid, Path)), request_body = NewCard,
    responses((status = 201, body = Card), (status = 409, body = Problem)))]
pub async fn add_card(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewCard>) -> Result<Answer> {
    let clubs = caller.clubs("desk.use")?;
    caller.person()?;
    let Json(body) = body?;
    let value = body.value.trim();
    if value.is_empty() || value.len() > 100 {
        return Err(Error::invalid("value", "Scan the card or type its number."));
    }
    if harbor_core::check::holds_card_number(value) {
        return Err(Error::invalid("value", "This looks like a payment card. Never keep one of those here."));
    }
    if !["card", "band", "barcode"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Use card, band or barcode."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/cards"));
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &clubs).await?;
    match who(tx, value, Uuid::nil(), Utc::now()).await? {
        Some(Found::Person(other, _)) if other != id => return Err(Error::conflict("Someone else has this card. Switch it off on their page first.")),
        Some(Found::Person(..)) => return Err(Error::conflict("They already have this card.")),
        _ => {}
    }
    let made: Card = sqlx::query_as(
        "INSERT INTO access.entry_credential (id, person_id, kind, value) VALUES ($1, $2, $3, $4) RETURNING id, kind, value, ended_at, ended_why, created_at",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(&body.kind)
    .bind(value)
    .fetch_one(&mut **tx)
    .await
    .map_err(refused("entry_credential_live", "Someone else has this card. Switch it off on their page first."))?;
    let actor = caller.actor();
    let card = made.id.unwrap_or_default();
    audit(tx, &actor, "pass.given", ("card", card), Some(id), None, Some(json!({ "kind": made.kind }))).await?;
    event(tx, &actor, "card.added", ("card", card), 1, json!({ "person_id": id })).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EndCard {
    pub value: String,
    /// Such as "Lost".
    pub reason: String,
}

/// Switch a card off, so it opens nothing. Only a person can do this.
#[utoipa::path(post, path = "/v1/people/{id}/cards/end", operation_id = "endCard", tag = "Access", params(("id" = Uuid, Path)), request_body = EndCard,
    responses((status = 200, body = Card), (status = 404, body = Problem)))]
pub async fn end_card(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<EndCard>) -> Result<Answer> {
    let clubs = caller.clubs("desk.use")?;
    caller.person()?;
    let Json(body) = body?;
    let why = body.reason.trim();
    if why.is_empty() {
        return Err(Error::invalid("reason", "Give a reason, such as lost."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/cards/end"));
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &clubs).await?;
    if !matches!(who(tx, &body.value, Uuid::nil(), Utc::now()).await?, Some(Found::Person(p, "card")) if p == id) {
        return Err(Error::not_found("card"));
    }
    // A card from an old system gets a row here that says it has ended.
    let ended: Card = sqlx::query_as(
        "WITH had AS (UPDATE access.entry_credential SET ended_at = now(), ended_why = $4, version = version + 1
             WHERE lower(value) = lower($3) AND ended_at IS NULL RETURNING *),
           made AS (INSERT INTO access.entry_credential (id, person_id, kind, value, ended_at, ended_why)
             SELECT $1, $2, 'card', $3, now(), $4 WHERE NOT EXISTS (SELECT 1 FROM had) RETURNING *)
         SELECT id, kind, value, ended_at, ended_why, created_at FROM had UNION ALL SELECT id, kind, value, ended_at, ended_why, created_at FROM made",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(body.value.trim())
    .bind(why)
    .fetch_one(&mut **tx)
    .await?;
    let actor = caller.actor();
    let card = ended.id.unwrap_or_default();
    audit(tx, &actor, "pass.taken_back", ("card", card), Some(id), None, Some(json!({ "reason": why }))).await?;
    event(tx, &actor, "card.ended", ("card", card), 2, json!({ "person_id": id })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, 2, &ended)?).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtClub {
    pub club_id: Uuid,
}

/// What a club chose about coming in.
#[utoipa::path(get, path = "/v1/access/rules", operation_id = "readEntryRules", tag = "Access", params(AtClub), responses((status = 200, body = EntryRule)))]
pub async fn read_rule(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<EntryRule>> {
    caller.need_at("access.manage", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    Club::read(&mut db, q.club_id).await?;
    Ok(Json(rule(&mut db, q.club_id).await?))
}

/// Change what a club chose. Send back the version you read, or 0 when it never chose. Only a person can do this.
#[utoipa::path(put, path = "/v1/access/rules", operation_id = "changeEntryRules", tag = "Access", request_body = EntryRule,
    responses((status = 200, body = EntryRule), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<EntryRule>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("access.manage", body.club_id)?;
    let bounds = [
        ("owes_limit_minor", body.owes_limit_minor.is_none_or(|v| v >= 0), "This cannot be below zero."),
        ("code_seconds", (10..=300).contains(&body.code_seconds), "Use 10 to 300 seconds."),
        ("allow_list_hours", (1..=168).contains(&body.allow_list_hours), "Use 1 to 168 hours."),
        ("guest_passes_month", body.guest_passes_month >= 0, "This cannot be below zero."),
        ("card_lengths", body.card_lengths.len() <= 8 && body.card_lengths.iter().all(|l| (4..=100).contains(l)), "Use up to eight numbers from 4 to 100."),
    ];
    if let Some((field, _, words)) = bounds.iter().find(|b| !b.1) {
        return Err(Error::invalid(field, *words));
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/access/rules");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let before = rule(tx, body.club_id).await?;
    let saved: Option<EntryRule> = sqlx::query_as(
        "INSERT INTO access.club_rule (club_id, owes_limit_minor, code_seconds, allow_list_hours, guest_passes_month, card_lengths)
         SELECT $1, $2, $3, $4, $5, $7 WHERE $6 = 0 OR EXISTS (SELECT 1 FROM access.club_rule WHERE club_id = $1)
         ON CONFLICT (club_id) DO UPDATE SET owes_limit_minor = excluded.owes_limit_minor, code_seconds = excluded.code_seconds,
           allow_list_hours = excluded.allow_list_hours, guest_passes_month = excluded.guest_passes_month, card_lengths = excluded.card_lengths,
           version = access.club_rule.version + 1, updated_at = now() WHERE access.club_rule.version = $6
         RETURNING club_id, owes_limit_minor, code_seconds, allow_list_hours, guest_passes_month, card_lengths, version",
    )
    .bind(body.club_id)
    .bind(body.owes_limit_minor)
    .bind(body.code_seconds)
    .bind(body.allow_list_hours)
    .bind(body.guest_passes_month)
    .bind(body.version)
    .bind(&body.card_lengths)
    .fetch_optional(&mut **tx)
    .await?;
    let saved = saved.ok_or_else(Error::stale)?;
    let actor = caller.actor();
    audit(tx, &actor, "entry_rules.set", ("club", body.club_id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&saved)?)).await?;
    event(tx, &actor, "entry_rules.changed", ("club", body.club_id), saved.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, saved.version, &saved)?).await
}

/// One stretch of the week a plan opens the door.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct Stretch {
    /// Any club, and not only the one the membership belongs to.
    pub every_club: bool,
    /// 1 is Monday and 7 is Sunday.
    pub days: Vec<i32>,
    /// Minutes after midnight at the club. 1440 is the end of the day.
    pub opens: i32,
    pub closes: i32,
}

#[derive(Serialize, ToSchema)]
pub struct PlanAccess {
    pub plan_id: Uuid,
    pub plan: String,
    /// Empty means its own club at any time.
    pub stretches: Vec<Stretch>,
}

/// Where and when each plan opens the door.
#[utoipa::path(get, path = "/v1/access/plans", operation_id = "listPlanAccess", tag = "Access", responses((status = 200, body = Vec<PlanAccess>)))]
pub async fn plan_access(State(app): State<App>, caller: Caller) -> Result<Json<Vec<PlanAccess>>> {
    caller.need_any(&["access.manage"])?;
    let mut db = app.pool.acquire().await?;
    let plans: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM catalog.plan ORDER BY name, id").fetch_all(&mut *db).await?;
    let mut opens = opens(&mut db).await?;
    let stretches = |rows: Vec<(bool, Hours)>| {
        rows.into_iter()
            .map(|(every_club, h)| Stretch { every_club, days: h.days.into_iter().map(|d| d as i32).collect(), opens: h.opens as i32, closes: h.closes as i32 })
            .collect()
    };
    Ok(Json(
        plans.into_iter().map(|(plan_id, plan)| PlanAccess { plan_id, plan, stretches: opens.remove(&plan_id).map(stretches).unwrap_or_default() }).collect(),
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PlanAccessChange {
    pub stretches: Vec<Stretch>,
}

/// Say where and when a plan opens the door. Replaces what was there. Only a person can do this.
#[utoipa::path(put, path = "/v1/access/plans/{id}", operation_id = "changePlanAccess", tag = "Access", params(("id" = Uuid, Path)), request_body = PlanAccessChange,
    responses((status = 200, body = PlanAccessChange), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn save_plan_access(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Sent<PlanAccessChange>,
) -> Result<Answer> {
    caller.need("access.manage")?;
    caller.person()?;
    let Json(body) = body?;
    for s in &body.stretches {
        if s.days.is_empty() || s.days.iter().any(|d| !(1..=7).contains(d)) {
            return Err(Error::invalid("days", "Choose at least one day."));
        }
        if s.opens < 0 || s.closes > 1440 || s.closes <= s.opens {
            return Err(Error::invalid("closes", "This must be later than when it opens."));
        }
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/access/plans/{id}"));
    let tx = &mut change.tx;
    // The lock keeps two changes to one plan from mixing.
    let plan: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM catalog.plan WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    plan.ok_or_else(|| Error::not_found("plan"))?;
    let before: Vec<(Value,)> =
        sqlx::query_as("DELETE FROM access.plan_access WHERE plan_id = $1 RETURNING jsonb_build_object('every_club', every_club, 'days', days, 'opens', opens, 'closes', closes)")
            .bind(id)
            .fetch_all(&mut **tx)
            .await?;
    for s in &body.stretches {
        sqlx::query("INSERT INTO access.plan_access (id, plan_id, every_club, days, opens, closes) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(s.every_club)
            .bind(&s.days)
            .bind(s.opens)
            .bind(s.closes)
            .execute(&mut **tx)
            .await?;
    }
    let actor = caller.actor();
    let before = before.into_iter().map(|b| b.0).collect::<Vec<_>>();
    audit(tx, &actor, "plan_access.set", ("plan", id), None, Some(json!({ "stretches": before })), Some(serde_json::to_value(&body)?)).await?;
    event(tx, &actor, "plan_access.changed", ("plan", id), 1, json!({})).await?;
    let answer = Answer::unversioned(StatusCode::OK, &body)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Point {
    pub id: Uuid,
    pub club_id: Uuid,
    pub name: String,
    /// `desk` or `door`.
    pub kind: String,
    pub version: i32,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MaybeClub {
    pub club_id: Option<Uuid>,
}

/// The desks and doors people come in by.
#[utoipa::path(get, path = "/v1/access/points", operation_id = "listPoints", tag = "Access", params(MaybeClub), responses((status = 200, body = Vec<Point>)))]
pub async fn points(State(app): State<App>, caller: Caller, Query(q): Query<MaybeClub>) -> Result<Json<Vec<Point>>> {
    let clubs = caller.clubs("desk.use")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT id, club_id, name, kind, version FROM access.point
             WHERE closed_at IS NULL AND ($1::uuid IS NULL OR club_id = $1) AND ($2::uuid[] IS NULL OR club_id = ANY($2)) ORDER BY kind, created_at, id",
        )
        .bind(q.club_id)
        .bind(clubs)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPoint {
    pub club_id: Uuid,
    pub name: String,
    /// `desk` or `door`.
    pub kind: String,
}

/// Add a desk or a door.
#[utoipa::path(post, path = "/v1/access/points", operation_id = "addPoint", tag = "Access", request_body = NewPoint,
    responses((status = 201, body = Point), (status = 409, body = Problem)))]
pub async fn add_point(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewPoint>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    let Json(body) = body?;
    caller.need_at("access.manage", body.club_id)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(Error::invalid("name", "Give it a name staff will know."));
    }
    if !["desk", "door"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Use desk or door."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/access/points");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let made: Point = sqlx::query_as("INSERT INTO access.point (id, club_id, name, kind) VALUES ($1, $2, $3, $4) RETURNING id, club_id, name, kind, version")
        .bind(Uuid::now_v7())
        .bind(body.club_id)
        .bind(name)
        .bind(&body.kind)
        .fetch_one(&mut **tx)
        .await
        .map_err(refused("point_name", "This club already has one with that name."))?;
    let actor = caller.actor();
    audit(tx, &actor, "point.added", ("point", made.id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "point.added", ("point", made.id), 1, json!({ "club_id": made.club_id })).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

/// Take a desk or a door out of use. Its machines must be off first. Only a person can do this.
#[utoipa::path(post, path = "/v1/access/points/{id}/close", operation_id = "closePoint", tag = "Access",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), responses((status = 200, body = Point), (status = 409, body = Problem)))]
pub async fn close_point(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let version = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/access/points/{id}/close {version}"));
    let tx = &mut change.tx;
    let point: Option<Point> = sqlx::query_as("SELECT id, club_id, name, kind, version FROM access.point WHERE id = $1 AND closed_at IS NULL FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    let mut point = point.ok_or_else(|| Error::not_found("desk or door"))?;
    caller.need_of("access.manage", point.club_id, "desk or door")?;
    if point.version != version {
        return Err(Error::stale());
    }
    let busy: (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM access.machine WHERE point_id = $1 AND switched_off_at IS NULL) OR EXISTS (SELECT 1 FROM desk.drawer WHERE point_id = $1 AND closed_at IS NULL)",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    if busy.0 {
        return Err(Error::conflict("Switch off its machines and count its drawer first."));
    }
    sqlx::query("UPDATE access.point SET closed_at = now(), version = version + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    point.version += 1;
    let actor = caller.actor();
    audit(tx, &actor, "point.closed", ("point", id), None, None, Some(json!({ "name": point.name, "club_id": point.club_id }))).await?;
    event(tx, &actor, "point.closed", ("point", id), point.version, json!({ "club_id": point.club_id })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, point.version, &point)?).await
}
