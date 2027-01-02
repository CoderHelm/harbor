//! What the next bill takes for one membership, worked out the way the run does it. This is what people are told at the desk.

use chrono::{Months, NaiveDate};
use harbor_core::membership::{Item, Life};
use sqlx::PgConnection;
use uuid::Uuid;

use super::corrections::{self, first_day};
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
    /// The last day that a person settles by hand: another system billed it, or the membership was given back since.
    pub billed_elsewhere: Option<NaiveDate>,
    /// Nobody has said until when another system billed it, so nobody knows when Harbor bills it next.
    pub no_last_day: bool,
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
    let mut fixes = corrections::of(db, &club, std::slice::from_ref(k)).await?.fixes;
    let paying = payers_named(db, &club, next.as_ref().map_or(&[], |n| &n.1), Before::Bills(&fixes)).await?;
    fixes.retain(|f| f.account_id == own && f.given.is_none());
    let corrected_minor = fixes.iter().map(|f| f.total()).sum();
    let mut noted = fees::open(db, club.id, Which { account: Some(own), ..Which::default() }).await?;
    noted.retain(|f| f.membership_id == Some(k.membership_id));
    let no_last_day = k.billed_through.is_none() && !owed::nobody_said(db, &[k.membership_id]).await?.is_empty();
    let mut out = Ahead { next: None, corrected_minor, billed_elsewhere, no_last_day };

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

/// The last bill there will be for a membership that ends: its day and its sum. Nothing where that is not certain, as with a change
/// of club or payer before the end, credit that is used up somewhere on the way, or days that another system may have billed.
pub async fn last(db: &mut PgConnection, k: &Known) -> Result<Option<(NaiveDate, i64)>> {
    let Some(ends) = k.life.ends_on else { return Ok(None) };
    let ahead = of(db, k).await?;
    let Some(next) = ahead.next.filter(|_| !ahead.no_last_day) else { return Ok(None) };
    let now = k.life.term_on(next.on);
    let same = |t: &harbor_core::membership::Term| t.club_id == now.club_id && t.account_id == now.account_id && t.currency == now.currency;
    let club = settings::club(db, now.club_id).await?;
    if ends > club.today + Months::new(23) || !k.life.terms.iter().filter(|t| t.from > next.on).all(same) {
        return Ok(None);
    }
    let mut months = owed::coming(db, k, &club, owed::Since::LastBilled, 24).await?;
    let (Some((month, owed)), false) = (months.pop(), months.is_empty()) else { return Ok(Some((next.on, next.amount_minor))) };
    if next.amount_minor == 0 {
        return Ok(None);
    }
    let paying = payers_named(db, &club, &owed, Before::Bills(&[])).await?;
    let Some(due) = dues(&owed, &paying, &books(db, club.id).await?, &Ways::default(), &club).remove(&(now.account_id, None)) else { return Ok(None) };
    let sum = due.bill(&settings::rates(db, club.id, month).await?, &club).priced.total();
    let on = owed.iter().filter(|o| o.amount() != 0).map(|o| o.from).min().unwrap_or(month);
    Ok((sum > 0).then_some((on, sum)))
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
