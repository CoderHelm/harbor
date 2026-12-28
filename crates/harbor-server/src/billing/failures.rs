//! What follows a payment that did not work or came back. The cause is read from its code in
//! `harbor_core::paying::cause`, and the database refuses every charge that `billing.why_not`
//! has a word against, whoever asks for it.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::paying::{Cause, Next, cause};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, FromRow, PgConnection, PgPool};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::debts;
use super::harbor;
use super::invoices::{Payer, Sum, hold, reason, use_credit};
use super::ledger::PAYER;
use super::payments::{self, Began, Pay, Want};
use super::settings::{self, Club};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{fixed, one_moment};
use crate::error::{Error, Problem, Result, Sent};

/// What is written down for a payment that was not collected. What goes for it on the day it is read is added
/// then, so that it never says something that is over.
pub(super) const NOT_COLLECTED: &str = "The provider could not collect this payment.";

/// Why nothing is charged to a way to pay between an update and the reading of what failed before it.
pub(crate) const UNREAD: &str =
    "Harbor has not read yet why an earlier payment failed. It is charged once that is done, which takes a day at most. If this stays, look into the log.";

/// The code of a payment that somebody let go of. It may have been taken after all.
pub(super) const LET_GO: &str = "let_go";

/// The code of a refusal because the provider does not know the stored card or bank account, or whose it is.
pub(super) const CARD_UNKNOWN: &str = "card_unknown";

/// Whether failure `f` of payment `p` is a card that the provider does not know and that nobody has decided on. While its run is not
/// over, it may still turn out to lie with the club.
const GONE: &str = "(f.lifted_at IS NULL AND f.next = 'person' AND f.kind = 'refused' AND f.code = 'card_unknown'
   AND NOT EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.id = p.run_item_id AND r.state IN ('running', 'paused')))";

/// How many payers are asked for another card in one step. They are held until it is done.
const ASKED_AT_ONCE: i64 = 100;

/// Until when the provider can still collect payment `p`, while nobody knows whether it did.
pub(super) const COLLECTS_UNTIL: &str = "(SELECT d.created_at + CASE WHEN d.reason = 'The money has not reached the provider.' THEN interval '0' ELSE interval '10 days' END FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'open' AND d.provider_ref LIKE 'capture:%')";

/// Since when the money of payment `p` is missing at the provider, which had paid it out already.
pub(super) const MISSING_SINCE: &str =
    "(SELECT d.created_at FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'open' AND d.reason = 'The money has not reached the provider.')";

/// Whether the bank waits for an answer about payment `p`, of which `f` is the failure.
pub(super) const TO_ANSWER: &str = "(p.how = 'card' AND CASE WHEN EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id)
   THEN EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'open' AND d.provider_ref NOT LIKE 'capture:%') ELSE f.kind IN ('inquiry', 'incoming') END)";

/// Whether nobody has looked for a week at a payment `f` that the provider did not try, while the payer still owes.
pub(super) const WAITS_LONG: &str = "(f.kind = 'refused' AND f.next = 'person' AND f.lifted_at IS NULL AND f.created_at <= now() - interval '7 days'
   AND billing.is_unclear(f.account_id) AND EXISTS (SELECT 1 FROM billing.invoice_standing s WHERE s.account_id = f.account_id AND s.open_minor > 0))";

/// What happened to a payment, as the provider tells it.
pub(crate) struct Heard<'a> {
    pub kind: &'a str,
    pub code: &'a str,
    pub answer_by: Option<DateTime<Utc>>,
}

fn why(kind: &str, how: &str, code: &str) -> Cause {
    match kind {
        "declined" | "returned" => cause(how, code),
        // A bank return on its way has the code it will come with.
        "incoming" if how == "bank" => cause(how, code),
        // Nobody can object to a charge that was never collected, and it may still be.
        "dispute" if code.starts_with("capture_failed") || code == "cancelled" => Cause::Unknown,
        // The provider's own refusal, before any bank was asked.
        "refused" => Cause::Unknown,
        _ => Cause::Disputed,
    }
}

fn next(cause: Cause) -> &'static str {
    match cause.next() {
        Next::Again => "again",
        Next::NobodysFault => "nobodys_fault",
        Next::Link => "link",
        Next::Rest => "rest",
        Next::Person => "person",
        Next::Another => "another",
        Next::Stop => "stop",
    }
}

/// Writes down a failure and what follows from it. Told twice, or in another order, it comes to
/// the same. The payer must be held.
pub(crate) async fn note(tx: &mut PgConnection, pay: &Pay, heard: Heard<'_>) -> Result<Cause> {
    let mut now = why(heard.kind, &pay.how, heard.code);
    // At a card reader the payer is there and sees it. Nothing is charged later because of it.
    if ["declined", "refused"].contains(&heard.kind) && pay.method_id.is_none() && heard.code != LET_GO {
        return Ok(now);
    }
    let before: Option<(String, String, bool)> =
        sqlx::query_as("SELECT kind, cause, lifted_at IS NOT NULL FROM billing.payment_failure WHERE payment_id = $1 FOR UPDATE")
            .bind(pay.id)
            .fetch_optional(&mut *tx)
            .await?;
    let known = before.as_ref().and_then(|b| Cause::named(&b.1));
    // What says nothing never replaces what says something.
    now = match known {
        Some(was) if now == Cause::Unknown => was,
        Some(was) if was != Cause::Unknown => now.max(was),
        _ => now,
    };
    // The day of an earlier question is over once another one begins.
    let goes_on = before.as_ref().is_some_and(|b| b.0 == heard.kind && !b.2);
    // A dispute that opens again after it was won counts again, and so does more news.
    let same = before.as_ref().is_some_and(|b| b.0 == heard.kind && !(b.2 && ["dispute", "news"].contains(&heard.kind))) && known == Some(now);
    let actor = harbor();
    sqlx::query(
        "INSERT INTO billing.payment_failure AS f (id, payment_id, account_id, method_id, kind, code, cause, next, answer_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (payment_id) DO UPDATE SET kind = excluded.kind, code = CASE WHEN f.cause = excluded.cause THEN f.code ELSE excluded.code END, cause = excluded.cause, next = excluded.next,
           answer_by = coalesce(excluded.answer_by, CASE WHEN $11 OR f.answer_by > now() THEN f.answer_by END), updated_at = now(),
           lifted_at = CASE WHEN $10 THEN f.lifted_at END, lifted_by = CASE WHEN $10 THEN f.lifted_by END, lifted_why = CASE WHEN $10 THEN f.lifted_why END",
    )
    .bind(Uuid::now_v7())
    .bind(pay.id)
    .bind(pay.account_id)
    .bind(pay.method_id)
    .bind(heard.kind)
    .bind(heard.code)
    .bind(now.name())
    .bind(next(now))
    .bind(heard.answer_by)
    .bind(same)
    .bind(goes_on)
    .execute(&mut *tx)
    .await?;
    if same {
        return Ok(now);
    }
    if let (Next::Another | Next::Stop, Some(method)) = (now.next(), pay.method_id) {
        finish(tx, method, now).await?;
    }
    if matches!(now.next(), Next::Person | Next::Stop) {
        event(tx, &actor, "payment.needs_a_person", ("payment", pay.id), pay.version + 1, json!({ "account_id": pay.account_id, "cause": now.name() })).await?;
    }
    Ok(now)
}

/// Whether the bank has asked about this payment before.
pub(super) async fn asked_already(tx: &mut PgConnection, payment: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.payment_failure WHERE payment_id = $1 AND kind = 'inquiry')")
        .bind(payment)
        .fetch_one(tx)
        .await?)
}

/// The last day to answer the bank can change. The last word counts, and saying nothing takes no day away.
pub(super) async fn answer_until(tx: &mut PgConnection, payment: Uuid, day: Option<DateTime<Utc>>) -> Result<()> {
    let Some(day) = day else { return Ok(()) };
    sqlx::query("UPDATE billing.payment_failure SET answer_by = $2 WHERE payment_id = $1").bind(payment).bind(day).execute(tx).await?;
    Ok(())
}

/// Ends the use of a way to pay at every club that has it, and for every payer with the same bank account.
pub(crate) async fn finish(tx: &mut PgConnection, method: Uuid, cause: Cause) -> Result<()> {
    let ended: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "UPDATE billing.payment_method m SET finished = CASE WHEN m.finished = 'stop' THEN 'stop' ELSE $2 END, finished_cause = CASE WHEN m.finished = 'stop' THEN m.finished_cause ELSE $3 END,
           version = version + 1, updated_at = now()
         WHERE (m.id = ANY (billing.same_card($1)) OR m.same_account = (SELECT same_account FROM billing.payment_method WHERE id = $1)) AND m.finished IS DISTINCT FROM 'stop' AND m.finished_cause IS DISTINCT FROM $3
         RETURNING m.id, m.account_id, (SELECT person_id FROM billing.account WHERE id = m.account_id)",
    )
    .bind(method)
    .bind(next(cause))
    .bind(cause.name())
    .fetch_all(&mut *tx)
    .await?;
    let actor = harbor();
    for (method, account, person) in ended {
        audit(tx, &actor, "payment_method.finished", ("account", account), person, None, Some(json!({ "with_id": method, "cause": cause.name() }))).await?;
        event(tx, &actor, "payment_method.finished", ("account", account), 1, json!({ "payment_method_id": method, "cause": cause.name() })).await?;
    }
    Ok(())
}

/// The payment was taken after all, or the club won the dispute.
pub(crate) async fn over(tx: &mut PgConnection, payment: Uuid, why: &str) -> Result<()> {
    sqlx::query(
        "UPDATE billing.payment_failure SET lifted_at = now(), lifted_by = $2, lifted_why = $3, updated_at = now() WHERE payment_id = $1 AND lifted_at IS NULL",
    )
    .bind(payment)
    .bind(harbor())
    .bind(why)
    .execute(tx)
    .await?;
    Ok(())
}

/// A payment that failed or was taken back before Harbor kept why.
#[derive(FromRow)]
struct Earlier {
    payment_id: Uuid,
    account_id: Uuid,
    method_id: Option<Uuid>,
    how: String,
    /// `open` or `lost`, when it was taken back.
    dispute: Option<String>,
    decline_code: Option<String>,
    happened_at: DateTime<Utc>,
    /// The way to pay is gone or worked again since, so nothing follows from it any more.
    over: bool,
}

/// Finds failed payments that are missing on the list that keeps their way to pay from being charged, and puts them on it.
/// A few thousand at a time, so that the database is never busy with it for long.
pub async fn compare(app: &App) -> Result<()> {
    let mut after = Some(Uuid::nil());
    while let Some(last) = after {
        let (upto, missing): (Option<Uuid>, Vec<Uuid>) =
            sqlx::query_as("SELECT upto, missing FROM billing.mend_unread($1, 5000)").bind(last).fetch_one(&app.pool).await?;
        for payment in missing {
            tracing::error!(alarm = "not_held", %payment, "this payment failed and did not hold its way to pay back, and is put right");
        }
        after = upto;
    }
    Ok(())
}

/// Reads what failed under an earlier version by the rules for what fails now. Until then the database refuses to charge
/// those ways to pay, so one that cannot be read keeps nobody else waiting. What is written down already stays as it is.
pub(crate) async fn read_earlier(pool: &PgPool) -> Result<()> {
    if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('billing.unread_failure') IS NOT NULL").fetch_one(pool).await? {
        return Ok(());
    }
    let mut left: Vec<Uuid> = vec![];
    loop {
        let mut tx = pool.begin().await?;
        let found: Vec<Earlier> = sqlx::query_as(
            "SELECT u.payment_id, u.account_id, u.method_id, u.how, u.dispute, u.decline_code, u.happened_at, u.dispute IS DISTINCT FROM 'open' AND NOT EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.id = u.method_id AND m.ended_at IS NULL
                 AND NOT EXISTS (SELECT 1 FROM billing.payment n WHERE n.method_id = m.id AND n.state = 'paid' AND n.created_at > u.happened_at
                   AND NOT EXISTS (SELECT 1 FROM billing.dispute x WHERE x.payment_id = n.id AND x.state <> 'won'))) AS over
             FROM billing.unread_failure u JOIN billing.payment p ON p.id = u.payment_id JOIN billing.account a ON a.id = p.account_id WHERE p.id <> ALL($1) ORDER BY p.id LIMIT 500
               FOR NO KEY UPDATE OF a SKIP LOCKED FOR UPDATE OF p SKIP LOCKED",
        )
        .bind(&left)
        .fetch_all(&mut *tx)
        .await?;
        if found.is_empty() {
            return if left.is_empty() { Ok(()) } else { Err(Error::Broken(anyhow::anyhow!("{} earlier payments could not be read", left.len()))) };
        }
        for e in &found {
            let mut one = tx.begin().await?;
            match e.read(&mut one).await {
                Ok(()) => one.commit().await?,
                Err(why) => {
                    one.rollback().await?;
                    tracing::error!(payment = %e.payment_id, error = %why, "why an earlier payment failed could not be read, so nothing is charged the same way");
                    left.push(e.payment_id);
                }
            }
        }
        // Which debit was the first for a debt is known only now, and the ones after it count towards its limit.
        let accounts: Vec<Uuid> = found.iter().map(|e| e.account_id).collect();
        sqlx::query(
            "UPDATE billing.payment p SET retry_of = r.id FROM billing.payment r WHERE p.account_id = ANY($1) AND p.retry_of IS NULL AND p.cause NOT IN ('run', 'history', 'desk')
               AND r.id = billing.first_try(p.account_id, p.method_id) AND p.id <> r.id AND p.created_at > r.created_at",
        )
        .bind(&accounts)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
}

impl Earlier {
    async fn read(&self, tx: &mut PgConnection) -> Result<()> {
        // Why a debit came back was kept only in words, so a person looks.
        let (kind, code) = match self.dispute.as_deref() {
            None => ("declined", self.decline_code.as_deref().unwrap_or("unknown")),
            Some("lost") if self.how == "bank" => ("returned", "unknown"),
            Some(_) => ("dispute", "disputed"),
        };
        let cause = why(kind, &self.how, code);
        let written = sqlx::query(
            "INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next, created_at, updated_at, lifted_at, lifted_by, lifted_why)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9, CASE WHEN $10 THEN now() END, CASE WHEN $10 THEN $11::jsonb END, CASE WHEN $10 THEN 'It was over when Harbor began to keep this.' END)
             ON CONFLICT (payment_id) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(self.payment_id)
        .bind(self.account_id)
        .bind(self.method_id)
        .bind(kind)
        .bind(code)
        .bind(cause.name())
        .bind(next(cause))
        .bind(self.happened_at)
        .bind(self.over)
        .bind(harbor())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if let (1, false, Next::Another | Next::Stop, Some(method)) = (written, self.over, cause.next(), self.method_id) {
            finish(tx, method, cause).await?;
        }
        Ok(())
    }
}

/// Why a way to pay, or the usual one, is not charged now, in words for staff. None when nothing is in the way.
pub(crate) async fn cannot_charge(db: &mut PgConnection, payer: Uuid, method: Option<Uuid>, cause: &str) -> Result<Option<&'static str>> {
    let why: Option<String> = sqlx::query_scalar("SELECT billing.cannot_charge($1, $2, $3)").bind(payer).bind(method).bind(cause).fetch_one(db).await?;
    Ok(why.as_deref().map(says))
}

/// What `billing.cannot_charge` answers, in words for staff.
pub(crate) fn says(why: &str) -> &'static str {
    match why {
        "unread" => UNREAD,
        "none" => "There is no way to pay on file.",
        "off" => "The payment provider for this way to pay is not switched on.",
        "elsewhere" => "This way to pay is kept in another account of the club at the provider. Ask for a new card, or send a link to pay.",
        "another" => "This way to pay cannot be used any more. Ask for another one.",
        "stop" => "The payer took back the permission to charge this way to pay. It can be used again once they agree again.",
        "person" => "Somebody has to look at the last payment first. See what needs a person.",
        "other_club" => "This card or account is stopped because of a payment at another club. It goes on when somebody has decided about that one there.",
        "there" => payments::PAID_THERE,
        "rest" => "This card was tried too often within 30 days. Ask for another way to pay.",
        "bank_limit" => "This bank debit was sent as often as the rules allow. Ask for another way to pay.",
        _ => "The bank wants the payer to confirm this. Send a link to pay.",
    }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Failure {
    pub payment_id: Uuid,
    pub club_id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub method: Option<String>,
    pub amount_minor: i64,
    pub currency: String,
    /// `declined`, `returned`, `inquiry`, `fraud_report`, `incoming`, `dispute`, `news` for something the provider said that Harbor could not act on,
    /// or `refused` when the provider did not even ask the bank.
    pub kind: String,
    /// The provider's own code, or the same as `cause` without `billing.read` at the club. For `refused`, it is `kind_off` when
    /// the club's account does not take this kind of payment or card, `card_unknown` when the provider does not know the stored card
    /// or bank account, and `refused` otherwise.
    pub code: String,
    pub cause: String,
    /// `again`, `nobodys_fault`, `link`, `rest`, `person`, `another` or `stop`.
    pub next: String,
    /// The last moment to answer the bank, at the provider.
    pub answer_by: Option<DateTime<Utc>>,
    /// Whether the bank waits for an answer. Without `answer_by`, the provider has not said until when.
    pub to_answer: bool,
    pub happened_at: DateTime<Utc>,
    /// Until when the provider can still collect a payment it could not collect at first.
    pub collects_until: Option<DateTime<Utc>>,
    /// Since when the provider waits for money it had paid out already.
    pub missing_since: Option<DateTime<Utc>>,
    /// Whether charging by itself is held back until somebody decides.
    pub held: bool,
    /// Whether the provider did not try it, and nobody has looked at it for a week.
    pub waits_long: bool,
    /// What the payer can be told.
    #[sqlx(skip)]
    pub to_say: String,
    /// For `refused` while it is held: whether what it was for is settled. Then only the card is left to decide about, and `again`
    /// charges nothing and lets Harbor use the card.
    pub covered: bool,
    /// The payment that settled it, when it was one, and with what, how much and when.
    pub paid_by: Option<Uuid>,
    pub paid_how: Option<String>,
    pub paid_minor: Option<i64>,
    pub paid_at: Option<DateTime<Utc>>,
    /// For `refused`: what the provider said, with `billing.read` at the club.
    pub said: Option<String>,
    #[serde(skip)]
    pub how: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FailureFind {
    pub club_id: Option<Uuid>,
    pub account_id: Option<Uuid>,
    pub payment_id: Option<Uuid>,
    /// Only the ones that wait for a person.
    pub held: Option<bool>,
    /// Only the ones that the provider did not try and that nobody has looked at for a week.
    pub waits_long: Option<bool>,
    /// Only the cards that `listGoneCards` counts, or all but them.
    pub gone_cards: Option<bool>,
}

/// Payments that did not work or came back, and what follows from each. The latest 500, with
/// the soonest deadline first. One the provider had time to collect and did not is due from the end of that time.
/// With a payment or the account of one member it takes `accounts.read`, otherwise `billing.read`.
#[utoipa::path(get, path = "/v1/billing/failures", operation_id = "listPaymentFailures", tag = "Billing", params(FailureFind), responses((status = 200, body = Vec<Failure>)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<FailureFind>) -> Result<Json<Vec<Failure>>> {
    let account = match (q.account_id, q.payment_id) {
        (None, Some(payment)) => sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE id = $1").bind(payment).fetch_optional(&app.pool).await?,
        (account, _) => account,
    };
    let right = match account {
        Some(account) => super::accounts::shown_by(&mut *app.pool.acquire().await?, account).await?,
        None => "billing.read",
    };
    let clubs = caller.clubs(right)?;
    let sql = format!(
        "SELECT f.payment_id, p.club_id, f.account_id, a.person_id, {PAYER} AS payer, m.label AS method, p.amount_minor, p.currency::text AS currency, f.kind, f.code, f.cause, f.next,
           CASE WHEN {TO_ANSWER} THEN f.answer_by END AS answer_by, {TO_ANSWER} AS to_answer,
           f.updated_at AS happened_at, f.lifted_at IS NULL AND f.next IN ('person', 'stop') AS held, CASE WHEN f.kind = 'refused' THEN p.decline_text END AS said, {WAITS_LONG} AS waits_long, p.how,
           {COLLECTS_UNTIL} AS collects_until, {MISSING_SINCE} AS missing_since,
           coalesce(c.covered, false) AS covered, n.id AS paid_by, n.how AS paid_how, n.taken_minor AS paid_minor, coalesce(n.settled_at, n.created_at) AS paid_at
         FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id JOIN billing.account a ON a.id = f.account_id LEFT JOIN billing.payment_method m ON m.id = f.method_id
           LEFT JOIN LATERAL (SELECT billing.is_covered(p.id) AS covered WHERE f.kind = 'refused' AND f.next = 'person' AND f.lifted_at IS NULL) c ON true
           LEFT JOIN LATERAL (SELECT s.payment_id FROM billing.paid_since(p.id) s WHERE c.covered) s ON true LEFT JOIN billing.payment n ON n.id = s.payment_id
         WHERE ($1::uuid[] IS NULL OR p.club_id = ANY($1)) AND ($2::uuid IS NULL OR p.club_id = $2) AND ($3::uuid IS NULL OR f.account_id = $3)
           AND ($5::uuid IS NULL OR p.id = $5) AND ($4::boolean IS NULL OR (f.lifted_at IS NULL AND f.next IN ('person', 'stop')) = $4) AND ($6::boolean IS NULL OR {WAITS_LONG} = $6) AND ($7::boolean IS NULL OR {GONE} = $7)
         ORDER BY least(CASE WHEN f.lifted_at IS NULL AND {TO_ANSWER} THEN f.answer_by END, CASE WHEN {COLLECTS_UNTIL} <= now() THEN {COLLECTS_UNTIL} END) NULLS LAST, f.updated_at DESC, f.id LIMIT 500"
    );
    let mut rows: Vec<Failure> = sqlx::query_as(fixed(sql))
        .bind(clubs)
        .bind(q.club_id)
        .bind(q.account_id)
        .bind(q.held)
        .bind(q.payment_id)
        .bind(q.waits_long)
        .bind(q.gone_cards)
        .fetch_all(&app.pool)
        .await?;
    for f in &mut rows {
        f.to_say = if f.code == LET_GO {
            "We could not find out whether this payment was taken. Please see whether it is on your statement before you pay again.".into()
        } else if f.kind == "news" {
            "We have to look at this payment with our payment provider first.".into()
        } else {
            Cause::named(&f.cause).unwrap_or(Cause::Unknown).told(f.how == "bank").into()
        };
    }
    let sight = super::desk::Sight::of(&caller);
    Ok(Json(rows.into_iter().map(|f| sight.failure(f)).collect()))
}

/// Tells other programs that nobody knows what became of a payment, once for each payment, whoever notices it and however often
/// what is said about it changes. The payer must be held.
pub(super) async fn hangs(tx: &mut PgConnection, payment: Uuid) -> Result<()> {
    let first: Option<(Uuid, i32)> =
        sqlx::query_as("UPDATE billing.payment SET hangs_since = now() WHERE id = $1 AND hangs_since IS NULL RETURNING account_id, version")
            .bind(payment)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((account, version)) = first {
        event(tx, &harbor(), "payment.pending_long", ("payment", payment), version, json!({ "account_id": account })).await?;
    }
    Ok(())
}

/// Lists payments that have been on their way for far longer than usual, or that nobody has an answer for. They stay what they are:
/// not paid, not owed again, and not charged a second time. Each is taken on its own, its payer first, as an answer or a notice
/// takes them.
pub async fn daily(app: &App, club: Uuid) -> Result<()> {
    // What to do about them is worked out whenever they are shown.
    let late = payments::late();
    let open: Vec<Uuid> =
        sqlx::query_scalar(fixed(format!("SELECT p.id FROM billing.payment p WHERE p.club_id = $1 AND p.hangs_since IS NULL AND {late} ORDER BY p.id")))
            .bind(club)
            .fetch_all(&app.pool)
            .await?;
    let still = format!("SELECT EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = $1 AND {late})");
    for id in open {
        let mut tx = app.pool.begin().await?;
        payments::held(&mut tx, id).await?;
        if sqlx::query_scalar(fixed(still.clone())).bind(id).fetch_one(&mut *tx).await? {
            hangs(&mut tx, id).await?;
        }
        tx.commit().await?;
    }
    // A payment that was in dispute may stand again since.
    let covered: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT f.account_id FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id CROSS JOIN LATERAL billing.paid_since(p.id) s
         WHERE p.club_id = $1 AND f.kind = 'refused' AND f.next = 'person' AND f.lifted_at IS NULL AND s.same_card ORDER BY 1",
    )
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    for account in covered {
        let mut tx = app.pool.begin().await?;
        let payer = hold(&mut tx, account).await?;
        paid_since(&mut tx, &payer).await?;
        tx.commit().await?;
    }
    let now = Utc::now();
    let (at_adyen, no_answer) = (now - payments::asks_for(Some("adyen"), false), now - payments::NO_ANSWER);
    let late =
        "r.state IN ('sent', 'unknown') AND r.provider_ref IS NULL AND r.failure IS NULL AND r.created_at < CASE WHEN p.provider = 'adyen' THEN $2 ELSE $3 END";
    let refunded: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT DISTINCT p.id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1 AND {late} ORDER BY p.id"
    )))
    .bind(club)
    .bind(at_adyen)
    .bind(no_answer)
    .fetch_all(&app.pool)
    .await?;
    let refunded_at = payments::ASKED_AT.replace("{id}", "r.id");
    // Said once for each refund, which keeps the words. Nothing ends it but the provider, so it is never given back twice.
    let list = format!(
        "WITH late AS (UPDATE billing.refund r SET state = 'unknown', failure = replace(replace($4, '{{id}}', r.id::text), '{{account}}', CASE WHEN p.provider = 'adyen' THEN 'In the merchant account ' || {refunded_at} ELSE 'At the provider' END), version = r.version + 1
           FROM billing.payment p WHERE p.id = r.payment_id AND p.id = $1 AND {late} RETURNING r.payment_id, r.failure)
         UPDATE billing.payment p SET look = concat_ws(' ', p.look, l.said), version = p.version + 1
         FROM (SELECT payment_id, string_agg(failure, ' ') AS said FROM late GROUP BY payment_id) l WHERE p.id = l.payment_id"
    );
    for id in refunded {
        let mut tx = app.pool.begin().await?;
        payments::held(&mut tx, id).await?;
        sqlx::query(fixed(list.clone()))
            .bind(id)
            .bind(at_adyen)
            .bind(no_answer)
            .bind("Nobody knows whether a refund went out. {account}, look for the refund with the reference {id}. If it is not there, give the money back there. Harbor does not send it a second time.")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    let mut tx = app.pool.begin().await?;
    // Said every week, for staff. The payer hears nothing.
    let left: Vec<(Uuid, i32, Uuid)> = sqlx::query_as(fixed(format!(
        "UPDATE billing.payment_failure f SET reminded_at = now() FROM billing.payment p
         WHERE p.id = f.payment_id AND p.club_id = $1 AND {WAITS_LONG} AND (f.reminded_at IS NULL OR f.reminded_at <= now() - interval '7 days') RETURNING p.id, p.version, f.account_id"
    )))
    .bind(club)
    .fetch_all(&mut *tx)
    .await?;
    for (payment, version, account) in left {
        event(&mut tx, &harbor(), "payment.still_needs_a_person", ("payment", payment), version, json!({ "account_id": account })).await?;
    }
    let high = rates(&mut tx, Some(&[club])).await?.iter().any(|r| r.warning);
    if high {
        let said: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM platform.outbox_event WHERE type = 'billing.returns_high' AND subject_id = $1 AND occurred_at > now() - interval '20 hours')",
        )
        .bind(club)
        .fetch_one(&mut *tx)
        .await?;
        if !said {
            event(&mut tx, &harbor(), "billing.returns_high", ("club", club), 1, json!({})).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// How often bank debits of a club came back in the last 60 days, against what the network for
/// bank payments in the United States allows. Shares are in millionths.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ReturnRate {
    pub club_id: Uuid,
    pub club: String,
    pub debits: i64,
    /// Came back because the payer had not agreed, or says so. The limit is 0.5 percent.
    pub unauthorized: i64,
    pub unauthorized_ppm: i64,
    /// Came back because the account was closed or not found. The limit is 3 percent.
    pub administrative: i64,
    pub administrative_ppm: i64,
    /// Came back for any reason. The limit is 15 percent.
    pub returned: i64,
    pub returned_ppm: i64,
    /// One of them is over its limit.
    pub over: bool,
    /// One of them has reached four fifths of its limit.
    pub warning: bool,
}

pub(crate) async fn rates(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<ReturnRate>> {
    Ok(sqlx::query_as(
        r"SELECT y.*, y.unauthorized_ppm > 5000 OR y.administrative_ppm > 30000 OR y.returned_ppm > 150000 AS over,
             y.unauthorized_ppm >= 4000 OR y.administrative_ppm >= 24000 OR y.returned_ppm >= 120000 AS warning
           FROM (SELECT x.*, x.unauthorized * 1000000 / x.debits AS unauthorized_ppm, x.administrative * 1000000 / x.debits AS administrative_ppm, x.returned * 1000000 / x.debits AS returned_ppm
             FROM (SELECT c.id AS club_id, c.name AS club, count(*) AS debits, count(*) FILTER (WHERE f.code ~ '\mR(05|07|10|11|29|51)\M') AS unauthorized,
                 count(*) FILTER (WHERE f.code ~ '\mR0[234]\M') AS administrative, count(*) FILTER (WHERE f.code ~ '\mR[0-9]{2}\M') AS returned
               FROM billing.payment p JOIN platform.club c ON c.id = p.club_id LEFT JOIN billing.payment_failure f ON f.payment_id = p.id AND f.kind IN ('declined', 'returned')
               WHERE p.how = 'bank' AND p.state IN ('paid', 'pending', 'declined') AND p.created_at > now() - interval '60 days' AND ($1::uuid[] IS NULL OR c.id = ANY($1)) GROUP BY c.id) x) y
           ORDER BY warning DESC, club, club_id",
    )
    .bind(clubs)
    .fetch_all(db)
    .await?)
}

/// How often bank debits came back, for each club that takes them.
#[utoipa::path(get, path = "/v1/billing/return-rates", operation_id = "listReturnRates", tag = "Billing", responses((status = 200, body = Vec<ReturnRate>)))]
pub async fn return_rates(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ReturnRate>>> {
    let clubs = caller.clubs("billing.read")?;
    Ok(Json(rates(&mut *app.pool.acquire().await?, clubs.as_deref()).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct UnplacedNotice {
    pub provider_account_id: Uuid,
    pub notice_id: String,
    pub club_id: Uuid,
    pub provider: String,
    /// The provider's own word for what happened.
    pub kind: String,
    /// `not_ours` when nobody here is known to have made the payment, `several` when more than
    /// one payer fits, `other_club` for a payment of a club with keys of its own, `unknown` when
    /// Harbor does not know what it means, or `waiting` for a payment that was never heard of.
    /// Money that left is listed at once, anything else after a day.
    pub why: String,
    pub provider_ref: Option<String>,
    /// How the provider knows the payer.
    pub payer_ref: Option<String>,
    pub amount_minor: Option<i64>,
    pub received_at: DateTime<Utc>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NoticeFind {
    pub club_id: Option<Uuid>,
}

/// Notices from a provider that fit no payment and no payer here. The latest 500.
#[utoipa::path(get, path = "/v1/billing/notices", operation_id = "listUnplacedNotices", tag = "Billing", params(NoticeFind), responses((status = 200, body = Vec<UnplacedNotice>)))]
pub async fn unplaced(State(app): State<App>, caller: Caller, Query(q): Query<NoticeFind>) -> Result<Json<Vec<UnplacedNotice>>> {
    let clubs = caller.clubs("billing.read")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT n.provider_account_id, n.notice_id, p.club_id, p.provider, n.kind, n.outcome AS why,
               coalesce(n.about #>> '{charge,provider_ref}', n.about #>> '{refund,provider_ref}', n.about #>> '{dispute,payment_ref}', n.about #>> '{warned,payment_ref}', n.seen ->> 'payment_ref') AS provider_ref,
               n.seen ->> 'payer' AS payer_ref, (n.seen ->> 'amount_minor')::bigint AS amount_minor, n.received_at
             FROM billing.provider_notice n JOIN billing.provider_account p ON p.id = n.provider_account_id
             WHERE NOT (n.outcome = 'several' AND EXISTS (SELECT 1 FROM billing.old_payment o WHERE o.provider = p.provider AND o.payment_ref = n.about #>> '{charge,provider_ref}'
                 AND (o.account_id IS NOT NULL OR billing.beside_harbor(o))))
               AND (n.outcome IN ('not_ours', 'several', 'other_club', 'unknown') OR (n.outcome = 'waiting' AND (n.about -> 'dispute' IS NOT NULL OR n.received_at < now() - interval '1 day')))
               AND ($1::uuid[] IS NULL OR p.club_id = ANY($1)) AND ($2::uuid IS NULL OR p.club_id = $2) ORDER BY n.received_at DESC, n.notice_id LIMIT 500",
        )
        .bind(clubs)
        .bind(q.club_id)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Decide {
    /// `allow` to charge this way to pay again. For a payment the provider could not collect at first,
    /// `collected` when it did after all, or `not_collected` when it will not try again. For one that is `refused`, `again` to charge
    /// it now, or `ask_for_card` when another way to pay is needed. Then the bill is a debt from today.
    pub action: String,
    /// For `allow` after the payer had taken the permission back: how and when they agreed again.
    pub reason: String,
    /// For `not_collected` within ten days: the provider said that it will not try again.
    #[serde(default)]
    pub provider_says_final: bool,
}

/// Decide about a payment that waits for a person. After somebody let go of a payment, `allow` lets Harbor charge the payer by itself again.
#[utoipa::path(post, path = "/v1/billing/failures/{id}", operation_id = "decideOnFailure", tag = "Billing", params(("id" = Uuid, Path)), request_body = Decide,
    responses((status = 200, body = super::payments::Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn decide(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Decide>) -> Result<Answer> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let said = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/failures/{id}"));
    let tx = &mut change.tx;
    let (payer, pay) = payments::held(tx, id).await?;
    caller.need_of("billing.refund", pay.club_id, "payment")?;
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT cause, next, kind FROM billing.payment_failure WHERE payment_id = $1 AND lifted_at IS NULL FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let mut ask = None;
    let (was, next, kind) = row.ok_or_else(|| Error::conflict("Somebody has decided about this payment already."))?;
    match body.action.as_str() {
        "again" if kind == "refused" => {
            over_by(tx, id, &caller.actor(), said).await?;
            looked_at(tx, id).await?;
            let covered = is_covered(tx, id).await?;
            if !covered {
                payments::none_just_taken(tx, &payer).await?;
            }
            let club = settings::club(tx, pay.club_id).await?;
            use_credit(tx, &club, &payer, &caller.actor()).await?;
            let due = match pay.invoice_id {
                // Only the card was left to decide about.
                _ if covered => 0,
                Some(invoice) => sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(invoice).fetch_one(&mut **tx).await?,
                None => debts::overdue(tx, payer.id, club.today + Days::new(1)).await?.min(pay.amount_minor),
            };
            if due > 0 {
                let want = Want { amount: due, invoice: pay.invoice_id, run_item: None, cause: "staff", method: pay.method_id, actor: &caller.actor() };
                match payments::begin_charge(tx, &payer, want).await? {
                    Began::Asked(_, it) => ask = Some(*it),
                    Began::No(why) => return Err(Error::conflict(why)),
                }
            }
        }
        "ask_for_card" if kind == "refused" => {
            let club = settings::club(tx, pay.club_id).await?;
            ask_for_card(tx, &club, &payer, &pay, &caller.actor(), said).await?;
        }
        _ if kind == "refused" => return Err(Error::invalid("action", "Choose again or ask_for_card.")),
        "allow" => {
            if next == "another" {
                return Err(Error::conflict("This way to pay cannot work again. Ask for another one."));
            }
            if kind == "incoming" || (kind == "dispute" && was == "disputed" && still_open(tx, id).await?) {
                return Err(Error::conflict("The bank has not decided yet. Wait until it has."));
            }
            if capture(tx, id).await?.is_some() {
                return Err(Error::conflict("Say first whether the provider collected this payment. Until then nobody knows whether it is paid."));
            }
            over_by(tx, id, &caller.actor(), said).await?;
            payments::news_is_read(tx, id).await?;
            if next == "stop" {
                // Only this payer agreed again, at whichever club, and nobody else with the same account.
                sqlx::query("UPDATE billing.payment_method SET finished = NULL, finished_cause = NULL, version = version + 1, updated_at = now() WHERE id = ANY (billing.same_card($1)) AND finished = 'stop'")
                    .bind(pay.method_id)
                    .execute(&mut **tx)
                    .await?;
            }
        }
        "not_collected" => {
            let (provider_ref, amount, trying) = capture(tx, id).await?.ok_or_else(not_said)?;
            if trying && !body.provider_says_final {
                return Err(Error::conflict(
                    "The provider can still collect this within 10 days. Wait until then, or confirm that the provider says it will not try again.",
                ));
            }
            let by = caller.actor();
            let taken = payments::TakenBack {
                provider_ref: &provider_ref,
                amount,
                state: "lost",
                reason: None,
                code: "capture_failed",
                answer_by: None,
                by: Some(&by),
            };
            payments::dispute_said(tx, &payer, &pay, taken).await?;
        }
        "collected" => {
            let (provider_ref, amount, _) = capture(tx, id).await?.ok_or_else(not_said)?;
            let by = caller.actor();
            let there =
                payments::TakenBack { provider_ref: &provider_ref, amount, state: "won", reason: None, code: "capture_failed", answer_by: None, by: Some(&by) };
            payments::dispute_said(tx, &payer, &pay, there).await?;
        }
        _ => return Err(Error::invalid("action", "Choose allow, collected or not_collected.")),
    }
    let about = json!({ "action": body.action, "reason": said, "amount_minor": pay.amount_minor, "currency": pay.currency });
    audit(tx, &caller.actor(), "payment_failure.decided", ("payment", id), payer.person_id, None, Some(about)).await?;
    event(tx, &caller.actor(), "payment_failure.decided", ("payment", id), pay.version + 1, json!({ "account_id": payer.id, "action": body.action })).await?;
    let payment = payments::one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, payment.row.version, &payment)?;
    let answer = change.finish(&app, answer).await?;
    if let Some(ask) = ask {
        payments::send_saved(&app, ask).await;
    }
    Ok(answer)
}

/// The card is of no use any more, so its bill is a debt from today and the payer is asked for another one. The payer must be held.
async fn is_covered(tx: &mut PgConnection, payment: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.is_covered($1)").bind(payment).fetch_one(tx).await?)
}

/// Ends what waits about a card that the provider did not ask for, once the same card has paid what it was for. The payer must be
/// held.
pub(super) async fn paid_since(tx: &mut PgConnection, payer: &Payer) -> Result<()> {
    let paid: Vec<(Uuid, i32, Uuid, i64, String, NaiveDate)> = sqlx::query_as(
        "SELECT p.id, p.version, n.id, n.taken_minor, n.currency::text, platform.local(coalesce(n.settled_at, n.created_at), c.zone_moments, c.zone_offsets)::date FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id JOIN platform.club c ON c.id = p.club_id
           CROSS JOIN LATERAL billing.paid_since(p.id) s JOIN billing.payment n ON n.id = s.payment_id
         WHERE f.account_id = $1 AND f.kind = 'refused' AND f.next = 'person' AND f.lifted_at IS NULL AND s.same_card ORDER BY p.id",
    )
    .bind(payer.id)
    .fetch_all(&mut *tx)
    .await?;
    let actor = harbor();
    for (payment, version, by, amount, currency, day) in paid {
        let why = paid_on(day, amount, &currency);
        over(tx, payment, &why).await?;
        looked_at(tx, payment).await?;
        let about = json!({ "reason": why, "club_id": payer.club_id, "amount_minor": amount, "currency": currency, "with_id": by });
        audit(tx, &actor, "payment_failure.paid_since", ("payment", payment), payer.person_id, None, Some(about)).await?;
        event(tx, &actor, "payment_failure.decided", ("payment", payment), version + 1, json!({ "account_id": payer.id, "action": "paid_since" })).await?;
    }
    Ok(())
}

fn paid_on(day: NaiveDate, minor: i64, currency: &str) -> String {
    format!("Paid with the same card on {}, {} {currency}.", day.format("%b %-d, %Y"), harbor_core::money::format(minor, currency))
}

/// A card that was taken since then works, whatever the provider said about it before.
async fn not_taken_since(tx: &mut PgConnection, pay: &Pay) -> Result<()> {
    let taken: Option<(Uuid, i64, String, NaiveDate)> = sqlx::query_as(
        "SELECT n.account_id, n.taken_minor, n.currency::text, platform.local(coalesce(n.settled_at, n.created_at), c.zone_moments, c.zone_offsets)::date FROM billing.payment p JOIN platform.club c ON c.id = p.club_id JOIN billing.payment n ON n.method_id = ANY (billing.same_card(p.method_id))
         WHERE p.id = $1 AND n.state = 'paid' AND n.created_at > p.created_at AND billing.stands(n.id) ORDER BY n.account_id = p.account_id DESC, n.created_at DESC LIMIT 1",
    )
    .bind(pay.id)
    .fetch_optional(tx)
    .await?;
    Err(Error::conflict(match taken {
        None => return Ok(()),
        Some((account, amount, currency, day)) if account == pay.account_id => {
            format!("{} The card works, so there is no other one to ask for.", paid_on(day, amount, &currency))
        }
        Some(_) => "The same card was taken at another club since. It works, so there is no other one to ask for.".into(),
    }))
}

async fn ask_for_card(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, actor: &Value, why: &str) -> Result<()> {
    not_taken_since(tx, pay).await?;
    let covered = is_covered(tx, pay.id).await?;
    sqlx::query("UPDATE billing.payment_failure SET cause = $2, next = $3, lifted_why = $4, updated_at = now() WHERE payment_id = $1")
        .bind(pay.id)
        .bind(Cause::WrongDetails.name())
        .bind(next(Cause::WrongDetails))
        .bind(why)
        .execute(&mut *tx)
        .await?;
    looked_at(tx, pay.id).await?;
    if let Some(method) = pay.method_id {
        finish(tx, method, Cause::WrongDetails).await?;
    }
    use_credit(tx, club, payer, actor).await?;
    if !covered && debts::overdue(tx, payer.id, club.today + Days::new(1)).await? > 0 {
        debts::open(tx, club, payer.id).await?;
    }
    Ok(())
}

/// Asks for another card where the provider does not know one and has taken others since, so that nobody has to look at each.
/// Where that is not sure, it goes on waiting for a person.
pub(super) async fn gone_cards(app: &App, club: &Club) -> Result<()> {
    let found: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT p.id FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id
         WHERE p.club_id = $1 AND {GONE} AND NOT EXISTS (SELECT 1 FROM billing.payment o WHERE o.account_id = p.account_id AND o.state IN ('sent', 'unknown', 'pending')) ORDER BY p.id"
    )))
    .bind(club.id)
    .fetch_all(&app.pool)
    .await?;
    let mut went = Ok(());
    for id in found {
        if let Err(e) = gone_card(app, club, id).await {
            tracing::error!(payment = %id, error = %e, "whether a card is gone could not be found out");
            went = Err(e);
        }
    }
    went
}

async fn gone_card(app: &App, club: &Club, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let (payer, pay) = payments::held(&mut tx, id).await?;
    if only_this_card(&mut tx, &pay).await? {
        let (actor, why) = (harbor(), "The payment provider does not know this card any more, and has taken others since.");
        ask_for_card(&mut tx, club, &payer, &pay, &actor, why).await?;
        let about = json!({ "reason": why, "club_id": pay.club_id, "amount_minor": pay.amount_minor, "currency": pay.currency, "with_id": pay.method_id });
        audit(&mut tx, &actor, "payment_failure.card_gone", ("payment", id), payer.person_id, None, Some(about)).await?;
        event(&mut tx, &actor, "payment_failure.decided", ("payment", id), pay.version + 1, json!({ "account_id": payer.id, "action": "ask_for_card" }))
            .await?;
        // Credit paid for something that is being charged at this moment. The next day looks again.
        if !payments::may_settle(app, &mut tx, payer.id).await? {
            return Ok(());
        }
    }
    tx.commit().await?;
    Ok(())
}

/// The cards of one club that its provider does not know, and that wait for a person.
#[derive(Serialize, FromRow, ToSchema)]
pub struct GoneCards {
    pub club_id: Uuid,
    pub club: String,
    pub cards: i64,
    /// When the first of them was turned down, and the last.
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// What those payments were for, one sum for each currency.
    #[sqlx(skip)]
    pub sums: Vec<Sum>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GoneFind {
    pub club_id: Option<Uuid>,
}

/// List the clubs where the provider does not know some stored cards and Harbor cannot be sure that only those cards are gone, with
/// how many there are. `listPaymentFailures` with `gone_cards` names them.
#[utoipa::path(get, path = "/v1/billing/gone-cards", operation_id = "listGoneCards", tag = "Billing", params(GoneFind), responses((status = 200, body = Vec<GoneCards>)))]
pub async fn gone(State(app): State<App>, caller: Caller, Query(q): Query<GoneFind>) -> Result<Json<Vec<GoneCards>>> {
    let clubs = caller.clubs("billing.read")?;
    let mut tx = one_moment(&app.pool).await?;
    let from = format!(
        "FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id JOIN platform.club c ON c.id = p.club_id
         WHERE ($1::uuid[] IS NULL OR c.id = ANY($1)) AND ($2::uuid IS NULL OR c.id = $2) AND {GONE}"
    );
    let mut all: Vec<GoneCards> = sqlx::query_as(fixed(format!(
        "SELECT c.id AS club_id, c.name AS club, count(*) AS cards, min(f.created_at) AS since, max(f.created_at) AS until {from} GROUP BY c.id ORDER BY cards DESC, c.name, c.id"
    )))
    .bind(&clubs)
    .bind(q.club_id)
    .fetch_all(&mut *tx)
    .await?;
    let sums: Vec<(Uuid, String, i64)> =
        sqlx::query_as(fixed(format!("SELECT c.id, p.currency::text, sum(p.amount_minor)::bigint {from} GROUP BY 1, 2 ORDER BY 1, 2")))
            .bind(&clubs)
            .bind(q.club_id)
            .fetch_all(&mut *tx)
            .await?;
    for (club, currency, amount_minor) in sums {
        if let Some(c) = all.iter_mut().find(|c| c.club_id == club) {
            c.sums.push(Sum { currency, amount_minor });
        }
    }
    Ok(Json(all))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskForCards {
    pub reason: String,
    /// The `until` that `listGoneCards` gave, so that nobody is asked who was not on the list.
    pub until: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct AskedForCards {
    /// How many payers were asked in this step.
    pub asked: i64,
    /// How many are left. Ask again, with a new key, until none is or nobody was asked.
    pub left: i64,
}

/// Ask all payers of a club for another card whose stored one the provider does not know. Their bills are debts from today, and those
/// cards are never charged again. It takes up to 100 payers at a time. Only a person who signed in just now can do it.
#[utoipa::path(post, path = "/v1/clubs/{id}/billing/gone-cards", operation_id = "askForCards", tag = "Billing", params(("id" = Uuid, Path)), request_body = AskForCards,
    responses((status = 200, body = AskedForCards), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn ask_all(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AskForCards>) -> Result<Answer> {
    caller.need_at("billing.refund", id)?;
    caller.proved_person()?;
    let Json(body) = body?;
    let said = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/billing/gone-cards"));
    let tx = &mut change.tx;
    // Until a debt is open, all that was found stays held, so everybody is held first and in the usual order.
    let sql = format!(
        "SELECT p.id, p.account_id, p.method_id FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id
         WHERE p.club_id = $1 AND f.created_at <= $2 AND {GONE} ORDER BY p.id LIMIT $3"
    );
    let found: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(fixed(sql)).bind(id).bind(body.until).bind(ASKED_AT_ONCE).fetch_all(&mut **tx).await?;
    if found.is_empty() {
        return Err(Error::conflict("Somebody has decided about these cards already."));
    }
    let (accounts, methods): (Vec<Uuid>, Vec<Uuid>) = (found.iter().map(|f| f.1).collect(), found.iter().filter_map(|f| f.2).collect());
    sqlx::query(
        "SELECT 1 FROM billing.account WHERE id = ANY($1) OR id IN (SELECT o.account_id FROM unnest($2::uuid[]) m (id) CROSS JOIN LATERAL unnest(billing.same_card(m.id)) s (id) JOIN billing.payment_method o ON o.id = s.id)
         ORDER BY id FOR UPDATE",
    )
    .bind(&accounts)
    .bind(&methods)
    .execute(&mut **tx)
    .await?;
    // Some may have been decided on while this waited.
    let ids: Vec<Uuid> = found.iter().map(|f| f.0).collect();
    let still: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT p.id FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.id = ANY($1) AND {GONE} ORDER BY p.id"
    )))
    .bind(&ids)
    .fetch_all(&mut **tx)
    .await?;
    let club = settings::club(tx, id).await?;
    let (actor, part_of) = (caller.actor(), Uuid::now_v7());
    let mut asked = 0;
    for payment in &still {
        // Trouble with one payer changes nothing for the others.
        let mut alone = tx.begin().await?;
        let about = json!({ "action": "ask_for_card", "reason": said, "club_id": id, "part_of": part_of, "count": still.len() });
        match ask_one(&mut alone, &club, *payment, &actor, said, about).await {
            Ok(()) => {
                alone.commit().await?;
                asked += 1;
            }
            Err(e) => {
                tracing::error!(%payment, error = %e, "a payer could not be asked for another card");
                alone.rollback().await?;
            }
        }
    }
    let left: i64 = sqlx::query_scalar(fixed(format!(
        "SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1 AND f.created_at <= $2 AND {GONE}"
    )))
    .bind(id)
    .bind(body.until)
    .fetch_one(&mut **tx)
    .await?;
    let answer = Answer::new(StatusCode::OK, 1, &AskedForCards { asked, left })?;
    change.finish(&app, answer).await
}

async fn ask_one(tx: &mut PgConnection, club: &Club, payment: Uuid, actor: &Value, why: &str, mut about: Value) -> Result<()> {
    let (payer, pay) = payments::held(tx, payment).await?;
    ask_for_card(tx, club, &payer, &pay, actor, why).await?;
    (about["amount_minor"], about["currency"]) = (pay.amount_minor.into(), pay.currency.as_str().into());
    audit(tx, actor, "payment_failure.decided", ("payment", payment), payer.person_id, None, Some(about)).await?;
    event(tx, actor, "payment_failure.decided", ("payment", payment), pay.version + 1, json!({ "account_id": payer.id, "action": "ask_for_card" })).await?;
    Ok(())
}

/// Whether the club's account worked all along when the provider did not know the card of this payment. The payer must be held.
async fn only_this_card(tx: &mut PgConnection, pay: &Pay) -> Result<bool> {
    let Some(account) = pay.provider_account_id else { return Ok(false) };
    let same = payments::same_place(tx, account).await?;
    // A card that was stored after it may be the first in another account, so it says nothing about the older ones.
    let since: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT f.created_at FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id JOIN billing.provider_account o ON o.id = p.provider_account_id
         WHERE p.id = $1 AND f.lifted_at IS NULL AND f.next = 'person' AND f.kind = 'refused' AND f.code = $3 AND o.state = 'on' AND o.updated_at <= f.created_at
           AND NOT EXISTS (SELECT 1 FROM billing.provider_refusal x WHERE x.provider_account_id = o.id AND (x.ended_at IS NULL OR x.ended_at > f.created_at))
           AND NOT EXISTS (SELECT 1 FROM billing.run_item own JOIN billing.run_item i ON i.run_id = own.run_id JOIN billing.untried u ON u.run_item_id = i.id AND u.why = 'alike' WHERE own.id = p.run_item_id)
           AND EXISTS (SELECT 1 FROM billing.payment n JOIN billing.payment_method m ON m.id = n.method_id
             WHERE n.club_id IN (SELECT club_id FROM billing.provider_account WHERE id = ANY($2)) AND n.provider_account_id = ANY($2)
               AND n.state = 'paid' AND n.created_at > f.created_at AND m.created_at < f.created_at)
           AND NOT EXISTS (SELECT 1 FROM billing.payment n WHERE n.method_id = ANY (billing.same_card(p.method_id)) AND n.state = 'paid' AND n.created_at > f.created_at)",
    )
    .bind(pay.id)
    .bind(&same)
    .bind(CARD_UNKNOWN)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(since) = since else { return Ok(false) };
    // Another card that was not known either and is taken again means that the account itself was wrong for a time.
    let mended: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment_failure g JOIN billing.payment q ON q.id = g.payment_id
           WHERE g.kind = 'refused' AND g.code = $3 AND q.provider_account_id = ANY($1)
             AND EXISTS (SELECT 1 FROM billing.payment n WHERE n.method_id = q.method_id AND n.state = 'paid' AND n.created_at > greatest(q.created_at, $2))
             AND NOT EXISTS (SELECT 1 FROM billing.payment n WHERE n.method_id = q.method_id AND n.state = 'paid' AND n.created_at > q.created_at AND n.created_at <= $2))",
    )
    .bind(&same)
    .bind(since)
    .bind(CARD_UNKNOWN)
    .fetch_one(tx)
    .await?;
    Ok(!mended)
}

/// A person says that it may go on.
async fn over_by(tx: &mut PgConnection, payment: Uuid, actor: &Value, why: &str) -> Result<()> {
    sqlx::query("UPDATE billing.payment_failure SET lifted_at = now(), lifted_by = $2, lifted_why = $3, updated_at = now() WHERE payment_id = $1")
        .bind(payment)
        .bind(actor)
        .bind(why)
        .execute(tx)
        .await?;
    Ok(())
}

/// Takes a payment off the ones to look at.
async fn looked_at(tx: &mut PgConnection, payment: Uuid) -> Result<()> {
    sqlx::query("UPDATE billing.payment SET look = NULL, version = version + 1 WHERE id = $1").bind(payment).execute(tx).await?;
    Ok(())
}

fn not_said() -> Error {
    Error::conflict("The provider has not said that it could not collect this payment.")
}

/// What the provider could not collect and nobody has decided on: its name, how much, and whether it can still come.
async fn capture(db: &mut PgConnection, payment: Uuid) -> Result<Option<(String, i64, bool)>> {
    Ok(sqlx::query_as(
        "SELECT provider_ref, amount_minor, created_at > now() - interval '10 days' AND reason IS DISTINCT FROM $2 FROM billing.dispute WHERE payment_id = $1 AND state = 'open' AND provider_ref LIKE 'capture:%'",
    )
    .bind(payment)
    .bind(super::provider::MISSING)
    .fetch_optional(db)
    .await?)
}

async fn still_open(db: &mut PgConnection, payment: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = $1 AND state = 'open')").bind(payment).fetch_one(db).await?)
}
