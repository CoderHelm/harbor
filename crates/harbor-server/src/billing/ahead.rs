//! What the next bill takes for one membership, worked out the way the run does it. This is what people are told at the desk.

use std::collections::{BTreeMap, HashMap};

use chrono::{Months, NaiveDate};
use harbor_core::membership::{Item, Life};
use sqlx::PgConnection;
use uuid::Uuid;

use super::corrections::{self, Unsettled, Waits, first_day};
use super::fees::{self, Which};
use super::owed::{self, Owed, days, month_of};
use super::runs::{Before, Part, Ways, books, dues, payers_named};
use super::{invoices, settings};
use crate::error::Result;
use crate::memberships::Known;
use crate::memberships::effect::{ExpectedPart, ExpectedPayment};

#[derive(Default)]
pub struct Ahead {
    pub next: Option<ExpectedPayment>,
    /// What the next bill changes by for days that were billed and cost something else now, with tax.
    pub corrected_minor: i64,
    /// What such days change by that no bill takes yet. It is in no sum here.
    pub held: Held,
    /// The last day that a person settles by hand: another system billed it, or the membership was given back since.
    pub billed_elsewhere: Option<NaiveDate>,
}

/// Corrections that wait for something, by what that is and the club that billed the days. A payer has an account at each club,
/// so they are kept by person or company.
#[derive(Default)]
pub struct Held {
    /// Who pays the next bill, and the club that sends it.
    pub next: Option<(Uuid, Uuid)>,
    pub waits: BTreeMap<(Waits, Uuid), HashMap<Uuid, i64>>,
}

async fn held(db: &mut PgConnection, club: Uuid, own: Uuid, unsettled: Vec<(Uuid, Unsettled)>) -> Result<Held> {
    if unsettled.is_empty() {
        return Ok(Held::default());
    }
    let accounts: Vec<Uuid> = unsettled.iter().flat_map(|(_, u)| u.by_payer.keys().copied()).chain([own]).collect();
    let payers: HashMap<Uuid, Uuid> = sqlx::query_as("SELECT id, coalesce(person_id, company_id) FROM billing.account WHERE id = ANY($1)")
        .bind(accounts)
        .fetch_all(db)
        .await?
        .into_iter()
        .collect();
    let mut out = Held { next: payers.get(&own).map(|p| (*p, club)), ..Held::default() };
    for (club, u) in unsettled {
        let to = out.waits.entry((u.waits, club)).or_default();
        for (account, minor) in u.by_payer {
            if let Some(payer) = payers.get(&account) {
                *to.entry(*payer).or_default() += minor;
            }
        }
    }
    Ok(out)
}

/// Looks ahead from a membership as it is given, which may be how it would stand after a change.
pub async fn of(db: &mut PgConnection, k: &Known) -> Result<Ahead> {
    let harbor_from = first_day(db, &[k.membership_id]).await?.get(&k.membership_id).copied();
    let billed_elsewhere = harbor_from.map_or(k.billed_through, |f| f.pred_opt());
    let unbilled = k.billed_through.and_then(|b| b.succ_opt()).unwrap_or(k.life.starts_on).max(k.life.starts_on);
    let here = settings::club(db, k.life.term_on(unbilled).club_id).await?;
    // The next bill is from the club it is at when the first day that is not billed comes, if it stays that long.
    let term = k.life.term_on(unbilled.max(here.today));
    let club = if term.club_id == here.id { here } else { settings::club(db, term.club_id).await? };
    let own = term.account_id;
    let next = owed::next(db, k, &club).await?;
    let found = corrections::of(db, &club, std::slice::from_ref(k)).await?;
    let mut unsettled: Vec<(Uuid, Unsettled)> = found.unsettled.into_iter().map(|u| (club.id, u)).collect();
    // Days that another club billed are looked at by that club.
    let others: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT club_id FROM billing.days_to_settle WHERE membership_id = $1 AND club_id <> $2 ORDER BY 1")
        .bind(k.membership_id)
        .bind(club.id)
        .fetch_all(&mut *db)
        .await?;
    for other in others {
        let other = settings::club(db, other).await?;
        for mut u in corrections::of(db, &other, std::slice::from_ref(k)).await?.unsettled {
            if other.currency != club.currency {
                u.waits = Waits::Abroad(other.currency.clone(), other.name.clone());
            }
            unsettled.push((other.id, u));
        }
    }
    let held = held(db, club.id, own, unsettled).await?;
    let mut fixes = found.fixes;
    let paying = payers_named(db, &club, next.as_ref().map_or(&[], |n| &n.1), Before::Bills(&fixes)).await?;
    fixes.retain(|f| f.account_id == own && f.given.is_none());
    let corrected_minor = fixes.iter().map(|f| f.total()).sum();
    let mut noted = fees::open(db, club.id, Which { account: Some(own), ..Which::default() }).await?;
    noted.retain(|f| f.membership_id == Some(k.membership_id));
    let mut out = Ahead { next: None, corrected_minor, held, billed_elsewhere };

    let (month, owed) = match next {
        Some(next) => next,
        // Nothing more is billed, so only something still to pay makes a bill.
        None if corrected_minor > 0 || !noted.is_empty() => (month_of(club.today).0 + Months::new(1), Vec::new()),
        None => return Ok(out),
    };
    // Without the ways to pay, everything this payer owes for the membership comes together.
    let mut all = dues(&owed, &paying, &books(db, club.id).await?, &Ways::default(), &club);
    let mut due = all.remove(&(own, None)).unwrap_or_default();
    let mut parts = parts(&k.life, &owed, own);
    // Shared with another payer, so the lines are not the whole price.
    if parts.iter().map(|p| p.amount_minor).sum::<i64>() != due.lines.iter().map(|l| l.1.amount_minor).sum::<i64>() {
        parts = due.lines.iter().map(|(_, l)| part(l.description.clone(), l.period, l.amount_minor)).collect();
    }
    for f in &noted {
        let line = f.line(&club);
        parts.push(part(line.description.clone(), None, line.amount_minor));
        due.lines.push((Part::Fee, line));
    }
    parts.extend(fixes.iter().map(|f| part(f.description.clone(), None, f.amount)));
    due.fixes = fixes;
    let bill = due.bill(&settings::rates(db, club.id, month).await?, &club);
    let left = bill.priced.total() - bill.credit();
    let tax = left - parts.iter().map(|p| p.amount_minor).sum::<i64>();
    if tax != 0 {
        parts.push(part("Tax".into(), None, tax));
    }
    let credit = invoices::usable(db, &[own]).await?.get(&own).map_or(0, |u| u.all());
    if left < 0 {
        parts.push(part("Kept as account credit".into(), None, -left));
    } else if credit.min(left) > 0 {
        parts.push(part("Account credit".into(), None, -credit.min(left)));
    }
    let on = owed.iter().filter(|o| o.amount() != 0).map(|o| o.from).min().unwrap_or(month).max(club.today);
    let whole = club.settings.prices_include_tax && bill.priced.tax > 0 && bill.credit() == 0 && credit <= 0;
    out.next = Some(ExpectedPayment { on, amount_minor: (left - credit).max(0), parts, tax_included_minor: whole.then_some(bill.priced.tax) });
    Ok(out)
}

fn part(text: String, period: Option<(NaiveDate, NaiveDate)>, amount_minor: i64) -> ExpectedPart {
    let dated = period.filter(|p| p.1 < NaiveDate::MAX);
    ExpectedPart { text, from: dated.map(|p| p.0), to: dated.map(|p| p.1), days: None, of_days: None, amount_minor, company_minor: 0 }
}

fn parts(life: &Life, owed: &[Owed], own: Uuid) -> Vec<ExpectedPart> {
    let lines = owed.iter().flat_map(|o| &o.lines).filter(|l| l.account_id == own);
    lines
        .map(|l| {
            let text = match &l.item {
                Item::Membership => life.term_on(l.from).plan.clone(),
                Item::Frozen => if l.amount_minor > 0 { "Freeze fee" } else { "Frozen" }.into(),
                Item::Free => "Free days".into(),
                Item::Addon { name, .. } => name.clone(),
                Item::Once { what, .. } if what == "joining" => "Joining fee".into(),
                Item::Once { what, .. } if what == "freeze" => "Cost of the freeze".into(),
                Item::Once { .. } => "To leave before the commitment ends".into(),
            };
            let dated = !matches!(l.item, Item::Once { .. });
            let some = dated && days(l) < l.of_days;
            ExpectedPart {
                days: some.then(|| days(l)),
                of_days: some.then_some(l.of_days),
                company_minor: l.company_minor,
                ..part(text, dated.then_some((l.from, l.to)), l.amount_minor)
            }
        })
        .collect()
}
