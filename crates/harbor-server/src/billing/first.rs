//! The first bill of a membership, made in the transaction that sells it, so that the payer can pay at the desk.

use chrono::NaiveDate;
use harbor_core::money;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::ahead;
use super::invoices::{self, Invoice, New, hold};
use super::owed::{self, Since, month_of};
use super::payments::{NOT_OURS, PAID_THERE, PART_NOT_OURS, may_charge, paid_there};
use super::runs::{Ways, books, dues, payers};
use super::settings;
use crate::error::{Error, Result};
use crate::memberships::effect::ExpectedPayment;
use crate::memberships::known;

/// What of the next payment is due when the membership is sold: all of it, or nothing when the first month is free and the
/// payment is for a later one.
pub fn at_sale(next: Option<&ExpectedPayment>, starts_on: NaiveDate, today: NaiveDate) -> i64 {
    next.filter(|n| month_of(n.on) == month_of(starts_on.max(today))).map_or(0, |n| n.amount_minor)
}

/// Bills the days of the first month that nobody billed yet, with the fee on joining and tax. `told` is what the payer was
/// told they pay now, after their credit, and nothing is billed when it is another amount. The days are recorded as a run
/// records them, so no run bills them again, and a second call gives the same bill. None when nothing is to be paid yet.
///
/// Call it after the membership is saved, in the same transaction. It counts the version of the membership up.
pub async fn bill(tx: &mut PgConnection, actor: &Value, membership_id: Uuid, told: i64) -> Result<Option<Invoice>> {
    let row: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT account_id, club_id FROM memberships.membership WHERE id = $1").bind(membership_id).fetch_optional(&mut *tx).await?;
    let (account, club) = row.ok_or_else(|| Error::not_found("membership"))?;
    // The payer first and then the membership, as a run does.
    let own = hold(tx, account).await?;
    sqlx::query("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(membership_id).execute(&mut *tx).await?;
    // From here on nobody takes over or goes back until this is saved, so the answer stays true.
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let before: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT i.id, i.run_id FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id
         WHERE i.account_id = $1 AND i.kind = 'invoice' AND l.membership_id = $2 ORDER BY i.created_at, i.id LIMIT 1",
    )
    .bind(account)
    .bind(membership_id)
    .fetch_optional(&mut *tx)
    .await?;
    match before {
        Some((id, None)) => return Ok(Some(invoices::one(tx, id).await?)),
        Some(_) => return Err(Error::conflict("A billing run has billed this membership already.")),
        None => {}
    }

    let club = settings::club(tx, club).await?;
    let k = known(tx, &[membership_id]).await?.pop().ok_or_else(|| Error::not_found("membership"))?;
    // The one place that says what the next payment is, so that nobody pays another amount than they were told.
    let next = ahead::of(tx, &k).await?.next;
    let now = at_sale(next.as_ref(), k.life.starts_on, club.today);
    if now != told {
        let amount = |minor| money::format(minor, &own.currency);
        return Err(Error::conflict(format!("The first payment is {} {} and not {}. Look at it again.", amount(now), own.currency, amount(told))));
    }
    let month = month_of(k.life.starts_on.max(club.today)).0;
    let owed = owed::owed(tx, club.id, month, Since::LastBilled, Some(&[membership_id])).await?;
    // Without the ways to pay, everything a payer owes for the membership comes together.
    let due = dues(&owed, &payers(tx, &club, &owed).await?, &books(tx, club.id).await?, &Ways::default(), &club);
    let rates = settings::rates(tx, club.id, month).await?;
    let mut bills = Vec::new();
    for ((payer, _), d) in due {
        let bill = d.bill(&rates, &club);
        if bill.priced.total() == 0 {
            continue;
        }
        let whole = payer == account;
        if !may_charge(tx, payer).await? {
            return Err(Error::conflict(if whole { NOT_OURS } else { PART_NOT_OURS }));
        }
        if whole && paid_there(tx, payer).await? {
            return Err(Error::conflict(PAID_THERE));
        }
        bills.push((payer, bill.lines));
    }
    if bills.is_empty() {
        return Ok(None);
    }
    for o in &owed {
        owed::billed(tx, o, &club, &rates).await?;
    }
    let mut made = None;
    for (payer, lines) in bills {
        let (from, to) = (lines.iter().filter_map(|l| l.period).map(|p| p.0).min(), lines.iter().filter_map(|l| l.period).map(|p| p.1).max());
        let new = New { lines, due_on: None, period: from.zip(to), run_id: None, taxed_on: month, actor };
        // A company that pays a part is billed for it here, because no run bills these days again.
        let who = if payer == account { None } else { Some(hold(tx, payer).await?) };
        let bill = Box::pin(invoices::issue(tx, &club, who.as_ref().unwrap_or(&own), new)).await?;
        if payer == account {
            made = Some(bill);
        }
    }
    let open = made.as_ref().map_or(0, |m| m.open);
    if open != told {
        return Err(Error::conflict("What is to pay for this membership has just changed. Look at it again."));
    }
    match made {
        Some(m) => Ok(Some(invoices::one(tx, m.id).await?)),
        None => Ok(None),
    }
}
