//! Why somebody was charged what they were charged, and what is different from the month before.
//! The causes are those the billing run wrote down when it billed. Nothing is worked out anew.

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::runs::BillChange;
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// A charge with its reason.
#[derive(Serialize, ToSchema)]
pub struct Charge {
    pub payment_id: Uuid,
    #[serde(skip)]
    pub club_id: Uuid,
    /// The club's day.
    pub on: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
    pub state: String,
    /// The card or bank account, or `cash`, `check` or `wire`.
    pub way: String,
    /// What it was for, such as a month or the first line of an invoice.
    pub what: Option<String>,
    /// What the bill came to, with tax. More than the charge when part of it was paid with account credit.
    pub billed_minor: Option<i64>,
    /// The bill of the month before. Left out when Harbor made none, or the charge was not for a monthly bill.
    pub before: Option<Before>,
    /// Set when the month before was billed by the system the club used before.
    pub before_elsewhere: bool,
    /// All of it in one or two sentences, without names.
    pub sentence: String,
}

#[derive(Serialize, ToSchema)]
pub struct Before {
    /// The first day of that month.
    pub month: NaiveDate,
    pub billed_minor: i64,
    pub difference_minor: i64,
    /// They come to the difference. Besides the kinds of a billing run there are `tax`, and `only_last_month` for what
    /// was on the bill before and belongs to no month.
    pub causes: Vec<BillChange>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    club_id: Uuid,
    account_id: Uuid,
    on: NaiveDate,
    amount_minor: i64,
    currency: String,
    state: String,
    way: String,
    invoice_minor: Option<i64>,
    line: Option<String>,
    more_lines: i64,
    item: Option<Uuid>,
}

#[derive(FromRow)]
struct Item {
    month: NaiveDate,
    method_id: Option<Uuid>,
    net_minor: i64,
    tax_minor: i64,
    total_minor: i64,
    previous_minor: i64,
    changes: Stored<Vec<BillChange>>,
}

const ITEM: &str = "SELECT r.period_start AS month, i.method_id, i.net_minor, i.tax_minor, i.total_minor, i.previous_minor, i.changes
    FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id";

fn cause(kind: &str, amount_minor: i64) -> BillChange {
    BillChange { kind: kind.into(), membership_id: None, plan: String::new(), person: None, amount_minor }
}

/// The bill of the month before, and what makes the difference to this one. Every cent of it has a cause.
fn compared(now: &Item, then: &Item) -> Before {
    let mut causes = now.changes.0.clone();
    causes.push(cause("only_last_month", now.previous_minor - then.net_minor));
    causes.push(cause("tax", now.tax_minor - then.tax_minor));
    let difference_minor = now.total_minor - then.total_minor;
    let left = difference_minor - causes.iter().map(|c| c.amount_minor).sum::<i64>();
    causes.push(cause("other", left));
    causes.retain(|c| c.amount_minor != 0);
    Before { month: then.month, billed_minor: then.total_minor, difference_minor, causes }
}

fn money(minor: i64, currency: &str) -> String {
    let sum = harbor_core::money::format(minor.abs(), currency);
    if currency == "USD" { format!("${sum}") } else { format!("{sum} {currency}") }
}

fn words(c: &BillChange) -> String {
    let more = c.amount_minor > 0;
    let what = match c.kind.as_str() {
        "started" => "new",
        "ended" => "ended",
        "frozen" => "frozen",
        "back" => "back from a freeze",
        "free_days" if more => "fewer free days",
        "free_days" => "free days",
        "price" if more => "higher price",
        "price" => "lower price",
        "part_month" => "billed for more or fewer days of the month",
        "yearly" if more => "yearly payment",
        "yearly" => "no yearly payment this month",
        "once" if more => "single payment",
        "once" => "no single payment this month",
        "caught_up" => "days from before",
        "billed" => "billed already",
        "shared" => "shared differently",
        "extra" => "extras",
        "leaving" => "leaving early",
        "booking_fee" if more => return "late cancels and missed classes".into(),
        "booking_fee" => return "fewer late cancels and missed classes".into(),
        "corrected" => "days billed before were corrected",
        "left_out" => "left out, since it changed",
        "tax" => return "tax".into(),
        "only_last_month" => return "something that was only on the bill before".into(),
        _ => return "something else".into(),
    };
    if c.plan.is_empty() { what.into() } else { format!("{}, {what}", c.plan) }
}

fn sentence(c: &Charge) -> String {
    let (sum, day) = (money(c.amount_minor, &c.currency), c.on.format("%-d %B %Y"));
    let mut text = match c.state.as_str() {
        "paid" => format!("{sum} was paid by {} on {day}", c.way),
        "declined" => format!("{sum} was asked for on {day} and declined by {}", c.way),
        "missed" => format!("{sum} was to be charged on {day} and never reached the provider"),
        _ => format!("{sum} was asked for on {day} by {}, and it is not known yet how it ended", c.way),
    };
    if let Some(what) = &c.what {
        text += &format!(", for {what}");
    }
    text += ".";
    if let Some(billed) = c.billed_minor.filter(|b| *b > c.amount_minor) {
        text += &format!(" The bill came to {}.", money(billed, &c.currency));
    }
    if let Some(b) = &c.before {
        let month = b.month.format("%B");
        text += &match b.difference_minor {
            0 => format!(" The same as in {month}."),
            by => {
                let causes: Vec<String> = match b.causes.as_slice() {
                    [one] => vec![words(one)],
                    all => all
                        .iter()
                        .map(|part| format!("{} ({}{})", words(part), if part.amount_minor < 0 { "-" } else { "+" }, money(part.amount_minor, &c.currency)))
                        .collect(),
                };
                format!(" {} {} than in {month}: {}.", money(by, &c.currency), if by > 0 { "more" } else { "less" }, causes.join("; "))
            }
        };
    } else if c.before_elsewhere {
        text += " The month before was billed by the system used before.";
    }
    text
}

/// A payment with its reason. None when there is no payment of this id.
pub async fn of(db: &mut PgConnection, payment: Uuid) -> Result<Option<Charge>> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT p.id, p.club_id, p.account_id, (coalesce(p.settled_at, p.created_at) AT TIME ZONE c.time_zone)::date AS on, coalesce(p.taken_minor, p.amount_minor) AS amount_minor,
           p.currency::text AS currency, p.state, coalesce(m.label, p.how) AS way, i.total_minor AS invoice_minor,
           (SELECT description FROM billing.invoice_line WHERE invoice_id = i.id ORDER BY position LIMIT 1) AS line,
           greatest((SELECT count(*) FROM billing.invoice_line WHERE invoice_id = i.id) - 1, 0) AS more_lines,
           coalesce(p.run_item_id, f.run_item_id, (SELECT id FROM billing.run_item WHERE invoice_id = i.id LIMIT 1)) AS item
         FROM billing.payment p JOIN platform.club c ON c.id = p.club_id LEFT JOIN billing.payment_method m ON m.id = p.method_id
         LEFT JOIN billing.payment f ON f.id = p.retry_of
         LEFT JOIN billing.invoice i ON i.id = coalesce(p.invoice_id, f.invoice_id) WHERE p.id = $1",
    )
    .bind(payment)
    .fetch_optional(&mut *db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let item: Option<Item> = match row.item {
        Some(id) => sqlx::query_as(crate::db::fixed(format!("{ITEM} WHERE i.id = $1"))).bind(id).fetch_optional(&mut *db).await?,
        None => None,
    };
    let (mut before, mut before_elsewhere) = (None, false);
    if let Some(item) = &item {
        let month = item.month - chrono::Months::new(1);
        let then: Vec<Item> = sqlx::query_as(crate::db::fixed(format!(
            "{ITEM} WHERE i.account_id = $1 AND r.period_start = $2 AND r.club_id = $3 AND r.kind = 'bill' AND i.invoice_id IS NOT NULL ORDER BY i.id"
        )))
        .bind(row.account_id)
        .bind(month)
        .bind(row.club_id)
        .fetch_all(&mut *db)
        .await?;
        // Two bills in a month are told apart by their card or account. Without that nothing is compared.
        let same = then.iter().find(|t| t.method_id == item.method_id).or(if then.len() == 1 { then.first() } else { None });
        before = same.map(|t| compared(item, t));
        before_elsewhere = then.is_empty()
            && sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.old_invoice WHERE account_id = $1 AND period_from >= $2 AND period_from < $3)")
                .bind(row.account_id)
                .bind(month)
                .bind(item.month)
                .fetch_one(&mut *db)
                .await?;
    }
    let what = match (&item, row.line) {
        (Some(i), _) => Some(i.month.format("%B %Y").to_string()),
        (None, Some(line)) if row.more_lines > 0 => Some(format!("{line} and {} more", row.more_lines)),
        (None, line) => line,
    };
    let mut charge = Charge {
        payment_id: row.id,
        club_id: row.club_id,
        on: row.on,
        amount_minor: row.amount_minor,
        currency: row.currency,
        state: row.state,
        way: row.way,
        what,
        billed_minor: item.as_ref().map(|i| i.total_minor).or(row.invoice_minor),
        before,
        before_elsewhere,
        sentence: String::new(),
    };
    charge.sentence = sentence(&charge);
    Ok(Some(charge))
}

/// The newest charge of a payer with its reason. It asks for no right: whoever calls it has.
pub async fn last_charge(db: &mut PgConnection, account: Uuid) -> Result<Option<Charge>> {
    let last: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.payment WHERE account_id = $1 AND cause <> 'history' ORDER BY created_at DESC, id DESC LIMIT 1")
            .bind(account)
            .fetch_optional(&mut *db)
            .await?;
    match last {
        Some(id) => of(db, id).await,
        None => Ok(None),
    }
}

/// Why this was charged: what it was for, and what is different from the month before.
#[utoipa::path(get, path = "/v1/payments/{id}/why", operation_id = "explainPayment", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = Charge), (status = 404, body = Problem)))]
pub async fn why(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Charge>> {
    caller.need_any(&["billing.read"])?;
    let charge = of(&mut *app.pool.acquire().await?, id).await?.ok_or_else(|| Error::not_found("payment"))?;
    caller.need_of("billing.read", charge.club_id, "payment")?;
    Ok(Json(charge))
}
