//! The billing run: look at a month first, then bill and charge it.
//!
//! A run is a list of payers. Each is billed in one transaction that writes the invoice, the
//! ledger and how far the membership is billed, so stopping anywhere leaves a payer either
//! billed or not. Charging follows, with its own record made before the provider is asked.
//! Starting again goes on with whoever is left.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::pin::Pin;
use std::sync::LazyLock;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Months, NaiveDate, Utc};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use harbor_core::membership::{Cadence, Item, Line as DueLine, within};
use harbor_core::shares::{self, Pays};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::accounts::{account_for, account_to_be};
use super::corrections::{self, Fix};
use super::failures::UNREAD;
use super::fees::{self, Which};
use super::in_part;
use super::invoices::{self, Line, New, hold, use_credit};
use super::ledger::PAYER;
use super::owed::{self, For, Owed, Since, days, month_of, once_key};
use super::payments::{self, Began, NOT_OURS, NOT_SAVED, ON_ITS_WAY, PAID_THERE, PART_NOT_OURS, TRIED_TODAY, Want, begin_charge, may_charge, send};
use super::refusals::{self, REFUSED};
use super::said_paid::{self, SAID_PAID};
use super::settings::{self, Club, Rates};
use super::slips::{self, RaisedPrice};
use super::{by_itself, check, debts, harbor, missed, on_record, stops, tries};
use crate::app::{App, Job};
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::{fixed, not_long};
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::{HALF_WRITTEN, half_written};

const CHANGED: &str = "This changed after the preview, so it was not billed.";

/// How many payers are worked on at once.
const AT_ONCE: usize = 8;

/// What a line is for, to say why a bill changed.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    Plan,
    Extra,
    /// The fee on joining.
    Joining,
    /// Anything else that is owed once, such as the price of leaving early.
    Once,
    /// A fee for a late cancel or a no show.
    Fee,
}

/// What one payer is to be billed.
#[derive(Default)]
pub(super) struct Due {
    pub(super) lines: Vec<(Part, Line)>,
    memberships: Vec<Uuid>,
    /// Days that were billed and cost something else now.
    pub(super) fixes: Vec<Fix>,
    gap: bool,
    nobody: bool,
    free: bool,
}

/// The bill of one payer, and what goes back as credit because it is more than the bill comes to.
pub(super) struct Bill {
    pub(super) lines: Vec<Line>,
    pub(super) priced: invoices::Priced,
    back: Vec<Line>,
}

impl Bill {
    pub(super) fn credit(&self) -> i64 {
        self.back.iter().filter_map(|l| l.fixed.as_ref()).map(|f| f.net + f.tax).sum()
    }
    /// How the database is told that a correction was made.
    fn how(&self, f: &Fix) -> &'static str {
        let on = |lines: &[Line]| lines.iter().any(|l| l.fixed.as_ref().is_some_and(|x| x.correction_id == f.id));
        match f.given {
            Some(_) => "given",
            None if on(&self.back) => "credit",
            None => "bill",
        }
    }
}

/// Memberships that are not billed with the others, with the state and the reason.
type LeftOut = HashMap<Uuid, (&'static str, &'static str)>;

impl Due {
    pub(super) fn net(&self) -> i64 {
        self.lines.iter().map(|l| l.1.amount_minor).sum()
    }
    fn of(&self, membership: Uuid, part: Part) -> i64 {
        self.lines.iter().filter(|(p, l)| *p == part && l.membership_id == Some(membership)).map(|l| l.1.amount_minor).sum()
    }
    /// Whether this bill asks anything for what a price is about.
    fn asks(&self, r: &RaisedPrice) -> bool {
        let of = |part| self.of(r.membership_id, part) > 0;
        let now = match r.kind {
            slips::Kind::Plan => of(Part::Plan) || of(Part::Once),
            slips::Kind::Extra => of(Part::Extra),
            slips::Kind::Fee | slips::Kind::Joining => of(Part::Plan) || of(Part::Once),
            slips::Kind::Corrected => false,
        };
        now || self.fixes.iter().any(|f| f.membership_id == r.membership_id && f.given.is_none() && f.total() > 0)
    }
    fn fees(&self) -> i64 {
        self.lines.iter().filter(|(p, _)| *p == Part::Fee).map(|l| l.1.amount_minor).sum()
    }
    fn add(&mut self, f: Fix) {
        if !self.memberships.contains(&f.membership_id) {
            self.memberships.push(f.membership_id);
        }
        self.fixes.push(f);
    }
    /// Corrections are lines on the bill. When it would come to nothing or less with them, what goes back is credit instead.
    pub(super) fn bill(&self, rates: &Rates, club: &Club) -> Bill {
        let included = club.settings.prices_include_tax;
        let usual = || self.lines.iter().map(|l| l.1.clone());
        let to_do = || self.fixes.iter().filter(|f| f.given.is_none());
        let lines: Vec<Line> = usual().chain(to_do().map(|f| f.line(false))).collect();
        let priced = invoices::priced(&lines, rates, included);
        if (priced.net >= 0 && priced.tax >= 0 && priced.total() > 0) || to_do().all(|f| f.total() > 0) {
            return Bill { lines, priced, back: Vec::new() };
        }
        let lines: Vec<Line> = usual().chain(to_do().filter(|f| f.total() > 0).map(|f| f.line(false))).collect();
        let priced = invoices::priced(&lines, rates, included);
        Bill { lines, priced, back: to_do().filter(|f| f.total() <= 0).map(|f| f.line(true)).collect() }
    }
    fn shown(&self, bill: &Bill) -> Vec<RunLine> {
        let line = |l: &Line, (net_minor, tax_minor): (i64, i64), amount_minor: i64| RunLine {
            description: l.description.clone(),
            detail: l.detail.clone(),
            amount_minor,
            net_minor,
            tax_minor,
            membership_id: l.membership_id,
            person_id: l.person_id,
            from: l.period.map(|p| p.0),
            to: l.period.map(|p| p.1),
            booking_id: l.once_key.as_deref().and_then(fees::booking),
            corrects: l.fixed.is_some(),
            to_credit: false,
        };
        let on_bill = bill.lines.iter().zip(&bill.priced.lines).map(|(l, sums)| line(l, *sums, l.amount_minor));
        let back = self.fixes.iter().filter(|f| bill.how(f) == "credit").map(|f| RunLine { to_credit: true, ..line(&f.line(false), (f.net, f.tax), f.amount) });
        // Given back by a person before, so nothing changes hands.
        let given = self.fixes.iter().filter(|f| f.given.is_some()).map(|f| line(&f.line(false), (0, 0), 0));
        on_bill.chain(back).chain(given).collect()
    }
    fn without(&mut self, out: &LeftOut) {
        self.lines.retain(|(_, l)| l.membership_id.is_none_or(|m| !out.contains_key(&m)));
        self.fixes.retain(|f| !out.contains_key(&f.membership_id));
        self.memberships.retain(|m| !out.contains_key(m));
    }
}

/// Who pays and with what. A payer whose memberships are paid with two cards gets two bills.
pub(crate) type Key = (Uuid, Option<Uuid>);

/// What each membership is paid with, and what the others who share its cost use.
#[derive(Default)]
pub(super) struct Ways {
    /// The payer of a membership and what it is paid with.
    named: HashMap<Uuid, (Uuid, Option<Uuid>)>,
    usual: HashMap<Uuid, Uuid>,
    /// They pay by invoice, so there is nothing to charge.
    invoice: HashSet<Uuid>,
}

impl Ways {
    async fn read(db: &mut PgConnection, club: Uuid, memberships: &[Uuid]) -> Result<Self> {
        let named: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
            // What a membership names stays with the club it came from. At another club its payer is charged as they usually are there.
            "SELECT m.id, m.account_id, w.method_id FROM memberships.membership m CROSS JOIN LATERAL billing.pays_with(m.id) w
             WHERE m.id = ANY($1) AND NOT (w.rule = 'other_payer' AND EXISTS (SELECT 1 FROM billing.payment_method p JOIN billing.account o ON o.id = p.account_id JOIN billing.account a ON a.id = m.account_id
               WHERE p.id = m.payment_method_id AND o.person_id = a.person_id))",
        )
        .bind(memberships)
        .fetch_all(&mut *db)
        .await?;
        let usual: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT p.account_id, p.id FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND p.is_default AND p.ended_at IS NULL",
        )
        .bind(club)
        .fetch_all(&mut *db)
        .await?;
        let invoice: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM billing.account WHERE club_id = $1 AND collect = 'invoice'").bind(club).fetch_all(db).await?;
        Ok(Self {
            named: named.into_iter().map(|(id, payer, method)| (id, (payer, method))).collect(),
            usual: usual.into_iter().collect(),
            invoice: invoice.into_iter().collect(),
        })
    }

    fn of(&self, membership: Uuid, account: Uuid) -> Key {
        match self.named.get(&membership) {
            Some((payer, method)) if *payer == account && !self.invoice.contains(&account) => (account, *method),
            _ => self.usual(account),
        }
    }

    /// For what belongs to no membership.
    fn usual(&self, account: Uuid) -> Key {
        (account, self.usual.get(&account).copied().filter(|_| !self.invoice.contains(&account)))
    }
}

#[derive(FromRow)]
struct Split {
    membership_id: Uuid,
    account_id: Uuid,
    /// The person or company behind the account, who can have one at each club.
    payer: Uuid,
    person_id: Option<Uuid>,
    company_id: Option<Uuid>,
    club_id: Uuid,
    currency: String,
    share_ppm: Option<i32>,
    amount_minor: Option<i64>,
    rest: bool,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
}

/// Who besides the member pays: the shared bills by membership, and the accounts of companies by currency.
pub(super) struct Payers {
    splits: HashMap<Uuid, Vec<Split>>,
    companies: HashMap<(Uuid, String), Uuid>,
    /// The accounts of the others at the club that bills, when their part was agreed on at another one.
    here: HashMap<(Uuid, String), Uuid>,
    taken: Taken,
}

impl Payers {
    /// The person or company behind each account that has none of its own yet, or was looked up for this club.
    pub(super) fn behind(&self) -> HashMap<Uuid, Uuid> {
        self.companies.iter().chain(&self.here).map(|((payer, _), account)| (*account, *payer)).collect()
    }
}

/// Which bills a fixed amount was taken from already. It counts once for each month of a membership, or year when it is paid by the year.
#[derive(Clone, Copy)]
pub(crate) enum Before<'a> {
    /// None, for a month that is worked out as a whole.
    Nothing,
    /// Those there are, as they stand after the corrections that come on the same bill.
    Bills(&'a [Fix]),
}

/// What payers of a fixed amount were billed for the plan, less what they got back. The fee on joining stands with the days and is not a part of it.
#[derive(Default)]
struct Taken {
    /// By membership, payer and the first day of the month or year. Two clubs can bill parts of the same one.
    periods: HashMap<(Uuid, Uuid, NaiveDate), i64>,
    /// By the billed days and payer.
    days: HashMap<Uuid, HashMap<Uuid, i64>>,
}

impl Taken {
    async fn read(db: &mut PgConnection, owed: &[Owed], splits: &HashMap<Uuid, Vec<Split>>, fixes: &[Fix]) -> Result<Taken> {
        let fixed: Vec<Uuid> = splits.iter().filter(|(_, s)| s.iter().any(|s| s.amount_minor.is_some())).map(|(m, _)| *m).collect();
        let mut out = Taken::default();
        let mut of: HashMap<Uuid, HashSet<(NaiveDate, NaiveDate)>> = fixed.iter().map(|m| (*m, HashSet::new())).collect();
        for o in owed {
            if let Some(periods) = of.get_mut(&o.membership_id) {
                periods.insert(o.period);
            }
        }
        let Some(from) = of.values().flatten().map(|p| p.0).min() else { return Ok(out) };
        let rows: Vec<(Uuid, Uuid, NaiveDate, Option<Uuid>, i64)> = sqlx::query_as(
            "SELECT d.id, d.membership_id, d.first_day, coalesce(a.person_id, a.company_id, a.id), coalesce(sum(x.net_minor + CASE WHEN d.prices_include_tax THEN x.tax_minor ELSE 0 END), 0)::bigint
             FROM billing.billed_days d LEFT JOIN LATERAL (
               SELECT i.account_id, l.net_minor, l.tax_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
                 WHERE l.billed_days_id = d.id AND coalesce(l.once_key, '') NOT LIKE 'once:%'
               UNION ALL SELECT c.account_id, c.net_minor, c.tax_minor FROM billing.correction c WHERE c.billed_days_id = d.id) x ON true
             LEFT JOIN billing.account a ON a.id = x.account_id
             WHERE d.membership_id = ANY($1) AND d.first_day >= $2 AND d.billed_by = 'harbor' AND d.addon_id IS NULL GROUP BY d.id, coalesce(a.person_id, a.company_id, a.id)",
        )
        .bind(&fixed)
        .bind(from)
        .fetch_all(&mut *db)
        .await?;
        let mut began: HashMap<Uuid, NaiveDate> = HashMap::new();
        for (id, membership, first_day, payer, minor) in rows {
            // A bill of another month or year is not asked about.
            let Some(period) = of[&membership].iter().filter(|p| p.0 <= first_day && first_day <= p.1).map(|p| p.0).max() else { continue };
            began.insert(id, period);
            let days = out.days.entry(id).or_default();
            if let Some(payer) = payer {
                days.insert(payer, minor);
                *out.periods.entry((membership, payer, period)).or_default() += minor;
            }
        }
        // What another system billed of the amount before, as a person said it.
        for (membership, payer, period, minor) in in_part::said(db, &fixed).await? {
            if of[&membership].iter().any(|p| p.0 == period) {
                *out.periods.entry((membership, payer, period)).or_default() += minor;
            }
        }
        let about: Vec<&Fix> = fixes.iter().filter(|f| began.contains_key(&f.days)).collect();
        if !about.is_empty() {
            let payers = payers_of(db, &about.iter().map(|f| f.account_id).collect::<Vec<_>>()).await?;
            for f in about {
                let payer = payers.get(&f.account_id).copied().unwrap_or(f.account_id);
                *out.periods.entry((f.membership_id, payer, began[&f.days])).or_default() += f.amount;
            }
        }
        Ok(out)
    }
}

/// The person or company behind each account.
pub(super) async fn payers_of(db: &mut PgConnection, accounts: &[Uuid]) -> Result<HashMap<Uuid, Uuid>> {
    let sql = "SELECT id, coalesce(person_id, company_id, id) FROM billing.account WHERE id = ANY($1)";
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(sql).bind(accounts).fetch_all(db).await?;
    Ok(rows.into_iter().collect())
}

/// What happens to a payer who has no account at the club yet.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum NewPayers {
    /// They get one, for a bill that is kept.
    Made,
    /// They are named by the account they would get, and nothing is written.
    Named,
}

/// Who pays, for a bill that is kept.
pub(super) async fn payers(db: &mut PgConnection, club: &Club, owed: &[Owed], before: Before<'_>) -> Result<Payers> {
    who_pays(db, club, owed, NewPayers::Made, before).await
}

/// The same for something that is only looked at.
pub(super) async fn payers_named(db: &mut PgConnection, club: &Club, owed: &[Owed], before: Before<'_>) -> Result<Payers> {
    who_pays(db, club, owed, NewPayers::Named, before).await
}

async fn who_pays(db: &mut PgConnection, club: &Club, owed: &[Owed], new: NewPayers, before: Before<'_>) -> Result<Payers> {
    let ids: Vec<Uuid> = owed.iter().map(|o| o.membership_id).collect();
    let rows: Vec<Split> = sqlx::query_as(
        "SELECT s.membership_id, s.account_id, coalesce(a.person_id, a.company_id, a.id) AS payer, a.person_id, a.company_id, a.club_id, a.currency::text AS currency, s.share_ppm, s.amount_minor, s.rest, s.starts_on, s.ends_on
         FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE s.membership_id = ANY($1) ORDER BY s.created_at, s.id",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let mut splits: HashMap<Uuid, Vec<Split>> = HashMap::new();
    for s in rows {
        splits.entry(s.membership_id).or_default().push(s);
    }
    let here = at_this_club(db, club, owed, &mut splits, new).await?;
    let mut companies = HashMap::new();
    let paying: BTreeSet<(Uuid, String)> =
        owed.iter().flat_map(|o| &o.lines).filter(|l| l.company_minor != 0).filter_map(|l| Some((l.company_id?, l.currency.clone()))).collect();
    for (company, currency) in paying {
        let account = if new == NewPayers::Made {
            account_for(db, (club.id, &currency), None, Some(company)).await?
        } else {
            let known: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.account WHERE company_id = $1 AND club_id = $2 AND currency = $3")
                .bind(company)
                .bind(club.id)
                .bind(&currency)
                .fetch_optional(&mut *db)
                .await?;
            known.unwrap_or_else(|| account_to_be(company, club.id, &currency))
        };
        companies.insert((company, currency), account);
    }
    let taken = match before {
        Before::Nothing => Taken::default(),
        Before::Bills(fixes) => Taken::read(db, owed, &splits, fixes).await?,
    };
    Ok(Payers { splits, companies, here, taken })
}

/// A membership that moved is billed by its new club, so everybody who pays a part of it pays it there, from their own account at that
/// club. The part itself still names the account of the club where it was agreed on.
async fn at_this_club(
    db: &mut PgConnection,
    club: &Club,
    owed: &[Owed],
    splits: &mut HashMap<Uuid, Vec<Split>>,
    new: NewPayers,
) -> Result<HashMap<(Uuid, String), Uuid>> {
    // Only what is asked for now, so that nobody gets an account for a part that is over or begins later.
    let mut asked: HashMap<Uuid, (HashSet<NaiveDate>, &str)> = HashMap::new();
    for o in owed {
        let currency = o.lines.first().map_or(club.currency.as_str(), |l| l.currency.as_str());
        asked.entry(o.membership_id).or_insert_with(|| (HashSet::new(), currency)).0.insert(o.from);
    }
    let mut wanted: BTreeMap<(Uuid, String), (Option<Uuid>, Option<Uuid>)> = BTreeMap::new();
    for (membership, all) in splits.iter_mut() {
        let Some((days, currency)) = asked.get(membership) else { continue };
        // A fixed amount was agreed on in the money of its own club, and is never read as the same number in another.
        all.retain(|s| {
            s.club_id == club.id || (days.iter().any(|d| within(s.starts_on, s.ends_on, *d)) && (s.amount_minor.is_none() || s.currency == *currency))
        });
        for s in all.iter_mut().filter(|s| s.club_id != club.id) {
            s.currency = (*currency).to_string();
            wanted.insert((s.payer, s.currency.clone()), (s.person_id, s.company_id));
        }
    }
    let mut here = HashMap::new();
    if wanted.is_empty() {
        return Ok(here);
    }
    let rows: Vec<(Uuid, String, Uuid)> = sqlx::query_as(
        "SELECT coalesce(person_id, company_id), currency::text, id FROM billing.account WHERE club_id = $1 AND (person_id = ANY($2) OR company_id = ANY($2))",
    )
    .bind(club.id)
    .bind(wanted.keys().map(|k| k.0).collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?;
    let known: HashMap<(Uuid, String), Uuid> = rows.into_iter().map(|(payer, currency, id)| ((payer, currency), id)).collect();
    // In one order, so that two who make the same accounts take turns.
    for (key, (person, company)) in wanted {
        let account = match known.get(&key) {
            Some(id) => *id,
            None if new == NewPayers::Made => account_for(db, (club.id, &key.1), person, company).await?,
            None => account_to_be(key.0, club.id, &key.1),
        };
        here.insert(key, account);
    }
    for s in splits.values_mut().flatten().filter(|s| s.club_id != club.id) {
        if let Some(account) = here.get(&(s.payer, s.currency.clone())) {
            s.account_id = *account;
        }
    }
    Ok(here)
}

/// Who pays how much of an amount. The parts always come to the amount. `left` is what is left of the fixed amounts.
fn share(amount: i64, own: Uuid, splits: &[&Split], day: NaiveDate, left: &HashMap<Uuid, i64>) -> Vec<(Uuid, i64)> {
    let parts: Vec<shares::Part<Uuid>> = splits
        .iter()
        .map(|s| {
            let pays = match (s.rest, s.amount_minor) {
                (true, _) => Pays::Rest,
                (_, Some(n)) => Pays::Amount(left.get(&s.account_id).copied().unwrap_or(n)),
                _ => Pays::Share(i64::from(s.share_ppm.unwrap_or(0))),
            };
            shares::Part { who: s.account_id, pays, from: Some(s.starts_on), to: s.ends_on }
        })
        .collect();
    shares::share(amount, own, &parts, day)
}

/// One side of an amount that two pay together.
fn side(minor: i64, whole: i64, currency: &str) -> String {
    format!("{} of {}", harbor_core::money::format(minor, currency), harbor_core::money::format(whole, currency))
}

fn joined(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a}, {b}")),
        (a, b) => a.or(b),
    }
}

fn describe(o: &Owed, l: &DueLine) -> String {
    let plan = o.plan_of(l);
    match &l.item {
        Item::Membership => match l.reasons.last().map(String::as_str) {
            Some("promotion") => format!("{plan}, promotion"),
            Some("complimentary") => format!("{plan}, free of charge"),
            _ => plan.into(),
        },
        Item::Frozen => format!("{plan}, while frozen"),
        Item::Free => format!("{plan}, free days"),
        Item::Addon { name, .. } => name.clone(),
        Item::Once { what, .. } if what == "joining" => format!("{plan}, joining fee"),
        Item::Once { what, .. } if what == "freeze" => format!("{plan}, cost of a freeze"),
        Item::Once { .. } => format!("{plan}, leaving early"),
    }
}

/// How an amount came about, when it is not for the whole time.
fn detail(o: &Owed, l: &DueLine) -> Option<String> {
    let (n, frozen, free) = (days(l), o.frozen_days(), o.free_days());
    if n == l.of_days {
        return None;
    }
    let mut text = format!("{n} of {} days", l.of_days);
    if o.lines.iter().filter(|x| x.item == l.item).count() > 1 {
        text = format!("{} to {}, {text}", l.from.format("%b %-d"), l.to.format("%b %-d"));
    }
    if l.item == Item::Membership && frozen > 0 {
        text += &format!(", frozen for {frozen}");
    }
    if l.item == Item::Membership && free > 0 {
        text += &format!(", {free} free");
    }
    Some(text)
}

/// How income is booked and taxed, by plan.
pub(super) type Books = HashMap<Uuid, (String, String)>;

pub(super) async fn books(db: &mut PgConnection, club: Uuid) -> Result<Books> {
    let rows: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT plan_id, ledger_code, tax_category FROM billing.accounting_map WHERE club_id = $1").bind(club).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(plan, code, tax)| (plan, (code, tax))).collect())
}

pub(super) fn dues(owed: &[Owed], payers: &Payers, books: &Books, ways: &Ways, club: &Club) -> BTreeMap<Key, Due> {
    let mut out: BTreeMap<Key, Due> = BTreeMap::new();
    let mut taken = payers.taken.periods.clone();
    for o in owed {
        let (kind, key) = match o.what {
            For::Plan => (Part::Plan, format!("{}:{}", o.membership_id, o.from)),
            For::Extra(id) => (Part::Extra, format!("{id}:{}", o.from)),
            For::Once(change) if change == o.membership_id => (Part::Joining, once_key(change)),
            For::Once(change) => (Part::Once, once_key(change)),
        };
        let mut n = 0;
        let mut give = |account: Uuid, plan_id: Uuid, amount_minor: i64, description: String, detail: Option<String>| {
            let due = out.entry(ways.of(o.membership_id, account)).or_default();
            if !due.memberships.contains(&o.membership_id) {
                due.memberships.push(o.membership_id);
            }
            due.gap |= o.gap;
            due.nobody |= o.person_id.is_none();
            due.free |= o.what == For::Plan && o.live_days() > 0 && o.lines.iter().all(|l| l.whole_minor == 0);
            if amount_minor == 0 {
                return;
            }
            let (ledger_code, tax_category) =
                books.get(&plan_id).cloned().unwrap_or_else(|| (club.settings.default_ledger_code.clone(), club.settings.default_tax.clone()));
            let tax_category = o.tax_category.clone().unwrap_or(tax_category);
            let dated = matches!(kind, Part::Plan | Part::Extra);
            let line = Line {
                description,
                detail,
                amount_minor,
                tax_category,
                ledger_code,
                membership_id: Some(o.membership_id),
                plan_id: Some(plan_id),
                person_id: o.person_id,
                period: dated.then_some((o.from, o.to)),
                days: if dated { Some(o.id) } else { o.with },
                once_key: Some(if dated { format!("{key}:{n}") } else { key.clone() }),
                fixed: None,
            };
            due.lines.push((kind, line));
            n += 1;
        };
        // A fixed amount is a part of the plan, and is not taken again from an extra. What is owed once, such as the fee on joining, stays with its own payer.
        let wanted = |s: &&Split| {
            s.starts_on <= o.from && s.ends_on.is_none_or(|e| e >= o.from) && (kind == Part::Plan || (kind == Part::Extra && s.share_ppm.is_some()))
        };
        let splits: Vec<&Split> = payers.splits.get(&o.membership_id).into_iter().flatten().filter(wanted).collect();
        let mut left: HashMap<Uuid, i64> = HashMap::new();
        for s in &splits {
            let Some(whole) = s.amount_minor else { continue };
            let used = taken.entry((o.membership_id, s.payer, o.period.0)).or_default();
            let open = match payers.taken.days.get(&o.id) {
                None => whole - *used,
                Some(billed) => {
                    // Billed days are divided anew only when they cost something else, and nobody gives up a part to another bill.
                    let had = billed.get(&s.payer).copied().unwrap_or(0);
                    *used -= had;
                    if billed.values().sum::<i64>() == o.amount() { had } else { had.max(whole - *used) }
                }
            };
            left.insert(s.account_id, open.max(0));
        }
        let mut own: Vec<Uuid> = Vec::new();
        for l in &o.lines {
            if !own.contains(&l.account_id) {
                own.push(l.account_id);
            }
        }
        if own.is_empty() {
            give(o.account_id, o.plan_id, 0, String::new(), None);
        }
        for account in own {
            let lines: Vec<&DueLine> = o.lines.iter().filter(|l| l.account_id == account).collect();
            let amount: i64 = lines.iter().map(|l| l.amount_minor).sum();
            let costs: Vec<&DueLine> = lines.iter().copied().filter(|l| l.amount_minor != 0).collect();
            match costs.first().filter(|_| !splits.is_empty() && amount > 0) {
                Some(first) => {
                    let more = if costs.len() == 1 { detail(o, first) } else { None };
                    for (other, minor) in share(amount, account, &splits, o.from, &left) {
                        if let Some(open) = left.get_mut(&other).filter(|open| **open > 0) {
                            let part = minor.min(*open);
                            *open -= part;
                            let payer = splits.iter().find(|s| s.account_id == other).map_or(other, |s| s.payer);
                            *taken.entry((o.membership_id, payer, o.period.0)).or_default() += part;
                        }
                        give(other, first.plan_id, minor, describe(o, first), joined(Some(side(minor, amount, &first.currency)), more.clone()));
                    }
                }
                None => {
                    for l in lines {
                        let part = (l.company_minor != 0).then(|| side(l.amount_minor, l.amount_minor + l.company_minor, &l.currency));
                        give(account, l.plan_id, l.amount_minor, describe(o, l), joined(part, detail(o, l)));
                    }
                }
            }
        }
        for l in o.lines.iter().filter(|l| l.company_minor != 0) {
            let Some(account) = l.company_id.and_then(|c| payers.companies.get(&(c, l.currency.clone()))) else { continue };
            let part = side(l.company_minor, l.amount_minor + l.company_minor, &l.currency);
            give(*account, l.plan_id, l.company_minor, describe(o, l), joined(Some(part), detail(o, l)));
        }
    }
    out
}

/// The lines each account would get for what is owed.
pub(crate) async fn parts(db: &mut PgConnection, club: &Club, owed: &[Owed], new: NewPayers, before: Before<'_>) -> Result<Vec<(Uuid, Line)>> {
    let (payers, books) = (who_pays(db, club, owed, new, before).await?, books(db, club.id).await?);
    Ok(dues(owed, &payers, &books, &Ways::default(), club)
        .into_iter()
        .flat_map(|((account, _), due)| due.lines.into_iter().map(move |(_, line)| (account, line)))
        .collect())
}

/// Why a payer's bill is not what it was last month.
#[derive(Serialize, Deserialize, Clone, ToSchema)]
pub struct BillChange {
    /// `started`, `ended`, `frozen`, `back`, `free_days`, `price`, `part_month`, `yearly`, `once`, `caught_up`, `billed`, `shared`, `extra`,
    /// `joining` for the fee on joining, `leaving` for the price of leaving early, `booking_fee` for late cancels and no shows, `corrected` for days billed before that cost something else now, or `left_out` when it changed after the preview and was not billed.
    pub kind: String,
    /// None for a fee, which belongs to a booking.
    pub membership_id: Option<Uuid>,
    pub plan: String,
    pub person: Option<String>,
    pub amount_minor: i64,
}

/// `later` says that the membership goes on, so having nothing to bill means it was billed before.
fn why(now: &[&Owed], before: &[&Owed], later: bool, month: NaiveDate, amount: i64, was: i64) -> &'static str {
    match now.last().or(before.last()).map(|o| o.cadence) {
        Some(Cadence::Yearly) => return "yearly",
        Some(Cadence::Once) => return "once",
        _ => {}
    }
    let sum = |all: &[&Owed], of: fn(&Owed) -> i64| all.iter().map(|o| of(o)).sum::<i64>();
    let missing = |all: &[&Owed]| all.iter().flat_map(|o| &o.lines).map(|l| l.of_days).next().unwrap_or(0) - sum(all, Owed::live_days);
    let (frozen, was_frozen) = (sum(now, Owed::frozen_days), sum(before, Owed::frozen_days));
    if now.is_empty() {
        return if later { "billed" } else { "ended" };
    }
    if now.iter().any(|o| o.from < month) {
        return "caught_up";
    }
    if before.is_empty() {
        return "started";
    }
    if frozen != was_frozen {
        return if frozen > was_frozen { "frozen" } else { "back" };
    }
    if sum(now, Owed::free_days) != sum(before, Owed::free_days) {
        return "free_days";
    }
    if missing(now) != missing(before) {
        return if amount < was { "ended" } else { "part_month" };
    }
    if sum(now, Owed::amount) == sum(before, Owed::amount) { "shared" } else { "price" }
}

#[derive(Serialize)]
pub(crate) struct NewItem {
    id: Uuid,
    pub(crate) account_id: Uuid,
    pub(crate) method_id: Option<Uuid>,
    pub(super) group_no: i32,
    memberships: Vec<Uuid>,
    /// The ones that wait until somebody says what another system billed of a fixed amount.
    in_part: Vec<Uuid>,
    pub(super) net_minor: i64,
    tax_minor: i64,
    pub(super) total_minor: i64,
    credit_minor: i64,
    credit_used_minor: i64,
    waits_minor: i64,
    previous_minor: i64,
    currency: String,
    how: String,
    pub(crate) lines: Value,
    changes: Vec<BillChange>,
    pub(super) odd: Vec<&'static str>,
    raised: Vec<RaisedPrice>,
}

#[derive(FromRow)]
struct Paying {
    id: Uuid,
    method_id: Option<Uuid>,
    currency: String,
    how: String,
    expired: bool,
    owes: bool,
}

fn by_membership(owed: &[Owed]) -> HashMap<Uuid, Vec<&Owed>> {
    let mut out: HashMap<Uuid, Vec<&Owed>> = HashMap::new();
    for o in owed {
        out.entry(o.membership_id).or_default().push(o);
    }
    out
}

fn plan_only<'a>(owed: &[&'a Owed]) -> Vec<&'a Owed> {
    owed.iter().copied().filter(|o| o.what == For::Plan).collect()
}

/// Works out a month for every payer of a club.
pub(crate) async fn work_out(db: &mut PgConnection, club: &Club, month: NaiveDate, compare: bool, new: NewPayers) -> Result<Vec<NewItem>> {
    let last_month = month - Months::new(1);
    // A comparison is about the month itself, whatever Harbor has billed.
    let since = if compare { Since::Never } else { Since::LastBilled };
    let now = owed::owed(db, club.id, month, since, None).await?;
    let nominal = owed::owed(db, club.id, month, Since::Never, None).await?;
    let before = owed::owed(db, club.id, last_month, Since::Never, None).await?;
    let books = books(db, club.id).await?;
    let rates = settings::rates(db, club.id, month).await?;
    let corrections = if compare { Default::default() } else { corrections::work_out(db, club, None).await? };
    let memberships: HashSet<Uuid> = now.iter().chain(&before).map(|o| o.membership_id).chain(corrections.fixes.iter().map(|f| f.membership_id)).collect();
    let ways = Ways::read(db, club.id, &memberships.into_iter().collect::<Vec<_>>()).await?;
    let taken = if compare { Before::Nothing } else { Before::Bills(&corrections.fixes) };
    let (paying_now, paid_before) = (who_pays(db, club, &now, new, taken).await?, who_pays(db, club, &before, new, Before::Nothing).await?);
    let asked: LeftOut = if compare {
        LeftOut::new()
    } else {
        let days: Vec<&Owed> = now.iter().collect();
        in_part::open(db, &days).await?.into_keys().map(|at| (days[at].membership_id, ("held", in_part::WAITS))).collect()
    };
    let mut due = dues(&now, &paying_now, &books, &ways, club);
    for f in corrections.fixes {
        due.entry(ways.of(f.membership_id, f.account_id)).or_default().add(f);
    }
    let noted = if compare { Vec::new() } else { fees::open(db, club.id, Which::default()).await? };
    let raised = if compare { slips::Found::default() } else { slips::raised(db, club, &now, &corrections.dearer, &noted, month_of(month).1).await? };
    for (account, f) in fees::with_payers(db, club, noted).await? {
        due.entry(ways.usual(account)).or_default().lines.push((Part::Fee, f.line(club)));
    }
    // What waits for an answer is named, and is in no sum.
    let mut waits: HashMap<Key, Vec<Uuid>> = HashMap::new();
    for (key, d) in &mut due {
        let theirs: Vec<Uuid> = d.memberships.iter().copied().filter(|m| asked.contains_key(m)).collect();
        if !theirs.is_empty() {
            waits.insert(*key, theirs);
            d.without(&asked);
        }
    }
    let unclear: HashSet<Uuid> = corrections.unsettled.iter().map(|u| u.membership_id).collect();
    let mut was = dues(&before, &paid_before, &books, &ways, club);
    if !compare {
        for (account, line) in fees::billed_in(db, club, last_month).await? {
            was.entry(ways.usual(account)).or_default().lines.push((Part::Fee, line));
        }
    }

    let (now_by, before_by) = (by_membership(&now), by_membership(&before));
    let going_on: HashSet<Uuid> = nominal.iter().filter(|o| o.what == For::Plan).map(|o| o.membership_id).collect();

    let keys: Vec<Key> = due.keys().chain(was.keys()).copied().collect::<HashSet<_>>().into_iter().collect();
    // One that is only named has no row to read its currency from.
    let currencies: HashMap<Uuid, &String> =
        [&paying_now, &paid_before].iter().flat_map(|p| p.companies.iter().chain(&p.here)).map(|((_, currency), account)| (*account, currency)).collect();
    let people: HashSet<Uuid> =
        [&paying_now, &paid_before].iter().flat_map(|p| p.splits.values().flatten()).filter(|s| s.person_id.is_some()).map(|s| s.account_id).collect();
    let paying: Vec<Paying> = sqlx::query_as(
        "SELECT k.account AS id, m.id AS method_id, coalesce(a.currency::text, k.currency) AS currency, CASE WHEN a.collect = 'invoice' OR a.id IS NULL AND k.by_invoice THEN 'invoice' ELSE coalesce(m.kind, 'none') END AS how, coalesce(m.expires_on < $2, false) AS expired,
           EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open') AS owes
         FROM unnest($1::uuid[], $3::uuid[], $4::text[], $5::boolean[]) k(account, method, currency, by_invoice) LEFT JOIN billing.account a ON a.id = k.account LEFT JOIN billing.payment_method m ON m.id = k.method
         WHERE a.id IS NOT NULL OR k.currency IS NOT NULL ORDER BY k.account, m.id",
    )
    .bind(keys.iter().map(|k| k.0).collect::<Vec<_>>())
    .bind(club.today)
    .bind(keys.iter().map(|k| k.1).collect::<Vec<_>>())
    .bind(keys.iter().map(|k| currencies.get(&k.0).map(|c| c.as_str())).collect::<Vec<Option<&str>>>())
    .bind(keys.iter().map(|k| !people.contains(&k.0)).collect::<Vec<bool>>())
    .fetch_all(&mut *db)
    .await?;

    let groups = groups(&due);
    let nothing = Due::default();
    let mut items = Vec::new();
    for p in paying {
        // Whoever had a bill last month and has none now is listed too, as a change.
        let key = (p.id, p.method_id);
        let (d, w) = (due.get(&key).unwrap_or(&nothing), was.get(&key).unwrap_or(&nothing));
        let bill = d.bill(&rates, club);
        let priced = &bill.priced;
        let mut changes = Vec::new();
        for m in d.memberships.iter().chain(w.memberships.iter().filter(|m| !d.memberships.contains(m))) {
            let (n, b) = (now_by.get(m).map(Vec::as_slice).unwrap_or_default(), before_by.get(m).map(Vec::as_slice).unwrap_or_default());
            let on_bill: Vec<&Fix> = d.fixes.iter().filter(|f| f.membership_id == *m && bill.how(f) == "bill").collect();
            let corrected: i64 = on_bill.iter().map(|f| f.amount).sum();
            if let Some(f) = on_bill.first().filter(|_| corrected != 0) {
                changes.push(BillChange {
                    kind: "corrected".into(),
                    membership_id: Some(*m),
                    plan: f.plan.clone(),
                    person: f.person.clone(),
                    amount_minor: corrected,
                });
            }
            let Some(about) = n.last().or(b.last()) else { continue };
            if asked.contains_key(m) {
                let was: i64 = [Part::Plan, Part::Extra, Part::Joining, Part::Once].into_iter().map(|of| w.of(*m, of)).sum();
                changes.push(BillChange {
                    kind: "left_out".into(),
                    membership_id: Some(*m),
                    plan: about.plan.clone(),
                    person: about.person.clone(),
                    amount_minor: -was,
                });
                continue;
            }
            for of in [Part::Plan, Part::Extra, Part::Joining, Part::Once] {
                let (amount, was) = (d.of(*m, of), w.of(*m, of));
                if amount == was {
                    continue;
                }
                let kind = match of {
                    Part::Plan => why(&plan_only(n), &plan_only(b), going_on.contains(m), month, amount, was),
                    Part::Extra => "extra",
                    Part::Joining => "joining",
                    Part::Once => "leaving",
                    Part::Fee => "booking_fee",
                };
                changes.push(BillChange {
                    kind: kind.into(),
                    membership_id: Some(*m),
                    plan: about.plan.clone(),
                    person: about.person.clone(),
                    amount_minor: amount - was,
                });
            }
        }
        if d.fees() != w.fees() {
            let plan = "Booking fees".into();
            changes.push(BillChange { kind: "booking_fee".into(), membership_id: None, plan, person: None, amount_minor: d.fees() - w.fees() });
        }
        let in_part = waits.remove(&key).unwrap_or_default();
        if d.memberships.is_empty() && d.lines.is_empty() && changes.is_empty() && in_part.is_empty() {
            continue;
        }
        let bills = priced.total() > 0;
        let too_high: Vec<RaisedPrice> = d
            .memberships
            .iter()
            .flat_map(|m| raised.open.get(m).into_iter().flatten())
            .filter(|r| d.asks(r))
            .chain(d.lines.iter().filter_map(|(_, l)| raised.fees.get(&fees::booking(l.once_key.as_deref()?)?)))
            .cloned()
            .collect();
        let odd = [
            ("no_method", bills && p.how == "none"),
            ("expired", bills && p.expired && p.how != "invoice"),
            ("owes", bills && p.owes),
            ("gap", d.gap),
            ("nobody", d.nobody),
            ("free", d.free && priced.total() == 0),
            ("part_free", d.free && priced.total() != 0),
            ("below_zero", priced.net < 0),
            ("not_corrected", d.memberships.iter().any(|m| unclear.contains(m))),
            ("raised", !too_high.is_empty()),
        ];
        let lines = serde_json::to_value(d.shown(&bill))?;
        items.push(NewItem {
            id: Uuid::now_v7(),
            account_id: p.id,
            method_id: p.method_id,
            group_no: groups.get(&key).copied().unwrap_or(0),
            memberships: d.memberships.clone(),
            in_part,
            net_minor: priced.net,
            tax_minor: priced.tax,
            total_minor: priced.total(),
            credit_minor: bill.credit(),
            credit_used_minor: 0,
            waits_minor: 0,
            previous_minor: w.net(),
            currency: p.currency,
            how: p.how,
            lines,
            changes,
            odd: odd.into_iter().filter(|o| o.1).map(|o| o.0).collect(),
            raised: too_high,
        });
    }
    // Far above what the others pay, which is often a slip of the keyboard.
    let mut nets: Vec<i64> = items.iter().map(|i| i.net_minor).filter(|n| *n > 0).collect();
    nets.sort_unstable();
    if let Some(middle) = nets.get(nets.len() / 2).copied().filter(|_| nets.len() >= 10) {
        // A price that is asked about by itself, or was, does not make its bill large as well.
        let known =
            |i: &NewItem| -> i64 { i.raised.iter().map(|r| r.price_minor).chain(i.memberships.iter().filter_map(|m| raised.settled.get(m).copied())).sum() };
        let large =
            |i: &&mut NewItem| i.net_minor - known(i) > middle * 10 && i.previous_minor * 2 < i.net_minor && !i.changes.iter().any(|c| c.kind == "yearly");
        let mut found: Vec<&mut NewItem> = items.iter_mut().filter(large).collect();
        if !found.is_empty() {
            let right = slips::confirmed(db, club.id, &found.iter().map(|i| i.account_id).collect::<Vec<_>>()).await?;
            found.retain(|i| right.get(&i.account_id).is_none_or(|most| i.net_minor > *most));
        }
        found.into_iter().for_each(|i| i.odd.push("large"));
    }
    Ok(items)
}

/// How much of each bill credit pays, in the order in which they are billed.
async fn use_up(db: &mut PgConnection, items: &mut [NewItem]) -> Result<()> {
    let accounts: HashSet<Uuid> = items.iter().filter(|i| i.total_minor > 0).map(|i| i.account_id).collect();
    let mut has = invoices::usable(db, &accounts.into_iter().collect::<Vec<_>>()).await?;
    items.sort_by_key(|i| (i.group_no, i.account_id, i.id));
    for i in items.iter_mut().filter(|i| i.total_minor > 0 || i.credit_minor > 0) {
        let theirs = has.entry(i.account_id).or_default();
        i.credit_used_minor = theirs.bill(i.total_minor, i.credit_minor);
        // They are charged while the club holds money of theirs. That is looked at before anything else.
        if theirs.waits > 0 && i.total_minor > i.credit_used_minor {
            i.waits_minor = theirs.waits;
            i.odd.insert(0, "waits");
        }
    }
    Ok(())
}

/// Payers who share a membership get the same number, since they are billed together.
fn groups(due: &BTreeMap<Key, Due>) -> HashMap<Key, i32> {
    let mut of: HashMap<Key, i32> = HashMap::new();
    let mut by_membership: HashMap<Uuid, i32> = HashMap::new();
    let mut next = 0;
    for (key, d) in due {
        let met: HashSet<i32> = d.memberships.iter().filter_map(|m| by_membership.get(m).copied()).collect();
        let number = met.iter().copied().min().unwrap_or_else(|| {
            next += 1;
            next
        });
        if met.len() > 1 {
            for n in of.values_mut().chain(by_membership.values_mut()).filter(|n| met.contains(n)) {
                *n = number;
            }
        }
        of.insert(*key, number);
        by_membership.extend(d.memberships.iter().map(|m| (*m, number)));
    }
    of
}

/// Fills in a run that was asked for. Doing it twice changes nothing.
pub async fn preview(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let row: Option<(Uuid, NaiveDate, String, Option<Uuid>)> =
        sqlx::query_as("SELECT club_id, period_start, kind, rest_of FROM billing.run WHERE id = $1 AND state = 'previewing' FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((club, month, kind, rest_of)) = row else { return Ok(()) };
    if half_written(&mut tx, club).await? {
        sqlx::query("UPDATE billing.run SET state = 'failed', failure = $2, updated_at = now(), version = version + 1 WHERE id = $1")
            .bind(id)
            .bind(HALF_WRITTEN)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(());
    }
    let club = settings::to_bill(&mut tx, club).await?;
    let found = async {
        let items = Box::pin(work_out(&mut tx, &club, month, kind == "compare", NewPayers::Made)).await?;
        let mut items = if rest_of.is_some() { by_itself::only_the_rest(&mut tx, &club, month, items).await? } else { items };
        // A run that is only compared with another system uses nothing.
        if kind == "bill" {
            use_up(&mut tx, &mut items).await?;
        }
        Ok(items)
    };
    let items = match found.await {
        Ok(items) => items,
        Err(e) => {
            tx.rollback().await?;
            sqlx::query("UPDATE billing.run SET state = 'failed', failure = 'The month could not be worked out. Nothing was billed.', updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'previewing'")
                .bind(id)
                .execute(&app.pool)
                .await?;
            return Err(e);
        }
    };
    for some in items.chunks(1000) {
        sqlx::query(
            "INSERT INTO billing.run_item (id, run_id, account_id, method_id, group_no, memberships, in_part, net_minor, tax_minor, total_minor, credit_minor, credit_used_minor, waits_minor, previous_minor, currency, how, lines, changes, odd, raised)
             SELECT id, $1, account_id, method_id, group_no, ARRAY(SELECT jsonb_array_elements_text(memberships)::uuid), ARRAY(SELECT jsonb_array_elements_text(in_part)::uuid), net_minor, tax_minor, total_minor, credit_minor, CASE WHEN $3 THEN credit_used_minor END, waits_minor, previous_minor, currency, how, lines, changes,
               ARRAY(SELECT jsonb_array_elements_text(odd)), raised
             FROM jsonb_to_recordset($2) AS x(id uuid, account_id uuid, method_id uuid, group_no int, memberships jsonb, in_part jsonb, net_minor bigint, tax_minor bigint, total_minor bigint, credit_minor bigint, credit_used_minor bigint, waits_minor bigint, previous_minor bigint, currency text,
               how text, lines jsonb, changes jsonb, odd jsonb, raised jsonb)",
        )
        .bind(id)
        .bind(serde_json::to_value(some)?)
        .bind(kind == "bill")
        .execute(&mut *tx)
        .await?;
        stops::here().await;
    }
    sqlx::query("UPDATE billing.run SET state = 'ready', previewed_at = now(), updated_at = now(), version = version + 1 WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    stops::here().await;
    tx.commit().await?;
    Ok(())
}

/// Bills and charges whoever is left in a run. False when time ran out before the end.
/// Only one worker is at a run. Another one leaves it alone.
pub async fn bill(app: &App, id: Uuid, deadline: Option<Instant>) -> Result<bool> {
    Ok(go_on(app, id, deadline).await == Pass::Through)
}

/// The same as a job, which leaves a run alone until it is time to try it again.
pub async fn next_try(app: &App, id: Uuid, deadline: Option<Instant>) -> Pass {
    match tries::waits_until(app, id).await {
        Ok(Some(at)) => Pass::Again(at),
        // Without an answer the try itself finds out what is wrong.
        Ok(None) | Err(_) => go_on(app, id, deadline).await,
    }
}

/// How far one try came.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// Nobody is left, or the run was paused.
    Through,
    /// Time ran out, and the rest can be done at once.
    Late,
    /// Somebody else is at the run or something went wrong, and somebody is left. The next try has to wait a little.
    Again(DateTime<Utc>),
}

/// One try at a run. What went wrong is in the log, and never looks like the end of the run.
pub async fn go_on(app: &App, id: Uuid, deadline: Option<Instant>) -> Pass {
    let soon = || Pass::Again(Utc::now() + tries::SOON);
    let went = match tries::take(app, id).await {
        Ok(Some(mut mine)) => {
            // Named by its type, or the compiler gives up on how deep everything below goes.
            let going: Pin<Box<dyn Future<Output = Result<Pass>> + Send + '_>> = Box::pin(bill_alone(app, id, deadline, &mut mine));
            let went = going.await;
            mine.let_go().await;
            went
        }
        Ok(None) => {
            tracing::info!(run = %id, "somebody else is at this billing run");
            Ok(soon())
        }
        Err(e) => Err(e),
    };
    let went = went.unwrap_or_else(|e| {
        tracing::error!(run = %id, error = %e, "a try at a billing run did not end well");
        soon()
    });
    if !matches!(went, Pass::Again(_)) {
        return went;
    }
    match tries::somebody_left(app, id).await {
        Ok(false) => Pass::Through,
        Ok(true) => went,
        Err(e) => {
            tracing::error!(run = %id, error = %e, "nobody knows whether anybody is left in a billing run");
            went
        }
    }
}

async fn bill_alone(app: &App, id: Uuid, deadline: Option<Instant>, mine: &mut tries::Mine) -> Result<Pass> {
    if !mine.begin(app).await? {
        return Ok(Pass::Through);
    }
    let missed = match Box::pin(go_through(app, id, deadline, mine)).await {
        Ok(End::Through) => return Ok(Pass::Through),
        Ok(End::Late) => {
            mine.late(app).await?;
            return Ok(Pass::Late);
        }
        Ok(End::Missed(missed)) => missed,
        Err(e) => {
            tracing::error!(run = %id, error = %e, "a billing run could not go on");
            tries::Missed { why: tries::words(&e), often: false }
        }
    };
    // Without a time the run waits for a person.
    Ok(mine.not_done(app, missed).await?.map_or(Pass::Through, Pass::Again))
}

enum End {
    Through,
    Late,
    Missed(tries::Missed),
}

async fn go_through(app: &App, id: Uuid, deadline: Option<Instant>, mine: &mut tries::Mine) -> Result<End> {
    let row: Option<(Uuid, NaiveDate, Value)> = sqlx::query_as("SELECT club_id, period_start, started_by FROM billing.run WHERE id = $1 AND state = 'running'")
        .bind(id)
        .fetch_optional(&app.pool)
        .await?;
    let Some((club, month, actor)) = row else { return Ok(End::Through) };
    // Who decided that Harbor starts it stands on the run, and not on every bill.
    let actor = if actor["kind"] == "harbor" { harbor() } else { actor };
    let record = match on_record::begin(app, club, month, id, false).await? {
        Ok(record) => record,
        Err(mark) => {
            Box::pin(by_itself::stand_still(app, club, id, mark)).await?;
            return Ok(End::Through);
        }
    };
    let mut missed: Option<tries::Missed> = None;
    // Any charge that was saved before a stop, and never asked for or never heard back.
    let loose: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = $1 AND p.state = 'sent' ORDER BY p.created_at, p.id",
    )
    .bind(id)
    .fetch_all(&app.pool)
    .await?;
    record.asks(&loose).await?;
    if let Err(e) = Box::pin(payments::loose_ends(app, club, Some(id))).await {
        missed = Some(tries::Missed { why: tries::words(&e), often: false });
    }
    let club = {
        let mut db = app.pool.acquire().await?;
        settings::to_bill(&mut db, club).await?
    };
    let run = Run { app, id, club: &club, month, actor: &actor, deadline, record: &record };
    // Whoever something went wrong with waits for the next try, so nobody else waits for them.
    let (mut groups, mut bills): (Vec<i32>, Vec<Uuid>) = Default::default();
    let mut cut_off = 0;
    loop {
        mine.still().await?;
        // One that was billed and not charged is on its own. The others go by group.
        // A payer with two ways to pay gets one bill after the other, so credit pays the one it did in the preview.
        // Whoever the provider refused before is asked for once nobody else is left, so that they stop nobody else a second time.
        let mut work: Vec<(bool, i32, Option<Uuid>)> = sqlx::query_as(
            "SELECT DISTINCT EXISTS (SELECT 1 FROM billing.untried u WHERE u.run_item_id = run_item.id), group_no, CASE WHEN state = 'invoiced' THEN id END FROM billing.run_item WHERE run_id = $1 AND state IN ('new', 'invoiced')
               AND (first OR NOT (SELECT first_only FROM billing.run WHERE id = $1)) AND NOT (state = 'new' AND group_no = ANY($2)) AND id <> ALL($3)
               AND NOT (state = 'new' AND EXISTS (SELECT 1 FROM billing.run_item o WHERE o.run_id = $1 AND o.account_id = run_item.account_id AND o.state = 'new' AND o.group_no < run_item.group_no
                 AND o.group_no <> ALL($2) AND (o.first OR NOT (SELECT first_only FROM billing.run WHERE id = $1)))) ORDER BY 1, 2 LIMIT 200",
        )
        .bind(id)
        .bind(&groups)
        .bind(&bills)
        .fetch_all(&app.pool)
        .await?;
        if work.is_empty() {
            break;
        }
        let others = work.iter().filter(|w| !w.0).count();
        if others > 0 {
            work.truncate(others);
        }
        let mut todo = work.into_iter();
        let mut doing: FuturesUnordered<_> = todo.by_ref().take(AT_ONCE).map(|(_, group, invoiced)| run.one_noted(group, invoiced)).collect();
        let mut end = None;
        while let Some(went) = doing.next().await {
            // Nothing here waits for the database: while it did, nobody would go on with the others, and they hold the connections.
            match went {
                Went::On(misses) if misses.is_empty() => cut_off = 0,
                Went::On(misses) => {
                    for (m, noted) in misses {
                        cut_off = if tries::is_cut_off(&m.why) { cut_off + 1 } else { 0 };
                        match m.item {
                            Some(item) => bills.push(item),
                            None => groups.push(m.group),
                        }
                        if let Some(this) = noted {
                            let often = this.often || missed.is_some_and(|b| b.often);
                            missed = Some(tries::Missed { often, ..this });
                        }
                    }
                    // Without the database everybody else would only fail as well.
                    if cut_off >= 3 {
                        end.get_or_insert(End::Through);
                    }
                }
                Went::Paused => _ = end.get_or_insert(End::Through),
                Went::Late => _ = end.get_or_insert(End::Late),
            }
            // After an end nobody new is begun, and the ones being charged are heard out.
            if let (None, Some((_, group, invoiced))) = (&end, todo.next()) {
                doing.push(run.one_noted(group, invoiced));
            }
        }
        match (end, missed) {
            (None, _) => {}
            (Some(End::Late), _) => return Ok(End::Late),
            (_, Some(missed)) => return Ok(End::Missed(missed)),
            (Some(end), None) => return Ok(end),
        }
    }
    if let Some(missed) = missed {
        return Ok(End::Missed(missed));
    }
    sqlx::query("UPDATE billing.run SET failure = NULL, version = version + 1 WHERE id = $1 AND state = 'running' AND failure IS NOT NULL")
        .bind(id)
        .execute(&app.pool)
        .await?;
    if !first_done(app, id).await? {
        close(app, id).await?;
    }
    Ok(End::Through)
}

/// Pauses a run once its first group is billed and others are left.
async fn first_done(app: &App, id: Uuid) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    let paused: Option<i32> = sqlx::query_scalar(
        "UPDATE billing.run SET state = 'paused', first_only = false, updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'running' AND first_only
           AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND state = 'new' AND NOT first) RETURNING version",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(version) = paused {
        event(&mut tx, &harbor(), "billing_run.first_done", ("billing_run", id), version, json!({})).await?;
    }
    stops::here().await;
    tx.commit().await?;
    Ok(paused.is_some())
}

/// Ends a run once nobody in it is waiting to be billed or asked.
async fn close(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let done: Option<i32> = sqlx::query_scalar(
        "UPDATE billing.run SET state = 'done', failure = NULL, finished_at = now(), updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'running'
           AND NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND state IN ('new', 'invoiced', 'charging')) RETURNING version",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(version) = done {
        let check = Box::pin(check::check(&mut tx, id)).await?;
        sqlx::query("UPDATE billing.run SET left_over = $2, left_who = $3 WHERE id = $1")
            .bind(id)
            .bind(check.left_over() as i32)
            .bind(check.left_who())
            .execute(&mut *tx)
            .await?;
        event(&mut tx, &harbor(), "billing_run.finished", ("billing_run", id), version, json!({})).await?;
    }
    stops::here().await;
    tx.commit().await?;
    Ok(())
}

/// Why a run paused by itself.
const TROUBLE: &str =
    "Several payments in a row did not work for the same reason, and it does not look like the members' fault. Look at the payment provider, then go on.";

/// Pauses the run a payment is in when the trouble does not lie with the payers: the last five
/// charges met a problem of the provider or got no answer, or half of the last twenty were turned
/// down with one and the same code that is not a lack of money. What was charged since the run last went on counts.
pub async fn pause_on_trouble(app: &App, payment: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let paused: Option<(Uuid, i32)> = sqlx::query_as(
        "UPDATE billing.run r SET state = 'paused', failure = $2, refused = false, updated_at = now(), version = r.version + 1
         WHERE (r.state = 'running' OR (r.state = 'paused' AND r.refused)) AND r.id = (SELECT i.run_id FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE p.id = $1)
           AND EXISTS (SELECT 1 FROM billing.run_item i WHERE i.run_id = r.id AND (i.state IN ('new', 'invoiced') OR (i.state = 'declined'
             AND EXISTS (SELECT 1 FROM billing.payment p JOIN billing.payment_failure f ON f.payment_id = p.id AND f.kind = 'refused' WHERE p.run_item_id = i.id AND p.state = 'missed')
             AND NOT EXISTS (SELECT 1 FROM billing.untried u WHERE u.run_item_id = i.id AND u.why = 'alike'))))
           AND (SELECT count(*) FILTER (WHERE x.n <= 5 AND x.theirs) >= 5 OR max(x.alike) >= 10 FROM (
             SELECT l.n, l.theirs, count(l.code) OVER (PARTITION BY l.code) AS alike FROM (
               SELECT row_number() OVER (ORDER BY p.id DESC) AS n, coalesce(p.state = 'unknown' OR f.next = 'nobodys_fault' OR f.kind = 'refused', false) AS theirs, CASE WHEN p.state = 'declined' AND f.next <> 'nobodys_fault' AND f.cause <> 'no_money' THEN f.code END AS code
               FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id LEFT JOIN billing.payment_failure f ON f.payment_id = p.id
               WHERE i.run_id = r.id AND p.state <> 'sent' AND p.created_at >= r.updated_at ORDER BY p.id DESC LIMIT 20) l) x)
         RETURNING r.id, r.version",
    )
    .bind(payment)
    .bind(TROUBLE)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((run, version)) = paused {
        tracing::warn!(%run, "a billing run paused because its payments met the same trouble");
        event(&mut tx, &harbor(), "billing_run.trouble", ("billing_run", run), version, json!({})).await?;
        refusals::alike(&mut tx, run).await?;
    } else {
        // An answer to a question from before the run paused is one of those alike too.
        let late: Option<Uuid> = sqlx::query_scalar(
            "SELECT r.id FROM billing.run r WHERE r.state = 'paused' AND r.failure = $2 AND r.id = (SELECT i.run_id FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id
                 JOIN billing.payment_failure f ON f.payment_id = p.id AND f.kind = 'refused' WHERE p.id = $1 AND p.state = 'missed') FOR UPDATE",
        )
        .bind(payment)
        .bind(TROUBLE)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(run) = late {
            refusals::alike(&mut tx, run).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Ends the run a payment was in, when that was the last one waiting.
pub async fn close_for(app: &App, payment: Uuid) -> Result<()> {
    let run: Option<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id JOIN billing.run r ON r.id = i.run_id WHERE p.id = $1 AND r.state = 'running'
           AND NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced', 'charging'))",
    )
    .bind(payment)
    .fetch_optional(&app.pool)
    .await?;
    if let Some(run) = run { close(app, run).await } else { Ok(()) }
}

/// Writes down in which runs nothing happens, so that the hours in which Harbor was off do not count as standing still. Whoever holds
/// a run is at it.
pub async fn see_still(app: &App) -> Result<()> {
    let sql = "INSERT INTO billing.run_work AS w (run_id, tries, waiting, still_since)
         SELECT r.id, 0, 0, now() FROM billing.run r LEFT JOIN billing.run_work k ON k.run_id = r.id
           CROSS JOIN LATERAL (SELECT greatest(r.updated_at, max(i.updated_at)) AS at FROM billing.run_item i WHERE i.run_id = r.id) moved
         WHERE r.state IN ('previewing', 'running') AND moved.at < now() - interval '10 minutes' AND (k.still_since IS NULL OR k.still_since < moved.at)
         ORDER BY r.id FOR KEY SHARE OF r SKIP LOCKED
       ON CONFLICT (run_id) DO UPDATE SET still_since = excluded.still_since";
    sqlx::query(sql).execute(&app.pool).await?;
    Ok(())
}

/// Goes on with runs nobody is at, because the program stopped or something went wrong. A run that only
/// waits for a payment is left alone until it is time to ask about it.
pub async fn carry_on(app: &App) -> Result<()> {
    if let Err(e) = see_still(app).await {
        tracing::error!(error = %e, "could not write down in which billing runs nothing happens");
    }
    // Whoever works a month out holds the run until it is done.
    let previews: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.run WHERE state = 'previewing' FOR UPDATE SKIP LOCKED").fetch_all(&app.pool).await?;
    for id in previews {
        app.start(Job::Preview(id)).await?;
    }
    let open: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM billing.run r WHERE r.state = 'running' AND NOT EXISTS (SELECT 1 FROM billing.run_work WHERE run_id = r.id AND next_at > now()) AND (
           EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced'))
           OR NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state = 'charging')
           OR EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.payment p ON p.run_item_id = i.id WHERE i.run_id = r.id AND i.state = 'charging' AND p.state = 'sent'
             AND p.created_at <= now() - interval '10 minutes'
             AND NOT EXISTS (SELECT 1 FROM billing.provider_ask k WHERE k.subject_id = p.id AND k.created_at > now() - interval '10 minutes')))
         ORDER BY r.id",
    )
    .fetch_all(&app.pool)
    .await?;
    for id in open {
        if tries::nobody_at(app, id).await? {
            app.start(Job::Bill(id)).await?;
        }
    }
    Ok(())
}

enum Went {
    /// With whatever went wrong, and what the run says about it.
    On(Vec<(Miss, Option<tries::Missed>)>),
    Paused,
    Late,
}

/// Something went wrong at a group that is not billed yet, or at one bill.
struct Miss {
    group: i32,
    item: Option<Uuid>,
    why: Error,
}

struct Run<'a> {
    app: &'a App,
    id: Uuid,
    club: &'a Club,
    month: NaiveDate,
    actor: &'a Value,
    deadline: Option<Instant>,
    record: &'a on_record::Writing<'a>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    account_id: Uuid,
    method_id: Option<Uuid>,
    memberships: Vec<Uuid>,
    net_minor: i64,
    tax_minor: i64,
    /// What the preview said is charged, and what credit pays.
    charged_minor: Option<i64>,
    credit_used_minor: Option<i64>,
    how: String,
    #[sqlx(json)]
    lines: Vec<RunLine>,
}

impl Row {
    fn key(&self) -> Key {
        (self.account_id, self.method_id)
    }
}

/// The lines of each membership with who pays them and with what, in an order of their own, to tell whether anything changed.
fn compared<'a>(lines: impl Iterator<Item = (Key, &'a RunLine)>) -> HashMap<Uuid, Vec<String>> {
    let mut out: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (key, l) in lines {
        let text = format!("{key:?} {} {:?} {} {:?} {:?}", l.description, l.detail, l.amount_minor, l.from, l.to);
        out.entry(l.membership_id.unwrap_or_default()).or_default().push(text);
    }
    out.values_mut().for_each(|l| l.sort());
    out
}

impl Run<'_> {
    /// One payer or group, with what went wrong written down.
    async fn one_noted(&self, group: i32, invoiced: Option<Uuid>) -> Went {
        let misses = match self.one(group, invoiced).await {
            Ok(misses) => misses,
            Err(end) => return end,
        };
        let mut noted = Vec::new();
        for m in misses {
            let missed = Box::pin(self.missed(&m)).await;
            noted.push((m, missed));
        }
        Went::On(noted)
    }

    /// What went wrong at one payer or group. Otherwise the end that the run came to.
    async fn one(&self, group: i32, invoiced: Option<Uuid>) -> std::result::Result<Vec<Miss>, Went> {
        if self.deadline.is_some_and(|d| Instant::now() > d) {
            return Err(Went::Late);
        }
        let miss = |item, why| Miss { group, item, why };
        let items = match invoiced {
            Some(item) => {
                let state: sqlx::Result<String> =
                    sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1").bind(self.id).fetch_one(&self.app.pool).await;
                match state {
                    Ok(state) if state == "running" => vec![item],
                    Ok(_) => return Err(Went::Paused),
                    Err(e) => return Ok(vec![miss(Some(item), e.into())]),
                }
            }
            // Boxed, as is each step below, since together they are more than a thread's stack should hold.
            None => match Box::pin(self.invoice(group)).await {
                Ok(Some(items)) => items,
                Ok(None) => return Err(Went::Paused),
                Err(e) => return Ok(vec![miss(None, e)]),
            },
        };
        let mut misses = Vec::new();
        for item in items {
            if let Err(e) = Box::pin(self.charge(item)).await {
                misses.push(miss(Some(item), e));
            }
        }
        Ok(misses)
    }

    /// Writes down at the payer what went wrong. A payer it goes wrong with again after somebody looked
    /// at it is left out, so that one payer does not hold up the month. None when they are. Nobody looks at a run that
    /// started by itself, so there a few payers are left out after the last try, as long as others were billed.
    /// A charge that may have been sent stays as it is, and only the provider says what became of it.
    async fn missed(&self, m: &Miss) -> Option<tries::Missed> {
        tracing::error!(run = %self.id, group = m.group, item = ?m.item, error = %m.why, "something went wrong at a payer of a billing run");
        let why = tries::words(&m.why);
        let a_few: sqlx::Result<bool> = sqlx::query_scalar(
            "SELECT r.by_itself AND x.open <= greatest(5, x.all / 20) AND (x.went > 0 OR r.rest_of IS NOT NULL) FROM billing.run r
             CROSS JOIN LATERAL (SELECT count(*) AS all, count(*) FILTER (WHERE state IN ('paid', 'pending', 'billed')) AS went, count(*) FILTER (WHERE state IN ('new', 'invoiced', 'charging')) AS open FROM billing.run_item WHERE run_id = r.id) x WHERE r.id = $1",
        )
        .bind(self.id)
        .fetch_one(&self.app.pool)
        .await;
        let most = if a_few.unwrap_or(false) { tries::MOST - 1 } else { tries::MOST };
        let kept: sqlx::Result<Vec<(i32, String)>> = sqlx::query_as(
            "UPDATE billing.run_item SET note = $4, tries = tries + 1, updated_at = now(), held_back = held_back OR (state = 'invoiced' AND tries >= $5),
               state = CASE WHEN tries < $5 OR state = 'charging' THEN state WHEN state = 'new' THEN 'held' ELSE 'declined' END
             WHERE run_id = $1 AND CASE WHEN $3::uuid IS NULL THEN group_no = $2 AND state = 'new' ELSE id = $3 AND state IN ('invoiced', 'charging') END RETURNING tries, state",
        )
        .bind(self.id)
        .bind(m.group)
        .bind(m.item)
        .bind(why)
        .bind(most)
        .fetch_all(&self.app.pool)
        .await;
        match kept {
            Ok(kept) if !kept.iter().any(|(_, state)| ["new", "invoiced"].contains(&state.as_str())) => None,
            Ok(kept) => Some(tries::Missed { why, often: kept.iter().any(|(tries, _)| *tries >= tries::MOST) }),
            Err(e) => {
                tracing::error!(run = %self.id, error = %e, "what went wrong could not be written down");
                Some(tries::Missed { why, often: false })
            }
        }
    }

    /// Sets a group aside with the reason.
    async fn aside(&self, tx: &mut PgConnection, items: &[Row], state: &str, note: &str) -> Result<()> {
        let ids: Vec<Uuid> = items.iter().map(|i| i.id).collect();
        sqlx::query("UPDATE billing.run_item SET state = $2, note = $3, credit_used_minor = 0, updated_at = now() WHERE id = ANY($1)")
            .bind(ids)
            .bind(state)
            .bind(note)
            .execute(tx)
            .await?;
        Ok(())
    }

    /// Writes down what is billed after all, when some of a payer's memberships or fees are left out.
    async fn shrink(&self, tx: &mut PgConnection, i: &Row, lines: &[RunLine], bill: &Bill, out: &LeftOut) -> Result<()> {
        let priced = &bill.priced;
        let mut gone: Vec<BillChange> = Vec::new();
        for l in &i.lines {
            // What was to go back as credit was never on the bill.
            let net = if l.to_credit { 0 } else { l.net_minor };
            let waived = l.booking_id.is_some_and(|b| !lines.iter().any(|x| x.booking_id == Some(b)));
            if !waived && !l.membership_id.is_some_and(|m| out.contains_key(&m)) {
                continue;
            }
            match gone.iter_mut().find(|g| g.membership_id == l.membership_id) {
                Some(g) => g.amount_minor -= net,
                None => {
                    gone.push(BillChange {
                        kind: "left_out".into(),
                        membership_id: l.membership_id,
                        plan: l.description.clone(),
                        person: None,
                        amount_minor: -net,
                    });
                }
            }
        }
        // Tax that is part of the price is taken out of the sum, which can move a cent between lines.
        let off = priced.net - i.net_minor - gone.iter().map(|g| g.amount_minor).sum::<i64>();
        if let Some(last) = gone.last_mut() {
            last.amount_minor += off;
        }
        sqlx::query("UPDATE billing.run_item SET lines = $2, changes = changes || $3, net_minor = $4, tax_minor = $5, total_minor = $6, credit_minor = $7 WHERE id = $1")
            .bind(i.id)
            .bind(serde_json::to_value(lines)?)
            .bind(serde_json::to_value(gone)?)
            .bind(priced.net)
            .bind(priced.tax)
            .bind(priced.total())
            .bind(bill.credit())
            .execute(tx)
            .await?;
        Ok(())
    }

    /// Whether somebody would be charged more than the preview said, because their credit was used for something else since.
    async fn costs_more(&self, tx: &mut PgConnection, items: &[Row], due: &BTreeMap<Key, Due>, rates: &Rates) -> Result<bool> {
        if !items.iter().any(|i| i.credit_used_minor.is_some_and(|c| c > 0)) {
            return Ok(false);
        }
        let mut has = invoices::usable(tx, &items.iter().map(|i| i.account_id).collect::<Vec<_>>()).await?;
        Ok(items.iter().any(|i| {
            let Some(bill) = due.get(&i.key()).map(|d| d.bill(rates, self.club)) else { return false };
            let total = bill.priced.total();
            let charged = total - has.entry(i.account_id).or_default().bill(total, bill.credit());
            i.charged_minor.is_some_and(|said| charged > said)
        }))
    }

    /// Bills everyone in a group in one transaction. None when the run was paused.
    async fn invoice(&self, group: i32) -> Result<Option<Vec<Uuid>>> {
        let mut tx = self.app.pool.begin().await?;
        not_long(&mut tx).await?;
        // Before anything is held, because an import holds the same rows after this.
        let half = half_written(&mut tx, self.club.id).await?;
        // Held shared, so a pause waits for the payers being worked on and stops before the next.
        let state: String = sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1 FOR SHARE").bind(self.id).fetch_one(&mut *tx).await?;
        if state != "running" {
            return Ok(None);
        }
        // Another worker may have this group, and then waiting here finds nothing left of it.
        let items: Vec<Row> = sqlx::query_as(
            "SELECT id, account_id, method_id, memberships, net_minor, tax_minor, total_minor - credit_used_minor AS charged_minor, credit_used_minor, how, lines FROM billing.run_item WHERE run_id = $1 AND group_no = $2 AND state = 'new' ORDER BY account_id, id FOR UPDATE",
        )
        .bind(self.id)
        .bind(group)
        .fetch_all(&mut *tx)
        .await?;
        if items.is_empty() {
            return Ok(Some(Vec::new()));
        }
        if half {
            // The preview may have seen the same half, so nothing would look different from it.
            self.aside(&mut tx, &items, "held", HALF_WRITTEN).await?;
            tx.commit().await?;
            return Ok(Some(Vec::new()));
        }
        let mut held = HashMap::new();
        for i in &items {
            held.insert(i.account_id, hold(&mut tx, i.account_id).await?);
        }
        let memberships: Vec<Uuid> = items.iter().flat_map(|i| i.memberships.iter().copied()).collect::<HashSet<_>>().into_iter().collect();
        let bookings: Vec<Uuid> = items.iter().flat_map(|i| i.lines.iter().filter_map(|l| l.booking_id)).collect();
        fees::hold_people(&mut tx, &memberships, &bookings).await?;
        sqlx::query("SELECT id FROM memberships.membership WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&memberships).execute(&mut *tx).await?;
        // From here on nobody takes over or goes back until this is saved, so the answer stays true.
        sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
        let mut left_out = LeftOut::new();
        let mut not_ours: HashMap<Uuid, &'static str> = HashMap::new();
        for i in &items {
            let why = if !may_charge(&mut tx, i.account_id).await? {
                NOT_OURS
            } else if let Some(why) = said_paid::there(&mut tx, i.account_id).await? {
                why
            } else {
                continue;
            };
            not_ours.insert(i.account_id, why);
            left_out.extend(i.memberships.iter().map(|m| (*m, ("held", why))));
        }
        let club = self.club;
        let owed = Box::pin(owed::owed(&mut tx, club.id, self.month, Since::LastBilled, Some(&memberships))).await?;
        let days: Vec<&Owed> = owed.iter().collect();
        for at in in_part::open(&mut tx, &days).await?.into_keys() {
            left_out.entry(days[at].membership_id).or_insert(("held", in_part::WAITS));
        }
        let ways = Ways::read(&mut tx, club.id, &memberships).await?;
        let fixes = Box::pin(corrections::work_out(&mut tx, club, Some(&memberships))).await?.fixes;
        let paying = payers(&mut tx, club, &owed, Before::Bills(&fixes)).await?;
        let mut due = dues(&owed, &paying, &books(&mut tx, club.id).await?, &ways, club);
        let still: HashSet<Uuid> = owed.iter().map(|o| o.membership_id).chain(fixes.iter().map(|f| f.membership_id)).collect();
        for f in fixes {
            due.entry(ways.of(f.membership_id, f.account_id)).or_default().add(f);
        }
        let rates = settings::rates(&mut tx, club.id, self.month).await?;
        // Only what somebody looked at is billed. Anything else waits for the next preview.
        let now: Vec<(Key, Vec<RunLine>)> = due.iter().map(|(a, d)| (*a, d.shown(&d.bill(&rates, club)))).collect();
        let now = compared(now.iter().flat_map(|(a, lines)| lines.iter().map(move |l| (*a, l))));
        let seen = compared(items.iter().flat_map(|i| i.lines.iter().map(move |l| (i.key(), l))));
        for m in memberships.iter().filter(|m| now.get(m) != seen.get(m)) {
            let why = if still.contains(m) { ("held", CHANGED) } else { ("gone", "Nothing is owed for this month any more.") };
            left_out.entry(*m).or_insert(why);
        }
        due.values_mut().for_each(|d| d.without(&left_out));
        due.retain(|_, d| !d.memberships.is_empty());
        // A fee that was let go, or changed, since the preview is left out by itself. A new one waits for the next preview.
        let seen: HashMap<Uuid, (Key, i64)> =
            items.iter().flat_map(|i| i.lines.iter().filter_map(|l| Some((l.booking_id?, (i.key(), l.amount_minor))))).collect();
        let mut waived: HashMap<Key, (&str, &str)> = HashMap::new();
        if !bookings.is_empty() {
            let open = fees::open(&mut tx, club.id, Which { bookings: Some(&bookings), hold: true, ..Which::default() }).await?;
            let mut billed: HashSet<Uuid> = HashSet::new();
            let mut other_way: HashSet<Uuid> = HashSet::new();
            for (account, f) in fees::with_payers(&mut tx, club, open).await? {
                let Some((key, amount)) = seen.get(&f.booking_id) else { continue };
                if (key.0, *amount) != (account, f.amount_minor) || not_ours.contains_key(&account) {
                    continue;
                }
                if *key == ways.usual(account) {
                    billed.insert(f.booking_id);
                    due.entry(*key).or_default().lines.push((Part::Fee, f.line(club)));
                } else {
                    other_way.insert(f.booking_id);
                }
            }
            for (booking, (key, _)) in seen.iter().filter(|(b, _)| !billed.contains(b)) {
                let why = if let Some(why) = not_ours.get(&key.0) {
                    ("held", *why)
                } else if other_way.contains(booking) {
                    ("held", CHANGED)
                } else {
                    ("gone", "A fee is not owed any more.")
                };
                waived.insert(*key, why);
            }
        }
        let same_tax = |i: &Row| {
            let p = due.get(&i.key()).map(|d| d.bill(&rates, club).priced).unwrap_or_default();
            waived.contains_key(&i.key()) || i.memberships.iter().any(|m| left_out.contains_key(m)) || (p.net == i.net_minor && p.tax == i.tax_minor)
        };
        let stop =
            if !items.iter().all(same_tax) || due.keys().any(|k| !items.iter().any(|i| i.key() == *k)) || self.costs_more(&mut tx, &items, &due, &rates).await?
            {
                Some(CHANGED)
            } else if due.values().any(|d| d.net() < 0) {
                Some("This comes to less than zero. Look at the prices.")
            } else {
                None
            };
        if let Some(note) = stop {
            self.aside(&mut tx, &items, "held", note).await?;
            tx.commit().await?;
            return Ok(Some(Vec::new()));
        }
        for o in &owed {
            if !left_out.contains_key(&o.membership_id) {
                owed::billed(&mut tx, o, club, &rates).await?;
            }
        }
        stops::here().await;
        let mut out = Vec::new();
        let mut waiting: HashSet<Uuid> = HashSet::new();
        for i in &items {
            let reason = i.memberships.iter().find_map(|m| left_out.get(m).copied()).or_else(|| waived.get(&i.key()).copied());
            let reason = reason.map(|(state, why)| {
                let why = match why {
                    _ if not_ours.contains_key(&i.account_id) => why,
                    SAID_PAID => said_paid::SHARES,
                    NOT_OURS | PAID_THERE => PART_NOT_OURS,
                    _ => why,
                };
                (state, why)
            });
            let d = match (due.remove(&i.key()), reason) {
                (None, Some((state, note))) => {
                    self.aside(&mut tx, std::slice::from_ref(i), state, note).await?;
                    waiting.extend(&i.memberships);
                    continue;
                }
                (d, _) => d.unwrap_or_default(),
            };
            let bill = d.bill(&rates, club);
            if reason.is_some() {
                self.shrink(&mut tx, i, &d.shown(&bill), &bill, &left_out).await?;
            }
            for f in &d.fixes {
                corrections::record(&mut tx, self.id, f, bill.how(f)).await?;
            }
            // First, so that the bill is paid from it.
            let back = if bill.back.is_empty() {
                None
            } else {
                Some(Box::pin(invoices::give_back(&mut tx, club, &held[&i.account_id], bill.back, self.id, self.actor)).await?)
            };
            let (lines, priced) = (bill.lines, bill.priced);
            let (state, invoice, note, used) = if priced.total() == 0 {
                ("nothing", None, back.map(|_| "Kept as account credit."), 0)
            } else {
                let (from, to) = (lines.iter().filter_map(|l| l.period).map(|p| p.0).min(), lines.iter().filter_map(|l| l.period).map(|p| p.1).max());
                let new = New { lines, due_on: None, period: from.zip(to), run_id: Some(self.id), taxed_on: self.month, actor: self.actor };
                let made = Box::pin(invoices::issue(&mut tx, club, &held[&i.account_id], new)).await?;
                let used = made.total - made.open;
                match (made.open, i.how.as_str()) {
                    (0, _) => ("paid", Some(made.id), Some("Paid from credit."), used),
                    (_, "invoice") => ("billed", Some(made.id), None, used),
                    _ => ("invoiced", Some(made.id), None, used),
                }
            };
            if back.is_some() {
                use_credit(&mut tx, club, &held[&i.account_id], self.actor).await?;
                debts::look(&mut tx, club, i.account_id).await?;
            }
            sqlx::query("UPDATE billing.run_item SET state = $2, invoice_id = $3, note = $4, credit_note_id = $5, credit_used_minor = $6, updated_at = now() WHERE id = $1")
                .bind(i.id)
                .bind(state)
                .bind(invoice)
                .bind(note.or(reason.map(|r| r.1)))
                .bind(back)
                .bind(used)
                .execute(&mut *tx)
                .await?;
            stops::here().await;
            if state == "invoiced" {
                out.push(i.id);
            }
        }
        // Their payer got a bill for something else, so nobody waits in this run with these days. They are on the list by themselves.
        for o in
            owed.iter().filter(|o| matches!(left_out.get(&o.membership_id), Some(("held", CHANGED | in_part::WAITS))) && !waiting.contains(&o.membership_id))
        {
            owed::keep(&mut tx, o, club.id).await?;
        }
        payments::stop_or_refuse(self.app, &mut tx, None).await?;
        tx.commit().await?;
        stops::here().await;
        Ok(Some(out))
    }

    /// Charges one payer for the invoice the run made, or tries again when another payment was in the way.
    async fn charge(&self, item: Uuid) -> Result<()> {
        let mut tx = self.app.pool.begin().await?;
        not_long(&mut tx).await?;
        let account: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.run_item WHERE id = $1").bind(item).fetch_one(&mut *tx).await?;
        let payer = hold(&mut tx, account).await?;
        let row: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT invoice_id, method_id FROM billing.run_item WHERE id = $1 AND (state = 'invoiced' OR (state = 'declined' AND held_back)) FOR UPDATE",
        )
        .bind(item)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((invoice, method)) = row else { return Ok(()) };
        let actor = harbor();
        if use_credit(&mut tx, self.club, &payer, &actor).await? > 0 {
            payments::stop_or_refuse(self.app, &mut tx, Some(account)).await?;
        }
        let open: i64 = sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(invoice).fetch_one(&mut *tx).await?;
        let mut ask = None;
        let mut held_back = false;
        let (state, note) = if open == 0 {
            ("paid", None)
        } else if payer.collect == "invoice" {
            ("billed", None)
        } else if method.is_none() {
            // The preview showed no way to pay, so none is looked for here.
            debts::open(&mut tx, self.club, account).await?;
            ("declined", Some("There is no way to pay on file."))
        } else {
            match begin_charge(&mut tx, &payer, Want { amount: open, invoice: Some(invoice), run_item: Some(item), cause: "run", method, actor: &actor })
                .await?
            {
                Began::Asked(payment, a) => {
                    ask = Some((payment, a));
                    ("charging", None)
                }
                // Nobody turned this down, so it is no debt.
                Began::No(ON_ITS_WAY) => {
                    held_back = true;
                    ("declined", Some("Another payment was still on its way, so this one waits until that has ended."))
                }
                Began::No(why @ (PAID_THERE | SAID_PAID)) => {
                    held_back = true;
                    ("declined", Some(why))
                }
                Began::No(UNREAD) => {
                    held_back = true;
                    ("declined", Some(UNREAD))
                }
                Began::No(NOT_SAVED) => {
                    held_back = true;
                    ("declined", Some("This payment could not be saved, so nothing was taken. Harbor tries it again every day."))
                }
                Began::No(TRIED_TODAY) => {
                    held_back = true;
                    ("declined", Some("This card or account had been tried on the same day already, so this one waits until the day after."))
                }
                // The payer stays as they are, and the run stops for everybody.
                Began::No(REFUSED) => {
                    tx.commit().await?;
                    return refusals::stop_runs(self.app).await;
                }
                Began::No(why) => {
                    debts::open(&mut tx, self.club, account).await?;
                    ("declined", Some(why))
                }
            }
        };
        // Counted from the bill itself, so credit that came since is in it, and going on after a stop counts nothing twice.
        sqlx::query(
            "UPDATE billing.run_item SET state = $2, note = $3, held_back = $4, updated_at = now(),
               credit_used_minor = (SELECT coalesce(sum(amount_minor), 0) FROM billing.settlement WHERE invoice_id = run_item.invoice_id AND kind IN ('credit', 'balance')) WHERE id = $1",
        )
            .bind(item)
            .bind(state)
            .bind(note)
            .bind(held_back)
            .execute(&mut *tx)
            .await?;
        stops::here().await;
        tx.commit().await?;
        stops::here().await;
        self.record.asks(&[ask.as_ref().map_or(invoice, |a| a.0)]).await?;
        stops::here().await;
        if let Some((_, ask)) = ask {
            Box::pin(send(self.app, *ask)).await?;
        }
        Ok(())
    }
}

/// Charges what finished runs billed and could not charge when they met it. What still has to wait
/// stays as it is.
pub async fn held_back(app: &App, club: &Club) -> Result<()> {
    let held: Vec<(Uuid, Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT i.id, r.id, r.period_start FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id
         WHERE r.club_id = $1 AND r.state = 'done' AND i.state = 'declined' AND i.held_back ORDER BY i.id",
    )
    .bind(club.id)
    .fetch_all(&app.pool)
    .await?;
    let Some(&(_, run, month)) = held.last() else { return Ok(()) };
    let record = match on_record::begin(app, club.id, month, run, true).await? {
        Ok(record) => record,
        Err(mark) => return by_itself::nobody_charged(app, club, month, mark).await,
    };
    let actor = harbor();
    let mut went = Ok(());
    for (item, run, month) in held {
        let run = Run { app, id: run, club, month, actor: &actor, deadline: None, record: &record };
        if let Err(e) = payments::unless_asked(run.charge(item).await) {
            tracing::error!(%item, error = %e, "a bill that had to wait could not be charged");
            went = Err(e);
        }
    }
    went
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RunRow {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    /// `bill`, or `compare` for one that is only ever computed.
    pub kind: String,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    /// `previewing`, `ready`, `running`, `paused`, `done`, `dropped` or `failed`.
    pub state: String,
    /// What went wrong. While it is `running`, Harbor tries again by itself.
    pub failure: Option<String>,
    /// When Harbor tries it again after something went wrong. `resume` tries it at once.
    pub tries_again_at: Option<DateTime<Utc>>,
    pub currency: String,
    /// What is billed, with tax.
    pub total_minor: i64,
    /// How much of it is paid from account credit, or from what was paid ahead. Empty in a run that is only compared, and in one that
    /// was made before this was written down.
    pub credit_used_minor: Option<i64>,
    /// What cards and bank accounts are charged after the credit. Whoever is sent an invoice or has no way to pay is not in it, and is
    /// counted apart in `by_how`.
    pub charged_minor: Option<i64>,
    pub payers: i64,
    /// What is worked out and not billed in this run, with tax, and for how many payers. `total_minor` does not have it. Somebody set them
    /// aside, or nothing is owed any more. Before the start it is whoever waits for an answer
    /// about an amount far above the usual. Neither starting nor approving the run is an answer.
    pub not_billed_minor: i64,
    pub not_billed_payers: i64,
    /// Who is in the run and has nothing to pay this month. With `payers` and `not_billed_payers` they are everybody in it.
    pub nothing_to_pay: i64,
    /// Somebody else has to approve it before it can start.
    pub needs_approval: bool,
    pub approved_by: Option<String>,
    /// Whoever worked it out, or made the key that did. They cannot approve it.
    pub worked_out_by: Option<String>,
    pub worked_out_by_id: Option<Uuid>,
    pub started_by: Option<String>,
    /// Who decided that Harbor bills this club by itself, when Harbor started it.
    pub decided_by: Option<String>,
    /// It is billing the first group, and pauses after them.
    pub first_only: bool,
    /// Harbor made it, and starts it at `due_at` when nothing speaks against it.
    pub by_itself: bool,
    pub due_at: Option<DateTime<Utc>>,
    /// The run whose payers it bills, because they were set aside then.
    pub rest_of: Option<Uuid>,
    /// Why Harbor did not start it at its hour, a line for each reason. A person decides.
    pub stopped: Option<String>,
    /// Harbor started it, and it came to far less than last month.
    pub far_below: Option<String>,
    /// How many things somebody has to look at when it ended: who was not billed or did not pay, credit nobody uses, days that changed and booking fees. `checkBillingRun` lists them.
    pub left_over: Option<i32>,
    pub previewed_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
}

/// The groups of run `r` that wait for an answer: an amount is far above the usual and nobody confirmed it, or files of another system
/// say that it is paid. Whoever a later run
/// of the month has billed does not wait any more.
const WAIT: &str = "LEFT JOIN LATERAL (SELECT array_agg(DISTINCT f.group_no) AS groups FROM billing.run_item f WHERE f.run_id = r.id AND r.kind = 'bill'
    AND f.state IN ('new', 'held') AND f.group_no > 0 AND (f.odd && '{large,raised}' AND f.confirmed_at IS NULL OR f.account_id = ANY(ARRAY(SELECT h.account_id FROM billing.held_by_question h WHERE h.club_id = r.club_id)))
    AND NOT EXISTS (SELECT 1 FROM billing.run_item l JOIN billing.run lr ON lr.id = l.run_id WHERE l.account_id = f.account_id AND l.id > f.id AND lr.club_id = r.club_id AND lr.kind = 'bill'
      AND lr.period_start = r.period_start AND l.state NOT IN ('new', 'held', 'gone'))) wait ON true";

/// Whether item `i` waits with its group. They are set aside when the run starts.
const WAITS: &str = "coalesce(i.group_no = ANY(wait.groups) AND (i.state = 'held' OR i.state = 'new' AND r.state = 'ready'), false)";

/// Whether item `i` is not billed in its run.
static APART: LazyLock<String> = LazyLock::new(|| format!("(i.state IN ('held', 'gone') OR {WAITS} OR i.state = 'new' AND {ONLY_IN_PART})"));

/// Whether everything of item `i` waits until somebody says what another system billed of a fixed amount. It has no amount then, and is
/// set aside when the run starts.
pub(super) const ONLY_IN_PART: &str = "(cardinality(i.in_part) > 0 AND i.memberships = '{}' AND i.lines = '[]')";

static ROWS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT r.id, r.club_id, c.name AS club, r.kind, r.period_start, r.period_end, r.state,
      CASE WHEN r.refused AND EXISTS (SELECT 1 FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = r.id AND p.state IN ('paid', 'pending', 'unknown'))
        THEN 'The payment provider does not accept this club''s key any more. Nobody else was charged.' ELSE r.failure END AS failure, (SELECT w.next_at FROM billing.run_work w WHERE w.run_id = r.id AND r.state = 'running') AS tries_again_at, c.currency::text AS currency,
    coalesce(t.total, 0)::bigint AS total_minor, t.used::bigint AS credit_used_minor, t.charged::bigint AS charged_minor, coalesce(t.payers, 0) AS payers, coalesce(t.apart, 0)::bigint AS not_billed_minor, coalesce(t.apart_payers, 0) AS not_billed_payers, coalesce(t.nothing, 0) AS nothing_to_pay, r.needs_approval, r.approved_by ->> 'name' AS approved_by, w.who ->> 'name' AS worked_out_by, (w.who ->> 'id')::uuid AS worked_out_by_id, r.started_by ->> 'name' AS started_by, r.started_by -> 'decided_by' ->> 'name' AS decided_by, r.first_only, r.by_itself, r.due_at, r.rest_of, r.stopped, r.far_below, r.left_over, r.previewed_at, r.started_at, r.finished_at, r.created_at, r.version
  FROM billing.run r JOIN platform.club c ON c.id = r.club_id
  {WAIT}
  LEFT JOIN LATERAL (SELECT sum(i.total_minor) FILTER (WHERE NOT x.apart) AS total, CASE WHEN count(i.credit_used_minor) > 0 THEN coalesce(sum(i.credit_used_minor) FILTER (WHERE NOT x.apart), 0) END AS used,
      CASE WHEN count(i.credit_used_minor) > 0 THEN coalesce(sum(i.total_minor - coalesce(i.credit_used_minor, 0)) FILTER (WHERE i.how IN ('card', 'bank') AND NOT x.apart), 0) END AS charged,
      count(*) FILTER (WHERE i.total_minor > 0 AND NOT x.apart) AS payers, sum(i.total_minor) FILTER (WHERE x.apart) AS apart, count(*) FILTER (WHERE (i.total_minor > 0 OR {ONLY_IN_PART}) AND x.apart) AS apart_payers, count(*) FILTER (WHERE i.total_minor <= 0 AND NOT {ONLY_IN_PART}) AS nothing
    FROM billing.run_item i, LATERAL (SELECT {} AS apart) x WHERE i.run_id = r.id) t ON true
  CROSS JOIN LATERAL (SELECT CASE WHEN r.created_by ->> 'kind' = 'key' THEN r.created_by -> 'made_by' ELSE r.created_by END AS who) w",
        *APART
    )
});

/// How many payers there are of a kind, and what they come to.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Tally {
    pub key: String,
    pub count: i64,
    pub amount_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BillingRun {
    #[serde(flatten)]
    pub row: RunRow,
    pub net_minor: i64,
    pub tax_minor: i64,
    /// What the same payers owed last month, without tax. Whoever is not billed is left out of this and of all sums but `by_state` and `odd`.
    pub previous_minor: i64,
    pub by_state: Vec<Tally>,
    /// How it will be collected, after credit: `card`, `bank`, `invoice` or `none`, and `credit` for what account credit pays. A payer
    /// can be in two of them. They come to `total_minor`.
    pub by_how: Vec<Tally>,
    /// Why it is not what it was last month. These come to the whole difference without tax.
    pub by_change: Vec<Tally>,
    pub odd: Vec<Tally>,
    /// By the words on the lines, without tax. All corrections are together under `Corrections`.
    pub by_line: Vec<Tally>,
    pub corrections: RunCorrections,
    /// Prices of a plan or an extra far above what it cost before. `answerBillingRunPrice` answers one for everybody who pays it.
    pub prices: Vec<slips::PriceQuestion>,
    /// Payers with an amount far above the usual that only they have. `confirmBillingRunItem` answers one.
    pub asked_one_by_one: AskedOneByOne,
    /// Why it cannot be started or go on as things are, such as a payment provider that refuses the club. To let a paused run go on
    /// is to say that the provider accepts the club again.
    pub cannot_charge: Option<String>,
    /// Whether it only stands still because the provider refused the club. `chargeAgain` lets such runs go on together.
    pub refused: bool,
    /// Memberships it bills nothing for, because nobody has said until when another system billed them. `listUnbilledMonths` names them
    /// under `not_known`. As of now, also in a run that is done.
    pub no_last_day: i64,
}

#[derive(Serialize, ToSchema)]
pub struct AskedOneByOne {
    pub payers: i64,
    /// The three with the largest amounts.
    pub first: Vec<WaitsFor>,
}

/// Days that were billed before and cost something else now, with tax.
#[derive(Serialize, FromRow, ToSchema)]
pub struct RunCorrections {
    /// How many memberships have one.
    pub count: i64,
    /// What bills are less by. Below zero.
    pub less_minor: i64,
    /// What bills are more by.
    pub more_minor: i64,
    /// What goes back as account credit, because it is more than the bill comes to. It pays that bill first.
    pub to_credit_minor: i64,
}

pub async fn one(app: &App, db: &mut PgConnection, id: Uuid) -> Result<BillingRun> {
    let sql = format!("{} WHERE r.id = $1", *ROWS);
    let row: RunRow = sqlx::query_as(fixed(sql)).bind(id).fetch_optional(&mut *db).await?.ok_or_else(|| Error::not_found("billing run"))?;
    // Whoever is not billed is left out of both months, so that everything adds up to what is billed.
    let billed = format!(
        "(SELECT i.how, i.net_minor, i.tax_minor, i.total_minor, i.credit_used_minor, i.previous_minor, i.lines, i.changes
          FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id {WAIT} WHERE r.id = $1 AND NOT {}) i",
        *APART
    );
    let (net_minor, tax_minor, previous_minor): (i64, i64, i64) = sqlx::query_as(fixed(format!(
        "SELECT coalesce(sum(net_minor), 0)::bigint, coalesce(sum(tax_minor), 0)::bigint, coalesce(sum(previous_minor), 0)::bigint FROM {billed}"
    )))
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let mut tallies = Vec::new();
    for sql in [
        "SELECT state AS key, count(*), sum(total_minor)::bigint AS amount_minor FROM billing.run_item WHERE run_id = $1 GROUP BY 1 ORDER BY 1".to_owned(),
        format!("SELECT x.key, count(*), sum(x.amount)::bigint AS amount_minor FROM {billed},
           LATERAL (VALUES (i.how, i.total_minor - coalesce(i.credit_used_minor, 0)), ('credit', coalesce(i.credit_used_minor, 0))) x(key, amount) WHERE x.amount > 0 GROUP BY 1 ORDER BY x.key = 'credit', 3 DESC"),
        format!("SELECT x ->> 'kind' AS key, count(*), sum((x ->> 'amount_minor')::bigint)::bigint AS amount_minor FROM {billed}, jsonb_array_elements(changes) x
         GROUP BY 1 ORDER BY abs(sum((x ->> 'amount_minor')::bigint)) DESC"),
        "SELECT x AS key, count(*), sum(total_minor)::bigint AS amount_minor FROM billing.run_item, unnest(odd) x WHERE run_id = $1 GROUP BY 1 ORDER BY x = 'waits' DESC, 2 DESC, 1".to_owned(),
        format!("SELECT CASE WHEN (x ->> 'corrects')::boolean THEN 'Corrections' ELSE x ->> 'description' END AS key, count(*), sum((x ->> 'net_minor')::bigint)::bigint AS amount_minor
         FROM {billed}, jsonb_array_elements(lines) x WHERE NOT coalesce((x ->> 'to_credit')::boolean, false)
         GROUP BY 1 ORDER BY 3 DESC, 1"),
    ] {
        tallies.push(sqlx::query_as::<_, Tally>(fixed(sql)).bind(id).fetch_all(&mut *db).await?);
    }
    let corrections = sqlx::query_as(fixed(format!(
        "SELECT count(DISTINCT x ->> 'membership_id') AS count, coalesce(sum(t) FILTER (WHERE t < 0 AND NOT back), 0)::bigint AS less_minor, coalesce(sum(t) FILTER (WHERE t > 0), 0)::bigint AS more_minor,
           coalesce(-sum(t) FILTER (WHERE back), 0)::bigint AS to_credit_minor
         FROM {billed}, jsonb_array_elements(lines) x, LATERAL (SELECT (x ->> 'net_minor')::bigint + (x ->> 'tax_minor')::bigint AS t, (x ->> 'to_credit')::boolean AS back) y
         WHERE (x ->> 'corrects')::boolean",
    )))
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let prices = slips::questions(db, id).await?;
    // Whoever only has a price that is asked about for everybody is named there.
    let alone: Vec<(Uuid, Option<String>, i64)> = sqlx::query_as(fixed(format!(
        "SELECT i.id, {PAYER}, count(*) OVER () FROM billing.run r {WAIT} JOIN billing.run_item i ON i.run_id = r.id JOIN billing.account a ON a.id = i.account_id
         WHERE r.id = $1 AND {WAITS} AND i.odd && '{{large,raised}}' AND i.confirmed_at IS NULL
           AND ('large' = ANY(i.odd) OR EXISTS (SELECT 1 FROM jsonb_array_elements(i.raised) x WHERE NOT (x ->> 'for_all')::boolean)) ORDER BY i.total_minor DESC, i.id LIMIT 3"
    )))
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let asked_one_by_one =
        AskedOneByOne { payers: alone.first().map_or(0, |a| a.2), first: alone.into_iter().map(|(id, payer, _)| WaitsFor { id, payer }).collect() };
    let mut next = tallies.into_iter();
    let mut take = || next.next().unwrap_or_default();
    let refused = sqlx::query_scalar("SELECT refused AND state = 'paused' FROM billing.run WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    let cannot_charge = if row.kind == "bill" && ["ready", "paused"].contains(&row.state.as_str()) { refusals::no_way(app, &mut *db, id).await? } else { None };
    let no_last_day = if row.kind == "bill" && ["ready", "running", "paused", "done"].contains(&row.state.as_str()) {
        Box::pin(missed::wait_for_a_day(db, row.club_id, row.period_start)).await?
    } else {
        0
    };
    Ok(BillingRun {
        row,
        net_minor,
        tax_minor,
        previous_minor,
        by_state: take(),
        by_how: take(),
        by_change: take(),
        odd: take(),
        by_line: take(),
        corrections,
        prices,
        asked_one_by_one,
        cannot_charge,
        refused,
        no_last_day,
    })
}

/// The newest billing run of each club.
pub async fn newest(db: &mut PgConnection, clubs: Option<Vec<Uuid>>) -> Result<Vec<RunRow>> {
    let sql = format!(
        "{} WHERE r.id IN (SELECT DISTINCT ON (club_id) id FROM billing.run WHERE kind = 'bill' AND state <> 'dropped' AND ($1::uuid[] IS NULL OR club_id = ANY($1)) ORDER BY club_id, created_at DESC, id DESC)",
        *ROWS
    );
    Ok(sqlx::query_as(fixed(sql)).bind(clubs).fetch_all(db).await?)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunFind {
    pub club_id: Option<Uuid>,
    /// `bill` or `compare`.
    pub kind: Option<String>,
}

/// Billing runs, newest first.
#[utoipa::path(get, path = "/v1/billing/runs", operation_id = "listBillingRuns", tag = "Billing", params(RunFind), responses((status = 200, body = [RunRow])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<RunFind>) -> Result<Json<Vec<RunRow>>> {
    let clubs = caller.clubs("billing.read")?;
    let sql = format!(
        "{} WHERE ($1::uuid[] IS NULL OR r.club_id = ANY($1)) AND ($2::uuid IS NULL OR r.club_id = $2) AND ($3::text IS NULL OR r.kind = $3) AND r.state <> 'dropped' ORDER BY r.created_at DESC LIMIT 60",
        *ROWS
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(clubs).bind(q.club_id).bind(q.kind).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRun {
    pub club_id: Uuid,
    /// Any day of the month to bill.
    pub month: NaiveDate,
    /// Only compute it, to hold against another system's file. It can never be started.
    #[serde(default)]
    pub compare: bool,
    /// Hold it until somebody else approves it, also when the club does not always ask for that.
    #[serde(default)]
    pub needs_approval: bool,
}

/// A run that is to be made.
pub(super) struct NewMonth {
    /// Its first day.
    pub month: NaiveDate,
    pub compare: bool,
    pub needs_approval: bool,
    /// Nobody asked for it.
    pub by_itself: Option<Planned>,
}

pub(super) struct Planned {
    pub due_at: DateTime<Utc>,
    /// The run whose payers it bills, because they were set aside.
    pub rest_of: Option<Uuid>,
    /// Somebody heard already that this month waits.
    pub told_at: Option<DateTime<Utc>>,
}

/// Makes a run that is still to be worked out. A preview nobody started is dropped for it.
pub(super) async fn begin(tx: &mut PgConnection, club: &Club, new: &NewMonth, actor: &Value) -> Result<Uuid> {
    if !new.compare {
        // Two who ask at once take turns here.
        sqlx::query("SELECT club_id FROM billing.club_settings WHERE club_id = $1 FOR UPDATE").bind(club.id).execute(&mut *tx).await?;
        let live: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, state FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state IN ('previewing', 'ready', 'running', 'paused') FOR UPDATE",
        )
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await?;
        match live {
            Some((_, state)) if state == "running" || state == "paused" => {
                return Err(Error::conflict("A run has started and is not finished. Finish it before looking at another month."));
            }
            Some((old, _)) => {
                sqlx::query("UPDATE billing.run SET state = 'dropped', updated_at = now(), version = version + 1 WHERE id = $1")
                    .bind(old)
                    .execute(&mut *tx)
                    .await?;
            }
            None => {}
        }
    }
    let id = Uuid::now_v7();
    let planned = new.by_itself.as_ref();
    sqlx::query(
        "INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by, needs_approval, by_itself, due_at, rest_of, told_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(club.id)
    .bind(if new.compare { "compare" } else { "bill" })
    .bind(new.month)
    .bind(month_of(new.month).1)
    .bind(actor)
    .bind(!new.compare && (new.needs_approval || club.settings.approve_runs))
    .bind(planned.is_some())
    .bind(planned.map(|p| p.due_at))
    .bind(planned.and_then(|p| p.rest_of))
    .bind(planned.and_then(|p| p.told_at))
    .execute(&mut *tx)
    .await?;
    audit(tx, actor, "billing_run.previewed", ("billing_run", id), None, None, Some(json!({ "month": new.month }))).await?;
    Ok(id)
}

/// Says what a run does from now on, who said so and when. Whoever calls this holds the run and has looked whether it may.
pub(super) async fn goes_to(tx: &mut PgConnection, id: Uuid, to: &str, done: &str, actor: &Value, detail: Option<Value>) -> Result<()> {
    let by_harbor = harbor();
    let version: i32 = sqlx::query_scalar(
        "UPDATE billing.run SET state = $2, started_by = CASE WHEN $2 = 'running' THEN coalesce(started_by, $3) ELSE started_by END,
           started_at = CASE WHEN $2 = 'running' THEN coalesce(started_at, now()) ELSE started_at END, failure = CASE WHEN $2 = 'running' THEN NULL ELSE failure END,
           stopped = CASE WHEN $2 = 'running' THEN NULL ELSE stopped END, told_at = CASE WHEN $2 = 'running' THEN NULL ELSE told_at END, refused = false, updated_at = now(), version = version + 1 WHERE id = $1 RETURNING version",
    )
    .bind(id)
    .bind(to)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await?;
    if to == "running" {
        sqlx::query("UPDATE billing.run_work SET tries = 0, next_at = NULL, updated_at = now() WHERE run_id = $1").bind(id).execute(&mut *tx).await?;
    }
    audit(tx, actor, done, ("billing_run", id), None, None, detail).await?;
    // An event names nobody, and what Harbor starts carries who decided that it may.
    event(tx, if actor["kind"] == "harbor" { &by_harbor } else { actor }, done, ("billing_run", id), version, json!({})).await
}

/// Work out a month without billing anyone. A preview nobody started is dropped for the new one.
#[utoipa::path(post, path = "/v1/billing/runs", operation_id = "previewBillingRun", tag = "Billing", request_body = NewRun,
    responses((status = 202, body = BillingRun), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewRun>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    let Json(body) = body?;
    for permission in caller.bills_a_club() {
        caller.need_at(permission, body.club_id)?;
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/billing/runs");
    let tx = &mut change.tx;
    let club = settings::to_bill(tx, body.club_id).await?;
    let first = month_of(body.month).0;
    let this = month_of(club.today).0;
    let older = first < this - Months::new(if body.compare { 12 } else { 1 });
    // Whoever a run left out can still be billed for their month later on.
    let left_out = older && !body.compare && tries::run_can_bill(tx, club.id, first).await?;
    if first > this + Months::new(1) || (older && !left_out) {
        return Err(Error::invalid("month", "Choose this month, the one before or the next one."));
    }
    if half_written(tx, club.id).await? {
        return Err(Error::conflict(HALF_WRITTEN));
    }
    let actor = caller.actor();
    let new = NewMonth { month: first, compare: body.compare, needs_approval: body.needs_approval, by_itself: None };
    let id = begin(tx, &club, &new, &actor).await?;
    let run = one(&app, tx, id).await?;
    let answer = Answer::new(StatusCode::ACCEPTED, run.row.version, &run)?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Preview(id)).await?;
    Ok(answer)
}

/// One run, with its totals and what they are made of.
#[utoipa::path(get, path = "/v1/billing/runs/{id}", operation_id = "readBillingRun", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = BillingRun), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<BillingRun>> {
    caller.need_any(&["billing.read"])?;
    let mut db = app.pool.acquire().await?;
    let run = one(&app, &mut db, id).await?;
    caller.need_of("billing.read", run.row.club_id, "billing run")?;
    Ok(Json(run))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ItemFind {
    /// A state, as in `by_state`.
    pub state: Option<String>,
    /// How it is collected, as in `by_how`. With `how`, `change` or `line` only those who are billed are found, as in the sums.
    pub how: Option<String>,
    /// A kind of change, as in `by_change`. `none` for the ones that did not change.
    pub change: Option<String>,
    /// Something odd, as in `odd`. `any` for all of them.
    pub odd: Option<String>,
    /// Those with a price that is asked about, by the `about_id` of the question.
    pub about: Option<Uuid>,
    /// Words on a line, as in `by_line`.
    pub line: Option<String>,
    /// `true` for whoever waits for an answer and is not billed until somebody gives it.
    pub waits: Option<bool>,
    pub search: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

/// A payer whose amount is asked about.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct WaitsFor {
    /// The payer in the run.
    pub id: Uuid,
    pub payer: Option<String>,
}

/// A membership that is left out of a run until somebody answers.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct WaitsInPart {
    pub membership_id: Uuid,
    pub person: Option<String>,
    pub plan: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RunItem {
    pub id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub state: String,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub total_minor: i64,
    /// What goes back as account credit, because corrections come to more than the bill.
    pub credit_minor: i64,
    /// How much of the bill is paid from account credit, or from what was paid ahead. Before the run it is what Harbor expects, and it is
    /// worked out again when they are billed. Empty as in the run.
    pub credit_used_minor: Option<i64>,
    /// What is left of `total_minor` after the credit, when `how` is a card or a bank account. 0 for everybody else.
    pub charged_minor: Option<i64>,
    /// Credit of theirs that waits for a decision, so it pays nothing here.
    pub waits_minor: i64,
    pub previous_minor: i64,
    pub currency: String,
    pub how: String,
    pub method: Option<String>,
    #[sqlx(json)]
    pub lines: Vec<RunLine>,
    #[sqlx(json)]
    pub changes: Vec<BillChange>,
    pub odd: Vec<String>,
    /// Who has to be answered for before this payer is billed: themselves, or somebody they share a membership with. Empty when they do
    /// not wait.
    #[sqlx(json)]
    pub waits_for: Vec<WaitsFor>,
    /// The day up to which files of another system say that this payer has paid, while they wait for that. `answerDaysSaidPaid` answers it.
    pub said_paid_to: Option<NaiveDate>,
    /// Memberships that are not in any amount here, because another system billed the first days of the month while somebody pays a fixed
    /// amount. They wait for an answer, and `billRestOfMonth` gives it.
    #[sqlx(json)]
    pub billed_in_part: Vec<WaitsInPart>,
    /// Prices that are far above what they were or what the plan costs.
    #[sqlx(json)]
    pub raised: Vec<RaisedPrice>,
    /// Who said that the amount is right, when it was far above the usual one.
    pub confirmed_by: Option<String>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub invoice_id: Option<Uuid>,
    pub invoice: Option<String>,
    pub credit_note_id: Option<Uuid>,
    pub payment_id: Option<Uuid>,
    pub note: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RunLine {
    pub description: String,
    /// How the amount came about.
    pub detail: Option<String>,
    /// The price as the club writes prices, with or without tax in it.
    pub amount_minor: i64,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub membership_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// The booking a fee is for.
    #[serde(default)]
    pub booking_id: Option<Uuid>,
    /// It corrects days that were billed before. The words say which days, and why.
    #[serde(default)]
    pub corrects: bool,
    /// It goes back as account credit and is not on the bill.
    #[serde(default)]
    pub to_credit: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ItemPage {
    pub items: Vec<RunItem>,
    pub count: i64,
    pub total_minor: i64,
    /// What cards and bank accounts are charged of it after credit. Empty as in the run.
    pub charged_minor: Option<i64>,
}

/// The payers in a run.
#[utoipa::path(get, path = "/v1/billing/runs/{id}/items", operation_id = "listBillingRunItems", tag = "Billing", params(("id" = Uuid, Path), ItemFind), responses((status = 200, body = ItemPage)))]
pub async fn items(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ItemFind>) -> Result<Json<ItemPage>> {
    caller.need_any(&["billing.read"])?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_of("billing.read", club.ok_or_else(|| Error::not_found("billing run"))?, "billing run")?;
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let filter = format!(
        "FROM billing.run r {WAIT} JOIN billing.run_item i ON i.run_id = r.id JOIN billing.account a ON a.id = i.account_id WHERE r.id = $1 AND (coalesce($3::text, $4::text, $6::text) IS NULL OR NOT {apart}) AND ($2::text IS NULL OR i.state = $2) AND ($3::text IS NULL OR (i.how = $3 AND i.total_minor > coalesce(i.credit_used_minor, 0)) OR ($3 = 'credit' AND i.credit_used_minor > 0))
         AND ($4::text IS NULL OR i.changes @> jsonb_build_array(jsonb_build_object('kind', $4)) OR ($4 = 'none' AND i.changes = '[]')) AND ($5::text IS NULL OR $5 = ANY(i.odd) OR ($5 = 'any' AND i.odd <> '{{}}'))
         AND ($6::text IS NULL OR i.lines @> jsonb_build_array(jsonb_build_object('description', $6)) OR ($6 = 'Corrections' AND i.lines @> jsonb_build_array(jsonb_build_object('corrects', true)))) AND ($7::text IS NULL OR lower({PAYER}) LIKE $7)
         AND ($8::uuid IS NULL OR i.raised @> jsonb_build_array(jsonb_build_object('about_id', $8))) AND ($9::bool IS NULL OR ({WAITS} OR i.state IN ('new', 'held') AND {ONLY_IN_PART}) = $9)",
        apart = *APART
    );
    let page = format!(
        "SELECT i.id, i.account_id, a.person_id, {PAYER} AS payer, i.state, i.net_minor, i.tax_minor, i.total_minor, i.credit_minor, i.credit_used_minor, CASE WHEN i.how IN ('card', 'bank') THEN i.total_minor - i.credit_used_minor WHEN i.credit_used_minor IS NOT NULL THEN 0 END AS charged_minor, i.waits_minor, i.previous_minor, i.currency::text AS currency, i.how,
           (SELECT label FROM billing.payment_method WHERE id = i.method_id) AS method, i.lines, i.changes, i.odd,
           CASE WHEN {WAITS} THEN (SELECT coalesce(jsonb_agg(jsonb_build_object('id', w.id, 'payer', w.payer) ORDER BY w.id), '[]') FROM (SELECT f.id, {PAYER} AS payer FROM billing.run_item f JOIN billing.account a ON a.id = f.account_id
             WHERE f.run_id = i.run_id AND f.group_no = i.group_no AND (f.odd && '{{large,raised}}' AND f.confirmed_at IS NULL OR billing.said_paid_to(f.account_id) IS NOT NULL)) w) ELSE '[]' END AS waits_for,
           CASE WHEN {WAITS} THEN billing.said_paid_to(i.account_id) END AS said_paid_to, (SELECT coalesce(jsonb_agg(jsonb_build_object('membership_id', m.id, 'person', p.first_name || ' ' || p.last_name, 'plan', n.name) ORDER BY m.id), '[]')
             FROM memberships.membership m JOIN catalog.plan n ON n.id = m.plan_id JOIN billing.account h ON h.id = m.account_id LEFT JOIN people.person p ON p.id = h.person_id WHERE m.id = ANY(i.in_part)) AS billed_in_part, i.raised, i.confirmed_by ->> 'name' AS confirmed_by, i.confirmed_at, i.invoice_id,
           (SELECT prefix || lpad(number::text, 5, '0') FROM billing.invoice WHERE id = i.invoice_id) AS invoice, i.credit_note_id, (SELECT id FROM billing.payment WHERE run_item_id = i.id) AS payment_id, i.note
         {filter} ORDER BY i.total_minor DESC, payer, i.id LIMIT $10 OFFSET $11"
    );
    let items = sqlx::query_as(fixed(page))
        .bind(id)
        .bind(&q.state)
        .bind(&q.how)
        .bind(&q.change)
        .bind(&q.odd)
        .bind(&q.line)
        .bind(&search)
        .bind(q.about)
        .bind(q.waits)
        .bind(q.limit.unwrap_or(50).clamp(1, 200))
        .bind(q.offset.unwrap_or(0).max(0))
        .fetch_all(&app.pool)
        .await?;
    let sums = format!(
        "SELECT count(*), coalesce(sum(i.total_minor), 0)::bigint, (CASE WHEN count(i.credit_used_minor) > 0 THEN coalesce(sum(i.total_minor - i.credit_used_minor) FILTER (WHERE i.how IN ('card', 'bank')), 0) END)::bigint {filter}"
    );
    let (count, total_minor, charged_minor) = sqlx::query_as(fixed(sums))
        .bind(id)
        .bind(&q.state)
        .bind(&q.how)
        .bind(&q.change)
        .bind(&q.odd)
        .bind(&q.line)
        .bind(&search)
        .bind(q.about)
        .bind(q.waits)
        .fetch_one(&app.pool)
        .await?;
    Ok(Json(ItemPage { items, count, total_minor, charged_minor }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RunAction {
    /// `approve`, `start`, `pause`, `resume` or `drop`. Approving needs `billing.refund`. Only a person can approve, start or resume.
    pub action: String,
    /// With `start`: bill only about this many payers first, and then pause. Payers who share a bill stay together.
    #[serde(default)]
    pub first: Option<i64>,
    /// With `start`: bill only these payers first, and then pause.
    #[serde(default)]
    pub first_accounts: Vec<Uuid>,
}

/// Approve, start, pause, resume or drop a run. Needs `If-Match`, so nobody starts a run they have not seen.
#[utoipa::path(post, path = "/v1/billing/runs/{id}", operation_id = "changeBillingRun", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RunAction,
    responses((status = 200, body = BillingRun), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn act(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RunAction>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    let Json(body) = body?;
    if ["approve", "start", "resume"].contains(&body.action.as_str()) {
        caller.proved_person()?;
    }
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/runs/{id} {expected}"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, String, String, i32, Value, bool, bool, bool)> = sqlx::query_as(
        "SELECT club_id, kind, state, version, created_by, needs_approval AND approved_by IS NULL, refused,
           state = 'running' AND EXISTS (SELECT 1 FROM billing.run_work WHERE run_id = $1 AND next_at IS NOT NULL) FROM billing.run WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, kind, state, version, created_by, waits, refused, tries_later) = row.ok_or_else(|| Error::not_found("billing run"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "billing run")?;
    }
    if version != expected {
        return Err(Error::stale());
    }
    let (to, done) = match (body.action.as_str(), state.as_str()) {
        ("start", "ready") if kind == "compare" => return Err(Error::conflict("This run was only made to compare. It cannot bill anyone.")),
        ("approve", "ready") if !waits => return Err(Error::conflict("This run does not need to be approved.")),
        ("approve", "ready") => {
            caller.need_at("billing.refund", club)?;
            if auth::behind(&created_by) == auth::behind(&caller.actor()) {
                return Err(Error::forbidden("You worked this run out. Somebody else has to approve it."));
            }
            ("ready", "billing_run.approved")
        }
        ("start", "ready") if waits => return Err(Error::conflict("Somebody else has to approve this run before it can start.")),
        ("start", "ready") => ("running", "billing_run.started"),
        ("resume", "paused") => ("running", "billing_run.resumed"),
        // It only waits for its next try.
        ("resume", "running") if tries_later => ("running", "billing_run.resumed"),
        ("pause", "running") => ("paused", "billing_run.paused"),
        ("drop", "ready" | "previewing" | "failed") => ("dropped", "billing_run.dropped"),
        ("approve" | "start" | "pause" | "resume" | "drop", _) => return Err(Error::conflict(format!("This cannot be done with a run that is {state}."))),
        _ => return Err(Error::invalid("action", "Choose approve, start, pause, resume or drop.")),
    };
    if to == "running" && half_written(tx, club).await? {
        return Err(Error::conflict(HALF_WRITTEN));
    }
    if done == "billing_run.started" {
        let today = settings::club(tx, club).await?.today;
        if let Some(day) = crate::messages::remind::told(tx, id, today).await? {
            let day = crate::documents::long(day);
            return Err(Error::conflict(format!("Members were told their money is taken on {day}. Start the run then.")));
        }
    }
    let actor = caller.actor();
    let few = done == "billing_run.started" && (body.first.is_some() || !body.first_accounts.is_empty());
    if done == "billing_run.started" {
        let first: bool = sqlx::query_scalar("SELECT billing.first_run_due($1)").bind(club).fetch_one(&mut **tx).await?;
        if first && !few {
            return Err(Error::invalid(
                "first",
                "This is the first run since the club moved. Choose a small group to bill first, look at how it went, and then go on.",
            ));
        }
    }
    if done == "billing_run.resumed" && !tries_later {
        refusals::ended(tx, &caller, club).await?;
    }
    if done == "billing_run.started"
        && let Some(why) = refusals::no_way(&app, tx, id).await?
    {
        return Err(Error::conflict(why));
    }
    if done == "billing_run.started" && by_itself::set_aside(tx, id).await? {
        return Err(Error::conflict("Everybody in this run waits for an answer. Answer first, and then start it."));
    }
    if few {
        let marked = sqlx::query(
            "UPDATE billing.run_item SET first = true WHERE run_id = $1 AND group_no IN (
               SELECT group_no FROM (SELECT group_no, bool_or(account_id = ANY($3)) AS chosen, sum(count(*) FILTER (WHERE total_minor > 0)) OVER (ORDER BY group_no) - count(*) FILTER (WHERE total_minor > 0) AS before,
                 bool_or(total_minor > 0) AS bills FROM billing.run_item WHERE run_id = $1 AND state = 'new' GROUP BY group_no) g WHERE chosen OR (bills AND before < $2))",
        )
        .bind(id)
        .bind(body.first.unwrap_or(0))
        .bind(&body.first_accounts)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if marked == 0 {
            return Err(Error::invalid("first", "None of these payers can be billed in this run now."));
        }
        sqlx::query("UPDATE billing.run SET first_only = true WHERE id = $1").bind(id).execute(&mut **tx).await?;
    }
    if done == "billing_run.approved" {
        sqlx::query("UPDATE billing.run SET approved_by = $2 WHERE id = $1").bind(id).bind(&actor).execute(&mut **tx).await?;
    }
    // Whoever says that the provider works again has said nothing about a database that was put back.
    if done == "billing_run.resumed" && !refused && !tries_later {
        on_record::let_go(tx, club).await?;
    }
    let detail = few.then(|| json!({ "first": body.first, "first_accounts": body.first_accounts }));
    goes_to(tx, id, to, done, &actor, detail).await?;
    let run = one(&app, tx, id).await?;
    let answer = Answer::new(StatusCode::OK, run.row.version, &run)?;
    let answer = change.finish(&app, answer).await?;
    if to == "running" {
        app.start(Job::Bill(id)).await?;
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn shares_always_come_to_the_whole(amount in 0i64..10_000_000, parts in prop::collection::vec((any::<bool>(), 1i64..1_000_000), 0..5)) {
            let split = |(fixed, n): &(bool, i64)| Split {
                membership_id: Uuid::nil(),
                account_id: Uuid::now_v7(),
                payer: Uuid::now_v7(),
                person_id: None,
                company_id: None,
                club_id: Uuid::nil(),
                currency: "USD".into(),
                share_ppm: (!fixed).then_some(*n as i32),
                amount_minor: fixed.then_some(*n),
                rest: false,
                starts_on: NaiveDate::MIN,
                ends_on: None,
            };
            let splits: Vec<Split> = parts.iter().map(split).collect();
            let shared = share(amount, Uuid::nil(), &splits.iter().collect::<Vec<_>>(), NaiveDate::MIN, &HashMap::new());
            prop_assert_eq!(shared.iter().map(|s| s.1).sum::<i64>(), amount);
            prop_assert!(shared.iter().all(|s| s.1 >= 0));
        }
    }

    #[test]
    fn payers_who_share_a_membership_are_billed_together() {
        let id = |n: u128| Uuid::from_u128(n);
        let due = |m: &[u128]| Due { memberships: m.iter().map(|n| id(*n)).collect(), ..Due::default() };
        let key = |n: u128| (id(n), None);
        let all: BTreeMap<Key, Due> = [(key(1), due(&[10])), (key(2), due(&[20])), (key(3), due(&[10, 20])), (key(4), due(&[30]))].into();
        let g = groups(&all);
        assert!(g[&key(1)] == g[&key(2)] && g[&key(2)] == g[&key(3)] && g[&key(3)] != g[&key(4)]);
    }
}
