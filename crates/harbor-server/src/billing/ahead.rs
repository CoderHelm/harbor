//! What the next bill takes for one membership, worked out the way the run does it. This is what people are told at the desk.

use chrono::{Months, NaiveDate};
use harbor_core::membership::{Item, Life};
use sqlx::PgConnection;
use uuid::Uuid;

use super::books::Books;
use super::corrections::{self, first_day};
use super::fees::{self, Which};
use super::owed::{self, Owed, days, month_of};
use super::runs::{Part, Ways, dues, payers};
use super::settings::Club;
use super::{desk_sales, invoices, ledger, settings};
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
}

/// What the payer bought on account and the next run bills, and whether it comes on the same bill as this membership.
/// Only for the payer: nobody else is told what they bought. `about` is who is looked at, or else whoever holds the membership.
async fn bought(db: &mut PgConnection, k: &Known, club: &Club, own: Uuid, about: Option<Uuid>, next: Option<NaiveDate>) -> Result<(Vec<invoices::Line>, bool)> {
    let about = about.or_else(|| k.life.people.iter().rev().find(|p| p.role == "holder").map(|p| p.person_id));
    let payer: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(own).fetch_one(&mut *db).await?;
    if payer.is_none() || payer != about {
        return Ok((Vec::new(), false));
    }
    let lines = desk_sales::on_next_bill(db, club, own).await?;
    if lines.is_empty() {
        return Ok((lines, false));
    }
    // One membership names the sum. With several, or parts of others, it is said once, at the account.
    let others: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership WHERE account_id = $1 AND id <> $2 AND ($4 OR (state <> 'ended' AND (ends_on IS NULL OR ends_on >= $3))))
           OR EXISTS (SELECT 1 FROM billing.split WHERE account_id = $1 AND membership_id <> $2 AND (ends_on IS NULL OR ends_on >= $3))",
    )
    .bind(own)
    .bind(k.membership_id)
    .bind(club.today)
    .bind(next.is_none())
    .fetch_one(&mut *db)
    .await?;
    // The next run bills it, whatever the membership waits for, and with the usual way to pay.
    let soon = next.is_none_or(|month| month <= month_of(club.today).0 + Months::new(1));
    let ways = Ways::read(db, club.id, &[k.membership_id]).await?;
    let together = !others && soon && ways.of(k.membership_id, own) == ways.usual(own);
    Ok((lines, together))
}

/// Looks ahead from a membership as it is given, which may be how it would stand after a change. `about` is the person looked at.
pub async fn of(db: &mut PgConnection, k: &Known, about: Option<Uuid>) -> Result<Ahead> {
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
    fixes.retain(|f| f.account_id == own && f.given.is_none());
    let corrected_minor = fixes.iter().map(|f| f.total()).sum();
    let mut noted = fees::open(db, club.id, Which { account: Some(own), ..Which::default() }).await?;
    noted.retain(|f| f.membership_id == Some(k.membership_id));
    let (desk, together) = bought(db, k, &club, own, about, next.as_ref().map(|n| n.0)).await?;
    let on_account = !desk.is_empty() && !together;
    let desk = if together { desk } else { Vec::new() };
    let mut out = Ahead { next: None, corrected_minor, billed_elsewhere };

    let (month, owed) = match next {
        Some(next) => next,
        // Nothing more is billed, so only something still to pay makes a bill.
        None if corrected_minor > 0 || !noted.is_empty() || !desk.is_empty() => (month_of(club.today).0 + Months::new(1), Vec::new()),
        None => return Ok(out),
    };
    let books = Books::read(db, &club, month).await?;
    // Without the ways to pay, everything this payer owes for the membership comes together.
    let mut all = dues(&owed, &payers(db, &club, &owed).await?, &books, &Ways::default());
    let mut due = all.remove(&(own, None)).unwrap_or_default();
    let mut parts = parts(&k.life, &owed, own);
    // Shared with another payer, so the lines are not the whole price.
    if parts.iter().map(|p| p.amount_minor).sum::<i64>() != due.lines.iter().map(|l| l.1.amount_minor).sum::<i64>() {
        parts = due.lines.iter().map(|(_, l)| part(l.description.clone(), l.period, l.amount_minor)).collect();
    }
    for f in &noted {
        let line = f.line(&books);
        parts.push(part(line.description.clone(), None, line.amount_minor));
        due.lines.push((Part::Fee, line));
    }
    if !desk.is_empty() {
        parts.push(part("Bought on account".into(), None, desk_sales::sum(&desk)));
        due.lines.extend(desk.into_iter().map(|l| (Part::Desk, l)));
    }
    parts.extend(fixes.iter().map(|f| part(f.description.clone(), None, f.amount)));
    due.fixes = fixes;
    let bill = due.bill(&settings::rates(db, club.id, month).await?, &club);
    let left = bill.priced.total() - bill.credit();
    let tax = left - parts.iter().map(|p| p.amount_minor).sum::<i64>();
    if tax != 0 {
        parts.push(part("Tax".into(), None, tax));
    }
    let credit = ledger::credit(db, own).await? + invoices::paid_ahead(db, own).await?;
    if left < 0 {
        parts.push(part("Kept as account credit".into(), None, -left));
    } else if credit.min(left) > 0 {
        parts.push(part("Account credit".into(), None, -credit.min(left)));
    }
    let on = owed.iter().filter(|o| o.amount() != 0).map(|o| o.from).min().unwrap_or(month).max(club.today);
    let whole = club.settings.prices_include_tax && bill.priced.tax > 0 && bill.credit() == 0 && credit <= 0;
    out.next = Some(ExpectedPayment { on, amount_minor: (left - credit).max(0), parts, tax_included_minor: whole.then_some(bill.priced.tax), on_account });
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
                Item::Frozen => "Frozen".into(),
                Item::Free => "Free days".into(),
                Item::Addon { name, .. } => name.clone(),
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
