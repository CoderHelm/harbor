//! What somebody bought at the desk on account. The next bill of whoever pays for it has it. The sale posted the money,
//! the income and the tax when it was made, so the lines on the bill post nothing. They only say what it is for.

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;
use harbor_core::money::format as money;
use harbor_core::tax::{part, spread};
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::invoices::{self, Billed, Fixed, Line, hold};
use super::settings::{self, Club};
use super::{debts, fees, stops};
use crate::error::{Error, Result};
use crate::stock::SHOP_INCOME;

const KEY: &str = "sale:";
const BACK: &str = "sale-back:";

/// The payment on account that an invoice line is for.
pub(super) fn payment(once_key: &str) -> Option<Uuid> {
    once_key.strip_prefix(KEY)?.split(':').next()?.parse().ok()
}

#[derive(FromRow)]
struct Open {
    sale_payment_id: Uuid,
    sale_id: Uuid,
    account_id: Uuid,
    whole_minor: i64,
    open_minor: i64,
    /// Paid by others, or in another way, before this part of the same sale.
    before_minor: i64,
    /// Something came back and the money went another way, so the account still owes for all of it.
    other_way: bool,
    number: i64,
    sold_on: NaiveDate,
    person_id: Option<Uuid>,
    currency: String,
}

/// A line of a sale, less what came back of it.
#[derive(FromRow)]
struct Sold {
    id: Uuid,
    sale_id: Uuid,
    name: String,
    whole_quantity: i64,
    quantity: i64,
    price_minor: i64,
    tax_minor: i64,
    back_minor: i64,
    back_tax_minor: i64,
    tax_included: bool,
    income: Option<String>,
    tax_category: Option<String>,
    taxes: Option<sqlx::types::Json<Vec<(String, i32)>>>,
}

impl Sold {
    /// A price of this line before tax, and its tax.
    fn split(&self, price: i64, tax: i64) -> (i64, i64) {
        (if self.tax_included { price - tax } else { price }, tax)
    }
    /// The rates it was sold with. A sale that did not write them down says only how much tax there was.
    fn rates(&self) -> Vec<(String, i32)> {
        let known = self.taxes.as_ref().map(|t| t.0.clone()).unwrap_or_default();
        if !known.is_empty() || self.tax_minor == 0 {
            return known;
        }
        let (net, tax) = self.split(self.price_minor, self.tax_minor);
        vec![("Tax".into(), i32::try_from(part(tax, 1_000_000, net)).unwrap_or_default())]
    }
}

/// A payment on account that waits for a bill, and the lines it would get there.
pub(super) struct Waiting {
    pub payment: Uuid,
    pub account: Uuid,
    pub lines: Vec<Line>,
}

/// What a run at this club would bill, oldest first: for everybody, or for some accounts. A company pays what its
/// agreement says and never what somebody takes at the desk.
pub(super) async fn waiting(db: &mut PgConnection, club: &Club, only: Option<&[Uuid]>) -> Result<Vec<Waiting>> {
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND a.currency = $2 AND a.person_id IS NOT NULL AND ($3::uuid[] IS NULL OR a.id = ANY($3))
           AND a.id IN (SELECT sp.account_id FROM billing.desk_waiting w JOIN desk.sale_payment sp ON sp.id = w.sale_payment_id WHERE $3 IS NULL OR sp.account_id = ANY($3))
           AND platform.may_charge(a.club_id, a.person_id)",
    )
    .bind(club.id)
    .bind(&club.currency)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    if accounts.is_empty() {
        return Ok(Vec::new());
    }
    let found: Vec<Open> = sqlx::query_as(
        "SELECT o.sale_payment_id, o.sale_id, o.account_id, o.whole_minor, o.open_minor, s.number, s.sold_on, s.person_id, s.currency::text AS currency,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM desk.sale_payment WHERE sale_id = s.id AND id < o.sale_payment_id) AS before_minor,
           EXISTS (SELECT 1 FROM desk.sale t JOIN desk.sale_payment r ON r.sale_id = t.id WHERE t.returns_id = s.id AND r.method <> 'on_account') AS other_way
         FROM billing.desk_left($1) o JOIN desk.sale s ON s.id = o.sale_id WHERE o.open_minor > 0 ORDER BY s.created_at, o.sale_payment_id",
    )
    .bind(accounts)
    .fetch_all(&mut *db)
    .await?;
    let sales: Vec<Uuid> = found.iter().map(|o| o.sale_id).collect();
    let sold: Vec<Sold> = sqlx::query_as(
        "SELECT l.id, l.sale_id, l.name, l.quantity::bigint AS whole_quantity, l.quantity - r.quantity AS quantity, l.unit_minor * l.quantity - l.off_minor AS price_minor, l.tax_minor, r.price_minor AS back_minor,
           r.tax_minor AS back_tax_minor, l.tax_included, l.income, l.tax_category, l.taxes
         FROM desk.sale_line l CROSS JOIN LATERAL (SELECT coalesce(sum(quantity), 0)::bigint AS quantity, coalesce(sum(unit_minor * quantity - off_minor), 0)::bigint AS price_minor,
           coalesce(sum(tax_minor), 0)::bigint AS tax_minor FROM desk.sale_line WHERE returns_line_id = l.id) r
         WHERE l.sale_id = ANY($1) ORDER BY l.id",
    )
    .bind(sales)
    .fetch_all(db)
    .await?;
    let mut by: HashMap<Uuid, Vec<Sold>> = HashMap::new();
    for l in sold {
        by.entry(l.sale_id).or_default().push(l);
    }
    Ok(found
        .into_iter()
        .map(|o| {
            let lines = lines(&o, by.get(&o.sale_id).map(Vec::as_slice).unwrap_or_default(), club);
            Waiting { payment: o.sale_payment_id, account: o.account_id, lines }
        })
        .collect())
}

/// What the next run would bill one account for all of this.
pub(super) async fn on_next_bill(db: &mut PgConnection, club: &Club, account: Uuid) -> Result<Vec<Line>> {
    Ok(waiting(db, club, Some(&[account])).await?.into_iter().flat_map(|w| w.lines).collect())
}

/// What lines from the desk come to with tax.
pub(super) fn sum(lines: &[Line]) -> i64 {
    lines.iter().filter_map(|l| l.fixed.as_ref()).map(|f| f.net + f.tax).sum()
}

fn lines(o: &Open, sold: &[Sold], club: &Club) -> Vec<Line> {
    let whole = |l: &Sold| l.split(l.price_minor, l.tax_minor);
    let left = |l: &Sold| l.split(l.price_minor - l.back_minor, l.tax_minor - l.back_tax_minor);
    let worth: Vec<(i64, i64)> = sold.iter().map(|l| if o.other_way { whole(l) } else { left(l) }).collect();
    let totals: Vec<i64> = worth.iter().map(|(net, tax)| net + tax).collect();
    let all: i64 = totals.iter().sum();
    let of = o.whole_minor.max(all);
    let mut detail = format!("Bought at the desk on {}, receipt {}", o.sold_on.format("%b %-d"), o.number);
    if o.open_minor < of {
        detail += &format!(", {} of {}", money(o.open_minor, &o.currency), money(of, &o.currency));
    }
    let shares = spread(o.open_minor, &totals);
    // Where several pay for one sale, the tax of each begins where the one before ended, so together it is the tax of the sale.
    let before = spread(o.before_minor.min(all - o.open_minor).max(0), &totals);
    sold.iter()
        .zip(worth)
        .zip(shares.into_iter().zip(before))
        .filter(|(_, (share, _))| *share != 0)
        .map(|((l, (net, tax)), (share, before))| {
            let tax = part(before + share, tax, net + tax) - part(before, tax, net + tax);
            let quantity = if o.other_way { l.whole_quantity } else { l.quantity };
            Line {
                description: if quantity > 1 { format!("{quantity} x {}", l.name) } else { l.name.clone() },
                detail: Some(detail.clone()),
                amount_minor: if club.settings.prices_include_tax { share } else { share - tax },
                tax_category: l.tax_category.clone().unwrap_or_else(|| club.settings.default_tax.clone()),
                ledger_code: l.income.clone().unwrap_or_else(|| SHOP_INCOME.into()),
                membership_id: None,
                plan_id: None,
                person_id: o.person_id,
                period: None,
                days: None,
                once_key: Some(format!("{KEY}{}:{}", o.sale_payment_id, l.id)),
                fixed: Some(Fixed { correction_id: None, net: share - tax, tax, rates: l.rates() }),
            }
        })
        .collect()
}

/// Notes which payments a new bill is for. The database takes each of them once.
pub(super) async fn billed(tx: &mut PgConnection, invoice: Uuid, lines: &[Line]) -> Result<()> {
    let mut payments: Vec<Uuid> = lines.iter().filter_map(|l| payment(l.once_key.as_deref()?)).collect();
    payments.sort_unstable();
    payments.dedup();
    if !payments.is_empty() {
        sqlx::query("INSERT INTO billing.desk_billed (sale_payment_id, invoice_id) SELECT id, $2 FROM unnest($1::uuid[]) id")
            .bind(payments)
            .bind(invoice)
            .execute(tx)
            .await?;
        stops::here().await;
    }
    Ok(())
}

/// What each payer had of this on a bill in the month a day begins, to hold the next month against.
pub(super) async fn billed_in(db: &mut PgConnection, club: &Club, month: NaiveDate) -> Result<Vec<(Uuid, Line)>> {
    fees::billed_as(db, club, month, "sale:%").await
}

/// What a return gives back to an account, and what came back: each line of the sale with its worth.
pub struct Back<'a> {
    pub sale: Uuid,
    pub returned: Uuid,
    pub account: Uuid,
    pub amount_minor: i64,
    pub lines: &'a [(Uuid, i64)],
    pub why: &'a str,
}

/// A line of a bill that is for a sale, and what was taken off it before.
#[derive(FromRow)]
struct OnBill {
    invoice_id: Uuid,
    #[sqlx(flatten)]
    line: Billed,
    credited_minor: i64,
}

impl OnBill {
    fn whole(&self) -> i64 {
        self.line.net_minor + self.line.tax_minor
    }
    /// The payment and the line of the sale.
    fn of(&self) -> &str {
        self.line.once_key.as_deref().and_then(|k| k.strip_prefix(KEY)).unwrap_or_default()
    }
    fn is_for(&self, line: Uuid) -> bool {
        self.of().rsplit(':').next().and_then(|k| k.parse().ok()) == Some(line)
    }
}

const LOOK_FIRST: &str = "A part of the bill with this sale was taken off before, perhaps for this. Someone who works on bills has to look at this first.";

/// Refuses a return of a sale on a bill that something else was taken off, however the money goes back.
pub async fn unclear(db: &mut PgConnection, sale: Uuid) -> Result<()> {
    let unclear: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM desk.sale_payment sp JOIN billing.desk_billed d ON d.sale_payment_id = sp.id JOIN billing.invoice n ON n.credits_id = d.invoice_id
           WHERE sp.sale_id = $1 AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = n.id AND (once_key LIKE 'booking-back:%' OR once_key LIKE 'sale-back:%')))",
    )
    .bind(sale)
    .fetch_one(db)
    .await?;
    if unclear { Err(Error::conflict(LOOK_FIRST)) } else { Ok(()) }
}

/// Refuses to give money back for a part of a sale that was written off, because nobody paid it. `amount` is what goes back in
/// another way than to the account it was sold on. There the bill and what was written off get smaller instead.
pub async fn was_paid(db: &mut PgConnection, sale: Uuid, amount: i64) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    let (left, written_off, currency): (i64, i64, String) = sqlx::query_as(
        "SELECT s.total_minor - (SELECT coalesce(sum(total_minor), 0) FROM desk.sale WHERE returns_id = s.id)::bigint,
           (SELECT coalesce(sum(least(b.minor, o.minor)), 0)::bigint FROM (
               SELECT d.invoice_id, sum((SELECT coalesce(sum(net_minor + tax_minor), 0) FROM billing.invoice_line WHERE invoice_id = d.invoice_id AND once_key LIKE 'sale:' || sp.id || ':%')
                 - (SELECT coalesce(sum(c.net_minor + c.tax_minor), 0) FROM billing.invoice n JOIN billing.invoice_line c ON c.invoice_id = n.id
                     WHERE n.credits_id = d.invoice_id AND c.once_key LIKE 'sale-back:%' AND split_part(c.once_key, ':', 3) = sp.id::text)) AS minor
               FROM desk.sale_payment sp JOIN billing.desk_billed d ON d.sale_payment_id = sp.id WHERE sp.sale_id = s.id GROUP BY d.invoice_id) b
             CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0) AS minor FROM billing.settlement WHERE invoice_id = b.invoice_id AND kind = 'write_off') o),
           s.currency::text
         FROM desk.sale s WHERE s.id = $1",
    )
    .bind(sale)
    .fetch_one(db)
    .await?;
    let most = (left - written_off).max(0);
    if written_off > 0 && amount > most {
        return Err(Error::conflict(format!(
            "A part of this sale was written off and never paid. Up to {} {currency} can go back this way. Put the rest on the account it was sold on.",
            money(most, &currency)
        )));
    }
    Ok(())
}

/// Takes what came back off the bill the sale is on, with a credit note. The return posted the money, so the note does not.
/// The next bill has only what is left of a sale that is on none yet. What was paid before goes to other bills, and then to account credit.
pub async fn came_back(tx: &mut PgConnection, b: Back<'_>, actor: &Value) -> Result<()> {
    let payer = hold(tx, b.account).await?;
    let club = settings::club(tx, payer.club_id).await?;
    unclear(tx, b.sale).await?;
    let on_bill: Vec<OnBill> = sqlx::query_as(
        "SELECT l.invoice_id, l.description, l.detail, l.net_minor, l.tax_minor, l.tax_category, l.ledger_code, l.membership_id, l.plan_id, l.person_id, l.once_key, l.taxes,
           coalesce((SELECT sum(c.net_minor + c.tax_minor) FROM billing.invoice n JOIN billing.invoice_line c ON c.invoice_id = n.id
             WHERE n.credits_id = l.invoice_id AND c.once_key LIKE 'sale-back:%' AND split_part(c.once_key, ':', 3) || ':' || split_part(c.once_key, ':', 4) = substr(l.once_key, 6)), 0)::bigint AS credited_minor
         FROM desk.sale_payment sp JOIN billing.desk_billed d ON d.sale_payment_id = sp.id JOIN billing.invoice_line l ON l.invoice_id = d.invoice_id AND l.once_key LIKE 'sale:' || sp.id || ':%'
         WHERE sp.sale_id = $1 AND sp.account_id = $2 ORDER BY l.invoice_id, l.position",
    )
    .bind(b.sale)
    .bind(b.account)
    .fetch_all(&mut *tx)
    .await?;
    // First off the lines that came back. What is over comes off the others of the same sale, when a part of it was paid before the bill.
    let mut takes = vec![0i64; on_bill.len()];
    let mut left = b.amount_minor;
    for (line, worth) in b.lines {
        let mut worth = *worth;
        for (l, taken) in on_bill.iter().zip(&mut takes).filter(|(l, _)| l.is_for(*line)) {
            let take = (l.whole() - l.credited_minor - *taken).min(worth).min(left).max(0);
            *taken += take;
            worth -= take;
            left -= take;
        }
    }
    for (l, taken) in on_bill.iter().zip(&mut takes) {
        let take = (l.whole() - l.credited_minor - *taken).min(left).max(0);
        *taken += take;
        left -= take;
    }
    let mut by: BTreeMap<Uuid, Vec<(Billed, (i64, i64), String)>> = BTreeMap::new();
    for (l, take) in on_bill.into_iter().zip(takes).filter(|(_, take)| *take > 0) {
        let tax_at = |credited| part(credited, l.line.tax_minor, l.whole());
        let tax = tax_at(l.credited_minor + take) - tax_at(l.credited_minor);
        let key = format!("{BACK}{}:{}", b.returned, l.of());
        by.entry(l.invoice_id).or_default().push((l.line, (take - tax, tax), key));
    }
    for (invoice, off) in by {
        invoices::sale_back(tx, &club, &payer, invoice, off, b.why, actor).await?;
    }
    invoices::use_ahead(tx, &club, &payer, b.amount_minor, actor).await?;
    debts::look(tx, &club, payer.id).await
}
