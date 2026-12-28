//! Holding what reached the bank against what Harbor recorded.
//!
//! Money a provider took waits in the clearing account until a payout with its line arrives.
//! Anything a payout holds that Harbor cannot place is kept as not matched and shown, so
//! that the bank always agrees and nothing is guessed.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices::hold;
use super::ledger::{PAYER, Post, post};
use super::payments::{self, ByHand, ProviderAccount, by_hand, question, send};
use super::provider::{About, MISSING, NOT_COLLECTED, Payout as Sent, PayoutLine as SentLine, RefundOutcome, What};
use super::settings::{self, Club};
use super::{harbor, stops};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{self, Error, Problem, Result};
use crate::till::{self, DeskMoney};

const OLD_NOTE: &str = "Taken by the system the club used before";

/// A line of which nothing has a place yet, and nobody has said what it was. The payment, refund or dispute it names can still
/// be heard of, so it is looked at again. What a line has a place for is posted once and stays.
const WAITS: &str = "l.problem IS NOT NULL AND l.settled_by IS NULL AND l.provider_ref IS NOT NULL AND l.unmatched_minor = l.gross_minor";

/// A line of which something has a place, or somebody has said what it was.
const PLACED: &str = "(l.unmatched_minor <> l.gross_minor OR l.settled_by IS NOT NULL)";

/// One of the 1024 locks of a provider account that stand for the references of a provider, so that a payout with many lines
/// takes no more of them than the database has room for. All that is said about the money of one payment has the same one.
const MEETS: &str = "hashtext('payout ' || $1::text), hashtext(regexp_replace(r.ref, '^(capture|returned):', '')) & 1023";

/// Asks each provider of a club for the payouts since the last time.
pub async fn ask_payouts(app: &App, club: Uuid) -> Result<()> {
    let c = settings::club(&mut *app.pool.acquire().await?, club).await?;
    let old: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT l.id FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account p ON p.id = o.provider_account_id
         WHERE p.club_id = $1 AND {WAITS} ORDER BY l.id"
    )))
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    // Each on its own, so that nobody holds one payer while waiting for another.
    for line in old {
        let mut tx = app.pool.begin().await?;
        place_later(&mut tx, &c, line).await?;
        payments::stop_what_is_wrong(app, &mut tx, None).await?;
        tx.commit().await?;
    }
    let mut asks = Vec::new();
    {
        let mut tx = app.pool.begin().await?;
        let accounts: Vec<(Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT id, payouts_to FROM billing.provider_account WHERE club_id = $1 AND provider <> 'adyen' AND (state = 'on' OR updated_at > now() - interval '90 days') ORDER BY id",
        )
        .bind(club)
        .fetch_all(&mut *tx)
        .await?;
        for (id, to) in accounts {
            // Adyen sends its report by itself.
            // One that was switched off still pays out what it took before.
            // A few days again each time, since a payout can be reported late.
            let since = to.map_or(c.today - Days::new(30), |t| t.date_naive() - Days::new(5));
            let account: ProviderAccount = payments::provider_account(&mut tx, id).await?;
            asks.push(question(&mut tx, &account, "payouts", id, What::Payouts { since, until: c.today }).await?);
        }
        tx.commit().await?;
    }
    for ask in asks {
        send(app, ask).await?;
    }
    Ok(())
}

#[derive(Default)]
struct Placed {
    payment: Option<Uuid>,
    refund: Option<Uuid>,
    /// What leaves the clearing account for it.
    clearing: i64,
    problem: Option<&'static str>,
    /// The system the club used before took it, so its money was never in the clearing account.
    before: bool,
}

/// Whether a line is about a payment that was brought over from another system.
async fn taken_before(tx: &mut PgConnection, account: Uuid, line: &SentLine) -> Result<bool> {
    let refs: Vec<&String> = line.provider_ref.iter().chain(&line.payment_ref).collect();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.old_payment o JOIN billing.account a ON a.id = o.account_id OR (o.account_id IS NULL AND a.id IN (SELECT account_id FROM billing.old_payment_fits WHERE old_payment_id = o.id))
           JOIN billing.provider_account v ON v.club_id = a.club_id AND v.provider = o.provider WHERE v.id = $1 AND o.payment_ref = ANY($2))",
    )
    .bind(account)
    .bind(refs)
    .fetch_one(tx)
    .await?)
}

/// What lines of a payout name, of which more than the payout itself can change.
#[derive(Default)]
struct Named {
    payments: Vec<String>,
    refunds: Vec<String>,
    /// Payments that only change when their money was missing.
    paid: Vec<String>,
}

impl Named {
    fn add(&mut self, line: &SentLine) {
        let Some(provider_ref) = &line.provider_ref else { return };
        match (line.kind.as_str(), provider_ref.strip_prefix(NOT_COLLECTED)) {
            ("dispute", Some(payment)) if line.gross_minor < 0 => self.payments.push(payment.into()),
            ("dispute", None) if line.gross_minor < 0 => self.payments.extend(line.payment_ref.clone()),
            ("payment", _) if line.gross_minor > 0 => self.paid.push(provider_ref.clone()),
            ("refund", _) if line.gross_minor > 0 => self.refunds.push(provider_ref.clone()),
            _ => {}
        }
    }

    /// The payers, in the order in which everybody holds more than one. What is said about a card is said to the payer at
    /// every club that has it.
    async fn payers(&self, tx: &mut PgConnection, account: Uuid) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar(
            "WITH named (account_id, method_id) AS (
               SELECT p.account_id, p.method_id FROM billing.payment p WHERE p.provider_account_id = ANY($2) AND p.provider_ref = ANY($3)
             UNION SELECT p.account_id, p.method_id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.provider_account_id = ANY($2) AND r.provider_ref = ANY($4)
             UNION SELECT p.account_id, p.method_id FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id
               WHERE p.provider_account_id = ANY($2) AND p.provider_ref = ANY($5) AND d.provider_ref IN ('capture:' || p.provider_ref, 'returned:' || p.provider_ref)
             UNION SELECT o.account_id, o.method_id FROM billing.old_payment o JOIN billing.provider_account v ON v.id = $1 AND v.provider = o.provider WHERE o.payment_ref = ANY($3) AND o.account_id IS NOT NULL)
             SELECT account_id FROM named UNION SELECT m.account_id FROM named n JOIN billing.payment_method m ON m.id = ANY (billing.same_card(n.method_id)) ORDER BY 1",
        )
        .bind(account)
        .bind(payments::same_place(tx, account).await?)
        .bind(&self.payments)
        .bind(&self.refunds)
        .bind(&self.paid)
        .fetch_all(tx)
        .await?)
    }
}

/// A payout can say that a payment was disputed or not collected, or that a refund came back, before any notice does or
/// without one.
async fn hear(tx: &mut PgConnection, account: Uuid, currency: &str, line: &SentLine) -> Result<()> {
    let Some(provider_ref) = &line.provider_ref else { return Ok(()) };
    let about = match (line.kind.as_str(), provider_ref.strip_prefix(NOT_COLLECTED)) {
        ("dispute", Some(payment)) if line.gross_minor < 0 => {
            let known: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = $1 AND d.provider_ref IN ($2, 'returned:' || $3) LIMIT 1",
            )
            .bind(account)
            .bind(provider_ref)
            .bind(payment)
            .fetch_optional(&mut *tx)
            .await?;
            if known.is_some() {
                return Ok(());
            }
            About::Dispute {
                payment_ref: payment.into(),
                provider_ref: provider_ref.clone(),
                amount_minor: -line.gross_minor,
                state: "open".into(),
                reason: Some(MISSING.into()),
                code: Some("capture_failed".into()),
                answer_by: None,
            }
        }
        ("dispute", None) if line.gross_minor < 0 => {
            let Some(payment_ref) = &line.payment_ref else { return Ok(()) };
            let same = payments::same_place(tx, account).await?;
            let known: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = ANY($1) AND d.provider_ref = $2)",
            )
            .bind(&same)
            .bind(provider_ref)
            .fetch_one(&mut *tx)
            .await?;
            // An amount in another currency cannot be held against the payment, so such a line is left for a person.
            let paid: Option<(String, bool)> = sqlx::query_as(
                "SELECT how, currency::text = $3 FROM billing.payment WHERE provider_account_id = ANY($1) AND provider_ref = $2
                 UNION ALL SELECT o.kind, c.currency::text = $3 FROM billing.old_payment o JOIN billing.provider_account v ON v.id = $4 AND v.provider = o.provider
                   JOIN platform.club c ON c.id = v.club_id WHERE o.payment_ref = $2 LIMIT 1",
            )
            .bind(&same)
            .bind(payment_ref)
            .bind(currency)
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((how, true)) = paid.filter(|_| !known) else { return Ok(()) };
            About::Dispute {
                payment_ref: payment_ref.clone(),
                provider_ref: provider_ref.clone(),
                amount_minor: -line.gross_minor,
                // Nobody can argue with a bank that takes a debit back, or with the second time.
                state: if how == "bank" || provider_ref.ends_with("-second") { "lost" } else { "open" }.into(),
                reason: None,
                code: None,
                answer_by: None,
            }
        }
        ("payment", _) if line.gross_minor > 0 => {
            // Paid out, taken back, and paid out once more: the money came after all.
            let missing: Option<(String, i64)> = sqlx::query_as(fixed(format!(
                "SELECT d.provider_ref, d.amount_minor FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id
                 WHERE p.provider_account_id = $1 AND p.provider_ref = $2 AND d.state <> 'won' AND d.provider_ref IN ('capture:' || $2, 'returned:' || $2)
                   AND (SELECT count(*) FILTER (WHERE l.kind = 'dispute') > 0 AND count(*) FILTER (WHERE l.kind = 'dispute') = count(*) FILTER (WHERE l.kind = 'payment')
                     FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_account_id = $1 AND {PLACED}
                       AND (l.kind, l.provider_ref, sign(l.gross_minor)) IN (('payment', $2, 1), ('dispute', 'capture:' || $2, -1)))
                 ORDER BY d.counted_minor DESC, d.id LIMIT 1"
            )))
            .bind(account)
            .bind(provider_ref)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((missing, amount_minor)) = missing else { return Ok(()) };
            About::Dispute {
                payment_ref: provider_ref.clone(),
                provider_ref: missing,
                amount_minor,
                state: "won".into(),
                reason: None,
                code: None,
                answer_by: None,
            }
        }
        ("refund", _) if line.gross_minor > 0 => About::Refund {
            reference: None,
            provider_ref: provider_ref.clone(),
            outcome: RefundOutcome::Failed { provider_ref: None, why: "The payout says that the refund came back.".into() },
        },
        _ => return Ok(()),
    };
    payments::told_by_payout(tx, account, &about).await?;
    Ok(())
}

/// Finds what a line of a payout is for.
async fn place(tx: &mut PgConnection, account: Uuid, line: &SentLine, except: Option<Uuid>) -> Result<Placed> {
    let unknown = Placed { problem: Some("unknown"), ..Placed::default() };
    let Some(provider_ref) = &line.provider_ref else { return Ok(unknown) };
    let (sql, sign) = match line.kind.as_str() {
        "payment" => ("SELECT id, coalesce(taken_minor, 0), state = 'paid' FROM billing.payment WHERE provider_account_id = $1 AND provider_ref = $2", 1),
        "refund" => (
            "SELECT r.id, r.amount_minor, r.state IN ('done', 'failed') FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.provider_account_id = $1 AND r.provider_ref = $2",
            -1,
        ),
        "dispute" => (
            "SELECT d.id, coalesce((SELECT counted_minor FROM billing.dispute WHERE id = d.same_as), d.counted_minor), true FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = $1
               AND d.provider_ref IN ($2, 'returned:' || nullif(split_part($2, 'capture:', 2), '')) ORDER BY d.provider_ref = $2 DESC LIMIT 1",
            -1,
        ),
        _ => return Ok(unknown),
    };
    let found: Option<(Uuid, i64, bool)> = sqlx::query_as(sql).bind(account).bind(provider_ref).fetch_optional(&mut *tx).await?;
    let Some((id, amount, settled)) = found else {
        return Ok(if taken_before(tx, account, line).await? { Placed { before: true, ..Placed::default() } } else { unknown });
    };
    let mut placed = Placed { clearing: sign * amount, ..Placed::default() };
    match line.kind.as_str() {
        "payment" => placed.payment = Some(id),
        "refund" => placed.refund = Some(id),
        _ => {}
    }
    // The money of a dispute or a refund can come back, which is the same amount the other way.
    if sign < 0 && line.gross_minor > 0 {
        placed.clearing = amount;
    }
    if !settled {
        return Ok(Placed { problem: Some("not_paid_here"), clearing: 0, ..placed });
    }
    // Money that was taken back in between can be paid out once more.
    let again: bool = sqlx::query_scalar(fixed(format!(
        "SELECT count(*) FILTER (WHERE l.kind = $2 AND l.provider_ref = $3 AND sign(l.gross_minor) = sign($4::bigint))
             > count(*) FILTER (WHERE $2 = 'payment' AND $4 > 0 AND l.kind = 'dispute' AND l.provider_ref = 'capture:' || $3 AND l.gross_minor < 0)
         FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_account_id = $1 AND l.provider_ref IN ($3, 'capture:' || $3) AND {PLACED} AND ($5::uuid IS NULL OR l.id <> $5)"
    )))
    .bind(account)
    .bind(&line.kind)
    .bind(provider_ref)
    .bind(line.gross_minor)
    .bind(except)
    .fetch_one(tx)
    .await?;
    if again {
        return Ok(Placed { problem: Some("again"), clearing: 0, ..placed });
    }
    if placed.clearing != line.gross_minor {
        placed.problem = Some("amount");
    }
    Ok(placed)
}

/// Looks once more at new lines whose payment, refund or dispute was not known, as the last thing before they are saved.
/// Whoever is making one of them known in this moment is waited for, and whoever does it later waits, and finds the line.
async fn look_once_more(tx: &mut PgConnection, club: &Club, account: Uuid, mut lines: Vec<Uuid>) -> Result<()> {
    while !lines.is_empty() {
        let mut part = tx.begin().await?;
        // In one order, since two payouts can wait for the same ones.
        sqlx::query(fixed(format!(
            "SELECT pg_advisory_xact_lock(o, n) FROM (SELECT DISTINCT {MEETS} FROM (SELECT provider_ref FROM billing.payout_line WHERE id = ANY($2)) r (ref) ORDER BY 1, 2) x (o, n)"
        )))
        .bind(account)
        .bind(&lines)
        .execute(&mut *part)
        .await?;
        let known: Vec<Uuid> = sqlx::query_scalar(
            "SELECT l.id FROM billing.payout_line l WHERE l.id = ANY($2) AND CASE l.kind
               WHEN 'payment' THEN EXISTS (SELECT 1 FROM billing.payment WHERE provider_account_id = $1 AND provider_ref = l.provider_ref AND state = 'paid')
               WHEN 'refund' THEN EXISTS (SELECT 1 FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
                 WHERE p.provider_account_id = $1 AND r.provider_ref = l.provider_ref AND r.state IN ('done', 'failed'))
               ELSE EXISTS (SELECT 1 FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = $1 AND d.provider_ref = l.provider_ref)
                 OR EXISTS (SELECT 1 FROM billing.payment WHERE provider_account_id = $1 AND 'capture:' || provider_ref = l.provider_ref AND provider_ref = substr(l.provider_ref, 9) AND state = 'paid')
               END ORDER BY l.id",
        )
        .bind(account)
        .bind(&lines)
        .fetch_all(&mut *part)
        .await?;
        if known.is_empty() {
            return Ok(part.commit().await?);
        }
        // A payer is held before these locks, so they are let go meanwhile.
        part.rollback().await?;
        for line in &known {
            // Other payers are held by now, so nobody is waited for here. All of it is written once more instead.
            let payers = payers_of(tx, *line).await?;
            sqlx::query("SELECT 1 FROM billing.account WHERE id = ANY($1) ORDER BY id FOR UPDATE NOWAIT").bind(payers).execute(&mut *tx).await?;
            place_later(tx, club, *line).await?;
        }
        lines.retain(|l| !known.contains(l));
    }
    Ok(())
}

/// Records payouts once each, and posts what they are made of.
///
/// It holds the provider account, then the payers, then what is said about their payments. The lock of `MEETS` comes last of
/// all, once every line is written, and is held until the end. `learned` waits for it, so nothing slow may come after it.
pub async fn arrived(tx: &mut PgConnection, account: Uuid, payouts: &[Sent], until: Option<NaiveDate>) -> Result<()> {
    // One report at a time, since two can name the same payments in another order.
    sqlx::query("SELECT 1 FROM billing.provider_account WHERE id = $1 FOR NO KEY UPDATE").bind(account).execute(&mut *tx).await?;
    let mut named = Named::default();
    let refs: Vec<&String> = payouts.iter().map(|p| &p.provider_ref).collect();
    let read: Vec<String> = sqlx::query_scalar("SELECT provider_ref FROM billing.payout WHERE provider_account_id = $1 AND provider_ref = ANY($2)")
        .bind(account)
        .bind(refs)
        .fetch_all(&mut *tx)
        .await?;
    payouts.iter().filter(|p| !read.contains(&p.provider_ref)).flat_map(|p| &p.lines).for_each(|l| named.add(l));
    for payer in named.payers(tx, account).await? {
        hold(tx, payer).await?;
    }
    let provider = payments::provider_account(tx, account).await?;
    let club = settings::club(tx, provider.club_id).await?;
    let actor = harbor();
    let mut not_known = Vec::new();
    for p in payouts {
        let id = Uuid::now_v7();
        let fresh = sqlx::query("INSERT INTO billing.payout (id, provider_account_id, provider_ref, arrived_on, net_minor, currency) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING")
            .bind(id)
            .bind(account)
            .bind(&p.provider_ref)
            .bind(p.arrived_on)
            .bind(p.net_minor)
            .bind(&p.currency)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if fresh == 0 {
            continue;
        }
        // A payout that was read before says nothing new.
        for line in &p.lines {
            hear(tx, account, &p.currency, line).await?;
        }
        let (mut clearing, mut fees, mut unmatched, mut opening) = (0, 0, 0, 0);
        let mut lines = p.lines.clone();
        let sum: i64 = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
        if sum != p.net_minor {
            // What the lines leave unexplained is a line of its own, for somebody to look at.
            lines.push(SentLine {
                line_ref: "rest".into(),
                kind: "other".into(),
                provider_ref: None,
                payment_ref: None,
                gross_minor: p.net_minor - sum,
                fee_minor: 0,
            });
        }
        for l in &lines {
            let line = Uuid::now_v7();
            let mut placed = if l.kind == "fee" { Placed::default() } else { place(tx, account, l, None).await? };
            let held = if l.kind == "fee" {
                fees -= l.gross_minor;
                0
            } else if placed.before {
                opening += l.gross_minor;
                0
            } else {
                l.gross_minor - placed.clearing
            };
            if l.line_ref == "rest" {
                placed.problem = Some("sum");
            }
            if ["payment", "refund", "dispute"].contains(&l.kind.as_str())
                && l.provider_ref.is_some()
                && matches!(placed.problem, Some("unknown" | "not_paid_here"))
            {
                not_known.push(line);
            }
            clearing += placed.clearing;
            unmatched += held;
            fees += l.fee_minor;
            sqlx::query(
                "INSERT INTO billing.payout_line (id, payout_id, line_ref, kind, provider_ref, gross_minor, fee_minor, payment_id, refund_id, problem, unmatched_minor, payment_ref, settled_note)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) ON CONFLICT DO NOTHING",
            )
            .bind(line)
            .bind(id)
            .bind(&l.line_ref)
            .bind(if ["payment", "refund", "dispute", "fee"].contains(&l.kind.as_str()) { &l.kind } else { "other" })
            .bind(&l.provider_ref)
            .bind(l.gross_minor)
            .bind(l.fee_minor)
            .bind(placed.payment)
            .bind(placed.refund)
            .bind(placed.problem)
            .bind(held)
            .bind(&l.payment_ref)
            .bind(placed.before.then_some(OLD_NOTE))
            .execute(&mut *tx)
            .await?;
        }
        let post_it =
            Post { club: club.id, kind: "payout", source: id, on: club.today, currency: &p.currency, memo: "Payout from the payment provider", actor: &actor };
        post(
            tx,
            post_it,
            &[("bank", None, p.net_minor), ("fees", None, fees), ("clearing", None, -clearing), ("unmatched", None, -unmatched), ("opening", None, -opening)],
        )
        .await?;
        event(tx, &actor, "payout.arrived", ("payout", id), 1, json!({})).await?;
        stops::here().await;
    }
    if let Some(until) = until {
        sqlx::query("UPDATE billing.provider_account SET payouts_to = greatest(payouts_to, $2::date::timestamptz) WHERE id = $1")
            .bind(account)
            .bind(until)
            .execute(&mut *tx)
            .await?;
    }
    look_once_more(tx, &club, account, not_known).await
}

/// Matches the lines of earlier payouts that waited for something Harbor has just learned of.
///
/// Whoever calls it holds the payer, then the payment, then the refund or dispute, and has written down what is new. The lock
/// of `MEETS` comes after those, and before the lines are looked for. `arrived` holds it alone, and everybody here shares it.
pub(crate) async fn learned(tx: &mut PgConnection, account: Uuid, provider_ref: &str) -> Result<()> {
    sqlx::query(fixed(format!("SELECT pg_advisory_xact_lock_shared({MEETS}) FROM (SELECT $2::text) r (ref)")))
        .bind(account)
        .bind(provider_ref)
        .execute(&mut *tx)
        .await?;
    let lines: Vec<(Uuid, Uuid)> = sqlx::query_as(fixed(format!(
        "SELECT l.id, v.club_id FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
         WHERE v.id = $1 AND l.provider_ref = $2 AND {WAITS} ORDER BY l.id"
    )))
    .bind(account)
    .bind(provider_ref)
    .fetch_all(&mut *tx)
    .await?;
    for (line, club) in lines {
        let club = settings::club(tx, club).await?;
        place_later(tx, &club, line).await?;
    }
    Ok(())
}

/// The payers of a line, which are held before the line itself.
async fn payers_of(tx: &mut PgConnection, id: Uuid) -> Result<Vec<Uuid>> {
    let line: Option<(Uuid, String, String, Option<String>)> = sqlx::query_as(
        "SELECT o.provider_account_id, l.kind, l.provider_ref, l.payment_ref FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE l.id = $1 AND l.provider_ref IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((account, kind, provider_ref, payment_ref)) = line else { return Ok(vec![]) };
    let mut named = Named::default();
    if kind == "refund" {
        named.refunds.push(provider_ref);
    } else {
        named.payments.push(provider_ref.strip_prefix(NOT_COLLECTED).unwrap_or(&provider_ref).into());
        named.payments.extend(payment_ref.filter(|_| kind == "dispute"));
    }
    named.payers(tx, account).await
}

/// Looks again at a line that waits.
async fn place_later(tx: &mut PgConnection, club: &Club, id: Uuid) -> Result<()> {
    let payers = payers_of(tx, id).await?;
    for payer in &payers {
        hold(tx, *payer).await?;
    }
    type Row = (String, Uuid, String, String, Option<String>, i64, i64, Option<String>);
    let waits = format!(
        "SELECT l.problem, o.provider_account_id, o.currency::text, l.kind, l.provider_ref, l.gross_minor, l.unmatched_minor, l.payment_ref
         FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE l.id = $1 AND {WAITS} FOR UPDATE OF l"
    );
    let row: Option<Row> = sqlx::query_as(fixed(waits.clone())).bind(id).fetch_optional(&mut *tx).await?;
    let Some((problem, account, currency, kind, provider_ref, gross_minor, held, payment_ref)) = row else { return Ok(()) };
    // Whoever has made its payment known in this moment looks at the line as well.
    if payers_of(tx, id).await? != payers {
        return Ok(());
    }
    let line = SentLine { line_ref: String::new(), kind, provider_ref, payment_ref, gross_minor, fee_minor: 0 };
    hear(tx, account, &currency, &line).await?;
    // What was heard may have placed it already.
    if sqlx::query_as::<_, Row>(fixed(waits)).bind(id).fetch_optional(&mut *tx).await?.is_none() {
        return Ok(());
    }
    let placed = place(tx, account, &line, Some(id)).await?;
    if placed.problem == Some("unknown") || placed.problem == Some(problem.as_str()) {
        return Ok(());
    }
    let (to, found) = if placed.before { ("opening", held) } else { ("clearing", placed.clearing) };
    let actor = harbor();
    let done = placed.problem.is_none();
    sqlx::query(
        "UPDATE billing.payout_line SET payment_id = $2, refund_id = $3, settled_by = $4, settled_note = $5, problem = $6, unmatched_minor = $7 WHERE id = $1",
    )
    .bind(id)
    .bind(placed.payment)
    .bind(placed.refund)
    .bind(done.then_some(&actor))
    .bind(done.then_some(if placed.before { OLD_NOTE } else { "Found later" }))
    .bind(placed.problem)
    .bind(held - found)
    .execute(&mut *tx)
    .await?;
    let p = Post { club: club.id, kind: "payout_line_found", source: id, on: club.today, currency: &currency, memo: "Matched later", actor: &actor };
    post(tx, p, &[("unmatched", None, found), (to, None, -found)]).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MatchFind {
    pub club_id: Uuid,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PayoutRow {
    pub id: Uuid,
    pub provider: String,
    pub provider_ref: String,
    pub arrived_on: NaiveDate,
    pub gross_minor: i64,
    pub fee_minor: i64,
    pub net_minor: i64,
    pub currency: String,
    pub payments: i64,
    /// Lines that do not match and nobody settled yet.
    pub problems: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PayoutLine {
    pub id: Uuid,
    pub payout_id: Uuid,
    pub payout_ref: String,
    pub arrived_on: NaiveDate,
    /// `payment`, `refund`, `dispute`, `fee` or `other`.
    pub kind: String,
    pub provider_ref: Option<String>,
    pub gross_minor: i64,
    pub fee_minor: i64,
    pub currency: String,
    pub payment_id: Option<Uuid>,
    pub payer: Option<String>,
    /// `unknown`, `amount`, `again`, `not_paid_here` or `sum`.
    pub problem: Option<String>,
    /// What could not be placed.
    pub unmatched_minor: i64,
    pub settled_note: Option<String>,
    pub settled_by: Option<String>,
}

/// Money taken and not in the bank yet.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Waiting {
    pub payment_id: Uuid,
    pub payer: Option<String>,
    pub how: String,
    pub reference: Option<String>,
    /// What is left of it after refunds.
    pub amount_minor: i64,
    pub currency: String,
    pub taken_on: NaiveDate,
    pub days: i32,
    /// How long the provider usually takes to pay out at this club. Empty for money that does not go through one.
    pub usual_days: Option<i32>,
}

/// What is left of the payment `p` after what was given back.
pub const KEPT: &str = "(p.taken_minor - (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.refund WHERE payment_id = p.id AND state = 'done'))";

/// Whether the payment `p`, taken on the day `t.on`, should have been in a payout by the day `t.today` and is in none. Only where `usual u`
/// is known, and not for one that a payout from before the reports can have held.
pub const LATE: &str = "p.how IN ('card', 'bank') AND t.on + u.days < t.today AND t.on + u.days >= u.first
  AND NOT EXISTS (SELECT 1 FROM billing.payout_line WHERE payment_id = p.id) AND NOT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = p.id AND state <> 'won')";

#[derive(Serialize, FromRow, ToSchema)]
pub struct DepositRow {
    pub id: Uuid,
    /// `cash`, `check` or `wire`.
    pub kind: String,
    pub amount_minor: i64,
    pub currency: String,
    pub received_on: NaiveDate,
    pub reference: Option<String>,
    /// `waiting` until it is known whose money it is.
    pub state: String,
    pub difference_minor: i64,
    pub difference_reason: Option<String>,
    pub payments: i64,
    pub by: Option<String>,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct Matching {
    /// Another system still bills at this club. Money for what it bills is taken there and not put on an account here.
    pub billed_elsewhere: bool,
    pub payouts: Vec<PayoutRow>,
    pub problems: Vec<PayoutLine>,
    /// Whether the provider has reported a payout with a payment in it. Until then nobody can say what is `late`.
    pub reports: bool,
    /// Card and bank payments that no payout has named, though the provider usually needs less time.
    pub late: Vec<Waiting>,
    /// Cash, checks and wires that are in no deposit. Cash taken at a desk is with its drawer.
    pub by_hand: Vec<Waiting>,
    /// Money from the desk that is in no deposit: the cash of each counted drawer, and checks and wires from sales.
    pub desk: Vec<DeskMoney>,
    pub deposits: Vec<DepositRow>,
}

const LINES: &str = "SELECT l.id, l.payout_id, o.provider_ref AS payout_ref, o.arrived_on, l.kind, l.provider_ref, l.gross_minor, l.fee_minor, o.currency::text AS currency, l.payment_id,
    (SELECT PAYER FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE p.id = coalesce(l.payment_id, (SELECT payment_id FROM billing.refund WHERE id = l.refund_id))) AS payer,
    l.problem, l.unmatched_minor, l.settled_note, l.settled_by ->> 'name' AS settled_by
  FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id";

fn lines(filter: &str) -> String {
    format!("{} WHERE {filter}", LINES.replace("PAYER", PAYER))
}

/// Payouts, deposits and whatever does not match.
#[utoipa::path(get, path = "/v1/billing/matching", operation_id = "readMatching", tag = "Billing", params(MatchFind), responses((status = 200, body = Matching)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<MatchFind>) -> Result<Json<Matching>> {
    caller.need_at("billing.read", q.club_id)?;
    let payouts = sqlx::query_as(
        "SELECT o.id, v.provider, o.provider_ref, o.arrived_on, l.gross::bigint AS gross_minor, l.fee::bigint AS fee_minor, o.net_minor, o.currency::text AS currency, l.payments, l.problems
         FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id
         CROSS JOIN LATERAL (SELECT coalesce(sum(gross_minor) FILTER (WHERE kind <> 'fee'), 0) AS gross, coalesce(sum(fee_minor), 0) - coalesce(sum(gross_minor) FILTER (WHERE kind = 'fee'), 0) AS fee,
           count(*) FILTER (WHERE kind = 'payment') AS payments, count(*) FILTER (WHERE problem IS NOT NULL AND settled_by IS NULL) AS problems FROM billing.payout_line WHERE payout_id = o.id) l
         WHERE v.club_id = $1 ORDER BY o.arrived_on DESC, o.id DESC LIMIT 60",
    )
    .bind(q.club_id)
    .fetch_all(&app.pool)
    .await?;
    let sql = format!("{} ORDER BY o.arrived_on DESC, l.id LIMIT 200", lines("v.club_id = $1 AND l.problem IS NOT NULL AND l.settled_by IS NULL"));
    let problems = sqlx::query_as(fixed(sql)).bind(q.club_id).fetch_all(&app.pool).await?;
    let waiting = |filter: &str| {
        format!(
            "SELECT * FROM (SELECT p.id AS payment_id, {PAYER} AS payer, p.how, p.reference,
               {KEPT} AS amount_minor,
               p.currency::text AS currency, t.on AS taken_on, t.today - t.on AS days, u.days AS usual_days
             FROM billing.not_banked n JOIN billing.payment p ON p.id = n.payment_id JOIN billing.account a ON a.id = p.account_id JOIN platform.club c ON c.id = p.club_id
             LEFT JOIN billing.payout_usual u ON u.provider_account_id = p.provider_account_id
             CROSS JOIN LATERAL (SELECT coalesce(p.received_on, platform.local(p.settled_at, c.zone_moments, c.zone_offsets)::date) AS on, platform.local(now(), c.zone_moments, c.zone_offsets)::date AS today) t
             WHERE n.club_id = $1 AND {filter}) x WHERE amount_minor > 0 ORDER BY taken_on, payment_id LIMIT 300"
        )
    };
    let late = sqlx::query_as(fixed(waiting(LATE))).bind(q.club_id).fetch_all(&app.pool).await?;
    let reports = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id JOIN billing.payout_line l ON l.payout_id = o.id
         WHERE v.club_id = $1 AND l.kind = 'payment' AND l.payment_id IS NOT NULL)",
    )
    .bind(q.club_id)
    .fetch_one(&app.pool)
    .await?;
    let by_hand = sqlx::query_as(fixed(waiting(
        "p.how IN ('cash', 'check', 'wire') AND p.cause <> 'deposit' AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id)
         AND NOT EXISTS (SELECT 1 FROM desk.balance_payment b JOIN desk.sale_payment s ON s.id = b.sale_payment_id WHERE b.payment_id = p.id AND s.drawer_id IS NOT NULL)",
    )))
    .bind(q.club_id)
    .fetch_all(&app.pool)
    .await?;
    let sql = format!("{DEPOSITS} WHERE d.club_id = $1 ORDER BY d.state DESC, d.received_on DESC, d.id DESC LIMIT 60");
    let deposits = sqlx::query_as(fixed(sql)).bind(q.club_id).fetch_all(&app.pool).await?;
    let billed_elsewhere = sqlx::query_scalar("SELECT coalesce(platform.runner($1, 'payments') = 'there', false)").bind(q.club_id).fetch_one(&app.pool).await?;
    let desk = till::waiting(&mut *app.pool.acquire().await?, q.club_id).await?;
    Ok(Json(Matching { billed_elsewhere, payouts, problems, reports, late, by_hand, desk, deposits }))
}

const DEPOSITS: &str =
    "SELECT d.id, d.kind, d.amount_minor, d.currency::text AS currency, d.received_on, d.reference, d.state, d.difference_minor, d.difference_reason,
    (SELECT count(*) FROM billing.deposit_payment WHERE deposit_id = d.id) + (SELECT count(*) FROM desk.deposit_part WHERE deposit_id = d.id AND sale_payment_id IS NOT NULL) AS payments, d.actor ->> 'name' AS by, d.version FROM billing.deposit d";

/// Every line of a payout.
#[utoipa::path(get, path = "/v1/billing/payouts/{id}", operation_id = "readPayout", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = [PayoutLine]), (status = 404, body = Problem)))]
pub async fn payout(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<PayoutLine>>> {
    caller.need_any(&["billing.read"])?;
    let club: Option<Uuid> =
        sqlx::query_scalar("SELECT v.club_id FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE o.id = $1")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    caller.need_of("billing.read", club.ok_or_else(|| Error::not_found("payout"))?, "payout")?;
    let sql = format!("{} ORDER BY l.problem IS NULL, abs(l.gross_minor) DESC, l.id LIMIT 2000", lines("l.payout_id = $1"));
    Ok(Json(sqlx::query_as(fixed(sql)).bind(id).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Settle {
    /// Where the money belongs: `differences`, `fees` or `other_income`.
    pub to: String,
    pub note: String,
}

/// Settle a line of a payout that does not match, by saying what it was.
#[utoipa::path(post, path = "/v1/billing/payout-lines/{id}/settle", operation_id = "settlePayoutLine", tag = "Billing", params(("id" = Uuid, Path)), request_body = Settle,
    responses((status = 200, body = PayoutLine), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn settle_line(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: error::Sent<Settle>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    let Json(body) = body?;
    let note = super::invoices::reason(&body.note)?;
    if !["differences", "fees", "other_income"].contains(&body.to.as_str()) {
        return Err(Error::invalid("to", "Choose where this money belongs."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/payout-lines/{id}/settle"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, String, i64, bool)> = sqlx::query_as(
        "SELECT v.club_id, o.currency::text, l.unmatched_minor, l.problem IS NOT NULL AND l.settled_by IS NULL FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id
         JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE l.id = $1 FOR UPDATE OF l",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, currency, held, open) = row.ok_or_else(|| Error::not_found("line"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "line")?;
    }
    if !open {
        return Err(Error::conflict("This line has been settled already."));
    }
    let club = settings::club(tx, club).await?;
    let actor = caller.actor();
    sqlx::query("UPDATE billing.payout_line SET settled_note = $2, settled_by = $3 WHERE id = $1").bind(id).bind(note).bind(&actor).execute(&mut **tx).await?;
    let p = Post { club: club.id, kind: "payout_line", source: id, on: club.today, currency: &currency, memo: note, actor: &actor };
    post(tx, p, &[("unmatched", None, held), (&body.to, None, -held)]).await?;
    audit(tx, &actor, "payout_line.settled", ("payout_line", id), None, None, Some(json!({ "to": body.to, "amount_minor": held, "note": note }))).await?;
    let sql = lines("l.id = $1");
    let line: PayoutLine = sqlx::query_as(fixed(sql)).bind(id).fetch_one(&mut **tx).await?;
    let answer = Answer::new(StatusCode::OK, 1, &line)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewDeposit {
    pub club_id: Uuid,
    /// `cash`, `check` or `wire`.
    pub kind: String,
    /// What the bank says arrived.
    pub amount_minor: i64,
    pub received_on: NaiveDate,
    pub reference: Option<String>,
    /// The payments it is made of. Leave empty for money nobody has been found for yet.
    pub payment_ids: Vec<Uuid>,
    /// The money from the desk that is in it.
    #[serde(default)]
    pub desk_ids: Vec<Uuid>,
    /// Needed when it is not what the payments come to.
    pub difference_reason: Option<String>,
}

async fn deposit_row(db: &mut PgConnection, id: Uuid) -> Result<DepositRow> {
    let sql = format!("{DEPOSITS} WHERE d.id = $1");
    Ok(sqlx::query_as(fixed(sql)).bind(id).fetch_one(db).await?)
}

/// Record money that reached the bank by hand, and the payments it is made of.
#[utoipa::path(post, path = "/v1/billing/deposits", operation_id = "recordDeposit", tag = "Billing", request_body = NewDeposit,
    responses((status = 201, body = DepositRow), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn deposit(State(app): State<App>, caller: Caller, headers: HeaderMap, body: error::Sent<NewDeposit>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    let Json(body) = body?;
    for permission in caller.bills_a_club() {
        caller.need_at(permission, body.club_id)?;
    }
    if !["cash", "check", "wire"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Choose cash, check or wire."));
    }
    if body.amount_minor <= 0 {
        return Err(Error::invalid("amount_minor", "Choose an amount above zero."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/billing/deposits");
    let tx = &mut change.tx;
    let club = settings::club(tx, body.club_id).await?;
    if body.received_on > club.today {
        return Err(Error::invalid("received_on", "This day has not come yet."));
    }
    let mut ids = body.payment_ids.clone();
    ids.sort_unstable();
    ids.dedup();
    // Two deposits of the same payments take turns here, and the second one sees what the first did.
    sqlx::query("SELECT id FROM billing.payment WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&ids).execute(&mut **tx).await?;
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT p.id, p.taken_minor - (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.refund WHERE payment_id = p.id AND state = 'done') FROM billing.payment p
         WHERE p.id = ANY($1) AND p.club_id = $2 AND p.currency = $3 AND p.state = 'paid' AND p.how IN ('cash', 'check', 'wire') AND p.cause <> 'deposit'
           AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id)
           AND NOT EXISTS (SELECT 1 FROM desk.balance_payment b JOIN desk.sale_payment s ON s.id = b.sale_payment_id WHERE b.payment_id = p.id AND s.drawer_id IS NOT NULL) ORDER BY p.id",
    )
    .bind(&ids)
    .bind(club.id)
    .bind(&club.currency)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() != ids.len() {
        return Err(Error::conflict("One of these payments is in another deposit already. Load the list again."));
    }
    let mut desk = body.desk_ids.clone();
    desk.sort_unstable();
    desk.dedup();
    let sum = rows.iter().map(|r| r.1).sum::<i64>() + till::hold(tx, club.id, &club.currency, &desk).await?;
    let nobodys = ids.is_empty() && desk.is_empty();
    let difference = if nobodys { 0 } else { body.amount_minor - sum };
    let why = body.difference_reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    if difference != 0 && why.is_none() {
        let (more, by) = (if difference > 0 { "more" } else { "less" }, harbor_core::money::format(difference.abs(), &club.currency));
        return Err(Error::invalid("difference_reason", format!("This is {by} {} {more} than the payments come to. Say why.", club.currency)));
    }
    let id = Uuid::now_v7();
    let actor = caller.actor();
    sqlx::query(
        "INSERT INTO billing.deposit (id, club_id, kind, amount_minor, currency, received_on, reference, state, difference_minor, difference_reason, actor)
         VALUES ($1, $2, $3, $4, $5, $6, nullif(trim($7), ''), $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(club.id)
    .bind(&body.kind)
    .bind(body.amount_minor)
    .bind(&club.currency)
    .bind(body.received_on)
    .bind(&body.reference)
    .bind(if nobodys { "waiting" } else { "matched" })
    .bind(difference)
    .bind(why.filter(|_| difference != 0))
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    for payment in &ids {
        sqlx::query("INSERT INTO billing.deposit_payment (payment_id, deposit_id) VALUES ($1, $2)").bind(payment).bind(id).execute(&mut **tx).await?;
    }
    till::banked(tx, id, &desk).await?;
    let p = Post { club: club.id, kind: "deposit", source: id, on: club.today, currency: &club.currency, memo: "Deposit at the bank", actor: &actor };
    if nobodys {
        post(tx, p, &[("bank", None, body.amount_minor), ("unmatched", None, -body.amount_minor)]).await?;
    } else {
        post(tx, p, &[("bank", None, body.amount_minor), ("undeposited", None, -sum), ("differences", None, -difference)]).await?;
    }
    audit(
        tx,
        &actor,
        "deposit.recorded",
        ("deposit", id),
        None,
        None,
        Some(json!({ "amount_minor": body.amount_minor, "currency": club.currency, "count": ids.len() + desk.len(), "difference_minor": difference, "reason": why, "club_id": club.id })),
    )
    .await?;
    event(tx, &actor, "deposit.recorded", ("deposit", id), 1, json!({})).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &deposit_row(tx, id).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Whose {
    pub account_id: Uuid,
    pub invoice_id: Option<Uuid>,
}

/// Say whose money a waiting deposit was. It pays what they owe.
#[utoipa::path(post, path = "/v1/billing/deposits/{id}/match", operation_id = "matchDeposit", tag = "Billing", params(("id" = Uuid, Path)), request_body = Whose,
    responses((status = 200, body = DepositRow), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn whose(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: error::Sent<Whose>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/deposits/{id}/match"));
    let tx = &mut change.tx;
    let payer = hold(tx, body.account_id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    type Row = (Uuid, String, i64, String, NaiveDate, Option<String>, String);
    let row: Option<Row> =
        sqlx::query_as("SELECT club_id, kind, amount_minor, currency::text, received_on, reference, state FROM billing.deposit WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, kind, amount, currency, on, reference, state) = row.ok_or_else(|| Error::not_found("deposit"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "deposit")?;
    }
    if state != "waiting" {
        return Err(Error::conflict("This deposit has been matched already."));
    }
    if payer.club_id != club || payer.currency != currency {
        return Err(Error::invalid("account_id", "This account belongs to another club."));
    }
    let club = settings::club(tx, club).await?;
    let actor = caller.actor();
    if let Some(bill) = body.invoice_id {
        payments::within_bill(tx, &payer, bill, amount).await?;
    }
    let hand = ByHand { how: &kind, amount, invoice: body.invoice_id, reference: reference.as_deref(), received_on: Some(on), cause: "deposit" };
    let payment = by_hand(tx, &club, &payer, &hand, &actor).await?;
    sqlx::query("INSERT INTO billing.deposit_payment (payment_id, deposit_id) VALUES ($1, $2)").bind(payment).bind(id).execute(&mut **tx).await?;
    sqlx::query("UPDATE billing.deposit SET state = 'matched', version = version + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    audit(tx, &actor, "deposit.matched", ("deposit", id), payer.person_id, None, Some(json!({ "payment_id": payment }))).await?;
    let row = deposit_row(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, row.version, &row)?;
    change.finish(&app, answer).await
}
