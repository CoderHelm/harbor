//! Holding what reached the bank against what Harbor recorded.
//!
//! Money a provider took waits in the clearing account until a payout with its line arrives.
//! Anything a payout holds that Harbor cannot place is kept as not matched and shown, so
//! that the bank always agrees and nothing is guessed.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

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
use super::payments::{self, ByHand, Until, by_hand};
use super::provider::{self, About, MISSING, NOT_COLLECTED, Payout as Sent, PayoutLine as SentLine, RefundOutcome};
use super::settings::{self, Club};
use super::{harbor, payout_parts, shared_payouts, stops};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{at_most, fixed};
use crate::error::{self, Error, Problem, Result};
use crate::till::{self, DeskMoney};

const OLD_NOTE: &str = "Taken by the system the club used before";

/// A line of which nothing has a place yet, and nobody has said what it was. The payment, refund or dispute it names can still
/// be heard of, so it is looked at again. What a line has a place for is posted once and stays.
const WAITS: &str = "l.problem IS NOT NULL AND l.settled_by IS NULL AND l.provider_ref IS NOT NULL AND l.unmatched_minor = l.gross_minor";

/// A line of which something has a place, or somebody has said what it was.
const PLACED: &str = "(l.unmatched_minor <> l.gross_minor OR l.settled_by IS NOT NULL)";

/// One of the 1024 locks of a provider account that stand for the references of a provider, so that a payout with many lines
/// takes no more of them than the database has room for. Clubs that share a key use the locks of one of their accounts. All that
/// is said about the money of one payment has the same one.
const MEETS: &str = "hashtext('payout ' || $1::text), hashtext(regexp_replace(r.ref, '^(capture|returned):', '')) & 1023";

/// Asks each provider of a club for the payouts since the last time.
pub async fn ask_payouts(app: &App, club: Uuid) -> Result<()> {
    look_for_payouts(app, club, None).await
}

/// The same after a provider has told the address of one account that there is a payout.
pub(super) async fn look_for_payouts(app: &App, club: Uuid, told: Option<Uuid>) -> Result<()> {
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
    shared_payouts::look_again(app, club).await?;
    payout_parts::ask(app, &c, told).await
}

#[derive(Clone, Default)]
pub(super) struct Placed {
    /// Through which account it went, also when only the payment behind it is known.
    pub(super) account: Option<Uuid>,
    payment: Option<Uuid>,
    refund: Option<Uuid>,
    /// What leaves the clearing account for it.
    clearing: i64,
    problem: Option<&'static str>,
    /// The system the club used before took it, so its money was never in the clearing account.
    before: bool,
}

impl Placed {
    fn unknown() -> Self {
        Self { problem: Some("unknown"), ..Self::default() }
    }
}

/// Which of the references are of payments that were brought over from another system, and through which of the accounts.
async fn taken_before(tx: &mut PgConnection, accounts: &[Uuid], refs: &[&str]) -> Result<HashMap<String, Uuid>> {
    if refs.is_empty() {
        return Ok(HashMap::new());
    }
    let found: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT ON (o.payment_ref) o.payment_ref, v.id FROM billing.old_payment o JOIN billing.account a ON a.id = o.account_id OR (o.account_id IS NULL AND a.id IN (SELECT account_id FROM billing.old_payment_fits WHERE old_payment_id = o.id))
           JOIN billing.provider_account v ON v.club_id = a.club_id AND v.provider = o.provider
         WHERE v.id = ANY($1) AND o.payment_ref = ANY($2) ORDER BY o.payment_ref, v.id",
    )
    .bind(accounts)
    .bind(refs)
    .fetch_all(tx)
    .await?;
    Ok(found.into_iter().collect())
}

/// What lines of a payout name, of which more than the payout itself can change.
#[derive(Default)]
pub(super) struct Named {
    payments: Vec<String>,
    refunds: Vec<String>,
    /// Payments that only change when their money was missing.
    paid: Vec<String>,
}

impl Named {
    pub(super) fn add(&mut self, line: &SentLine) {
        let Some(provider_ref) = &line.provider_ref else { return };
        match (line.kind.as_str(), provider_ref.strip_prefix(NOT_COLLECTED)) {
            ("dispute", Some(payment)) if line.gross_minor < 0 => self.payments.push(payment.into()),
            ("dispute", None) if line.gross_minor < 0 => self.payments.extend(line.payment_ref.clone()),
            ("payment", _) if line.gross_minor > 0 => self.paid.push(provider_ref.clone()),
            ("refund", _) if line.gross_minor > 0 => self.refunds.push(provider_ref.clone()),
            _ => {}
        }
    }

    /// The same for a line that is looked at again, where its amount says nothing new.
    pub(super) fn add_later(&mut self, kind: &str, provider_ref: Option<&str>, payment_ref: Option<&str>) {
        if kind == "dispute" {
            self.payments.extend(payment_ref.map(String::from));
        }
        let Some(provider_ref) = provider_ref else { return };
        if kind == "refund" {
            self.refunds.push(provider_ref.into());
        } else {
            self.payments.push(paid_as(provider_ref).into());
        }
    }

    /// The payers, in the order in which everybody holds more than one. What is said about a card is said to the payer at
    /// every club that has it.
    pub(super) async fn payers(&self, tx: &mut PgConnection, account: Uuid) -> Result<Vec<Uuid>> {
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

/// The payments that a provider had said it could not collect, or whose money went missing, out of those that are named. For the others
/// a line about money that came has nothing to say.
async fn missing(tx: &mut PgConnection, accounts: &[Uuid], lines: &[SentLine]) -> Result<HashSet<String>> {
    let came: Vec<&str> = lines.iter().filter(|l| l.kind == "payment" && l.gross_minor > 0).filter_map(|l| l.provider_ref.as_deref()).collect();
    let found: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT p.provider_ref FROM billing.payment p JOIN billing.dispute d ON d.payment_id = p.id
         WHERE p.provider_account_id = ANY($1) AND p.provider_ref = ANY($2) AND d.state <> 'won' AND d.provider_ref IN ('capture:' || p.provider_ref, 'returned:' || p.provider_ref)",
    )
    .bind(accounts)
    .bind(came)
    .fetch_all(tx)
    .await?;
    // The payout itself can say that one is missing, and that it came after all.
    let here = lines.iter().filter(|l| l.kind == "dispute").filter_map(|l| l.provider_ref.as_deref()?.strip_prefix(NOT_COLLECTED).map(String::from));
    Ok(found.into_iter().chain(here).collect())
}

/// A payout can say that a payment was disputed or not collected, or that a refund came back, before any notice does or
/// without one.
async fn hear(tx: &mut PgConnection, account: Uuid, currency: &str, line: &SentLine) -> Result<()> {
    let Some(provider_ref) = &line.provider_ref else { return Ok(()) };
    let same = payments::same_place(tx, account).await?;
    let about = match (line.kind.as_str(), provider_ref.strip_prefix(NOT_COLLECTED)) {
        ("dispute", Some(payment)) if line.gross_minor < 0 => {
            let known: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = ANY($1) AND d.provider_ref IN ($2, 'returned:' || $3) LIMIT 1",
            )
            .bind(&same)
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
                 WHERE p.provider_account_id = ANY($1) AND p.provider_ref = $2 AND d.state <> 'won' AND d.provider_ref IN ('capture:' || $2, 'returned:' || $2)
                   AND (SELECT count(*) FILTER (WHERE l.kind = 'dispute') > 0 AND count(*) FILTER (WHERE l.kind = 'dispute') = count(*) FILTER (WHERE l.kind = 'payment')
                     FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE o.provider_account_id = ANY($1) AND {PLACED}
                       AND (l.kind, l.provider_ref, sign(l.gross_minor)) IN (('payment', $2, 1), ('dispute', 'capture:' || $2, -1)))
                 ORDER BY d.counted_minor DESC, d.id LIMIT 1"
            )))
            .bind(&same)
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

/// The kinds of lines that name something Harbor can know.
const NAMING: [&str; 3] = ["payment", "refund", "dispute"];

/// Something a line names, as Harbor has it.
#[derive(Clone, Copy)]
struct Its {
    id: Uuid,
    amount: i64,
    /// Whether that is certain.
    settled: bool,
    /// The account it went through.
    account: Uuid,
}

type Known = HashMap<(&'static str, String), Its>;

fn of(known: &Known, l: &SentLine) -> Option<Its> {
    let kind = NAMING.into_iter().find(|k| *k == l.kind)?;
    known.get(&(kind, l.provider_ref.clone()?)).copied()
}

/// The name of the payment in the name of something that says it was not collected.
fn paid_as(provider_ref: &str) -> &str {
    provider_ref.strip_prefix(NOT_COLLECTED).unwrap_or(provider_ref)
}

/// How many lines of a kind, a name and a direction have a place already.
type Times = HashMap<(String, String, i32), i64>;

/// Finds what the lines of one payout are for, in their order, among what went through these accounts. A payout can have many
/// thousands of lines, so they are looked up together.
pub(super) async fn place(tx: &mut PgConnection, accounts: &[Uuid], lines: &[SentLine], except: Option<Uuid>) -> Result<Vec<Placed>> {
    let mut known = Known::new();
    for (kind, sql) in [
        (
            "payment",
            "SELECT provider_ref, id, coalesce(taken_minor, 0), state = 'paid', provider_account_id FROM billing.payment WHERE provider_account_id = ANY($1) AND provider_ref = ANY($2) ORDER BY id",
        ),
        (
            "refund",
            "SELECT r.provider_ref, r.id, r.amount_minor, r.state IN ('done', 'failed'), p.provider_account_id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
             WHERE p.provider_account_id = ANY($1) AND r.provider_ref = ANY($2) ORDER BY r.id",
        ),
        // One that the payout says was not collected may have come back under the other name.
        (
            "dispute",
            "SELECT n.name, d.id, coalesce((SELECT counted_minor FROM billing.dispute WHERE id = d.same_as), d.counted_minor), true, p.provider_account_id
             FROM (SELECT DISTINCT name FROM unnest($2::text[]) name) n CROSS JOIN LATERAL (VALUES (n.name, 1), ('returned:' || nullif(split_part(n.name, 'capture:', 2), ''), 2)) x (its, turn)
               JOIN billing.dispute d ON d.provider_ref = x.its JOIN billing.payment p ON p.id = d.payment_id
             WHERE p.provider_account_id = ANY($1) ORDER BY x.turn, d.id",
        ),
    ] {
        let named: Vec<&str> = lines.iter().filter(|l| l.kind == kind).filter_map(|l| l.provider_ref.as_deref()).collect();
        if named.is_empty() {
            continue;
        }
        let found: Vec<(String, Uuid, i64, bool, Uuid)> = sqlx::query_as(sql).bind(accounts).bind(named).fetch_all(&mut *tx).await?;
        for (provider_ref, id, amount, settled, account) in found {
            known.entry((kind, provider_ref)).or_insert(Its { id, amount, settled, account });
        }
    }
    let nowhere: Vec<&str> = lines
        .iter()
        .filter(|l| of(&known, l).is_none())
        .flat_map(|l| l.provider_ref.iter().chain(&l.payment_ref))
        .flat_map(|r| [r.as_str(), paid_as(r)])
        .collect();
    let old = taken_before(tx, accounts, &nowhere).await?;
    // A line that names nothing known can still say which payment it is about.
    let mut about: HashMap<String, Uuid> = HashMap::new();
    if accounts.len() > 1 && !nowhere.is_empty() {
        let found: Vec<(String, Uuid)> = sqlx::query_as(
            "SELECT provider_ref, provider_account_id FROM billing.payment WHERE provider_account_id = ANY($1) AND provider_ref = ANY($2) ORDER BY id DESC",
        )
        .bind(accounts)
        .bind(&nowhere)
        .fetch_all(&mut *tx)
        .await?;
        about.extend(found);
    }
    let named: Vec<String> = lines
        .iter()
        .filter(|l| of(&known, l).is_some())
        .filter_map(|l| l.provider_ref.as_ref())
        .flat_map(|r| [r.clone(), format!("{NOT_COLLECTED}{r}")])
        .collect();
    // What a line already took off the clearing account, or what somebody settled, is not placed a second time.
    let mut times = Times::new();
    if !named.is_empty() {
        let found: Vec<(String, String, i32, i64)> = sqlx::query_as(fixed(format!(
            "SELECT l.kind, l.provider_ref, sign(l.gross_minor)::int, count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id
             WHERE o.provider_account_id = ANY($1) AND l.provider_ref = ANY($2) AND {PLACED} AND ($3::uuid IS NULL OR l.id <> $3) GROUP BY 1, 2, 3"
        )))
        .bind(accounts)
        .bind(named)
        .bind(except)
        .fetch_all(tx)
        .await?;
        times.extend(found.into_iter().map(|(kind, name, way, n)| ((kind, name, way), n)));
    }
    let mut kept: HashSet<&str> = HashSet::new();
    let mut out = Vec::with_capacity(lines.len());
    for l in lines {
        let names = || l.provider_ref.iter().chain(&l.payment_ref);
        let mut placed = match (&l.provider_ref, of(&known, l)) {
            (Some(provider_ref), Some(its)) => {
                let this = (l.kind.clone(), provider_ref.clone(), l.gross_minor.signum() as i32);
                // The money of a dispute or a refund can come back, which is the same amount the other way.
                let clearing = if l.kind == "payment" || l.gross_minor > 0 { its.amount } else { -its.amount };
                let mut placed = Placed { clearing, account: Some(its.account), ..Placed::default() };
                match l.kind.as_str() {
                    "payment" => placed.payment = Some(its.id),
                    "refund" => placed.refund = Some(its.id),
                    _ => {}
                }
                // Money that was taken back in between can be paid out once more.
                let back = ("dispute".to_string(), format!("{NOT_COLLECTED}{provider_ref}"), -1);
                let may = if l.kind == "payment" && l.gross_minor > 0 { times.get(&back).copied().unwrap_or(0) } else { 0 };
                if !its.settled {
                    placed = Placed { problem: Some("not_paid_here"), clearing: 0, ..placed };
                } else if times.get(&this).copied().unwrap_or(0) > may {
                    placed = Placed { problem: Some("again"), clearing: 0, ..placed };
                } else if placed.clearing != l.gross_minor {
                    placed.problem = Some("amount");
                }
                if placed.clearing != 0 && !kept.contains(l.line_ref.as_str()) {
                    *times.entry(this).or_default() += 1;
                }
                placed
            }
            _ if NAMING.contains(&l.kind.as_str()) && l.provider_ref.is_some() && names().any(|r| old.contains_key(r)) => {
                Placed { before: true, ..Placed::default() }
            }
            _ => Placed::unknown(),
        };
        placed.account = placed.account.or_else(|| names().find_map(|r| about.get(paid_as(r)).or_else(|| old.get(r))).copied());
        // A line that comes twice in one payout is kept once.
        kept.insert(&l.line_ref);
        out.push(placed);
    }
    Ok(out)
}

/// The lines of a payout, column by column, so that all of them are written at once.
#[derive(Default)]
struct Lines {
    ids: Vec<Uuid>,
    refs: Vec<String>,
    kinds: Vec<String>,
    provider_refs: Vec<Option<String>>,
    gross: Vec<i64>,
    fees: Vec<i64>,
    payments: Vec<Option<Uuid>>,
    refunds: Vec<Option<Uuid>>,
    problems: Vec<Option<&'static str>>,
    held: Vec<i64>,
    payment_refs: Vec<Option<String>>,
    notes: Vec<Option<&'static str>>,
}

impl Lines {
    fn push(&mut self, l: SentLine, placed: &Placed, held: i64) -> Uuid {
        let id = Uuid::now_v7();
        self.ids.push(id);
        self.refs.push(l.line_ref);
        self.kinds.push(if ["payment", "refund", "dispute", "fee"].contains(&l.kind.as_str()) { l.kind } else { "other".into() });
        self.provider_refs.push(l.provider_ref);
        self.gross.push(l.gross_minor);
        self.fees.push(l.fee_minor);
        self.payments.push(placed.payment);
        self.refunds.push(placed.refund);
        self.problems.push(placed.problem);
        self.held.push(held);
        self.payment_refs.push(l.payment_ref);
        self.notes.push(placed.before.then_some(OLD_NOTE));
        id
    }

    async fn save(self, tx: &mut PgConnection, payout: Uuid) -> Result<()> {
        sqlx::query(
            "INSERT INTO billing.payout_line (id, payout_id, line_ref, kind, provider_ref, gross_minor, fee_minor, payment_id, refund_id, problem, unmatched_minor, payment_ref, settled_note)
             SELECT x.id, $1, x.line_ref, x.kind, x.provider_ref, x.gross, x.fee, x.payment, x.refund, x.problem, x.held, x.payment_ref, x.note
             FROM unnest($2::uuid[], $3::text[], $4::text[], $5::text[], $6::bigint[], $7::bigint[], $8::uuid[], $9::uuid[], $10::text[], $11::bigint[], $12::text[], $13::text[])
               WITH ORDINALITY x (id, line_ref, kind, provider_ref, gross, fee, payment, refund, problem, held, payment_ref, note, n)
             ORDER BY x.n ON CONFLICT DO NOTHING",
        )
        .bind(payout)
        .bind(self.ids)
        .bind(self.refs)
        .bind(self.kinds)
        .bind(self.provider_refs)
        .bind(self.gross)
        .bind(self.fees)
        .bind(self.payments)
        .bind(self.refunds)
        .bind(self.problems)
        .bind(self.held)
        .bind(self.payment_refs)
        .bind(self.notes)
        .execute(tx)
        .await?;
        Ok(())
    }
}

/// Lines of a payout that were written down before what they name was known.
#[derive(Default)]
pub(super) struct NotKnown {
    /// Lines in the books of a club.
    pub(super) lines: Vec<Uuid>,
    /// Lines of a shared payout that are in nobody's books.
    pub(super) shared: Vec<Uuid>,
}

/// The account that stands for all of one place at the provider in the locks of `MEETS`.
async fn meets_at(tx: &mut PgConnection, account: Uuid) -> Result<Uuid> {
    Ok(payments::same_place(tx, account).await?.into_iter().min().unwrap_or(account))
}

/// Looks once more at new lines whose payment, refund or dispute was not known, as the last thing before they are saved.
/// Whoever is making one of them known in this moment is waited for, and whoever does it later waits, and finds the line.
pub(super) async fn look_once_more(tx: &mut PgConnection, account: Uuid, mut new: NotKnown) -> Result<()> {
    if new.lines.is_empty() && new.shared.is_empty() {
        return Ok(());
    }
    let same = payments::same_place(tx, account).await?;
    let at = meets_at(tx, account).await?;
    loop {
        let mut part = tx.begin().await?;
        // In one order, since two payouts can wait for the same ones.
        sqlx::query(fixed(format!(
            "SELECT pg_advisory_xact_lock(o, n) FROM (SELECT DISTINCT {MEETS} FROM (SELECT provider_ref FROM billing.payout_line WHERE id = ANY($2)
               UNION SELECT unnest(ARRAY[provider_ref, payment_ref]) FROM billing.shared_line WHERE id = ANY($3)) r (ref) WHERE r.ref IS NOT NULL ORDER BY 1, 2) x (o, n)"
        )))
        .bind(at)
        .bind(&new.lines)
        .bind(&new.shared)
        .execute(&mut *part)
        .await?;
        let known: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT l.id, v.club_id FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
             CROSS JOIN LATERAL (SELECT ARRAY(SELECT id FROM billing.provider_account WHERE id = ANY($1) AND club_id = v.club_id) AS own) w
             WHERE l.id = ANY($2) AND CASE l.kind
               WHEN 'payment' THEN EXISTS (SELECT 1 FROM billing.payment WHERE provider_account_id = ANY(w.own) AND provider_ref = l.provider_ref AND state = 'paid')
               WHEN 'refund' THEN EXISTS (SELECT 1 FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
                 WHERE p.provider_account_id = ANY(w.own) AND r.provider_ref = l.provider_ref AND r.state IN ('done', 'failed'))
               ELSE EXISTS (SELECT 1 FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = ANY(w.own) AND d.provider_ref = l.provider_ref)
                 OR EXISTS (SELECT 1 FROM billing.payment WHERE provider_account_id = ANY(w.own) AND 'capture:' || provider_ref = l.provider_ref AND provider_ref = substr(l.provider_ref, 9) AND state = 'paid')
               END ORDER BY l.id",
        )
        .bind(&same)
        .bind(&new.lines)
        .fetch_all(&mut *part)
        .await?;
        let found = shared_payouts::known_now(&mut part, &same, &new.shared).await?;
        if known.is_empty() && found.is_empty() {
            return Ok(part.commit().await?);
        }
        // A payer is held before these locks, so they are let go meanwhile.
        part.rollback().await?;
        for (line, club) in &known {
            // Other payers are held by now, so nobody is waited for here. All of it is written once more instead.
            let payers = payers_of(tx, *line).await?;
            hold_at_once(tx, payers).await?;
            let club = settings::club(tx, *club).await?;
            place_later(tx, &club, *line).await?;
        }
        for (line, its) in &found {
            shared_payouts::give_at_once(tx, *line, *its).await?;
        }
        new.lines.retain(|l| !known.iter().any(|k| k.0 == *l));
        new.shared.retain(|l| !found.iter().any(|f| f.0 == *l));
    }
}

/// Holds payers when nobody else does.
pub(super) async fn hold_at_once(tx: &mut PgConnection, payers: Vec<Uuid>) -> Result<()> {
    sqlx::query("SELECT 1 FROM billing.account WHERE id = ANY($1) ORDER BY id FOR UPDATE NOWAIT").bind(payers).execute(tx).await?;
    Ok(())
}

/// How much time a payout may need, besides what every job leaves over. With less left, the next run begins it.
const NEEDS: Duration = Duration::from_secs(30);

/// Books the payouts of a report one after the other, each by itself, so that whoever goes on after a stop begins with the
/// next one. False when time ran out before the last.
pub(super) async fn book(app: &App, report: Uuid, account: Uuid, payouts: &[&Sent], until: Until, deadline: Option<Instant>) -> Result<bool> {
    if payouts.is_empty() {
        return Ok(true);
    }
    let read: Option<bool> = sqlx::query_scalar(
        "INSERT INTO billing.payout_report AS r (id, provider_account_id, payouts) VALUES ($1, $2, $3) ON CONFLICT (id) DO UPDATE SET payouts = excluded.payouts RETURNING r.read_at IS NOT NULL",
    )
    .bind(report)
    .bind(account)
    .bind(i32::try_from(payouts.len()).unwrap_or(i32::MAX))
    .fetch_one(&app.pool)
    .await?;
    if read == Some(true) {
        return Ok(true);
    }
    for p in payouts {
        if deadline.is_some_and(|d| d.saturating_duration_since(Instant::now()) < NEEDS) {
            return Ok(false);
        }
        until
            .each(deadline)
            .written(|wait| async move {
                let mut tx = app.pool.begin().await?;
                at_most(&mut tx, wait).await?;
                arrived(&mut tx, account, std::slice::from_ref(*p), None).await?;
                payments::stop_what_is_wrong(app, &mut tx, None).await?;
                stops::here().await;
                Ok(tx.commit().await?)
            })
            .await?;
        stops::here().await;
    }
    sqlx::query("UPDATE billing.payout_report SET read_at = now() WHERE id = $1 AND read_at IS NULL").bind(report).execute(&app.pool).await?;
    Ok(true)
}

/// Holds all accounts that are one place at the provider, in one order, and says which they are.
pub(super) async fn hold_place(tx: &mut PgConnection, account: Uuid) -> Result<Vec<Uuid>> {
    let mut same = payments::same_place(tx, account).await?;
    same.sort_unstable();
    sqlx::query("SELECT 1 FROM billing.provider_account WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE").bind(&same).execute(tx).await?;
    Ok(same)
}

/// Which of these payouts are in the books already, for a place that is held.
pub(super) async fn in_the_books(tx: &mut PgConnection, account: Uuid, same: &[Uuid], refs: Vec<&String>) -> Result<HashSet<String>> {
    let read: Vec<String> = sqlx::query_scalar(
        "SELECT provider_ref FROM billing.payout WHERE provider_account_id = ANY($1) AND provider_ref = ANY($2)
         UNION SELECT s.provider_ref FROM billing.shared_payout s JOIN billing.provider_account v ON v.id = $3 WHERE s.provider_ref = ANY($2)
           AND (s.accounts && $1 OR (s.provider = v.provider AND s.key_name = v.key_name AND s.merchant_account IS NOT DISTINCT FROM v.settings ->> 'merchant_account'))",
    )
    .bind(same)
    .bind(refs)
    .bind(account)
    .fetch_all(tx)
    .await?;
    Ok(read.into_iter().collect())
}

/// Records payouts once each, and posts what they are made of. One that comes from an account which several clubs share is
/// split among them.
///
/// It holds the provider accounts, then the payers, then what is said about their payments. The lock of `MEETS` comes last of
/// all, once every line is written, and is held until the end. `learned` waits for it, so nothing slow may come after it.
pub async fn arrived(tx: &mut PgConnection, account: Uuid, payouts: &[Sent], until: Option<NaiveDate>) -> Result<()> {
    // One report at a time, since two can name the same payments in another order.
    let same = hold_place(tx, account).await?;
    let clubs: i64 =
        sqlx::query_scalar("SELECT count(DISTINCT club_id) FROM billing.provider_account WHERE id = ANY($1)").bind(&same).fetch_one(&mut *tx).await?;
    // A payout that was read before says nothing new.
    let mut read = in_the_books(tx, account, &same, payouts.iter().map(|p| &p.provider_ref).collect()).await?;
    let mut named = Named::default();
    payouts.iter().filter(|p| !read.contains(&p.provider_ref)).flat_map(|p| &p.lines).for_each(|l| named.add(l));
    for payer in named.payers(tx, account).await? {
        hold(tx, payer).await?;
    }
    let mut new = NotKnown::default();
    for p in payouts {
        if !read.insert(p.provider_ref.clone()) {
            continue;
        }
        let missing = missing(tx, &same, &p.lines).await?;
        for l in &p.lines {
            if ["refund", "dispute"].contains(&l.kind.as_str()) || l.provider_ref.as_ref().is_some_and(|r| missing.contains(r)) {
                hear(tx, account, &p.currency, l).await?;
            }
        }
        let mut lines = p.lines.clone();
        // One that is told twice counts once, as it is kept once.
        let mut kept = HashSet::new();
        lines.retain(|l| kept.insert(l.line_ref.clone()));
        let sum: i64 = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
        if sum != p.net_minor {
            // What the lines leave unexplained is a line of its own, for somebody to look at.
            let gross_minor = p.net_minor - sum;
            lines.push(SentLine { line_ref: REST.into(), kind: "other".into(), what: None, provider_ref: None, payment_ref: None, gross_minor, fee_minor: 0 });
        }
        let placed = place(tx, &same, &lines, None).await?;
        let lines: Vec<(SentLine, Placed)> = lines.into_iter().zip(placed).collect();
        if clubs == 1 {
            new.lines.extend(part(tx, account, p, p.net_minor, lines, None).await?);
        } else {
            shared_payouts::split(tx, account, &same, p, lines, &mut new).await?;
        }
    }
    if let Some(until) = until {
        sqlx::query("UPDATE billing.provider_account SET payouts_to = greatest(payouts_to, $2::date::timestamptz), payouts_trouble = NULL WHERE id = $1")
            .bind(account)
            .bind(until)
            .execute(&mut *tx)
            .await?;
    }
    look_once_more(tx, account, new).await
}

/// The name of the line for what the others leave unexplained.
pub(super) const REST: &str = "rest";

/// Writes a payout, or a club's part of a shared one, into the books of the club that has this account. Gives back the lines whose
/// payment, refund or dispute is not known.
pub(super) async fn part(
    tx: &mut PgConnection,
    account: Uuid,
    p: &Sent,
    net_minor: i64,
    lines: Vec<(SentLine, Placed)>,
    shared: Option<Uuid>,
) -> Result<Vec<Uuid>> {
    let provider = payments::provider_account(tx, account).await?;
    let club = settings::club(tx, provider.club_id).await?;
    let (id, actor) = (Uuid::now_v7(), harbor());
    sqlx::query("INSERT INTO billing.payout (id, provider_account_id, provider_ref, arrived_on, net_minor, currency, shared_payout_id) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(id)
        .bind(account)
        .bind(&p.provider_ref)
        .bind(p.arrived_on)
        .bind(net_minor)
        .bind(&p.currency)
        .bind(shared)
        .execute(&mut *tx)
        .await?;
    let (mut clearing, mut fees, mut unmatched, mut opening) = (0, 0, 0, 0);
    let (mut kept, mut not_known) = (Lines::default(), Vec::new());
    for (l, mut placed) in lines {
        if l.kind == "fee" {
            placed = Placed::default();
        }
        let held = if l.kind == "fee" {
            fees -= l.gross_minor;
            0
        } else if placed.before {
            opening += l.gross_minor;
            0
        } else {
            l.gross_minor - placed.clearing
        };
        if l.line_ref == REST {
            placed.problem = Some("sum");
        }
        clearing += placed.clearing;
        unmatched += held;
        fees += l.fee_minor;
        let waits = NAMING.contains(&l.kind.as_str()) && l.provider_ref.is_some() && matches!(placed.problem, Some("unknown" | "not_paid_here"));
        let line = kept.push(l, &placed, held);
        if waits {
            not_known.push(line);
        }
    }
    kept.save(tx, id).await?;
    let post_it =
        Post { club: club.id, kind: "payout", source: id, on: club.today, currency: &p.currency, memo: "Payout from the payment provider", actor: &actor };
    post(
        tx,
        post_it,
        &[("bank", None, net_minor), ("fees", None, fees), ("clearing", None, -clearing), ("unmatched", None, -unmatched), ("opening", None, -opening)],
    )
    .await?;
    event(tx, &actor, "payout.arrived", ("payout", id), 1, json!({})).await?;
    stops::here().await;
    Ok(not_known)
}

/// Matches the lines of earlier payouts that waited for something Harbor has just learned of.
///
/// Whoever calls it holds the payer, then the payment, then the refund or dispute, and has written down what is new. The lock
/// of `MEETS` comes after those, and before the lines are looked for. `arrived` holds it alone, and everybody here shares it.
pub(crate) async fn learned(tx: &mut PgConnection, account: Uuid, provider_ref: &str) -> Result<()> {
    let at = meets_at(tx, account).await?;
    sqlx::query(fixed(format!("SELECT pg_advisory_xact_lock_shared({MEETS}) FROM (SELECT $2::text) r (ref)")))
        .bind(at)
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
    shared_payouts::learned(tx, account, provider_ref).await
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
    named.add_later(&kind, Some(&provider_ref), payment_ref.as_deref());
    named.payers(tx, account).await
}

/// Looks again at a line that waits.
pub(super) async fn place_later(tx: &mut PgConnection, club: &Club, id: Uuid) -> Result<()> {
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
    let line = SentLine { line_ref: String::new(), kind, what: None, provider_ref, payment_ref, gross_minor, fee_minor: 0 };
    hear(tx, account, &currency, &line).await?;
    // What was heard may have placed it already.
    if sqlx::query_as::<_, Row>(fixed(waits)).bind(id).fetch_optional(&mut *tx).await?.is_none() {
        return Ok(());
    }
    // A payment of another club never takes a line out of this one's books.
    let own: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE id = ANY($1) AND club_id = $2")
        .bind(payments::same_place(tx, account).await?)
        .bind(club.id)
        .fetch_all(&mut *tx)
        .await?;
    let placed = place(tx, &own, std::slice::from_ref(&line), Some(id)).await?.pop().unwrap_or_else(Placed::unknown);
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

/// A payout report that is not in the books to its end yet. Each payout of it that is in is there whole.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PayoutReport {
    pub id: Uuid,
    pub provider: String,
    pub arrived_at: DateTime<Utc>,
    /// How many payouts are in it.
    pub payouts: i32,
    /// It should have been read long ago, so somebody has to look why it was not.
    pub late: bool,
    /// Why the provider did not give it, the last time.
    pub why: Option<String>,
}

/// An account whose payouts nobody could read to their end for two days.
#[derive(Serialize, ToSchema)]
pub struct PayoutsNotRead {
    /// The name of the provider, such as `Stripe`.
    pub provider: String,
    /// Up to when they were read. Empty when they never were.
    pub read_to: Option<NaiveDate>,
    /// What the provider said, the last time it was asked. Empty when it gave no answer.
    pub why: Option<String>,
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
    pub payouts: Vec<PayoutRow>,
    /// Payout reports that are not in the books to their end yet.
    pub reading: Vec<PayoutReport>,
    /// Accounts whose payouts could not be read for two days, so some can be missing.
    pub not_read: Vec<PayoutsNotRead>,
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
    let desk = till::waiting(&mut *app.pool.acquire().await?, q.club_id).await?;
    let sql = format!(
        "SELECT r.id, v.provider, r.arrived_at, r.payouts, {} AS late, r.trouble AS why FROM billing.payout_report r JOIN billing.provider_account v ON v.id = r.provider_account_id
         WHERE r.read_at IS NULL AND EXISTS (SELECT 1 FROM billing.provider_account o WHERE o.club_id = $1 AND (o.id = v.id OR (r.provider_ref IS NOT NULL
           AND o.provider = r.provider AND o.key_name = r.key_name AND o.settings ->> 'merchant_account' IS NOT DISTINCT FROM r.merchant_account))) ORDER BY r.arrived_at, r.id",
        payout_parts::LATE
    );
    let reading = sqlx::query_as(fixed(sql)).bind(q.club_id).fetch_all(&app.pool).await?;
    let sql = format!(
        "SELECT v.provider, v.payouts_to::date AS read_to, v.payouts_trouble AS why FROM billing.provider_account v WHERE v.club_id = $1 AND {} ORDER BY v.id",
        payout_parts::NOT_READ
    );
    let not_read: Vec<(String, Option<NaiveDate>, Option<String>)> = sqlx::query_as(fixed(sql)).bind(q.club_id).fetch_all(&app.pool).await?;
    let not_read = not_read.into_iter().map(|(p, read_to, why)| PayoutsNotRead { provider: provider::name(&p).into(), read_to, why }).collect();
    Ok(Json(Matching { payouts, reading, not_read, problems, reports, late, by_hand, desk, deposits }))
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
