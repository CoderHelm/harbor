//! What a membership owes for a month. The preview, the run and the comparison all
//! ask here, so they can never disagree.
//!
//! What days cost is worked out by [`harbor_core::membership`], which also tells people at the desk.
//! This adds what was billed already.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Days, Months, NaiveDate};
use harbor_core::membership::{Addon, Billed, Cadence, Item, Life, Line, due, months_frozen, once, period, unbilled};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::corrections::{self, Again, made_of};
use super::settings::{Club, Rates};
use crate::error::{Error, Result};
use crate::memberships::{Known, known};

/// Whether a membership came from another system with a price in its file. One that was free there owes nothing from before, since
/// whatever it costs now was decided in Harbor.
macro_rules! brought_with_a_price {
    () => {
        "(EXISTS (SELECT 1 FROM platform.import_record r WHERE r.target_id = m.id AND r.file = 'memberships' AND r.source <> 'harbor')
          AND (EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.reason = 'imported' AND l.amount_minor > 0)
            OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = m.id AND b.amount_minor > 0)))"
    };
}
pub(super) use brought_with_a_price;

/// Memberships `m` that another system had, when nothing says until when it billed them: no file, no bill and no day on which Harbor
/// began to charge. Its days may be paid there, so nobody is billed for any of them until somebody gives the day.
const NOBODY_SAID: &str = concat!(
    brought_with_a_price!(),
    " AND m.billed_through IS NULL AND NOT EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL) AND billing.harbor_from(m.id) IS NULL"
);

/// Which of these are such memberships.
pub(super) async fn nobody_said(db: &mut PgConnection, memberships: &[Uuid]) -> Result<Vec<Uuid>> {
    let sql = format!("SELECT m.id FROM memberships.membership m WHERE m.id = ANY($1) AND {NOBODY_SAID}");
    Ok(sqlx::query_scalar(crate::db::fixed(sql)).bind(memberships).fetch_all(db).await?)
}

const BROUGHT: &str = brought_with_a_price!();

/// What something is owed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum For {
    /// Days of the membership itself.
    Plan,
    /// Days of an extra.
    Extra(Uuid),
    /// Something owed once, such as the price of leaving early, by the change that led to it.
    Once(Uuid),
}

/// What a fee that is owed once is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Single {
    Joining,
    /// A freeze, with the months it lasts.
    Freeze(i64),
    /// Leaving early, with what was left of the commitment.
    Leaving(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Owed {
    /// The id these days are saved under once they are billed.
    pub id: Uuid,
    pub membership_id: Uuid,
    pub what: For,
    pub plan: String,
    pub plan_id: Uuid,
    /// Who holds it, for the words on the bill.
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// The membership's own payer on the first day.
    pub account_id: Uuid,
    pub cadence: Cadence,
    /// The days it is for.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The whole month or year these days are part of.
    pub(super) period: (NaiveDate, NaiveDate),
    pub lines: Vec<Line>,
    /// The name of each plan it was ever on.
    pub(super) plans: Vec<(Uuid, String)>,
    /// It was not billed for longer than this looks back, so older months are left out.
    pub gap: bool,
    /// Another club has not billed its days before these yet.
    waits: bool,
    /// The tax category of a fee, when it is not taxed like the plan.
    pub(super) tax_category: Option<String>,
    /// The days of the membership that the fee on joining is kept with. Whoever takes the purchase back gets both.
    pub(super) with: Option<Uuid>,
    /// What it is for, when it is owed once.
    pub(super) fee: Option<Single>,
    /// How often the plan itself is paid.
    pub(super) plan_cadence: Cadence,
    /// Each price it had by the last of these days, with the day it began.
    pub(super) prices: Vec<(NaiveDate, i64)>,
    /// The days of prices for a while, which are lower than the one under them.
    pub(super) for_a_while: Vec<(NaiveDate, Option<NaiveDate>)>,
    /// Older days that cost something and that no run bills any more once these are billed.
    missed: Vec<Missed>,
}

#[derive(Debug, Clone, PartialEq)]
struct Missed {
    addon_id: Option<Uuid>,
    club_id: Uuid,
    from: NaiveDate,
    to: NaiveDate,
    /// False when nothing says whether another system billed them.
    known: bool,
}

impl Owed {
    /// What the days cost, whoever pays it.
    pub fn amount(&self) -> i64 {
        self.lines.iter().map(|l| l.amount_minor + l.company_minor).sum()
    }
    pub fn plan_of(&self, l: &Line) -> &str {
        self.plans.iter().rev().find(|p| p.0 == l.plan_id).map_or(&self.plan, |p| &p.1)
    }
    fn count(&self, item: Item) -> i64 {
        self.lines.iter().filter(|l| l.item == item).map(days).sum()
    }
    /// Days that cost the price of the plan.
    pub fn live_days(&self) -> i64 {
        self.count(Item::Membership)
    }
    pub fn frozen_days(&self) -> i64 {
        self.count(Item::Frozen)
    }
    pub fn free_days(&self) -> i64 {
        self.count(Item::Free)
    }
}

pub fn days(l: &Line) -> i64 {
    (l.to - l.from).num_days() + 1
}

/// The first and last day of the month a day is in.
pub fn month_of(day: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = day.with_day(1).unwrap_or(day);
    (first, first + Months::new(1) - Days::new(1))
}

/// How to count what was billed before.
#[derive(Clone, Copy, PartialEq)]
pub enum Since {
    /// Only what has not been billed yet, from the day Harbor bills.
    LastBilled,
    /// The same, whoever has to bill it.
    AnySystem,
    /// The month by itself, as if nothing had been billed. Used to compare months.
    Never,
}

/// Memberships that are or were at a club ($1) on some day, for a membership `m`.
pub(super) const AT_CLUB: &str = "(m.club_id = $1 OR EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = m.id AND c.state <> 'undone'
    AND c.details ->> 'what' = 'transfer_club' AND $1::text IN (c.details ->> 'club_id', c.details ->> 'from_club')))";

/// The key of the invoice line for something owed once. No two lines have the same one.
pub(super) fn once_key(change: Uuid) -> String {
    format!("once:{change}")
}

/// The keys of what these memberships owe once and was billed already.
pub(super) async fn billed_once(db: &mut PgConnection, all: &[Known]) -> Result<HashSet<String>> {
    let keys: Vec<String> = all.iter().flat_map(|k| &k.life.charges).map(|c| once_key(c.change_id)).collect();
    let found: Vec<String> = sqlx::query_scalar(
        "SELECT once_key FROM billing.invoice_line WHERE once_key = ANY($1)
         UNION ALL SELECT 'once:' || change_id FROM billing.missed_days WHERE membership_id = ANY($2) AND change_id IS NOT NULL AND settled_at IS NOT NULL",
    )
    .bind(keys)
    .bind(all.iter().map(|k| k.membership_id).collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// A membership `m` that may owe something at a club for the days from `first` to `last`.
fn may_owe(club: &str, first: &str, last: &str) -> String {
    format!(
        "{at} AND m.starts_on <= {last} AND NOT (m.state = 'ended' AND m.ends_on IS NULL)
           AND (m.ends_on IS NULL OR m.ends_on >= {first} OR EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = m.id AND c.state <> 'undone' AND (c.details ->> 'what' = 'buy_out' OR c.details ? 'once_on')
             AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || c.id))
           -- Somebody may have left before the first run, and owes the fee on joining all the same.
           OR EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = m.id AND s.life -> 'charges' <> '[]'
             AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || m.id)))",
        at = AT_CLUB.replace("$1", club)
    )
}

/// The first day of the month before. A bill looks one month back at most, and somebody has to look at anything older.
pub(super) fn floor_of(first: NaiveDate) -> NaiveDate {
    first - Months::new(1)
}

/// Whether a run for the one month also looks at the other.
pub(super) fn reaches(run: NaiveDate, month: NaiveDate) -> bool {
    floor_of(run) <= month && month <= run
}

/// What each membership of a club owes for the month that `month` is in. `only` narrows it to some memberships.
pub async fn owed(db: &mut PgConnection, club: Uuid, month: NaiveDate, since: Since, only: Option<&[Uuid]>) -> Result<Vec<Owed>> {
    let (first, last) = month_of(month);
    let floor = if since == Since::Never { first } else { floor_of(first) };
    let sql = format!("SELECT m.id FROM memberships.membership m WHERE {} AND ($4::uuid[] IS NULL OR m.id = ANY($4)) ORDER BY m.id", may_owe("$1", "$2", "$3"));
    let ids: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(sql)).bind(club).bind(floor).bind(last).bind(only).fetch_all(&mut *db).await?;
    let mut out = Vec::new();
    for some in ids.chunks(500) {
        let all = known(db, some).await?;
        let (billed, done) = if since == Since::Never { Default::default() } else { behind(db, &all, since).await? };
        let from_day = if since == Since::LastBilled { harbor_from(db, some).await? } else { HashMap::new() };
        let names = names(db, &all).await?;
        for k in &all {
            let billed = billed.get(&k.membership_id).map(Vec::as_slice).unwrap_or_default();
            of(k, club, (floor, last), since, billed, from_day.get(&k.membership_id).copied(), &done, &names, &mut out);
        }
    }
    let alone = |o: &Owed| o.what == For::Once(o.membership_id) && o.with.is_none();
    let ids: Vec<Uuid> = out.iter().filter(|o| alone(o)).map(|o| o.membership_id).collect();
    if !ids.is_empty() {
        // Its days are on a bill already, so it is kept with the first of those.
        let first = "SELECT DISTINCT ON (membership_id) membership_id, id FROM billing.days_to_settle WHERE membership_id = ANY($1) AND club_id = $2 AND addon_id IS NULL ORDER BY membership_id, first_day, id";
        let first: HashMap<Uuid, Uuid> = sqlx::query_as(first).bind(ids).bind(club).fetch_all(db).await?.into_iter().collect();
        for o in out.iter_mut().filter(|o| alone(o)) {
            o.with = first.get(&o.membership_id).copied();
        }
    }
    Ok(out)
}

/// For each club, month and membership that is asked about, what [`owed`] finds there. All of them in one go.
pub(super) async fn each(db: &mut PgConnection, asked: &[(Uuid, NaiveDate, Uuid)]) -> Result<Vec<Vec<Owed>>> {
    let mut out: Vec<Vec<Owed>> = Vec::new();
    out.resize_with(asked.len(), Vec::new);
    let sql = format!(
        "SELECT x.n - 1 FROM unnest($1::uuid[], $2::uuid[], $3::date[], $4::date[]) WITH ORDINALITY x(id, club_id, first, last, n) JOIN memberships.membership m ON m.id = x.id
         WHERE {} ORDER BY x.n",
        may_owe("x.club_id", "x.first", "x.last")
    );
    for (at, some) in asked.chunks(500).enumerate() {
        let days = |month| (floor_of(month_of(month).0), month_of(month).1);
        let may: Vec<i64> = sqlx::query_scalar(crate::db::fixed(sql.clone()))
            .bind(some.iter().map(|a| a.2).collect::<Vec<_>>())
            .bind(some.iter().map(|a| a.0).collect::<Vec<_>>())
            .bind(some.iter().map(|a| days(a.1).0).collect::<Vec<_>>())
            .bind(some.iter().map(|a| days(a.1).1).collect::<Vec<_>>())
            .fetch_all(&mut *db)
            .await?;
        let mut ids: Vec<Uuid> = may.iter().map(|n| some[*n as usize].2).collect();
        ids.sort_unstable();
        ids.dedup();
        let all = known(db, &ids).await?;
        let (billed, done) = behind(db, &all, Since::LastBilled).await?;
        let names = names(db, &all).await?;
        let all: HashMap<Uuid, &Known> = all.iter().map(|k| (k.membership_id, k)).collect();
        let from_day = harbor_from(db, &ids).await?;
        for n in may {
            let (club, month, id) = some[n as usize];
            let Some(k) = all.get(&id) else { continue };
            let billed = billed.get(&id).map(Vec::as_slice).unwrap_or_default();
            of(k, club, days(month), Since::LastBilled, billed, from_day.get(&id).copied(), &done, &names, &mut out[at * 500 + n as usize]);
        }
    }
    Ok(out)
}

/// The first day Harbor bills each of them, for those another system billed before.
async fn harbor_from(db: &mut PgConnection, memberships: &[Uuid]) -> Result<HashMap<Uuid, NaiveDate>> {
    let rows: Vec<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT m, day FROM (SELECT m, billing.harbor_from(m) AS day FROM unnest($1::uuid[]) m OFFSET 0) x WHERE day IS NOT NULL")
            .bind(memberships)
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().collect())
}

/// The first month from this one on for which a run at the club bills this membership something, by how it would stand then.
pub(super) async fn next(db: &mut PgConnection, k: &Known, club: &Club) -> Result<Option<(NaiveDate, Vec<Owed>)>> {
    Ok(coming(db, k, club, Since::LastBilled, 1).await?.pop())
}

/// Up to `many` months from this one on for which a run bills this membership something, each as if the ones before it were billed.
/// With `Since::AnySystem` also what the other system still bills.
pub(super) async fn coming(db: &mut PgConnection, k: &Known, club: &Club, since: Since, many: usize) -> Result<Vec<(NaiveDate, Vec<Owed>)>> {
    let all = std::slice::from_ref(k);
    let (billed, done) = behind(db, all, since).await?;
    let names = names(db, all).await?;
    let billed = billed.get(&k.membership_id).map(Vec::as_slice).unwrap_or_default();
    // A far day stands for one that is not known yet.
    let from_day = harbor_from(db, &[k.membership_id]).await?.remove(&k.membership_id).filter(|d| since == Since::LastBilled || d.year() < 9999);
    let mut month = month_of(club.today.max(k.life.starts_on)).0;
    let mut found = Vec::new();
    // Two years ahead is past the next payment of anything that still has one.
    for _ in 0..25 {
        let floor = if found.is_empty() { month - Months::new(1) } else { month };
        let mut out = Vec::new();
        of(k, club.id, (floor, month_of(month).1), since, billed, from_day, &done, &names, &mut out);
        out.retain(|o| found.is_empty() || o.from >= month);
        if out.iter().flat_map(|o| &o.lines).any(|l| l.amount_minor != 0) {
            found.push((month, out));
        }
        if found.len() == many {
            break;
        }
        month = month + Months::new(1);
    }
    Ok(found)
}

pub(super) async fn names(db: &mut PgConnection, all: &[Known]) -> Result<HashMap<Uuid, String>> {
    let people: Vec<Uuid> = all.iter().flat_map(|k| k.life.people.iter().map(|p| p.person_id)).collect();
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1)").bind(people).fetch_all(db).await?;
    Ok(rows.into_iter().collect())
}

/// Days that were billed, with what they cost by what is known now.
pub(super) fn again(k: &Known, d: &Again, names: &HashMap<Uuid, String>) -> Owed {
    let ours = |item: &Item| match item {
        Item::Addon { id, .. } => d.addon_id == Some(*id),
        _ => d.addon_id.is_none(),
    };
    let lines = due(&k.life, d.first_day, d.last_day, 1).into_iter().filter(|l| ours(&l.item)).collect();
    Owed { id: d.id, lines, ..blank(k, names, d.addon_id.map_or(For::Plan, For::Extra), k.life.term_on(d.first_day).cadence, d.first_day, d.last_day) }
}

fn blank(k: &Known, names: &HashMap<Uuid, String>, what: For, cadence: Cadence, from: NaiveDate, to: NaiveDate) -> Owed {
    let life = &k.life;
    let term = life.term_on(from);
    let mut period = period(cadence, life.cadence_began(from), 1, from);
    // The bills after a change of cadence are not of the year that ended there.
    if let Some(next) = life.terms.iter().filter(|t| t.from > from && t.cadence != term.cadence).map(|t| t.from).min() {
        period.1 = period.1.min(next - Days::new(1));
    }
    let person_id = life.people_on(from).chain(&life.people).max_by_key(|p| p.role == "holder" && p.from <= from).map(|p| p.person_id);
    Owed {
        id: Uuid::now_v7(),
        membership_id: k.membership_id,
        what,
        plan: term.plan.clone(),
        plan_id: term.plan_id,
        person_id,
        person: person_id.and_then(|p| names.get(&p).cloned()),
        account_id: term.account_id,
        cadence,
        from,
        to,
        period,
        lines: Vec::new(),
        plans: life.terms.iter().map(|t| (t.plan_id, t.plan.clone())).collect(),
        gap: false,
        waits: false,
        tax_category: None,
        with: None,
        fee: None,
        plan_cadence: term.cadence,
        prices: life.prices.iter().filter(|p| p.from <= to).map(|p| (p.from, p.amount_minor)).collect(),
        for_a_while: life.extras.iter().map(|p| (p.from, p.to)).collect(),
        missed: Vec::new(),
    }
}

/// What is behind each membership and never billed again: the days, and the keys of what is owed once.
async fn behind(db: &mut PgConnection, all: &[Known], since: Since) -> Result<(HashMap<Uuid, Vec<Billed>>, HashSet<String>)> {
    let ids: Vec<Uuid> = all.iter().map(|k| k.membership_id).collect();
    let mut days: HashMap<Uuid, Vec<Billed>> = HashMap::new();
    let rows: Vec<(Uuid, Option<Uuid>, NaiveDate, NaiveDate)> =
        sqlx::query_as("SELECT membership_id, addon_id, first_day, last_day FROM billing.billed_days WHERE membership_id = ANY($1)
           UNION ALL SELECT membership_id, addon_id, first_day, last_day FROM billing.missed_days WHERE membership_id = ANY($1) AND settled_at IS NOT NULL AND change_id IS NULL")
            .bind(&ids)
            .fetch_all(&mut *db)
            .await?;
    for (id, addon_id, from, to) in rows {
        days.entry(id).or_default().push(Billed { addon_id, from, to });
    }
    for k in all {
        if let Some(to) = k.billed_through {
            days.entry(k.membership_id).or_default().push(Billed { addon_id: None, from: NaiveDate::MIN, to });
        }
    }
    // An extra was sold by Harbor, so it is billed all the same.
    if since == Since::LastBilled {
        for id in nobody_said(db, &ids).await? {
            days.entry(id).or_default().push(Billed { addon_id: None, from: NaiveDate::MIN, to: NaiveDate::MAX });
        }
    }
    let once = billed_once(db, all).await?;
    Ok((days, once))
}

fn missed(life: &Life, p: &harbor_core::membership::Owed, known: bool) -> Missed {
    // One that is paid once is owed on its first day, however long it runs.
    let to = if p.cadence == Cadence::Once { p.from } else { p.to };
    Missed { addon_id: p.addon_id, club_id: life.term_on(p.from).club_id, from: p.from, to, known }
}

/// The days nobody asks for any more, with all that came before Harbor.
fn closed(life: &Life, billed: &[Billed], ours: NaiveDate) -> Vec<Billed> {
    let mut closed = billed.to_vec();
    if let Some(to) = ours.pred_opt() {
        closed.extend(std::iter::once(None).chain(life.addons.iter().map(|a| Some(a.id))).map(|addon_id| Billed { addon_id, from: NaiveDate::MIN, to }));
    }
    closed
}

/// The rest of a year that began over there and is not on record may be paid already. The check after the run names it.
fn paid_there(life: &Life, p: &harbor_core::membership::Owed, billed: &[Billed], ours: NaiveDate) -> bool {
    let on_record = || billed.iter().any(|b| b.addon_id == p.addon_id && b.from < ours && ours.pred_opt().is_some_and(|day| b.to >= day));
    let begins_there = || harbor_core::membership::owed(life, ours, ours, 1).iter().any(|b| b.addon_id == p.addon_id);
    p.cadence == Cadence::Yearly && p.from == ours && !on_record() && !begins_there()
}

/// The first day of a membership, or of an extra of it.
fn begins(life: &Life, addon_id: Option<Uuid>) -> NaiveDate {
    addon_id.and_then(|id| life.addons.iter().find(|a| a.id == id)).map_or(life.starts_on, |a| a.from.max(life.starts_on))
}

#[allow(clippy::too_many_arguments)]
fn of(
    k: &Known,
    club: Uuid,
    (floor, last): (NaiveDate, NaiveDate),
    since: Since,
    billed: &[Billed],
    harbor_from: Option<NaiveDate>,
    done: &HashSet<String>,
    names: &HashMap<Uuid, String>,
    out: &mut Vec<Owed>,
) {
    let life = &k.life;
    // Days before Harbor took over are never billed here. When nobody billed them, somebody has to look.
    let ours = harbor_from.unwrap_or(NaiveDate::MIN);
    let closed = closed(life, billed, ours);
    let mut elsewhere = None;
    for p in unbilled(life, floor, last, 1, &closed) {
        if paid_there(life, &p, billed, ours) {
            continue;
        }
        let what = p.addon_id.map_or(For::Plan, For::Extra);
        if life.term_on(p.from).club_id != club {
            if what == For::Plan {
                elsewhere.get_or_insert(p.from);
            }
            continue;
        }
        let begins = begins(life, p.addon_id);
        let before = billed.iter().filter(|b| b.addon_id == p.addon_id && b.from < floor).map(|b| b.to).max();
        let open_since = before.map_or(begins, |b| begins.max(b.succ_opt().unwrap_or(b)));
        let older = open_since.max(ours);
        let missed = if since == Since::LastBilled && older < floor && !out.iter().any(|o| (o.membership_id, o.what) == (k.membership_id, what)) {
            let known = harbor_from.is_some() || billed.iter().any(|b| b.addon_id.is_none());
            unbilled(life, older, floor - Days::new(1), 1, &closed)
                .into_iter()
                .filter(|m| m.addon_id == p.addon_id && m.lines.iter().any(|l| l.amount_minor + l.company_minor != 0))
                .map(|m| missed(life, &m, known))
                .collect()
        } else {
            Vec::new()
        };
        // One that is paid once is billed on its first day, however long it runs.
        let to = if p.cadence == Cadence::Once { p.from } else { p.to };
        out.push(Owed {
            gap: since != Since::Never && p.cadence == Cadence::Monthly && (open_since < floor || what == For::Plan && open_since < ours),
            waits: elsewhere.is_some(),
            missed,
            lines: p.lines,
            ..blank(k, names, what, p.cadence, p.from, to)
        });
    }
    // An extra that is over, or that is paid once, has no days of its own here any more. What nobody billed of it goes with the others.
    if since == Since::LastBilled && !life.addons.is_empty() {
        let known = harbor_from.is_some() || billed.iter().any(|b| b.addon_id.is_none());
        let mine = |o: &Owed| o.membership_id == k.membership_id;
        let here: HashSet<For> = out.iter().filter(|o| mine(o)).map(|o| o.what).collect();
        let over: Vec<Missed> = unbilled(life, life.starts_on.max(ours), floor - Days::new(1), 1, &closed)
            .into_iter()
            .filter(|m| m.addon_id.is_some_and(|id| !here.contains(&For::Extra(id))) && !paid_there(life, m, billed, ours))
            .filter(|m| m.lines.iter().any(|l| l.amount_minor + l.company_minor != 0))
            .map(|m| missed(life, &m, known))
            .collect();
        if let Some(o) = out.iter_mut().find(|o| mine(o)) {
            o.missed.extend(over);
        }
    }
    let from = if since == Since::Never { floor } else { ours };
    for l in once(life, from, last) {
        let Item::Once { change_id, .. } = l.item else { continue };
        if l.club_id == club && l.amount_minor != 0 && !done.contains(&once_key(change_id)) {
            let begun = |o: &&Owed| o.membership_id == k.membership_id && o.what == For::Plan;
            out.push(Owed {
                lines: vec![l.clone()],
                tax_category: life.charges.iter().find(|c| c.change_id == change_id).and_then(|c| c.tax_category.clone()),
                fee: Some(fee_of(life, change_id, l.from)),
                with: out.iter().find(begun).filter(|_| change_id == k.membership_id).map(|o| o.id),
                ..blank(k, names, For::Once(change_id), Cadence::Once, l.from, l.to)
            });
        }
    }
}

fn fee_of(life: &Life, change: Uuid, on: NaiveDate) -> Single {
    match life.charges.iter().find(|c| c.change_id == change).map(|c| c.what.as_str()) {
        Some("joining") => Single::Joining,
        Some("freeze") => Single::Freeze(life.freeze_on(on).map_or(1, |f| months_frozen(f.from, f.to))),
        _ => Single::Leaving(left_of(life)),
    }
}

/// What the days after the last one until the end of the commitment would have cost.
fn left_of(life: &Life) -> i64 {
    let (Some(last), Some(end)) = (life.ends_on, life.commitment()) else { return 0 };
    let Some(next) = last.succ_opt().filter(|n| *n <= end) else { return 0 };
    let stays = Life { ends_on: None, ..life.clone() };
    due(&stays, next, end, 1).iter().map(|l| l.amount_minor).sum()
}

/// Days of months whose run is over, and that nobody has decided about.
#[derive(FromRow)]
pub(super) struct Kept {
    pub id: Uuid,
    pub club_id: Uuid,
    pub membership_id: Uuid,
    addon_id: Option<Uuid>,
    /// They stand on a bill from before the club went back to its old system, and were given back since.
    pub billed_before: bool,
    /// An extra that the membership lost when the club went back.
    #[sqlx(json(nullable))]
    extra: Option<Addon>,
    first_day: NaiveDate,
    last_day: NaiveDate,
}

/// A row that nobody has decided about. Counting asks only about the few that have such days, where NOT EXISTS reads every billed day.
macro_rules! waits_for_a_person {
    () => {
        "settled_at IS NULL AND (given_back IS NULL OR (SELECT count(*) FROM billing.days_to_settle d WHERE d.id = given_back) = 0)"
    };
}

/// The first day that waits for a person, for each membership of a club. Only days from `first` to `last` count.
pub(super) async fn kept_from(db: &mut PgConnection, club: Uuid, (first, last): (NaiveDate, NaiveDate)) -> Result<Vec<(Uuid, NaiveDate)>> {
    let sql = concat!(
        "SELECT membership_id, min(first_day) FROM billing.missed_days WHERE club_id = $1 AND first_day <= $3 AND last_day >= $2 AND ",
        waits_for_a_person!(),
        " GROUP BY 1"
    );
    Ok(sqlx::query_as(sql).bind(club).bind(first).bind(last).fetch_all(db).await?)
}

/// What is still owed for each of these, by what is known now. Nothing is, for days somebody billed since, or that cost nothing.
pub(super) async fn kept(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<&[Uuid]>) -> Result<Vec<(Kept, Vec<Owed>)>> {
    let rows: Vec<Kept> = sqlx::query_as(concat!(
        "SELECT id, club_id, membership_id, addon_id, given_back IS NOT NULL AS billed_before, extra, first_day, last_day FROM billing.missed_days
         WHERE ",
        waits_for_a_person!(),
        " AND ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid[] IS NULL OR membership_id = ANY($2)) ORDER BY membership_id, first_day, id"
    ))
    .bind(clubs)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    let mut ids: Vec<Uuid> = rows.iter().map(|r| r.membership_id).collect();
    ids.dedup();
    let (mut all, mut billed, mut people): (HashMap<Uuid, Known>, HashMap<Uuid, Vec<Billed>>, HashMap<Uuid, String>) = Default::default();
    for some in ids.chunks(500) {
        let found = known(db, some).await?;
        people.extend(names(db, &found).await?);
        let days: Vec<(Uuid, Option<Uuid>, NaiveDate, NaiveDate)> =
            sqlx::query_as("SELECT membership_id, addon_id, first_day, last_day FROM billing.billed_days WHERE membership_id = ANY($1)")
                .bind(some)
                .fetch_all(&mut *db)
                .await?;
        for (id, addon_id, from, to) in days {
            billed.entry(id).or_default().push(Billed { addon_id, from, to });
        }
        all.extend(found.into_iter().map(|k| (k.membership_id, k)));
    }
    let mut out = Vec::new();
    for r in &rows {
        if let (Some(x), Some(k)) = (&r.extra, all.get_mut(&r.membership_id))
            && k.life.addons.iter().all(|a| a.id != x.id)
        {
            k.life.addons.push(x.clone());
        }
    }
    for r in rows {
        let Some(k) = all.get(&r.membership_id) else { continue };
        if r.billed_before {
            let what = r.addon_id.map_or(For::Plan, For::Extra);
            let ours = |l: &Line| if let Item::Addon { id, .. } = &l.item { r.addon_id == Some(*id) } else { r.addon_id.is_none() };
            let lines = due(&k.life, r.first_day, r.last_day, 1).into_iter().filter(ours).collect();
            let o = Owed { lines, ..blank(k, &people, what, k.life.term_on(r.first_day).cadence, r.first_day, r.last_day) };
            if o.amount() != 0 {
                out.push((r, vec![o]));
            }
            continue;
        }
        let mut closed = billed.get(&r.membership_id).cloned().unwrap_or_default();
        closed.extend(r.first_day.pred_opt().map(|to| Billed { addon_id: r.addon_id, from: NaiveDate::MIN, to }));
        let what = r.addon_id.map_or(For::Plan, For::Extra);
        // One that is paid once is owed on its first day, however long it runs. The days after a row are never its own: they have a
        // row for themselves, or nobody has asked about them yet.
        let mut found = unbilled(&k.life, r.first_day, r.last_day, 1, &closed);
        found.retain(|p| p.cadence == Cadence::Once);
        closed.extend(r.last_day.succ_opt().map(|from| Billed { addon_id: r.addon_id, from, to: NaiveDate::MAX }));
        found.extend(unbilled(&k.life, r.first_day, r.last_day, 1, &closed).into_iter().filter(|p| p.cadence != Cadence::Once));
        let found = found.into_iter().filter(|p| p.addon_id == r.addon_id);
        let owed = found.map(|p| {
            let to = if p.cadence == Cadence::Once { p.from } else { p.to };
            Owed { lines: p.lines, ..blank(k, &people, what, p.cadence, p.from, to) }
        });
        let owed: Vec<Owed> = owed.filter(|o| o.amount() != 0).collect();
        if !owed.is_empty() {
            out.push((r, owed));
        }
    }
    Ok(out)
}

/// Says that Harbor bills a membership for these days. The database refuses a day it has already.
/// The invoice lines for them have to follow in the same transaction. Something owed once has no days:
/// its invoice line is the record, and the database refuses a second one for the same change.
pub async fn billed(tx: &mut PgConnection, o: &Owed, club: &Club, rates: &Rates) -> Result<()> {
    if !record(tx, o, club, rates).await? {
        return Ok(());
    }
    older(tx, o).await?;
    // While another club still has to bill the days before these, the membership is not billed up to here.
    if o.what == For::Plan && !o.waits {
        let last: Option<NaiveDate> = sqlx::query_scalar("SELECT max(last_day) FROM billing.billed_days WHERE membership_id = $1 AND addon_id IS NULL")
            .bind(o.membership_id)
            .fetch_one(&mut *tx)
            .await?;
        through(tx, o.membership_id, last.unwrap_or(o.to)).await?;
    }
    Ok(())
}

/// Writes down the days of a bill, with all it takes to correct them later. False for something owed once, which has none.
pub(super) async fn record(tx: &mut PgConnection, o: &Owed, club: &Club, rates: &Rates) -> Result<bool> {
    let addon_id = match o.what {
        For::Plan => None,
        For::Extra(id) => Some(id),
        For::Once(_) => return Ok(false),
    };
    sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, addon_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of)
         VALUES ($1, $2, $3, $4, $5, 'harbor', $6, $7, $8, $9, $10)",
    )
    .bind(o.id)
    .bind(o.membership_id)
    .bind(addon_id)
    .bind(o.from)
    .bind(o.to)
    .bind(o.amount())
    .bind(club.id)
    .bind(serde_json::to_value(rates)?)
    .bind(club.settings.prices_include_tax)
    .bind(serde_json::to_value(made_of(o))?)
    .execute(&mut *tx)
    .await?;
    Ok(true)
}

/// Keeps the days before these that nobody was billed for. No later bill looks behind the ones that are settled now.
pub(super) async fn older(tx: &mut PgConnection, o: &Owed) -> Result<()> {
    for m in &o.missed {
        miss(tx, o.membership_id, m).await?;
    }
    Ok(())
}

/// Keeps what is owed here until a person decides, because no run finds it any more.
pub(super) async fn keep(tx: &mut PgConnection, o: &Owed, club: Uuid) -> Result<()> {
    let addon_id = match o.what {
        For::Plan => None,
        For::Extra(id) => Some(id),
        // The next run bills it, however long ago that was.
        For::Once(_) => return Ok(()),
    };
    miss(tx, o.membership_id, &Missed { addon_id, club_id: club, from: o.from, to: o.to, known: true }).await.map(drop)
}

/// Whether a change can leave days open that no list has yet: more days cost something than before, or it is known now where they end.
pub(crate) fn may_open(before: &Life, after: &Life, today: NaiveDate) -> bool {
    if last_there(after) != last_there(before) && last_there(after).is_some() {
        return true;
    }
    // No run is ever further ahead, also when the change is written down as of an earlier day.
    let until = today + Months::new(12);
    let costs = |life: &Life| {
        let mut days: HashMap<(Option<Uuid>, Uuid), Vec<(NaiveDate, NaiveDate)>> = HashMap::new();
        for p in harbor_core::membership::owed(life, life.starts_on, until, 1) {
            for l in p.lines.iter().filter(|l| l.amount_minor + l.company_minor != 0) {
                days.entry((p.addon_id, l.club_id)).or_default().push((l.from, l.to));
            }
        }
        for all in days.values_mut() {
            all.sort_unstable();
            all.dedup_by(|next, last| {
                let on = last.1.succ_opt().is_none_or(|day| next.0 <= day);
                if on {
                    last.1 = last.1.max(next.1);
                }
                on
            });
        }
        days
    };
    let was = costs(before);
    costs(after).iter().any(|(what, now)| now.iter().any(|n| !was.get(what).is_some_and(|all| all.iter().any(|w| w.0 <= n.0 && n.1 <= w.1))))
}

/// The last day at a club for good, once it is known.
fn last_there(life: &Life) -> Option<(usize, Option<NaiveDate>)> {
    let clubs = life.terms.windows(2).filter(|t| t[0].club_id != t[1].club_id).count();
    (clubs > 0 || life.ends_on.is_some()).then_some((clubs, life.ends_on))
}

/// Keeps the days that are open in a month whose run is over, so that they are listed at once. Asked after a membership was changed and
/// after a person decided about some of its days. When a run still bills them, nothing is left of what is kept here.
pub(crate) async fn opened(tx: &mut PgConnection, k: &Known) -> Result<()> {
    keep_open(tx, std::slice::from_ref(k), None).await
}

/// Harbor stops billing these people, or everybody who is not here on their own, so no run comes for the first days of what was sold
/// lately. Asked before the other system is in charge again.
pub(crate) async fn given_back(tx: &mut PgConnection, club: Uuid, people: Option<&[Uuid]>) -> Result<()> {
    // Who goes back, by a payer `a` of the membership.
    const GOES: &str = "CASE WHEN $2::uuid[] IS NOT NULL THEN a.person_id = ANY($2)
         ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = $1 AND h.ended_at IS NULL) END";
    let sold = format!(
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
           CROSS JOIN (SELECT max(period_start) - interval '2 months' AS since FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND started_at IS NOT NULL AND state <> 'dropped') r
         WHERE m.club_id = $1 AND (m.starts_on >= r.since OR EXISTS (SELECT 1 FROM memberships.membership_addon x WHERE x.membership_id = m.id AND x.starts_on >= r.since)) AND {GOES}
         ORDER BY m.id"
    );
    let ids: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(sold)).bind(club).bind(people).fetch_all(&mut *tx).await?;
    let today = crate::db::today(&mut *tx, Some(club)).await?;
    for some in ids.chunks(500) {
        let all = known(tx, some).await?;
        keep_open(tx, &all, Some(today)).await?;
    }
    // Days that were given back and are owed again stand on a bill already, so only a correction would ask for them, and none comes.
    let corrected = format!(
        "SELECT DISTINCT m.id FROM billing.days_to_settle d JOIN memberships.membership m ON m.id = d.membership_id JOIN billing.account a ON a.id = m.account_id
         WHERE d.club_id = $1 AND m.club_id = $1 AND EXISTS (SELECT 1 FROM billing.correction WHERE billed_days_id = d.id) AND {GOES} ORDER BY m.id"
    );
    let corrected: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(corrected)).bind(club).bind(people).fetch_all(&mut *tx).await?;
    for some in corrected.chunks(500) {
        let all = known(tx, some).await?;
        for (d, open) in corrections::owed_again(tx, &all).await? {
            for (from, to) in open {
                list_given_back(tx, d.id, from, to).await?;
            }
        }
    }
    // The membership loses the extras it got in Harbor.
    let extras = format!(
        "UPDATE billing.missed_days d SET extra = jsonb_build_object('id', x.id, 'name', x.name, 'from', x.starts_on, 'to', x.ends_on, 'amount_minor', x.amount_minor, 'cadence', x.cadence, 'while_frozen', x.while_frozen)
         FROM memberships.membership_addon x JOIN memberships.membership m ON m.id = x.membership_id JOIN billing.account a ON a.id = m.account_id
         WHERE x.id = d.addon_id AND d.settled_at IS NULL AND d.club_id = $1 AND m.club_id = $1 AND {GOES}"
    );
    sqlx::query(crate::db::fixed(extras)).bind(club).bind(people).execute(&mut *tx).await?;
    Ok(())
}

/// Lists a part of billed days that was given back and is owed again. A day that waits for a person already is not listed twice, and
/// what a person let go stays so.
async fn list_given_back(tx: &mut PgConnection, days: Uuid, from: NaiveDate, to: NaiveDate) -> Result<()> {
    let waiting: Vec<(Uuid, NaiveDate, NaiveDate)> = sqlx::query_as(
        "SELECT m.id, m.first_day, m.last_day FROM billing.missed_days m JOIN billing.billed_days d ON d.membership_id = m.membership_id
           AND coalesce(d.addon_id, d.membership_id) = coalesce(m.addon_id, m.membership_id)
         WHERE d.id = $1 AND m.settled_at IS NULL AND m.change_id IS NULL AND m.given_back IS NULL AND m.first_day <= $3 AND m.last_day >= $2 ORDER BY m.first_day FOR UPDATE OF m",
    )
    .bind(days)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *tx)
    .await?;
    for (row, first, last) in waiting {
        sqlx::query("UPDATE billing.missed_days SET first_day = greatest(first_day, $2), last_day = least(last_day, $3), given_back = $4 WHERE id = $1")
            .bind(row)
            .bind(from)
            .bind(to)
            .bind(days)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO billing.missed_days (id, membership_id, addon_id, club_id, first_day, last_day, found_at)
             SELECT gen_random_uuid(), m.membership_id, m.addon_id, m.club_id, lower(x), upper(x) - 1, m.found_at FROM billing.missed_days m
               CROSS JOIN LATERAL unnest(datemultirange(daterange($2, $3, '[]')) - datemultirange(daterange(m.first_day, m.last_day, '[]'))) x WHERE m.id = $1",
        )
        .bind(row)
        .bind(first)
        .bind(last)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO billing.missed_days (id, membership_id, addon_id, club_id, first_day, last_day, given_back)
         SELECT gen_random_uuid(), d.membership_id, d.addon_id, d.club_id, lower(x), upper(x) - 1, d.id FROM billing.billed_days d
           CROSS JOIN LATERAL unnest(datemultirange(daterange($2, $3, '[]')) - coalesce((SELECT range_agg(daterange(m.first_day, m.last_day, '[]'))
             FROM billing.missed_days m WHERE m.membership_id = d.membership_id AND m.addon_id IS NOT DISTINCT FROM d.addon_id AND m.change_id IS NULL
               AND (m.given_back IS NOT NULL OR m.how IS DISTINCT FROM 'billed')), '{}')) x
         WHERE d.id = $1",
    )
    .bind(days)
    .bind(from)
    .bind(to)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// With a last day of Harbor's, only the days up to it are kept, and no later run is counted on.
async fn keep_open(tx: &mut PgConnection, all: &[Known], harbors_last: Option<NaiveDate>) -> Result<()> {
    let ids: Vec<Uuid> = all.iter().map(|k| k.membership_id).collect();
    let clubs: HashSet<Uuid> = all.iter().flat_map(|k| k.life.terms.iter().map(|t| t.club_id)).collect();
    let runs: Vec<(Uuid, Uuid, NaiveDate, bool)> = sqlx::query_as(
        "SELECT id, club_id, period_start, state IN ('running', 'paused') FROM billing.run WHERE club_id = ANY($1) AND kind = 'bill' AND started_at IS NOT NULL AND state <> 'dropped'",
    )
    .bind(clubs.into_iter().collect::<Vec<_>>())
    .fetch_all(&mut *tx)
    .await?;
    if runs.is_empty() {
        return Ok(());
    }
    // A run that has not come to a payer yet still looks at what changed.
    let still: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT i.run_id, m FROM billing.run_item i CROSS JOIN unnest(i.memberships) m WHERE i.run_id = ANY($1) AND i.state = 'new' AND i.memberships && $2 AND m = ANY($2)",
    )
    .bind(runs.iter().filter(|r| r.3).map(|r| r.0).collect::<Vec<_>>())
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let still: HashSet<(Uuid, Uuid)> = still.into_iter().collect();
    let (mut billed, _) = behind(tx, all, Since::LastBilled).await?;
    let from_day = harbor_from(tx, &ids).await?;
    for k in all {
        let life = &k.life;
        let runs: Vec<(Uuid, NaiveDate)> = runs.iter().filter(|r| !still.contains(&(r.0, k.membership_id))).map(|r| (r.1, r.2)).collect();
        let Some(last) = runs.iter().filter(|r| life.terms.iter().any(|t| t.club_id == r.0)).map(|r| month_of(r.1).1).max() else { continue };
        let billed = billed.remove(&k.membership_id).unwrap_or_default();
        let from_day = from_day.get(&k.membership_id).copied();
        let ours = from_day.unwrap_or(NaiveDate::MIN);
        let known = from_day.is_some() || billed.iter().any(|b| b.addon_id.is_none());
        let until = harbors_last.map_or(last, |day| day.min(last));
        let mut open = Vec::new();
        for p in unbilled(life, life.starts_on.max(ours), until, 1, &closed(life, &billed, ours)) {
            let (club, month) = (life.term_on(p.from).club_id, month_of(p.from).0);
            let over = runs.iter().any(|r| r.0 == club && reaches(r.1, month));
            if over && p.lines.iter().any(|l| l.amount_minor + l.company_minor != 0) && !paid_there(life, &p, &billed, ours) {
                open.push((club, month, p));
            }
        }
        if open.is_empty() {
            continue;
        }
        let left_out = super::tries::held(tx, None, Some(k.membership_id)).await?;
        let rows: Vec<(NaiveDate, NaiveDate, bool)> = sqlx::query_as(
            "SELECT first_day, last_day, settled_at IS NOT NULL FROM billing.missed_days WHERE membership_id = $1 AND change_id IS NULL AND (settled_at IS NOT NULL OR given_back IS NULL)",
        )
        .bind(k.membership_id)
        .fetch_all(&mut *tx)
        .await?;
        for (club, month, p) in open {
            let last = month_of(month).1;
            let here = || rows.iter().filter(|r| r.0 <= last && r.1 >= month);
            let some_wait = here().any(|r| !r.2);
            // These are on the list with the run that left them out. A run for the month after looks at them too, but only until a newer one
            // leaves the member out as well. Once some days of a month are kept, all that are open are, so the list never has one twice.
            if !some_wait && left_out.iter().any(|h| h.club_id == club && h.month == month) {
                continue;
            }
            // The first days of something new were never in a run. As long as the member stays at the club, the next run bills them, and a
            // later one that does not reach back that far keeps them. For a member who leaves no such run may come.
            let stays = harbors_last.is_none() && life.ends_on.is_none() && life.terms.last().is_some_and(|t| t.club_id == club);
            let newest = runs.iter().filter(|r| r.0 == club).map(|r| r.1).max();
            if stays && p.from == begins(life, p.addon_id) && newest == Some(month) && here().next().is_none() {
                continue;
            }
            let mut days = missed(life, &p, known);
            days.to = harbors_last.map_or(days.to, |day| days.to.min(day));
            miss(tx, k.membership_id, &days).await?;
        }
    }
    Ok(())
}

/// The same after an import wrote many memberships at once. Only those Harbor has billed can have days it knows to be open.
pub(crate) async fn opened_by_import(tx: &mut PgConnection, memberships: &[Uuid]) -> Result<()> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT membership_id FROM billing.billed_days WHERE membership_id = ANY($1) AND billed_by = 'harbor'")
        .bind(memberships)
        .fetch_all(&mut *tx)
        .await?;
    for some in ids.chunks(500) {
        let all = known(tx, some).await?;
        keep_open(tx, &all, None).await?;
    }
    Ok(())
}

/// Keeps days that nobody was billed for until a person decides. Days that are kept already stay as they are, and only the others
/// are added. Says how many rows are new.
async fn miss(tx: &mut PgConnection, membership: Uuid, m: &Missed) -> Result<u64> {
    // Whether the days of a membership that was brought over were billed before is only known when something says so.
    let done = sqlx::query(concat!(
        "INSERT INTO billing.missed_days (id, membership_id, addon_id, club_id, first_day, last_day)
         SELECT gen_random_uuid(), $1, $2, $3, lower(x), upper(x) - 1 FROM unnest(datemultirange(daterange($4, $5, '[]')) - coalesce(
           (SELECT range_agg(daterange(first_day, last_day, '[]')) FROM billing.missed_days WHERE membership_id = $1 AND addon_id IS NOT DISTINCT FROM $2 AND change_id IS NULL), '{}')) x
         WHERE $6 OR NOT EXISTS (SELECT 1 FROM memberships.membership m WHERE m.id = $1 AND ",
        brought_with_a_price!(),
        ") ON CONFLICT DO NOTHING"
    ))
    .bind(membership)
    .bind(m.addon_id)
    .bind(m.club_id)
    .bind(m.from)
    .bind(m.to)
    .bind(m.known)
    .execute(tx)
    .await?;
    Ok(done.rows_affected())
}

/// Days another system billed before the club came to Harbor.
pub struct Before<'a> {
    pub membership_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// A name for that system. `harbor` is taken.
    pub billed_by: &'a str,
    pub reference: Option<&'a str>,
    pub amount_minor: Option<i64>,
}

/// Records days that were billed before, so that Harbor never bills them. False when exactly
/// this was recorded already. Days that meet any billed ones are refused.
pub async fn billed_before(tx: &mut PgConnection, b: Before<'_>) -> Result<bool> {
    if b.billed_by.trim().is_empty() || b.billed_by == "harbor" {
        return Err(Error::invalid("billed_by", "Name the system that billed these days."));
    }
    if b.to < b.from {
        return Err(Error::invalid("to", "The last day comes before the first."));
    }
    // Held, so that a run which is about to bill this membership waits or has finished.
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(b.membership_id).fetch_optional(&mut *tx).await?;
    if found.is_none() {
        return Err(Error::not_found("membership"));
    }
    #[derive(FromRow)]
    struct Met {
        first_day: NaiveDate,
        last_day: NaiveDate,
        billed_by: String,
        reference: Option<String>,
        amount_minor: Option<i64>,
    }
    let met: Option<Met> = sqlx::query_as(
        "SELECT first_day, last_day, billed_by, reference, amount_minor FROM billing.billed_days WHERE membership_id = $1 AND addon_id IS NULL AND first_day <= $3 AND last_day >= $2 ORDER BY first_day LIMIT 1",
    )
    .bind(b.membership_id)
    .bind(b.from)
    .bind(b.to)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(m) = met {
        if (m.first_day, m.last_day, m.billed_by.as_str(), m.reference.as_deref(), m.amount_minor) == (b.from, b.to, b.billed_by, b.reference, b.amount_minor) {
            return Ok(false);
        }
        return Err(Error::conflict(format!("This membership is billed from {} to {} already, by {}.", m.first_day, m.last_day, m.billed_by)));
    }
    sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, reference, amount_minor) VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(b.membership_id)
    .bind(b.from)
    .bind(b.to)
    .bind(b.billed_by)
    .bind(b.reference)
    .bind(b.amount_minor)
    .execute(&mut *tx)
    .await?;
    through(tx, b.membership_id, b.to).await?;
    Ok(true)
}

async fn through(tx: &mut PgConnection, membership: Uuid, day: NaiveDate) -> Result<()> {
    sqlx::query("UPDATE memberships.membership SET billed_through = $2, version = version + 1, updated_at = now() WHERE id = $1 AND (billed_through IS NULL OR billed_through < $2)")
        .bind(membership)
        .bind(day)
        .execute(tx)
        .await?;
    Ok(())
}

/// Keeps what memberships owe for months that no run bills any more, when they ended before `floor`, the first day the next run
/// looks at. The bill after it does the same for one that goes on. These have no such bill.
pub(super) async fn passed_by(db: &mut PgConnection, club: Uuid, months: &[NaiveDate], floor: NaiveDate) -> Result<()> {
    let (Some(first), Some(last)) = (months.iter().min(), months.iter().max()) else { return Ok(()) };
    let sql = format!(
        "SELECT m.id FROM memberships.membership m WHERE {AT_CLUB} AND m.ends_on < $2 AND m.ends_on >= $3 AND m.starts_on <= $4
           AND (m.billed_through IS NULL OR m.billed_through < m.ends_on OR EXISTS (SELECT 1 FROM memberships.membership_addon a WHERE a.membership_id = m.id)) ORDER BY m.id"
    );
    let ids: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(sql)).bind(club).bind(floor).bind(*first).bind(month_of(*last).1).fetch_all(&mut *db).await?;
    for some in ids.chunks(500) {
        let all = known(db, some).await?;
        let (mut billed, done) = behind(db, &all, Since::LastBilled).await?;
        let from_day = harbor_from(db, some).await?;
        for k in &all {
            let id = k.membership_id;
            let harbor_from = from_day.get(&id).copied();
            let closed = billed.remove(&id).unwrap_or_default();
            let known = harbor_from.is_some() || closed.iter().any(|b| b.addon_id.is_none());
            let mut out = Vec::new();
            for month in months {
                of(k, club, month_of(*month), Since::LastBilled, &closed, harbor_from, &done, &HashMap::new(), &mut out);
            }
            for o in out.into_iter().filter(|o| o.amount() != 0) {
                let addon_id = match o.what {
                    For::Plan => None,
                    For::Extra(id) => Some(id),
                    // The next run bills it, however long ago that was.
                    For::Once(_) => continue,
                };
                let to = if o.cadence == Cadence::Once { o.from } else { o.to };
                miss(db, id, &Missed { addon_id, club_id: club, from: o.from, to, known }).await?;
            }
        }
    }
    Ok(())
}

/// Days of one membership that cost something, in a month no run looks at any more, and that nothing else speaks of.
pub(super) struct Overlooked {
    pub membership_id: Uuid,
    pub account_id: Uuid,
    /// Whether Harbor has billed it before.
    pub billed: bool,
    days: Missed,
}

/// Which memberships are asked about.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Whose<'a> {
    /// Those of these where it is known from which day on Harbor has to bill.
    Known(&'a [Uuid]),
    /// Those another system had, when neither a file nor the club says until when it billed. Up to the last day of this month.
    NotKnown(NaiveDate),
}

impl Overlooked {
    pub fn last_day(&self) -> NaiveDate {
        self.days.to
    }
    pub fn month(&self) -> NaiveDate {
        month_of(self.days.from).0
    }
    /// Lists the days until a person decides. Says how many rows are new.
    pub async fn keep(&self, tx: &mut PgConnection) -> Result<u64> {
        miss(tx, self.membership_id, &self.days).await
    }
}

#[derive(FromRow)]
struct Asked {
    id: Uuid,
    /// The first day Harbor billed.
    first: Option<NaiveDate>,
    /// The last day another system billed, as far as it is known.
    there_until: Option<NaiveDate>,
    /// Whether it came from another system with a price.
    brought: bool,
}

/// Memberships of a club, by their ids, with a day up to `last` that is neither on record as billed nor decided. Nearly every one has all
/// its days there, and only the others are worked out.
async fn asked(db: &mut PgConnection, club: Uuid, last: NaiveDate, only: Option<&[Uuid]>, after: Option<Uuid>) -> Result<Vec<Asked>> {
    let sql = format!(
        "SELECT m.id, b.first, b.there_until, {BROUGHT} AS brought FROM memberships.membership m
           CROSS JOIN LATERAL (SELECT min(first_day) AS first, CASE WHEN count(*) = 0 THEN m.billed_through ELSE max(there_until) END AS there_until
             FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL AND billed_by = 'harbor') b
           CROSS JOIN LATERAL (SELECT m.starts_on AS from_day, greatest(m.starts_on, b.there_until + 1) AS plan_from, least(m.ends_on, $2) AS to_day) x
         WHERE {AT_CLUB} AND ($3::uuid[] IS NULL OR m.id = ANY($3)) AND ($4::uuid IS NULL OR m.id > $4) AND x.from_day <= x.to_day AND NOT (m.state = 'ended' AND m.ends_on IS NULL)
           AND (EXISTS (SELECT 1 FROM memberships.membership_addon a
                 CROSS JOIN LATERAL (SELECT greatest(a.starts_on, x.from_day) AS from_day, least(a.ends_on, x.to_day, CASE WHEN a.cadence = 'once' THEN a.starts_on END) AS to_day) y
               WHERE a.membership_id = m.id AND y.from_day <= y.to_day
                 AND NOT coalesce((SELECT range_agg(daterange(d.first_day, d.last_day, '[]')) FROM (SELECT first_day, last_day FROM billing.billed_days WHERE membership_id = m.id AND addon_id = a.id
                      UNION ALL SELECT first_day, last_day FROM billing.missed_days WHERE membership_id = m.id AND addon_id = a.id) d), '{{}}') @> daterange(y.from_day, y.to_day, '[]'))
             OR x.plan_from <= x.to_day
               AND NOT coalesce((SELECT range_agg(daterange(d.first_day, d.last_day, '[]')) FROM (SELECT first_day, last_day FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL
                  UNION ALL SELECT first_day, last_day FROM billing.missed_days WHERE membership_id = m.id AND addon_id IS NULL AND change_id IS NULL) d), '{{}}') @> daterange(x.plan_from, x.to_day, '[]'))
         ORDER BY m.id"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(club).bind(last).bind(only).bind(after).fetch_all(db).await?)
}

/// Which memberships of a club have days to look at in the months before the one of its newest run. `after` is the last one that was
/// looked at already.
pub(super) async fn with_a_hole(db: &mut PgConnection, club: Uuid, after: Option<Uuid>) -> Result<Vec<Uuid>> {
    let Some(newest) = newest_done(db, club).await? else { return Ok(Vec::new()) };
    Ok(asked(db, club, newest - Days::new(1), None, after).await?.into_iter().map(|a| a.id).collect())
}

/// The month of the newest run that is done.
pub(super) async fn newest_done(db: &mut PgConnection, club: Uuid) -> Result<Option<NaiveDate>> {
    let sql = "SELECT max(period_start) FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done'";
    Ok(sqlx::query_scalar(sql).bind(club).fetch_one(db).await?)
}

/// Every day of a club's memberships in a month before its newest run that costs something, while it is on no bill, waits for nobody and
/// was not decided. `listed` are the days that wait with the run that left them out. This asks for the days themselves and not for the
/// last billed one, so a hole before the first bill or between two bills is found too. It begins on the first day of the membership,
/// after the last day another system billed or on the day Harbor began to charge, whichever is the latest. An extra was sold by Harbor,
/// so what another system billed says nothing about it.
pub(super) async fn overlooked(db: &mut PgConnection, club: Uuid, whose: Whose<'_>, listed: &HashMap<Uuid, Vec<Billed>>) -> Result<Vec<Overlooked>> {
    let last = match whose {
        Whose::NotKnown(month) => Some(month_of(month).1),
        // The next run still looks at the month of the newest one.
        Whose::Known(_) => newest_done(db, club).await?.map(|n| n - Days::new(1)),
    };
    let Some(last) = last else { return Ok(Vec::new()) };
    let only: Vec<Uuid> = match whose {
        Whose::Known(only) => only.to_vec(),
        // Hardly anybody is one of them, and a page asks, so nobody else is looked at.
        Whose::NotKnown(_) => {
            let harbors = "SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.billed_by = 'harbor'";
            // Nearly everybody has a last billed day, so that is asked first and the rest only about the others.
            let sql = format!(
                "WITH m AS MATERIALIZED (SELECT m.id, m.billed_through FROM memberships.membership m WHERE m.id IN (SELECT id FROM memberships.membership WHERE club_id = $1
                     UNION SELECT membership_id FROM memberships.membership_change WHERE kind = 'transfer_club' AND state <> 'undone' AND $1::text IN (details ->> 'club_id', details ->> 'from_club'))
                   AND NOT EXISTS ({harbors} AND d.there_until IS NOT NULL))
                 SELECT m.id FROM m WHERE {BROUGHT} AND (m.billed_through IS NULL OR EXISTS ({harbors}))"
            );
            sqlx::query_scalar(crate::db::fixed(sql)).bind(club).fetch_all(&mut *db).await?
        }
    };
    if only.is_empty() {
        return Ok(Vec::new());
    }
    let rows = asked(db, club, last, Some(&only), None).await?;
    let mut out = Vec::new();
    for some in rows.chunks(500) {
        let asked: HashMap<Uuid, &Asked> = some.iter().map(|a| (a.id, a)).collect();
        let some: Vec<Uuid> = some.iter().map(|a| a.id).collect();
        let all = known(db, &some).await?;
        let from_day = harbor_from(db, &some).await?;
        let mut done: HashMap<Uuid, Vec<Billed>> = HashMap::new();
        let rows: Vec<(Uuid, Option<Uuid>, NaiveDate, NaiveDate)> = sqlx::query_as(
            "SELECT membership_id, addon_id, first_day, last_day FROM billing.billed_days WHERE membership_id = ANY($1)
             UNION ALL SELECT membership_id, addon_id, first_day, last_day FROM billing.missed_days WHERE membership_id = ANY($1) AND change_id IS NULL",
        )
        .bind(&some)
        .fetch_all(&mut *db)
        .await?;
        for (id, addon_id, from, to) in rows {
            done.entry(id).or_default().push(Billed { addon_id, from, to });
        }
        let accounts: Vec<Uuid> = all.iter().flat_map(|k| k.life.terms.iter().map(|t| t.account_id)).collect();
        // A run says nothing of those whom Harbor does not charge now, and the list leaves them out as well.
        let charged: HashSet<Uuid> = sqlx::query_scalar(
            "SELECT id FROM billing.account WHERE id = ANY($1) AND platform.may_charge(club_id, person_id) AND NOT platform.credit_waits(club_id, person_id, company_id)",
        )
        .bind(accounts)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
        for k in &all {
            let life = &k.life;
            let harbor_from = from_day.get(&k.membership_id).copied();
            let ours = harbor_from.unwrap_or(NaiveDate::MIN);
            let Some(a) = asked.get(&k.membership_id) else { continue };
            let known = !a.brought || a.there_until.is_some() || a.first.is_none() && harbor_from.is_some();
            if known && matches!(whose, Whose::NotKnown(_)) {
                continue;
            }
            let mut done = done.remove(&k.membership_id).unwrap_or_default();
            done.extend(listed.get(&k.membership_id).into_iter().flatten().cloned());
            done.extend(a.there_until.map(|to| Billed { addon_id: None, from: NaiveDate::MIN, to }));
            let mut closed = closed(life, &done, ours);
            if !known {
                // What Harbor billed first is Harbor's, and so is all that comes after it. Nobody knows about the days before.
                let (from, to) = match (whose, a.first) {
                    (Whose::NotKnown(_), first) => (first, NaiveDate::MAX),
                    (_, first) => (Some(NaiveDate::MIN), first.and_then(|f| f.pred_opt()).unwrap_or(NaiveDate::MAX)),
                };
                closed.extend(from.map(|from| Billed { addon_id: None, from, to }));
            }
            for p in unbilled(life, life.starts_on.max(ours), last, 1, &closed) {
                let term = life.term_on(p.from);
                if term.club_id == club
                    && (matches!(whose, Whose::Known(_)) || p.addon_id.is_none())
                    && charged.contains(&term.account_id)
                    && p.lines.iter().any(|l| l.amount_minor + l.company_minor != 0)
                    && !paid_there(life, &p, &done, ours)
                {
                    let days = missed(life, &p, true);
                    out.push(Overlooked { membership_id: k.membership_id, account_id: term.account_id, billed: a.first.is_some(), days });
                }
            }
        }
    }
    Ok(out)
}
