//! What a membership owes for a month. The preview, the run and the comparison all
//! ask here, so they can never disagree.
//!
//! What days cost is worked out by [`harbor_core::membership`], which also tells people at the desk.
//! This adds what was billed already.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Days, Months, NaiveDate};
use harbor_core::membership::{Billed, Cadence, Item, Life, Line, due, once, unbilled};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::corrections::{Again, made_of};
use super::settings::{Club, Rates};
use crate::error::{Error, Result};
use crate::memberships::{Known, known};

/// What something is owed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// Days of the membership itself.
    Plan,
    /// Days of an extra.
    Extra(Uuid),
    /// Something owed once, such as the price of leaving early, by the change that led to it.
    Once(Uuid),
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
    pub lines: Vec<Line>,
    /// The name of each plan it was ever on.
    pub(super) plans: Vec<(Uuid, String)>,
    /// It was not billed for longer than this looks back, so older months are left out.
    pub gap: bool,
    /// Another club has not billed its days before these yet.
    waits: bool,
    /// For what leaving early costs, what was left of the commitment.
    pub(super) left: Option<i64>,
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
           AND (m.ends_on IS NULL OR m.ends_on >= {first} OR EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = m.id AND c.state <> 'undone' AND c.details ->> 'what' = 'buy_out'
             AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || c.id)))",
        at = AT_CLUB.replace("$1", club)
    )
}

/// The first day of the month before. A bill looks one month back at most, and somebody has to look at anything older.
fn floor_of(first: NaiveDate) -> NaiveDate {
    first - Months::new(1)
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
        let (billed, done) = if since == Since::Never { Default::default() } else { behind(db, &all).await? };
        let from_day = if since == Since::LastBilled { harbor_from(db, some).await? } else { HashMap::new() };
        let names = names(db, &all).await?;
        for k in &all {
            let billed = billed.get(&k.membership_id).map(Vec::as_slice).unwrap_or_default();
            of(k, club, (floor, last), since, billed, from_day.get(&k.membership_id).copied(), &done, &names, &mut out);
        }
    }
    Ok(out)
}

/// For each club, month and membership that is asked about, whether [`owed`] finds something there. All of them in one go.
pub(super) async fn owe(db: &mut PgConnection, asked: &[(Uuid, NaiveDate, Uuid)]) -> Result<Vec<bool>> {
    Ok(each(db, asked).await?.iter().map(|found| found.iter().any(|o| o.amount() != 0)).collect())
}

/// The same, with everything that is owed there.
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
        let (billed, done) = behind(db, &all).await?;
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
    let rows: Vec<(Uuid, NaiveDate)> = sqlx::query_as("SELECT m, billing.harbor_from(m) FROM unnest($1::uuid[]) m WHERE billing.harbor_from(m) IS NOT NULL")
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
    let (billed, done) = behind(db, all).await?;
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
        lines: Vec::new(),
        plans: life.terms.iter().map(|t| (t.plan_id, t.plan.clone())).collect(),
        gap: false,
        waits: false,
        left: None,
        plan_cadence: term.cadence,
        prices: life.prices.iter().filter(|p| p.from <= to).map(|p| (p.from, p.amount_minor)).collect(),
        for_a_while: life.extras.iter().map(|p| (p.from, p.to)).collect(),
        missed: Vec::new(),
    }
}

/// What is behind each membership and never billed again: the days, and the keys of what is owed once.
async fn behind(db: &mut PgConnection, all: &[Known]) -> Result<(HashMap<Uuid, Vec<Billed>>, HashSet<String>)> {
    let ids: Vec<Uuid> = all.iter().map(|k| k.membership_id).collect();
    let mut days: HashMap<Uuid, Vec<Billed>> = HashMap::new();
    let rows: Vec<(Uuid, Option<Uuid>, NaiveDate, NaiveDate)> =
        sqlx::query_as("SELECT membership_id, addon_id, first_day, last_day FROM billing.billed_days WHERE membership_id = ANY($1)
           UNION ALL SELECT membership_id, addon_id, first_day, last_day FROM billing.missed_days WHERE membership_id = ANY($1) AND settled_at IS NOT NULL AND change_id IS NULL")
            .bind(ids)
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
    let once = billed_once(db, all).await?;
    Ok((days, once))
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
    let mut closed = billed.to_vec();
    if let Some(to) = ours.pred_opt() {
        closed.extend(std::iter::once(None).chain(life.addons.iter().map(|a| Some(a.id))).map(|addon_id| Billed { addon_id, from: NaiveDate::MIN, to }));
    }
    let begins_there = harbor_core::membership::owed(life, ours, ours, 1);
    let mut elsewhere = None;
    for p in unbilled(life, floor, last, 1, &closed) {
        let on_record = || billed.iter().any(|b| b.addon_id == p.addon_id && b.from < ours && ours.pred_opt().is_some_and(|day| b.to >= day));
        // The rest of a year that began over there and is not on record may be paid already. The check after the run names it.
        if p.cadence == Cadence::Yearly && p.from == ours && !on_record() && !begins_there.iter().any(|b| b.addon_id == p.addon_id) {
            continue;
        }
        let what = p.addon_id.map_or(For::Plan, For::Extra);
        if life.term_on(p.from).club_id != club {
            if what == For::Plan {
                elsewhere.get_or_insert(p.from);
            }
            continue;
        }
        let begins = p.addon_id.and_then(|id| life.addons.iter().find(|a| a.id == id)).map_or(life.starts_on, |a| a.from.max(life.starts_on));
        let before = billed.iter().filter(|b| b.addon_id == p.addon_id && b.from < floor).map(|b| b.to).max();
        let open_since = before.map_or(begins, |b| begins.max(b.succ_opt().unwrap_or(b)));
        let older = open_since.max(ours);
        let missed = if since == Since::LastBilled && older < floor && !out.iter().any(|o| (o.membership_id, o.what) == (k.membership_id, what)) {
            let known = harbor_from.is_some() || billed.iter().any(|b| b.addon_id.is_none());
            unbilled(life, older, floor - Days::new(1), 1, &closed)
                .into_iter()
                .filter(|m| m.addon_id == p.addon_id && m.lines.iter().any(|l| l.amount_minor + l.company_minor != 0))
                .map(|m| Missed {
                    addon_id: m.addon_id,
                    club_id: life.term_on(m.from).club_id,
                    from: m.from,
                    to: if m.cadence == Cadence::Once { m.from } else { m.to },
                    known,
                })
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
    let from = if since == Since::Never { floor } else { ours };
    for l in once(life, from, last) {
        let Item::Once { change_id, .. } = l.item else { continue };
        if l.club_id == club && l.amount_minor != 0 && !done.contains(&once_key(change_id)) {
            out.push(Owed { lines: vec![l.clone()], left: Some(left_of(life)), ..blank(k, names, For::Once(change_id), Cadence::Once, l.from, l.to) });
        }
    }
}

/// What the days after the last one until the end of the commitment would have cost.
fn left_of(life: &Life) -> i64 {
    let (Some(last), Some(end)) = (life.ends_on, life.commitment()) else { return 0 };
    let Some(next) = last.succ_opt().filter(|n| *n <= end) else { return 0 };
    let stays = Life { ends_on: None, ..life.clone() };
    due(&stays, next, end, 1).iter().map(|l| l.amount_minor).sum()
}

/// Days that no run bills any more, and that nobody has decided about.
#[derive(FromRow)]
pub(super) struct Kept {
    pub id: Uuid,
    pub club_id: Uuid,
    pub membership_id: Uuid,
    addon_id: Option<Uuid>,
    first_day: NaiveDate,
    last_day: NaiveDate,
}

/// What is still owed for each of these, by what is known now. Nothing is, for days somebody billed since, or that cost nothing.
pub(super) async fn kept(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<Uuid>) -> Result<Vec<(Kept, Vec<Owed>)>> {
    let rows: Vec<Kept> = sqlx::query_as(
        "SELECT id, club_id, membership_id, addon_id, first_day, last_day FROM billing.missed_days
         WHERE settled_at IS NULL AND ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid IS NULL OR membership_id = $2) ORDER BY membership_id, first_day, id",
    )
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
    for r in rows {
        let Some(k) = all.get(&r.membership_id) else { continue };
        let mut closed = billed.get(&r.membership_id).cloned().unwrap_or_default();
        closed.extend(r.first_day.pred_opt().map(|to| Billed { addon_id: r.addon_id, from: NaiveDate::MIN, to }));
        let what = r.addon_id.map_or(For::Plan, For::Extra);
        let found = unbilled(&k.life, r.first_day, r.last_day, 1, &closed).into_iter().filter(|p| p.addon_id == r.addon_id);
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
    let addon_id = match o.what {
        For::Plan => None,
        For::Extra(id) => Some(id),
        For::Once(_) => return Ok(()),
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
    for m in &o.missed {
        miss(tx, o.membership_id, m).await?;
    }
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

/// Keeps days that nobody was billed for until a person decides. Days that are kept already stay as they are.
async fn miss(tx: &mut PgConnection, membership: Uuid, m: &Missed) -> Result<()> {
    // Whether the days of a membership that was brought over were billed before is only known when something says so.
    sqlx::query(
        "INSERT INTO billing.missed_days (id, membership_id, addon_id, club_id, first_day, last_day) SELECT $1, $2, $3, $4, $5, $6
         WHERE $7 OR NOT EXISTS (SELECT 1 FROM platform.import_record WHERE target_id = $2 AND file = 'memberships') ON CONFLICT DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(membership)
    .bind(m.addon_id)
    .bind(m.club_id)
    .bind(m.from)
    .bind(m.to)
    .bind(m.known)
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
        let (mut billed, done) = behind(db, &all).await?;
        let kept: Vec<(Uuid, Option<Uuid>, NaiveDate, NaiveDate)> = sqlx::query_as(
            "SELECT membership_id, addon_id, first_day, last_day FROM billing.missed_days WHERE membership_id = ANY($1) AND settled_at IS NULL AND change_id IS NULL",
        )
        .bind(some)
        .fetch_all(&mut *db)
        .await?;
        let from_day = harbor_from(db, some).await?;
        for k in &all {
            let id = k.membership_id;
            let harbor_from = from_day.get(&id).copied();
            let mut closed = billed.remove(&id).unwrap_or_default();
            let known = harbor_from.is_some() || closed.iter().any(|b| b.addon_id.is_none());
            closed.extend(kept.iter().filter(|d| d.0 == id).map(|d| Billed { addon_id: d.1, from: d.2, to: d.3 }));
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
