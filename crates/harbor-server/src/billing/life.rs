//! The whole life of one payment: what it paid for, who asked, what the provider said, what came back, how it reached
//! the bank and what the books say. A step that is not known is named and never guessed.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::paying::Cause;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ledger::{LedgerLine, PAYER};
use super::payments::{self, Payment};
use super::reason;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::memberships;

#[derive(Serialize, ToSchema)]
pub struct PaymentLife {
    pub payment: Payment,
    /// What it was for and what is different from the month before, in a sentence.
    pub sentence: String,
    /// Who asked for it: a person, a program or Harbor.
    pub asked_by: Option<String>,
    /// The billing run that asked for it, or for the payment this one tries again.
    pub run: Option<LifeRun>,
    pub bills: Vec<LifeBill>,
    /// The other payments for the same bills, oldest first.
    pub tries: Vec<LifeTry>,
    /// Everything that happened to it, in the order of time.
    pub steps: Vec<LifeStep>,
    pub payouts: Vec<LifePayout>,
    pub sums: LifeSums,
    /// The entries of this payment, its refunds and its disputes. Those of a payout stand for many payments and are left out.
    pub books: Vec<LedgerLine>,
    /// The steps that are missing, and why.
    pub missing: Vec<LifeGap>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LifeRun {
    pub id: Uuid,
    /// The first day of the month it billed.
    pub month: NaiveDate,
    pub started_by: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LifeBill {
    pub invoice_id: Uuid,
    pub number: String,
    pub issued_on: NaiveDate,
    pub due_on: NaiveDate,
    pub total_minor: i64,
    /// What this payment pays of it now. Nothing when it was declined or given back.
    pub paid_minor: i64,
    pub made_by: Option<String>,
    #[sqlx(skip)]
    pub lines: Vec<LifeLine>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LifeLine {
    #[serde(skip)]
    pub invoice_id: Uuid,
    pub description: String,
    pub detail: Option<String>,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub period_start: Option<NaiveDate>,
    pub period_end: Option<NaiveDate>,
    pub membership_id: Option<Uuid>,
    /// Who it is for.
    pub person: Option<String>,
    /// The price of the membership on the first day of the period, as Harbor has it now.
    #[sqlx(skip)]
    pub price: Option<LifePrice>,
}

#[derive(Serialize, ToSchema)]
pub struct LifePrice {
    pub amount_minor: i64,
    /// What it is for: `monthly`, `yearly` or `once`.
    pub cadence: String,
    /// The first day it holds.
    pub since: NaiveDate,
    /// Why it is this price, such as `List price` or `Price increase`.
    pub reason: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LifeTry {
    pub payment_id: Uuid,
    pub on: NaiveDate,
    pub amount_minor: i64,
    pub state: String,
    /// Why it did not work, such as `no_money`.
    pub cause: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LifeStep {
    pub at: DateTime<Utc>,
    /// `state` for what the payment was from then on. `question` for one Harbor asked the provider. `failure` for a payment that
    /// did not work or was questioned. `refund`, `dispute`, `payout` and `deposit` for what they say. `person` for what somebody did.
    pub kind: String,
    /// Which one: a state, a question such as `charge` or `charge_state`, the cause of a failure, or what the person did.
    pub what: String,
    /// The answer to a question, or how a refund or dispute stands. Empty while there is none.
    pub answer: Option<String>,
    pub answered_at: Option<DateTime<Utc>>,
    pub amount_minor: Option<i64>,
    /// In the words of the provider or of whoever did it.
    pub text: Option<String>,
    /// What the payer can be told about a failure.
    #[sqlx(skip)]
    pub to_say: Option<String>,
    pub by: Option<String>,
    /// The provider's own number for it.
    pub provider_ref: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LifePayout {
    /// The payout of a provider. Empty for a deposit.
    pub payout_id: Option<Uuid>,
    pub deposit_id: Option<Uuid>,
    /// The provider's number of the payout, or what is noted on the deposit.
    pub reference: Option<String>,
    /// The day the provider gave, or whoever recorded the deposit.
    pub on: NaiveDate,
    /// `payment`, `refund`, `dispute` or `other`: what the line in it is for. Empty for a deposit.
    pub kind: Option<String>,
    pub gross_minor: Option<i64>,
    /// Empty when the payout names none for this line.
    pub fee_minor: Option<i64>,
    /// All of the payout or deposit, with every other payment in it.
    pub total_minor: i64,
    /// Why the line does not match, until somebody settles it.
    pub problem: Option<String>,
}

/// What became of the money. The entries in `books` come to the same.
#[derive(Serialize, ToSchema)]
pub struct LifeSums {
    /// What was really taken. Zero while it is not paid.
    pub taken_minor: i64,
    pub given_back_minor: i64,
    /// Taken back by the bank, for as long as a dispute is open or when it was lost.
    pub taken_back_minor: i64,
    pub left_minor: i64,
    /// Empty when the provider has not told one.
    pub fee_minor: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct LifeGap {
    /// `answer`, `bill`, `payout`, `fee`, `bank_day`, `deposit`, `earlier_states` or `other_system`.
    pub what: String,
    pub text: String,
}

/// This payment and those it tries again.
const TRIED: &str = "WITH RECURSIVE tried AS (
    SELECT id, retry_of FROM billing.payment WHERE id = $1 UNION SELECT p.id, p.retry_of FROM billing.payment p JOIN tried t ON p.id = t.retry_of)";

/// This payment with its refunds and disputes.
const ITS: &str = "SELECT $1 UNION ALL SELECT id FROM billing.refund WHERE payment_id = $1 UNION ALL SELECT id FROM billing.dispute WHERE payment_id = $1";

fn bills_of() -> String {
    format!(
        "{TRIED} SELECT i.id AS invoice_id, i.prefix || lpad(i.number::text, 5, '0') AS number, i.issued_on, i.due_on, i.total_minor,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.settlement WHERE invoice_id = i.id AND source_id IN ({ITS})) AS paid_minor, i.actor ->> 'name' AS made_by
         FROM billing.invoice i WHERE i.kind = 'invoice' AND i.id IN (
           SELECT invoice_id FROM billing.settlement WHERE source_id = $1
           UNION SELECT p.invoice_id FROM tried t JOIN billing.payment p ON p.id = t.id
           UNION SELECT r.invoice_id FROM tried t JOIN billing.payment p ON p.id = t.id JOIN billing.run_item r ON r.id = p.run_item_id)
         ORDER BY i.number"
    )
}

const STEPS: &str = "SELECT s.said_at AS at, 'state' AS kind, s.state AS what, NULL::text AS answer, NULL::timestamptz AS answered_at, NULL::bigint AS amount_minor,
      s.decline_text AS text, NULL::text AS by, NULL::text AS provider_ref, 1 AS place, s.id::text AS nth
    FROM billing.payment_said s WHERE s.payment_id = $1
  UNION ALL SELECT q.created_at, 'question', q.what, q.answer, q.answered_at, NULL, q.note, NULL, NULL, 2, q.id::text
    FROM billing.provider_ask q WHERE q.subject_id IN (SELECT $1 UNION ALL SELECT id FROM billing.refund WHERE payment_id = $1)
  UNION ALL SELECT f.created_at, 'failure', f.cause, f.kind, NULL, NULL, NULL, NULL, NULL, 3, f.id::text FROM billing.payment_failure f WHERE f.payment_id = $1
  UNION ALL SELECT r.created_at, 'refund', 'refund', r.state, r.settled_at, r.amount_minor, coalesce(r.failure, r.reason), r.actor ->> 'name', r.provider_ref, 4, r.id::text
    FROM billing.refund r WHERE r.payment_id = $1
  UNION ALL SELECT d.created_at, 'dispute', 'dispute', d.state, CASE WHEN d.state <> 'open' THEN d.updated_at END, d.amount_minor, d.reason, NULL, d.provider_ref, 5, d.id::text
    FROM billing.dispute d WHERE d.payment_id = $1
  UNION ALL SELECT o.created_at, 'payout', l.kind, NULL, NULL, l.gross_minor, l.settled_note, l.settled_by ->> 'name', o.provider_ref, 6, l.id::text
    FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE l.id IN (SELECT id FROM billing.payout_line WHERE payment_id = $1
      UNION SELECT x.id FROM billing.refund r JOIN billing.payout_line x ON x.refund_id = r.id WHERE r.payment_id = $1)
  UNION ALL SELECT d.created_at, 'deposit', d.kind, NULL, NULL, NULL, d.reference, d.actor ->> 'name', NULL, 7, d.id::text
    FROM billing.deposit_payment x JOIN billing.deposit d ON d.id = x.deposit_id WHERE x.payment_id = $1
  UNION ALL SELECT g.occurred_at, 'person', g.action, NULL, NULL, NULL, coalesce(g.after ->> 'reason', g.after ->> 'note'), g.actor ->> 'name', NULL, 8, g.id::text
    FROM platform.audit_log g WHERE g.subject_id = $1 AND g.subject_type = 'payment'
      AND g.action NOT IN ('payment.paid', 'payment.declined', 'payment.refunded', 'payment.questioned', 'refund.asked', 'refund.failed') AND g.action NOT LIKE 'dispute.%'
  ORDER BY at, place, nth";

const PAYOUTS: &str = "SELECT o.id AS payout_id, NULL::uuid AS deposit_id, o.provider_ref AS reference, o.arrived_on AS on, l.kind, l.gross_minor, nullif(l.fee_minor, 0) AS fee_minor, o.net_minor AS total_minor,
      CASE WHEN l.settled_by IS NULL THEN l.problem END AS problem
    FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE l.id IN (SELECT id FROM billing.payout_line WHERE payment_id = $1
      UNION SELECT x.id FROM billing.refund r JOIN billing.payout_line x ON x.refund_id = r.id WHERE r.payment_id = $1)
  UNION ALL SELECT NULL, d.id, d.reference, d.received_on, NULL, NULL, NULL, d.amount_minor, NULL
    FROM billing.deposit_payment x JOIN billing.deposit d ON d.id = x.deposit_id WHERE x.payment_id = $1
  ORDER BY 4, 1, 5";

/// What is posted for a payment itself, by the kinds of its entries.
const POSTED: &[&str] = &[
    "payment",
    "refund",
    "refund_forgiven",
    "refund_returned",
    "note_back",
    "correction_back",
    "dispute_open",
    "dispute_won",
    "dispute_lost",
    "there_after_all",
];

/// Says what the membership of each line cost on the first day of its period.
async fn prices(db: &mut PgConnection, bills: &mut [LifeBill]) -> Result<()> {
    let mut ids: Vec<Uuid> = bills.iter().flat_map(|b| &b.lines).filter(|l| l.period_start.is_some()).filter_map(|l| l.membership_id).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let known: HashMap<Uuid, _> = memberships::known(db, &ids).await?.into_iter().map(|k| (k.membership_id, k.life)).collect();
    let reasons: Vec<(String, String)> = sqlx::query_as("SELECT code, name FROM memberships.price_reason").fetch_all(db).await?;
    let reasons: HashMap<String, String> = reasons.into_iter().collect();
    for line in bills.iter_mut().flat_map(|b| &mut b.lines) {
        let (Some(id), Some(day)) = (line.membership_id, line.period_start) else { continue };
        line.price = known.get(&id).and_then(|life| life.base_on(day).map(|p| (p, life.term_on(day).cadence))).map(|(p, cadence)| LifePrice {
            amount_minor: p.amount_minor,
            cadence: cadence.text().into(),
            since: p.from,
            reason: reasons.get(&p.reason).unwrap_or(&p.reason).clone(),
        });
    }
    Ok(())
}

/// The steps nothing is known of.
fn gaps(payment: &Payment, bills: &[LifeBill], payouts: &[LifePayout], states_since: Option<DateTime<Utc>>) -> Vec<LifeGap> {
    let row = &payment.row;
    let mut out = Vec::new();
    let mut say = |what: &str, text: &str| out.push(LifeGap { what: what.into(), text: text.into() });
    if row.cause == "history" {
        say("other_system", "Charged by the system used before. Its fee, its payout and its entries in the books are not known here.");
        return out;
    }
    match row.state.as_str() {
        "sent" | "unknown" => say("answer", "The provider has not said yet what became of it."),
        "pending" => say("answer", "The bank has not said yet whether it goes through."),
        _ => {}
    }
    if row.state == "paid" {
        if bills.is_empty() {
            say("bill", "No invoice belongs to it. It is account credit, or it paid something from the system used before.");
        }
        if !matches!(row.how.as_str(), "card" | "bank") {
            if payment.in_bank_on.is_none() {
                say("deposit", "Not yet in a deposit.");
            }
        } else if let Some(line) = payouts.iter().find(|p| p.kind.as_deref() == Some("payment")) {
            say("bank_day", "The day comes from the provider. The bank itself does not tell Harbor when the money is there.");
            if line.fee_minor.is_none() {
                say("fee", "The payout names no fee for this payment. Some providers charge their fees apart.");
            }
        } else {
            say("payout", "Not yet in a payout report.");
            say("fee", "The fee is known once a payout report names it.");
        }
    }
    if let Some(since) = states_since {
        let day = since.with_timezone(&row.time_zone.parse().unwrap_or(chrono_tz::UTC)).format("%-d %B %Y");
        say("earlier_states", &format!("What it went through until {day} was not written down. Only how it stood then is known."));
    }
    out
}

/// The whole life of a payment, from what it was for to the bank.
#[utoipa::path(get, path = "/v1/payments/{id}/life", operation_id = "tracePayment", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = PaymentLife), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PaymentLife>> {
    caller.need_any(&["billing.read"])?;
    // All of it as of one moment, so that the parts belong together.
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let payment = payments::one(&mut tx, id).await?;
    caller.need_of("billing.read", payment.row.club_id, "payment")?;
    let sentence = reason::of(&mut tx, id).await?.ok_or_else(|| Error::not_found("payment"))?.sentence;
    let asked_by = sqlx::query_scalar("SELECT actor ->> 'name' FROM billing.payment WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    let run = sqlx::query_as(fixed(format!(
        "{TRIED} SELECT r.id, r.period_start AS month, r.started_by ->> 'name' AS started_by FROM tried t JOIN billing.payment p ON p.id = t.id
         JOIN billing.run_item i ON i.id = p.run_item_id JOIN billing.run r ON r.id = i.run_id LIMIT 1"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    let mut bills: Vec<LifeBill> = sqlx::query_as(fixed(bills_of())).bind(id).fetch_all(&mut *tx).await?;
    let invoices: Vec<Uuid> = bills.iter().map(|b| b.invoice_id).collect();
    let lines: Vec<LifeLine> = sqlx::query_as(
        "SELECT l.invoice_id, l.description, l.detail, l.net_minor, l.tax_minor, l.period_start, l.period_end, l.membership_id, p.first_name || ' ' || p.last_name AS person
         FROM billing.invoice_line l LEFT JOIN people.person p ON p.id = l.person_id WHERE l.invoice_id = ANY($1) ORDER BY l.invoice_id, l.position",
    )
    .bind(&invoices)
    .fetch_all(&mut *tx)
    .await?;
    for line in lines {
        if let Some(bill) = bills.iter_mut().find(|b| b.invoice_id == line.invoice_id) {
            bill.lines.push(line);
        }
    }
    prices(&mut tx, &mut bills).await?;

    let tries = sqlx::query_as(fixed(format!(
        "{TRIED} SELECT p.id AS payment_id, (p.created_at AT TIME ZONE c.time_zone)::date AS on, coalesce(p.taken_minor, p.amount_minor) AS amount_minor, p.state, f.cause
         FROM billing.payment p JOIN platform.club c ON c.id = p.club_id LEFT JOIN billing.payment_failure f ON f.payment_id = p.id
         WHERE p.account_id = $2 AND p.id <> $1 AND (p.invoice_id = ANY($3) OR p.id IN (SELECT id FROM tried) OR p.retry_of IN (SELECT id FROM tried)
           OR p.id IN (SELECT source_id FROM billing.settlement WHERE invoice_id = ANY($3) AND kind = 'payment'))
         ORDER BY p.created_at, p.id"
    )))
    .bind(id)
    .bind(payment.row.account_id)
    .bind(&invoices)
    .fetch_all(&mut *tx)
    .await?;

    let mut steps: Vec<LifeStep> = sqlx::query_as(STEPS).bind(id).fetch_all(&mut *tx).await?;
    for step in steps.iter_mut().filter(|s| s.kind == "failure") {
        step.to_say = Cause::named(&step.what).map(|c| c.told(payment.row.how == "bank").into());
    }
    let payouts: Vec<LifePayout> = sqlx::query_as(PAYOUTS).bind(id).fetch_all(&mut *tx).await?;
    let books = sqlx::query_as(fixed(format!(
        "SELECT l.id, l.entry_date, l.kind, l.source_id, l.ledger_code, coalesce(c.name, g.name) AS ledger_name, l.account_id, {PAYER} AS payer, l.memo, l.amount_minor, l.currency::text AS currency
         FROM billing.ledger_line l JOIN billing.ledger_account g ON g.code = l.ledger_code LEFT JOIN billing.club_ledger c ON c.club_id = l.club_id AND c.code = l.ledger_code
         LEFT JOIN billing.account a ON a.id = l.account_id
         WHERE l.txn_id IN (SELECT id FROM billing.ledger_txn WHERE kind = ANY($2) AND source_id IN ({ITS}))
         ORDER BY l.created_at, l.txn_id, l.amount_minor DESC, l.id"
    )))
    .bind(id)
    .bind(POSTED)
    .fetch_all(&mut *tx)
    .await?;
    let states_since = sqlx::query_scalar("SELECT said_at FROM billing.payment_said WHERE payment_id = $1 AND NOT seen ORDER BY id LIMIT 1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let taken_minor = if payment.row.state == "paid" { payment.row.taken_minor.unwrap_or(payment.row.amount_minor) } else { 0 };
    let given_back_minor = payment.refunds.iter().filter(|r| r.state == "done").map(|r| r.amount_minor).sum::<i64>();
    let taken_back_minor = payment.disputes.iter().filter(|d| d.state != "won").map(|d| d.counted_minor).sum::<i64>();
    let sums = LifeSums {
        taken_minor,
        given_back_minor,
        taken_back_minor,
        left_minor: taken_minor - given_back_minor - taken_back_minor,
        fee_minor: payouts.iter().filter_map(|p| p.fee_minor).reduce(|a, b| a + b),
    };
    let missing = gaps(&payment, &bills, &payouts, states_since);
    Ok(Json(PaymentLife { payment, sentence, asked_by, run, bills, tries, steps, payouts, sums, books, missing }))
}
