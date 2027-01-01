//! Days that were billed and cost something else now, because of a freeze, another plan, an end or a price.
//!
//! Such days are not billed again. The next run bills the difference: what they cost now, less what was
//! billed for them, less every correction before. Only days that Harbor billed are looked at.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use harbor_core::membership::Item;
use harbor_core::tax::{part, taxes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::invoices::{Fixed, Line, hold};
use super::owed::{self, Owed};
use super::runs::{Before, Ways, books, dues, payers, payers_of};
use super::settings::{Club, Rates};
use super::stops;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::{Known, known};

/// The first day of each membership that a correction may look at. Every place that asks which billed
/// days Harbor may work out again asks here. A stretch of days that begins before it is left alone, and
/// so is all that was billed before the membership was given back to another system.
pub async fn first_day(db: &mut PgConnection, memberships: &[Uuid]) -> Result<HashMap<Uuid, NaiveDate>> {
    let rows: Vec<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT membership_id, min(first_day) FROM billing.days_to_settle WHERE membership_id = ANY($1) GROUP BY 1")
            .bind(memberships)
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Some days at one cost, as they were when they were billed or last corrected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Made {
    from: NaiveDate,
    to: NaiveDate,
    what: Is,
    plan_id: Uuid,
    /// The plan, or the extra.
    name: String,
    whole_minor: i64,
    of_days: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Is {
    Priced,
    Frozen,
    Free,
}

pub(super) fn made_of(o: &Owed) -> Vec<Made> {
    let one = |l: &harbor_core::membership::Line| Made {
        from: l.from,
        to: l.to,
        what: match l.item {
            Item::Frozen => Is::Frozen,
            Item::Free => Is::Free,
            _ => Is::Priced,
        },
        plan_id: l.plan_id,
        name: if let Item::Addon { name, .. } = &l.item { name.clone() } else { o.plan_of(l).into() },
        whole_minor: l.whole_minor,
        of_days: l.of_days,
    };
    o.lines.iter().map(one).collect()
}

/// Days that Harbor billed.
#[derive(FromRow)]
pub(super) struct Again {
    pub id: Uuid,
    membership_id: Uuid,
    pub addon_id: Option<Uuid>,
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    #[sqlx(json)]
    tax_rates: Rates,
    prices_include_tax: bool,
    #[sqlx(json)]
    made_of: Vec<Made>,
    created_at: DateTime<Utc>,
}

/// One correction of what one payer was billed for some days.
#[derive(Clone, Debug)]
pub struct Fix {
    pub id: Uuid,
    pub days: Uuid,
    pub membership_id: Uuid,
    pub account_id: Uuid,
    pub plan: String,
    pub plan_id: Uuid,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub description: String,
    pub detail: String,
    pub tax_category: String,
    pub ledger_code: String,
    was: (i64, i64),
    pub net: i64,
    pub tax: i64,
    /// The change of the price as the club wrote it when the days were billed.
    pub amount: i64,
    pub rates: Vec<(String, i32)>,
    /// The credit by which a person gave this back already.
    pub given: Option<Uuid>,
    made_of: Value,
}

impl Fix {
    pub fn total(&self) -> i64 {
        self.net + self.tax
    }
    /// The line for a bill, or for a credit note, where it counts the other way round.
    pub fn line(&self, back: bool) -> Line {
        let sign = if back { -1 } else { 1 };
        Line {
            description: self.description.clone(),
            detail: Some(self.detail.clone()),
            amount_minor: sign * self.amount,
            tax_category: self.tax_category.clone(),
            ledger_code: self.ledger_code.clone(),
            membership_id: Some(self.membership_id),
            plan_id: Some(self.plan_id),
            person_id: self.person_id,
            period: None,
            days: None,
            once_key: None,
            fixed: Some(Fixed { correction_id: self.id, net: sign * self.net, tax: sign * self.tax, rates: self.rates.clone() }),
        }
    }
}

/// A correction that a person has to decide on.
#[derive(Clone, Debug)]
pub struct Unsettled {
    pub membership_id: Uuid,
    /// `other_club`, `payment_open` or `credit_unclear`.
    pub reason: &'static str,
    pub amount_minor: i64,
    pub credit_id: Option<Uuid>,
    pub note: String,
    /// What each payer would get back, below zero, or pay on top.
    pub by_payer: HashMap<Uuid, i64>,
    pub waits: Waits,
}

/// What has to happen before a correction can be made.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Waits {
    /// The payment for the days is disputed.
    Dispute,
    /// The payment for the days has no answer yet.
    Answer,
    /// The payment for the days was taken back, so the bill is open again.
    Paid,
    /// A person has to say what a credit was for. This is the credit, in words.
    Explained(String),
    /// The membership has left the club of this name, and nobody corrects its days but a person.
    Moved(String),
    /// The club of this name billed the days in its own currency, which is the first of the two.
    Abroad(String, String),
}

fn by_payer(found: &[(Fix, DateTime<Utc>)], membership: Uuid) -> HashMap<Uuid, i64> {
    let mut out = HashMap::new();
    for (f, _) in found.iter().filter(|f| f.0.membership_id == membership) {
        *out.entry(f.account_id).or_default() += f.total();
    }
    out
}

#[derive(Default)]
pub struct Corrections {
    pub fixes: Vec<Fix>,
    pub unsettled: Vec<Unsettled>,
    /// Billed days that a bill asks more for now, with only the lines of a price they were not billed at, and how much more it is.
    pub(super) dearer: Vec<(Owed, i64)>,
}

/// What is to be corrected for the memberships a club has billed. `only` narrows it to some of them.
pub async fn work_out(db: &mut PgConnection, club: &Club, only: Option<&[Uuid]>) -> Result<Corrections> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT membership_id FROM billing.days_to_settle WHERE club_id = $1 AND ($2::uuid[] IS NULL OR membership_id = ANY($2)) ORDER BY 1",
    )
    .bind(club.id)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    let mut out = Corrections::default();
    for some in ids.chunks(500) {
        let all = known(db, some).await?;
        let found = of(db, club, &all).await?;
        out.fixes.extend(found.fixes);
        out.unsettled.extend(found.unsettled);
        out.dearer.extend(found.dearer);
    }
    Ok(out)
}

/// By payer, tax category and ledger account.
type Key = (Uuid, String, String);

/// What some days came to for one payer.
#[derive(Default, Clone)]
struct Sum {
    net: i64,
    tax: i64,
}

/// What a payer was billed for is put right on the account that has the bill, also when they have another one by now.
async fn on_their_account(
    db: &mut PgConnection,
    billed: &HashMap<Uuid, BTreeMap<Key, Sum>>,
    costs: &mut HashMap<Uuid, BTreeMap<Key, (i64, Uuid)>>,
) -> Result<()> {
    let has = |days: &Uuid, account: Uuid| billed.get(days).is_some_and(|was| has_key(was, account));
    let away: Vec<Uuid> = costs.iter().filter(|(d, all)| all.keys().any(|k| !has(d, k.0))).map(|(d, _)| *d).collect();
    if away.is_empty() {
        return Ok(());
    }
    let accounts: Vec<Uuid> =
        away.iter().flat_map(|d| costs[d].keys().map(|k| k.0).chain(billed.get(d).into_iter().flat_map(|was| was.keys().map(|k| k.0)))).collect();
    let payers = payers_of(db, &accounts).await?;
    for d in away {
        let Some(was) = billed.get(&d) else { continue };
        for (key, (cost, plan)) in costs.remove(&d).unwrap_or_default() {
            let theirs = was.keys().map(|k| k.0).find(|a| payers.contains_key(a) && payers.get(a) == payers.get(&key.0));
            let account = if has_key(was, key.0) { key.0 } else { theirs.unwrap_or(key.0) };
            costs.entry(d).or_default().entry((account, key.1, key.2)).or_insert((0, plan)).0 += cost;
        }
    }
    Ok(())
}

fn has_key(was: &BTreeMap<Key, Sum>, account: Uuid) -> bool {
    was.keys().any(|k| k.0 == account)
}

/// The same for memberships as they are given, so that a change can be looked at before it is made.
pub async fn of(db: &mut PgConnection, club: &Club, all: &[Known]) -> Result<Corrections> {
    let mut out = Corrections::default();
    let ids: Vec<Uuid> = all.iter().map(|k| k.membership_id).collect();
    let first = first_day(db, &ids).await?;
    let mut days: Vec<Again> = sqlx::query_as(
        "SELECT d.id, d.membership_id, d.addon_id, d.first_day, d.last_day, d.tax_rates, d.prices_include_tax, d.created_at,
           coalesce((SELECT c.made_of FROM billing.correction c WHERE c.billed_days_id = d.id ORDER BY c.id DESC LIMIT 1), d.made_of) AS made_of
         FROM billing.days_to_settle d WHERE d.membership_id = ANY($1) AND d.club_id = $2 ORDER BY d.membership_id, d.first_day, d.id",
    )
    .bind(&ids)
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    days.retain(|d| first.get(&d.membership_id).is_some_and(|f| d.first_day >= *f));
    if days.is_empty() {
        return Ok(out);
    }
    let billed = Billed::read(db, &days).await?;
    let names = owed::names(db, all).await?;
    let lives: HashMap<Uuid, &Known> = all.iter().map(|k| (k.membership_id, k)).collect();
    let now: Vec<Owed> = days.iter().filter_map(|d| Some(owed::again(lives.get(&d.membership_id)?, d, &names))).collect();
    let mut costs: HashMap<Uuid, BTreeMap<Key, (i64, Uuid)>> = HashMap::new();
    for ((account, _), due) in dues(&now, &payers(db, club, &now, Before::Bills(&[])).await?, &books(db, club.id).await?, &Ways::default(), club) {
        for (_, l) in due.lines {
            let (Some(d), Some(plan)) = (l.days, l.plan_id) else { continue };
            // Booked and taxed the way it was, unless the plan was not on the bill.
            let (category, code) = billed.books.get(&(d, plan)).cloned().unwrap_or((l.tax_category, l.ledger_code));
            costs.entry(d).or_default().entry((account, category, code)).or_insert((0, plan)).0 += l.amount_minor;
        }
    }
    // The fee on joining stays what it was, and only somebody who took the purchase back does not owe it.
    for d in days.iter().filter(|d| lives.get(&d.membership_id).is_some_and(|k| k.life.void_from.is_none())) {
        for (key, plan, sum) in billed.joining.get(&d.id).into_iter().flatten() {
            costs.entry(d.id).or_default().entry(key.clone()).or_insert((0, *plan)).0 += sum.net + if d.prices_include_tax { sum.tax } else { 0 };
        }
    }
    on_their_account(db, &billed.sums, &mut costs).await?;
    let mut found: Vec<(Fix, DateTime<Utc>)> = Vec::new();
    for (d, o) in days.iter().zip(&now) {
        let empty = BTreeMap::new();
        let was = billed.sums.get(&d.id).unwrap_or(&empty);
        let costs = costs.remove(&d.id).unwrap_or_default();
        let price = |s: &Sum| if d.prices_include_tax { s.net + s.tax } else { s.net };
        if o.lines.iter().any(|l| l.club_id != club.id) {
            let off = o.amount() - was.values().map(price).sum::<i64>();
            let abroad = lives.get(&d.membership_id).is_some_and(|k| o.lines.iter().any(|l| k.life.term_on(l.from).currency != club.currency));
            if off != 0 || abroad {
                let mut note = String::from("It has moved to another club since, so nobody can tell which of the two is to put this right.");
                if abroad {
                    note += &format!(" These days were billed in {}, and the other club has another currency.", club.currency);
                }
                let mut by_payer: HashMap<Uuid, i64> = HashMap::new();
                costs.iter().for_each(|(k, c)| *by_payer.entry(k.0).or_default() += c.0);
                was.iter().for_each(|(k, s)| *by_payer.entry(k.0).or_default() -= price(s));
                out.unsettled.push(Unsettled {
                    membership_id: d.membership_id,
                    reason: "other_club",
                    // Two currencies have no difference.
                    amount_minor: if abroad { 0 } else { off },
                    credit_id: None,
                    note,
                    by_payer,
                    waits: if abroad { Waits::Abroad(club.currency.clone(), club.name.clone()) } else { Waits::Moved(club.name.clone()) },
                });
            }
            continue;
        }
        let made = made_of(o);
        let keys: std::collections::BTreeSet<&Key> = was.keys().chain(costs.keys()).collect();
        for key in keys {
            let (account_id, category, code) = key;
            let before = was.get(key).cloned().unwrap_or_default();
            let (cost, plan_id) = costs.get(key).copied().unwrap_or((0, d.made_of.first().map_or(o.plan_id, |m| m.plan_id)));
            let amount = cost - price(&before);
            if amount == 0 {
                continue;
            }
            let rates = d.tax_rates.get(category).cloned().unwrap_or_default();
            let ppm: Vec<i32> = rates.iter().map(|r| r.1).collect();
            let tax = taxes(cost, &ppm, d.prices_include_tax).1.iter().sum::<i64>() - before.tax;
            // Tax was shared over a whole bill, so it can be a cent off here. It never goes against the amount.
            let (net, tax) = if d.prices_include_tax {
                let tax = tax.clamp(amount.min(0), amount.max(0));
                (amount - tax, tax)
            } else {
                (amount, if amount < 0 { tax.min(0) } else { tax.max(0) })
            };
            let text = |minor| harbor_core::money::format(minor, &club.currency);
            let fix = Fix {
                id: Uuid::now_v7(),
                days: d.id,
                membership_id: d.membership_id,
                account_id: *account_id,
                plan: o.plan.clone(),
                plan_id,
                person_id: o.person_id,
                person: o.person.clone(),
                description: words(&d.made_of, &made, (d.first_day, d.last_day), &name(d, o, &lives)),
                detail: format!("{} was billed, {} is owed", text(price(&before)), text(cost)),
                tax_category: category.clone(),
                ledger_code: code.clone(),
                was: (before.net, before.tax),
                net,
                tax,
                amount,
                rates,
                given: None,
                made_of: serde_json::to_value(&made)?,
            };
            found.push((fix, d.created_at));
        }
    }
    let found = paid_for(db, found, &billed, &mut out).await?;
    against_credit(db, club, found, &billed, &mut out).await?;
    let mut more: HashMap<Uuid, i64> = HashMap::new();
    for f in out.fixes.iter().filter(|f| f.given.is_none()) {
        *more.entry(f.days).or_default() += f.amount;
    }
    for (d, mut o) in days.iter().zip(now) {
        if let Some(more) = more.get(&d.id).copied().filter(|m| *m > 0) {
            o.lines.retain(|l| dearer(l, &d.made_of));
            out.dearer.push((o, more));
        }
    }
    Ok(out)
}

/// Billed days that were given back and cost something again, which a run would put on the next bill.
pub(super) async fn owed_again(db: &mut PgConnection, all: &[Known]) -> Result<Vec<(Again, Vec<(NaiveDate, NaiveDate)>)>> {
    let days: Vec<Again> = sqlx::query_as(
        "SELECT d.id, d.membership_id, d.addon_id, d.first_day, d.last_day, d.tax_rates, d.prices_include_tax, d.created_at, c.made_of
         FROM billing.days_to_settle d CROSS JOIN LATERAL (SELECT made_of FROM billing.correction WHERE billed_days_id = d.id ORDER BY id DESC LIMIT 1) c
         WHERE d.membership_id = ANY($1) ORDER BY d.membership_id, d.first_day, d.id",
    )
    .bind(all.iter().map(|k| k.membership_id).collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    let lives: HashMap<Uuid, &Known> = all.iter().map(|k| (k.membership_id, k)).collect();
    let mut out = Vec::new();
    for d in days {
        let Some(k) = lives.get(&d.membership_id) else { continue };
        let paid = |day: NaiveDate| d.made_of.iter().any(|m| m.what != Is::Free && m.whole_minor > 0 && m.from <= day && day <= m.to);
        let mut open: Vec<(NaiveDate, NaiveDate)> = Vec::new();
        for l in owed::again(k, &d, &HashMap::new()).lines.iter().filter(|l| l.item != Item::Free && l.whole_minor > 0) {
            for day in l.from.iter_days().take_while(|day| *day <= l.to).filter(|day| !paid(*day)) {
                match open.last_mut().filter(|o| o.1.succ_opt() == Some(day)) {
                    Some(last) => last.1 = day,
                    None => open.push((day, day)),
                }
            }
        }
        if !open.is_empty() {
            out.push((d, open));
        }
    }
    Ok(out)
}

/// Whether a line has days at a price, or at the fee of a freeze, that is above what they were billed at.
fn dearer(l: &harbor_core::membership::Line, was: &[Made]) -> bool {
    let what = match l.item {
        Item::Free => return false,
        Item::Frozen => Is::Frozen,
        _ => Is::Priced,
    };
    let turns = was.iter().flat_map(|m| [Some(m.from), m.to.succ_opt()]).flatten().filter(|t| *t > l.from && *t <= l.to);
    let billed =
        |day: NaiveDate| was.iter().any(|m| m.what == what && m.plan_id == l.plan_id && m.from <= day && day <= m.to && m.whole_minor >= l.whole_minor);
    std::iter::once(l.from).chain(turns).any(|day| !billed(day))
}

/// Leaves out memberships whose payment for the same days is disputed, was taken back or has no answer yet.
/// What such a payer owes is not settled, and a correction on top would hide it.
async fn paid_for(db: &mut PgConnection, found: Vec<(Fix, DateTime<Utc>)>, billed: &Billed, out: &mut Corrections) -> Result<Vec<(Fix, DateTime<Utc>)>> {
    let days: HashSet<Uuid> = found.iter().map(|f| f.0.days).collect();
    let invoices: Vec<Uuid> = billed.invoices.iter().filter(|i| days.contains(&i.0)).map(|i| i.1).collect();
    if invoices.is_empty() {
        return Ok(found);
    }
    let open: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT i.id, i.account_id, CASE WHEN bool_or(d.disputed) THEN 'disputed' WHEN bool_or(p.state <> 'paid') THEN 'unknown' ELSE 'lost' END
         FROM billing.invoice_standing i JOIN billing.payment p ON p.invoice_id = i.id OR p.id IN (SELECT source_id FROM billing.settlement WHERE invoice_id = i.id)
         CROSS JOIN LATERAL (SELECT coalesce(bool_or(state = 'open'), false) AS disputed, coalesce(bool_or(state = 'lost'), false) AS lost FROM billing.dispute WHERE payment_id = p.id) d
         WHERE i.id = ANY($1) AND (d.disputed OR p.state IN ('sent', 'unknown', 'pending') OR (d.lost AND i.open_minor > 0)) GROUP BY i.id, i.account_id",
    )
    .bind(invoices)
    .fetch_all(db)
    .await?;
    let mut waits: BTreeMap<Uuid, &str> = BTreeMap::new();
    for (f, _) in &found {
        if let Some(o) = open.iter().find(|o| o.1 == f.account_id && billed.invoices.contains(&(f.days, o.0))) {
            waits.entry(f.membership_id).or_insert(&o.2);
        }
    }
    for (membership_id, what) in &waits {
        let by_payer = by_payer(&found, *membership_id);
        let (what, waits) = match *what {
            "disputed" => ("is disputed", Waits::Dispute),
            "unknown" => ("has no answer yet", Waits::Answer),
            _ => ("was taken back", Waits::Paid),
        };
        let note = format!("The payment for the same days {what}. They are corrected once that is settled.");
        let amount_minor = by_payer.values().sum();
        out.unsettled.push(Unsettled { membership_id: *membership_id, reason: "payment_open", amount_minor, credit_id: None, note, by_payer, waits });
    }
    let waits: HashSet<Uuid> = waits.into_keys().collect();
    Ok(found.into_iter().filter(|f| !waits.contains(&f.0.membership_id)).collect())
}

fn name(d: &Again, o: &Owed, lives: &HashMap<Uuid, &Known>) -> String {
    let extra = || lives.get(&d.membership_id)?.life.addons.iter().find(|a| Some(a.id) == d.addon_id).map(|a| a.name.clone());
    d.made_of.first().map(|m| m.name.clone()).or_else(extra).unwrap_or_else(|| o.plan.clone())
}

/// What was billed for some days, on invoices and by corrections.
#[derive(Default)]
struct Billed {
    sums: HashMap<Uuid, BTreeMap<Key, Sum>>,
    /// How each plan on the bill was taxed and booked.
    books: HashMap<(Uuid, Uuid), (String, String)>,
    /// Fees on joining that were billed with the days, which are in the sums too, with their plan.
    joining: HashMap<Uuid, Vec<(Key, Uuid, Sum)>>,
    invoices: HashSet<(Uuid, Uuid)>,
}

impl Billed {
    async fn read(db: &mut PgConnection, days: &[Again]) -> Result<Billed> {
        #[derive(FromRow)]
        struct Row {
            days: Uuid,
            account_id: Uuid,
            tax_category: String,
            ledger_code: String,
            plan_id: Option<Uuid>,
            invoice_id: Option<Uuid>,
            net_minor: i64,
            tax_minor: i64,
            joining: bool,
            corrects: bool,
        }
        let ids: Vec<Uuid> = days.iter().map(|d| d.id).collect();
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT l.billed_days_id AS days, i.account_id, l.tax_category, l.ledger_code, l.plan_id, l.invoice_id, l.net_minor, l.tax_minor, coalesce(l.once_key LIKE 'once:%', false) AS joining, false AS corrects
             FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.billed_days_id = ANY($1)
             UNION ALL
             SELECT c.billed_days_id, c.account_id, c.tax_category, c.ledger_code, l.plan_id, l.invoice_id, c.net_minor, c.tax_minor, false, true
             FROM billing.correction c LEFT JOIN billing.invoice_line l ON l.correction_id = c.id WHERE c.billed_days_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(db)
        .await?;
        let mut out = Billed::default();
        for r in rows.iter().filter(|r| r.joining) {
            let key = (r.account_id, r.tax_category.clone(), r.ledger_code.clone());
            let of = out.joining.entry(r.days).or_default();
            of.extend(r.plan_id.map(|plan| (key, plan, Sum { net: r.net_minor, tax: r.tax_minor })));
        }
        for r in rows {
            let key = (r.account_id, r.tax_category.clone(), r.ledger_code.clone());
            // A correction booked like the fee may be of the fee, so it does not say how the plan is taxed.
            let of_the_fee = r.joining || (r.corrects && out.joining.get(&r.days).is_some_and(|all| all.iter().any(|j| j.0 == key)));
            if let Some(plan) = r.plan_id.filter(|_| !of_the_fee) {
                out.books.entry((r.days, plan)).or_insert((r.tax_category, r.ledger_code));
            }
            out.invoices.extend(r.invoice_id.map(|i| (r.days, i)));
            let sum = out.sums.entry(r.days).or_default().entry(key).or_default();
            sum.net += r.net_minor;
            sum.tax += r.tax_minor;
        }
        Ok(out)
    }
}

/// `Dec 22`, `Dec 22 to 31` or `Dec 22 to Jan 3`, with the years when there are two.
fn span(from: NaiveDate, to: NaiveDate) -> String {
    if from == to {
        return from.format("%b %-d").to_string();
    }
    if from.year() != to.year() {
        return format!("{} to {}", from.format("%b %-d, %Y"), to.format("%b %-d, %Y"));
    }
    let to = if from.month() == to.month() { to.format("%-d") } else { to.format("%b %-d") };
    format!("{} to {to}", from.format("%b %-d"))
}

/// Which days are different, and how: `One Club, Dec 22 to 31, frozen`.
fn words(before: &[Made], now: &[Made], (first, last): (NaiveDate, NaiveDate), name: &str) -> String {
    let at = |all: &'_ [Made], day: NaiveDate| all.iter().find(|m| m.from <= day && day <= m.to).cloned();
    let mut turns: Vec<NaiveDate> = before.iter().chain(now).flat_map(|m| [Some(m.from), m.to.succ_opt()]).flatten().chain([first]).collect();
    turns.retain(|t| *t >= first && *t <= last);
    turns.sort();
    turns.dedup();
    let mut days: Option<(NaiveDate, NaiveDate)> = None;
    let mut how: Vec<String> = Vec::new();
    for (n, from) in turns.iter().enumerate() {
        let to = turns.get(n + 1).and_then(|t| t.pred_opt()).unwrap_or(last);
        let (was, is) = (at(before, *from), at(now, *from));
        let same = |a: &Made, b: &Made| (a.what, a.plan_id, a.whole_minor, a.of_days) == (b.what, b.plan_id, b.whole_minor, b.of_days);
        let word = match (&was, &is) {
            (None, None) => continue,
            (Some(a), Some(b)) if same(a, b) => continue,
            (_, None) => "ended".into(),
            (_, Some(b)) if b.what == Is::Frozen => "frozen".into(),
            (_, Some(b)) if b.what == Is::Free => "free days".into(),
            (None, Some(_)) => "not ended".into(),
            (Some(a), Some(b)) if a.plan_id != b.plan_id => format!("now {}", b.name),
            (Some(a), Some(_)) if a.what == Is::Frozen => "not frozen".into(),
            (Some(a), Some(_)) if a.what == Is::Free => "not free".into(),
            _ => "another price".into(),
        };
        days = Some((days.map_or(*from, |d| d.0), to));
        if !how.contains(&word) {
            how.push(word);
        }
    }
    let (from, to) = days.unwrap_or((first, last));
    let how = if how.is_empty() { "shared another way".into() } else { how.join(" and ") };
    format!("{name}, {}, {how}", span(from, to))
}

/// Something a person gave or let go, that may have been for days which are now to be corrected.
#[derive(FromRow)]
struct Credit {
    id: Uuid,
    account_id: Uuid,
    /// The invoice it was taken off. None when it was given to the payer.
    invoice_id: Option<Uuid>,
    /// Whom it was for, when that is certain.
    membership_id: Option<Uuid>,
    certain: bool,
    /// A person said what it was for.
    said: bool,
    amount_minor: i64,
    used_minor: i64,
    given_on: NaiveDate,
    created_at: DateTime<Utc>,
    reason: Option<String>,
}

/// A credit note or a debt written off is for one membership when nothing else was on the invoice, or when all of the invoice is gone.
/// Anything else only a person can tell.
const CREDITS: &str = "WITH off AS (
    SELECT n.id, n.account_id, n.credits_id AS invoice_id, n.total_minor, n.issued_on AS given_on, n.created_at, n.reason FROM billing.invoice n WHERE n.kind = 'credit_note' AND n.credits_id IS NOT NULL AND n.account_id = ANY($1)
    UNION ALL
    SELECT w.id, i.account_id, i.id, sum(s.amount_minor)::bigint, platform.local(min(s.created_at), c.zone_moments, c.zone_offsets)::date, min(s.created_at), w.reason
    FROM billing.write_off w JOIN billing.settlement s ON s.source_id = w.id AND s.kind = 'write_off' JOIN billing.invoice i ON i.id = s.invoice_id JOIN billing.account a ON a.id = i.account_id JOIN platform.club c ON c.id = a.club_id WHERE i.account_id = ANY($1) GROUP BY w.id, i.account_id, i.id, c.id HAVING sum(s.amount_minor) > 0
  ), gone AS (
    SELECT invoice_id, sum(total_minor) AS gone FROM off GROUP BY 1
  ), on_it AS (
    SELECT l.invoice_id, l.membership_id, sum(l.net_minor + l.tax_minor) AS amount, count(*) OVER (PARTITION BY l.invoice_id) AS others
    FROM billing.invoice_line l WHERE l.invoice_id IN (SELECT invoice_id FROM off) GROUP BY 1, 2
  ), c AS (
    SELECT o.id, o.account_id, o.invoice_id, l.membership_id, l.others = 1 OR g.gone = i.total_minor AS certain,
      CASE WHEN l.others = 1 THEN o.total_minor WHEN g.gone = i.total_minor THEN round(l.amount * o.total_minor / i.total_minor) ELSE o.total_minor END::bigint AS amount_minor,
      o.given_on, o.created_at, o.reason
    FROM off o JOIN gone g ON g.invoice_id = o.invoice_id JOIN billing.invoice i ON i.id = o.invoice_id JOIN on_it l ON l.invoice_id = o.invoice_id
    UNION ALL
    SELECT t.source_id, coalesce(a.merged_into, a.id), NULL, NULL, false, -e.amount_minor, e.entry_date, t.created_at, e.memo
    FROM billing.ledger_txn t JOIN billing.ledger_entry e ON e.txn_id = t.id JOIN billing.account a ON a.id = e.account_id
    WHERE ((t.kind = 'credit_given' AND e.ledger_code = 'credit') OR (t.kind = 'refund_forgiven' AND e.ledger_code = 'receivable')) AND (a.id = ANY($1) OR a.merged_into = ANY($1))
    UNION ALL
    SELECT i.id, i.account_id, NULL, NULL, false, -sum(l.net_minor + l.tax_minor)::bigint, i.issued_on, i.created_at, min(l.description)
    FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id WHERE i.kind = 'invoice' AND i.run_id IS NULL AND i.account_id = ANY($1) AND l.net_minor < 0 GROUP BY i.id
  )
  SELECT c.id, c.account_id, c.invoice_id, CASE WHEN b.credit_id IS NULL THEN c.membership_id ELSE b.membership_id END AS membership_id, c.certain OR b.credit_id IS NOT NULL AS certain, b.credit_id IS NOT NULL AS said,
    CASE WHEN b.credit_id IS NULL THEN c.amount_minor ELSE coalesce((SELECT sum(o.total_minor) FROM off o WHERE o.id = c.id), c.amount_minor)::bigint END AS amount_minor,
    coalesce((SELECT -sum(x.net_minor + x.tax_minor) FROM billing.correction x JOIN billing.billed_days d ON d.id = x.billed_days_id WHERE x.given_id = c.id
      AND (b.credit_id IS NOT NULL OR c.invoice_id IS NULL OR (d.membership_id = c.membership_id AND EXISTS (SELECT 1 FROM billing.invoice_line l LEFT JOIN billing.correction y ON y.id = l.correction_id
        WHERE l.invoice_id = c.invoice_id AND d.id IN (l.billed_days_id, y.billed_days_id))))), 0)::bigint AS used_minor, c.given_on, c.created_at, c.reason
  FROM c LEFT JOIN billing.credit_about b ON b.credit_id = c.id ORDER BY c.created_at, c.id";

/// Money a person gave back for the same days counts, so nobody gets it twice. When that cannot be told, nothing is corrected.
async fn against_credit(db: &mut PgConnection, club: &Club, found: Vec<(Fix, DateTime<Utc>)>, billed: &Billed, out: &mut Corrections) -> Result<()> {
    if found.is_empty() {
        return Ok(());
    }
    let accounts: Vec<Uuid> = found.iter().map(|f| f.0.account_id).collect::<HashSet<_>>().into_iter().collect();
    let mut credits: Vec<Credit> = sqlx::query_as(CREDITS).bind(accounts).fetch_all(db).await?;
    // One credit can be there once for each membership on its invoice. When a person said whose it is, it counts once.
    let mut told = HashSet::new();
    credits.retain(|c| !c.said || (c.membership_id.is_some() && told.insert(c.id)));
    let about = |c: &Credit, f: &Fix, at: DateTime<Utc>| {
        c.account_id == f.account_id
            && c.created_at > at
            && c.amount_minor > c.used_minor
            && (c.said || c.invoice_id.is_none_or(|i| billed.invoices.contains(&(f.days, i))))
            && (!c.certain || c.membership_id == Some(f.membership_id))
    };
    let mut unclear: HashMap<Uuid, Uuid> = HashMap::new();
    for (f, at) in &found {
        if let Some(c) = credits.iter().find(|c| about(c, f, *at) && (!c.certain || f.total() > 0)) {
            unclear.entry(f.membership_id).or_insert(c.id);
        }
    }
    for (membership_id, credit_id) in &unclear {
        let Some(c) = credits.iter().find(|c| c.id == *credit_id) else { continue };
        let note = format!(
            "A credit of {} {} from {}{} may have been for the same days. Say what it was for.",
            harbor_core::money::format(c.amount_minor - c.used_minor, &club.currency),
            club.currency,
            c.given_on.format("%b %-d"),
            c.reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default()
        );
        let by_payer = by_payer(&found, *membership_id);
        let waits =
            Waits::Explained(format!("{} {} from {}", harbor_core::money::format(c.amount_minor - c.used_minor, &club.currency), club.currency, c.given_on));
        let amount_minor = by_payer.values().sum();
        out.unsettled.push(Unsettled {
            membership_id: *membership_id,
            reason: "credit_unclear",
            amount_minor,
            credit_id: Some(*credit_id),
            note,
            by_payer,
            waits,
        });
    }
    out.unsettled.sort_by_key(|u| u.membership_id);
    for (mut f, at) in found.into_iter().filter(|f| !unclear.contains_key(&f.0.membership_id)) {
        for c in &mut credits {
            if f.total() >= 0 || !about(c, &f, at) {
                continue;
            }
            let used = (c.amount_minor - c.used_minor).min(-f.total());
            c.used_minor += used;
            let tax = part(used, f.tax, f.total());
            let net = tax - used;
            let given = Fix {
                id: Uuid::now_v7(),
                net,
                tax: -tax,
                amount: if f.amount == f.net { net } else { -used },
                given: Some(c.id),
                detail: format!(
                    "{} less, which a credit from {} gave back already",
                    harbor_core::money::format(used, &club.currency),
                    c.given_on.format("%b %-d")
                ),
                ..f.clone()
            };
            f.was = (f.was.0 + given.net, f.was.1 + given.tax);
            f.net -= given.net;
            f.tax -= given.tax;
            f.amount -= given.amount;
            out.fixes.push(given);
        }
        if f.net != 0 || f.tax != 0 {
            out.fixes.push(f);
        }
    }
    Ok(())
}

/// Writes a correction down. The database refuses one that does not begin where the last one ended.
pub async fn record(tx: &mut PgConnection, run: Uuid, f: &Fix, how: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO billing.correction (id, billed_days_id, account_id, tax_category, ledger_code, was_net_minor, was_tax_minor, net_minor, tax_minor, how, given_id, run_id, made_of)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(f.id)
    .bind(f.days)
    .bind(f.account_id)
    .bind(&f.tax_category)
    .bind(&f.ledger_code)
    .bind(f.was.0)
    .bind(f.was.1)
    .bind(f.net)
    .bind(f.tax)
    .bind(how)
    .bind(f.given)
    .bind(run)
    .bind(&f.made_of)
    .execute(tx)
    .await?;
    stops::here().await;
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CreditAbout {
    /// The membership whose billed days it made good. None when it was for something else.
    pub membership_id: Option<Uuid>,
}

/// Say what a credit was for, when Harbor cannot tell. Give the id of the credit, the credit note or the debt that was written off.
/// A credit for billed days counts when those days are corrected, so nobody gets the money twice. Only a person can.
#[utoipa::path(post, path = "/v1/billing/credits/{id}", operation_id = "sayWhatCreditWasFor", tag = "Billing", params(("id" = Uuid, Path)), request_body = CreditAbout,
    responses((status = 200, body = CreditAbout), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn about(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CreditAbout>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/credits/{id}"));
    let tx = &mut change.tx;
    let account: Option<Uuid> = sqlx::query_scalar(
        "SELECT coalesce(a.merged_into, a.id) FROM billing.account a WHERE a.id = coalesce((SELECT account_id FROM billing.invoice WHERE id = $1 AND (kind = 'credit_note' OR run_id IS NULL)),
           (SELECT d.account_id FROM billing.write_off w JOIN billing.debt_case d ON d.id = w.case_id WHERE w.id = $1 AND w.state = 'approved'),
           (SELECT e.account_id FROM billing.ledger_txn t JOIN billing.ledger_entry e ON e.txn_id = t.id WHERE t.source_id = $1 AND t.kind IN ('credit_given', 'refund_forgiven') AND e.account_id IS NOT NULL LIMIT 1))",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let payer = hold(tx, account.ok_or_else(|| Error::not_found("credit"))?).await?;
    caller.need_of("billing.write", payer.club_id, "credit")?;
    say(tx, payer.id, id, body.membership_id, &caller.actor()).await?;
    let actor = caller.actor();
    audit(tx, &actor, "credit.explained", ("account", payer.id), payer.person_id, None, Some(json!({ "credit_id": id, "membership_id": body.membership_id })))
        .await?;
    event(tx, &actor, "credit.explained", ("account", payer.id), 1, json!({ "credit_id": id })).await?;
    let answer = Answer::new(StatusCode::OK, 1, &body)?;
    change.finish(&app, answer).await
}

/// Keeps what a person said a credit was for.
pub(super) async fn say(tx: &mut PgConnection, account: Uuid, credit: Uuid, membership: Option<Uuid>, actor: &Value) -> Result<()> {
    if let Some(m) = membership {
        let billed: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM memberships.membership m WHERE m.id = $1 AND (m.account_id = $2 OR EXISTS (SELECT 1 FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.membership_id = $1 AND i.account_id = $2))",
        )
        .bind(m)
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
        billed.ok_or_else(|| Error::invalid("membership_id", "This payer was never billed for that membership."))?;
    }
    sqlx::query(
        "INSERT INTO billing.credit_about (credit_id, membership_id, actor) VALUES ($1, $2, $3)
         ON CONFLICT (credit_id) DO UPDATE SET membership_id = excluded.membership_id, actor = excluded.actor, updated_at = now()",
    )
    .bind(credit)
    .bind(membership)
    .bind(actor)
    .execute(tx)
    .await?;
    Ok(())
}
