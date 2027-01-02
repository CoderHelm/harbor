//! Taking money and giving it back.
//!
//! A charge is saved before the provider is asked, and its own id is the key the provider
//! goes by, so asking twice takes the money once. What the provider answers is recorded in
//! one transaction with the ledger. An answer that never came is settled by asking what
//! became of the charge. The same facts may arrive as an answer and as a notice, in any
//! order and any number of times: each is only ever recorded once.

use std::collections::BTreeSet;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, SubsecRound, Utc};
use futures_util::future::BoxFuture;
use harbor_core::paying::{Cause, Next, cause};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::desk::Sight;
use super::failures::{COLLECTS_UNTIL, MISSING_SINCE};
use super::invoices::{self, Payer, hold, limit, put, reason, settle};
use super::ledger::{self, PAYER, Post, post};
use super::provider::{
    self, About, Answer as Said, Ask, CAPTURE_FAILED, Charge, Gate, MISSING, May, Moves, NOT_COLLECTED, Notice, Outcome, PageNow, Payout, Refund as RefundAsk,
    RefundOutcome, Seen, What, Whom,
};
use super::refusals::{self, REFUSED};
use super::settings::{self, Club};
use super::{accounts, debts, failures, harbor, matching, pay_links, provider_said, stops, terminals};
use crate::app::{App, Job, Work};
use crate::asking;
use crate::auth::Caller;
use crate::change::{Answer, audit, event};
use crate::db::{at_most, fixed, lock_key};
use crate::error::{Error, Problem, Result, Sent};
use crate::moving_payments::{history, proving};

#[derive(FromRow, Clone)]
pub struct Pay {
    pub id: Uuid,
    pub club_id: Uuid,
    pub account_id: Uuid,
    pub invoice_id: Option<Uuid>,
    pub run_item_id: Option<Uuid>,
    pub method_id: Option<Uuid>,
    pub provider_account_id: Option<Uuid>,
    pub how: String,
    pub amount_minor: i64,
    pub taken_minor: Option<i64>,
    pub currency: String,
    pub state: String,
    pub cause: String,
    pub terminal_id: Option<Uuid>,
    pub provider_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
    /// The provider's number for it, from somebody who found it there.
    pub found_ref: Option<String>,
}

impl Pay {
    /// Whether the provider took something else than it was asked for, such as another currency.
    pub fn took_other(&self) -> bool {
        self.state == "unknown" && self.provider_ref.is_some()
    }
}

const PAY: &str = "SELECT id, club_id, account_id, invoice_id, run_item_id, method_id, provider_account_id, how, amount_minor, taken_minor, currency::text AS currency, state, cause, terminal_id,
   provider_ref, created_at, version, found_ref FROM billing.payment";

#[derive(FromRow, Clone)]
pub struct ProviderAccount {
    pub id: Uuid,
    pub club_id: Uuid,
    pub provider: String,
    pub key_name: String,
    pub settings: Value,
}

const PROVIDER: &str = "SELECT id, club_id, provider, key_name, settings FROM billing.provider_account";

/// Saves a question. It is asked after the transaction is saved, with `send`.
pub async fn question(tx: &mut PgConnection, account: &ProviderAccount, kind: &str, subject: Uuid, what: What) -> Result<Ask> {
    let ask = Ask {
        id: Uuid::now_v7(),
        provider_account: account.id,
        provider: account.provider.clone(),
        key_name: account.key_name.clone(),
        settings: account.settings.clone(),
        what,
    };
    sqlx::query("INSERT INTO billing.provider_ask (id, provider_account_id, what, subject_id, body) VALUES ($1, $2, $3, $4, $5)")
        .bind(ask.id)
        .bind(account.id)
        .bind(kind)
        .bind(subject)
        .bind(serde_json::to_value(&ask)?)
        .execute(tx)
        .await?;
    Ok(ask)
}

/// Why a charge that was saved was not sent after all.
/// Something else was paid or taken off meanwhile.
const SETTLED: &str = "Less is owed by now, so this payment was not sent.";
pub const ON_ITS_WAY: &str = "Another payment is still on its way.";
pub const NOT_SAVED: &str = "This payment could not be saved, so nothing was taken.";
pub const TRIED_TODAY: &str = "This card or account was tried already today.";
/// Another system took a payment since Harbor charges this payer, and nobody has said what it was for.
pub const PAID_THERE: &str = "The old system took a payment too. Say what it was for before Harbor charges.";
/// It was stopped while its question waited, and none was ever asked.
pub(super) const STOPPED: &str = "This payment was stopped before the provider was asked for it. Nothing was taken.";
const REMOVED: &str = "The card or account was removed, so this payment was not sent.";
const HELD: &str = "The bank questioned an earlier payment, so this one was not sent.";
pub const NOT_OURS: &str = "Harbor does not charge this payer yet.";
pub const PART_NOT_OURS: &str = "Harbor may not charge somebody else who pays a part of this yet. The check names them.";

/// Whether Harbor may take money from a payer at this moment.
pub async fn may_charge(db: &mut PgConnection, account: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT platform.may_charge(club_id, person_id) AND NOT platform.credit_waits(club_id, person_id, company_id) FROM billing.account WHERE id = $1",
    )
    .bind(account)
    .fetch_one(db)
    .await?)
}

/// Whether a person has confirmed that Harbor bills a payer, also while a charge has to wait for something.
pub async fn began(db: &mut PgConnection, account: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT platform.harbor_began(club_id, person_id) FROM billing.account WHERE id = $1").bind(account).fetch_one(db).await?)
}

/// Whether another system charged a payer beside Harbor and nobody has looked at that yet.
pub async fn paid_there(db: &mut PgConnection, account: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.paid_there($1)").bind(account).fetch_one(db).await?)
}

/// Why a charge that was saved must not leave any more. Much can have happened since then.
async fn no_longer(db: &mut PgConnection, id: Uuid, first: bool) -> Result<Option<String>> {
    let (account, amount): (Uuid, i64) =
        sqlx::query_as("SELECT account_id, amount_minor FROM billing.payment WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    if !may_charge(db, account).await? {
        return Ok(Some(NOT_OURS.into()));
    }
    let (removed, held): (bool, bool) = sqlx::query_as(
        "SELECT m.ended_at IS NOT NULL, m.finished IS NOT NULL OR billing.overtaken(p.account_id, p.method_id, p.cause, p.actor, p.created_at)
         FROM billing.payment p LEFT JOIN billing.payment_method m ON m.id = p.method_id WHERE p.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    if removed {
        return Ok(Some(REMOVED.into()));
    }
    if held {
        return Ok(Some(HELD.into()));
    }
    if still_owed(db, id, account, amount).await? {
        return Ok(None);
    }
    if !first {
        sqlx::query("UPDATE billing.payment SET look = $2, version = version + 1 WHERE id = $1 AND state IN ('sent', 'unknown', 'pending') AND look IS DISTINCT FROM $2 AND found_ref IS NULL")
            .bind(id)
            .bind(LESS_OWED)
            .execute(db)
            .await?;
    }
    Ok(Some(SETTLED.into()))
}

/// Whether a payment that was asked for is still owed.
async fn still_owed(db: &mut PgConnection, id: Uuid, account: Uuid, amount: i64) -> Result<bool> {
    let held = ledger::held_back(db, account).await?;
    // What staff asked for may be more than is owed, so there it counts whether something came in since, or credit paid an
    // older bill. Credit that pays a new bill at once changes nothing.
    Ok(sqlx::query_scalar(
        "SELECT (p.invoice_id IS NULL OR (SELECT open_minor FROM billing.invoice_standing WHERE id = p.invoice_id) >= p.amount_minor)
           AND (coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = p.account_id AND ledger_code IN ('receivable', 'credit')), 0) + $2 >= $3
           OR (p.cause = 'staff' AND NOT EXISTS (SELECT 1 FROM billing.ledger_line l WHERE l.account_id = p.account_id AND l.ledger_code IN ('receivable', 'credit') AND l.amount_minor < 0
             AND l.created_at > p.created_at AND (l.kind IN ('payment', 'gift_card', 'credit_note', 'write_off', 'there_after_all')
               OR l.kind = 'credit_used' AND (SELECT sum(e.amount_minor) FROM billing.ledger_entry e WHERE e.account_id = l.account_id AND e.ledger_code = 'receivable' AND e.created_at = l.created_at) < 0))))
         FROM billing.payment p WHERE p.id = $1",
    )
    .bind(id)
    .bind(held)
    .bind(amount)
    .fetch_one(db)
    .await?)
}

/// Why a refund must not leave any more, neither for the first time nor again.
async fn not_given_back(db: &mut PgConnection, refund: Uuid) -> Result<Option<String>> {
    let back: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.refund r JOIN billing.dispute d ON d.payment_id = r.payment_id AND d.state <> 'won' WHERE r.id = $1)",
    )
    .bind(refund)
    .fetch_one(db)
    .await?;
    Ok(back.then(|| "The payment was taken back before this refund was sent.".into()))
}

/// Asks. Here the answer is recorded before this returns. On AWS the question goes to the
/// function that can reach the provider, and the answer comes back as a job.
///
/// Every charge leaves through here, also one that is sent again, and who may be charged can
/// have changed since it was saved.
pub async fn send(app: &App, mut ask: Ask) -> Result<()> {
    crate::change::something_left();
    let first = ask.what.moves_money();
    let stopped = match ask.what.moves() {
        Moves::Charge(c) => no_longer(&mut *app.pool.acquire().await?, c.reference, first).await?,
        Moves::Refund(r) => not_given_back(&mut *app.pool.acquire().await?, r.reference).await?,
        Moves::Nothing => None,
    };
    match stopped {
        // Asked here for the first time, or after the provider said that it never had it. While an earlier question can
        // still arrive there, it stays open and the regular work looks for it.
        Some(why) if first => {
            let said = if none_arrives(app, &ask).await? { Said::refused(why) } else { Said::Unknown { why } };
            record(app.clone(), Heard { ask, said }).await?;
            return Ok(());
        }
        // One that left before may have gone through, so it is looked for and stays open.
        Some(_) => {
            if let (Moves::Charge(Charge { reference, .. }) | Moves::Refund(RefundAsk { reference, .. }), true) = (ask.what.moves(), leaves(app)) {
                provider::stop(&app.files, *reference).await?;
            }
            ask.what = ask.what.only_find();
        }
        None => {}
    }
    match app.work {
        // Nothing leaves a copy of the demo, so its pretend provider answers right here.
        Work::Queue if leaves(app) => app.files.put(&provider::file_of(&ask), serde_json::to_vec(&ask)?).await?,
        Work::Caller => {
            Box::pin(ask_now(app.clone(), ask)).await?;
        }
        // On its own, so that a browser that goes away cannot stop it halfway.
        Work::Here | Work::Queue => ask_beside(app, ask).await?,
    }
    Ok(())
}

/// Stops every question for this money, and says whether none can reach the provider any more. One without a clear answer
/// may still be on its way there, except to the pretend provider, which does at once what it is asked.
async fn none_arrives(app: &App, ask: &Ask) -> Result<bool> {
    match ask.what.of() {
        Some(of) if leaves(app) => {
            let asked = stop_and_read(app, of).await?;
            Ok(!asked.ever || (ask.provider == provider::PRETEND && !asked.now && asked.answers.is_empty()))
        }
        _ => Ok(true),
    }
}

/// Whether what a question asks for became wrong since it was put the first time. Then nothing asks for it again.
pub(super) async fn became_wrong(app: &App, what: &What) -> anyhow::Result<bool> {
    let read = |e: Error| anyhow::anyhow!("what is owed could not be read again: {e:?}");
    let mut db = app.pool.acquire().await?;
    let (of, wrong) = match what.moves() {
        Moves::Charge(c) => (c.reference, no_longer(&mut db, c.reference, false).await.map_err(read)?),
        Moves::Refund(r) => (r.reference, not_given_back(&mut db, r.reference).await.map_err(read)?),
        Moves::Nothing => return Ok(false),
    };
    if wrong.is_some() && leaves(app) {
        provider::stop(&app.files, of).await?;
    }
    Ok(wrong.is_some())
}

/// Asks to the end, however long a provider takes. A request that cannot wait for that goes on, and finds the payment as
/// it does where a function asks: on its way, and holding the payer. The answer is recorded when it comes.
async fn ask_beside(app: &App, ask: Ask) -> Result<()> {
    let (question, open) = (ask.id, app.asking.begin()?);
    let (app, beside) = (app.clone(), app.clone());
    let mut asked = tokio::spawn(async move {
        let went = Box::pin(asking::asks(ask_now(app, ask))).await;
        drop(open);
        went
    });
    // A function stands still once it has answered, so there the question is waited for.
    let went = if beside.work == Work::Queue { Some((&mut asked).await) } else { asking::wait_for(&mut asked).await };
    if let Some(went) = went {
        went.map_err(|e| Error::Broken(e.into()))??;
        return Ok(());
    }
    tokio::spawn(async move {
        match asked.await {
            Ok(Ok(_)) => beside.publish().await,
            Ok(Err(e)) => tracing::error!(%question, error = %e, "what a provider said late could not be written down yet"),
            Err(e) => tracing::error!(%question, error = %e, "a question to a provider ended with a fault"),
        }
    });
    Ok(())
}

/// Asks about money that is written down as asked for. Whatever goes wrong from here on, the money may have moved. So
/// it is no error for whoever asked, who hears how the payment stands, and the regular work finds out the rest.
pub(super) async fn send_saved(app: &App, ask: Ask) {
    let question = ask.id;
    if let Err(e) = send(app, ask).await {
        tracing::error!(%question, error = %e, "what became of a payment could not be written down yet");
    }
}

/// Whether a question may go to the function that calls providers.
fn leaves(app: &App) -> bool {
    app.place.is_none() && app.team.is_none()
}

const NOT_STOPPED: &str = "Harbor could not make sure that nothing is charged any more, so nothing was changed. Try again in a moment.";

/// Stops every question about a payment or refund, before whoever holds the payer commits what makes it wrong. Says
/// whether one is being asked at this moment. When that cannot be known, nothing may be changed.
pub(super) async fn stop(app: &App, of: Uuid) -> Result<bool> {
    if !leaves(app) {
        return Ok(false);
    }
    let said = stop_and_read(app, of).await?;
    Ok(said.open || !said.answers.is_empty())
}

async fn stop_and_read(app: &App, of: Uuid) -> Result<provider::Asked> {
    provider::stop(&app.files, of).await.map_err(|e| {
        tracing::error!(%of, error = %e, "a payment could not be stopped");
        Error::because(503, "not_stopped", NOT_STOPPED)
    })
}

const ASKED_LATELY: &str =
    "Harbor asked the provider about this a few minutes ago, so the money can still be taken. Try again in five minutes, and look at the provider first.";
const ASKED_AGAIN: &str = "A question to the provider stopped halfway and will be asked again, within two hours at most. Until then this cannot be let go.";

/// The same for a person who lets go. A question that can still come back is not stopped, so that it brings its answer.
/// Gives back why it has to wait.
pub(super) async fn stop_unless_asked(app: &App, of: Uuid) -> Result<Option<&'static str>> {
    if leaves(app) {
        let said = marks(app, of).await?;
        if said.open {
            // Later than that only a question that is still there holds it.
            return Ok(Some(if said.lately { ASKED_LATELY } else { ASKED_AGAIN }));
        }
    }
    Ok(stop(app, of).await?.then_some(ASKED_LATELY))
}

/// Records the answers of a provider that wait, so that nobody decides about a payment without them. One that cannot be
/// recorded is said on the payment. Gives back whether none is left.
pub(super) async fn record_what_waits(app: &App, of: Uuid) -> Result<bool> {
    let mut all = true;
    if leaves(app) {
        all = record_these(app, marks(app, of).await?.answers).await;
    }
    if !all {
        sqlx::query(
            "UPDATE billing.payment SET look = concat_ws(' ', look, $2), version = version + 1
             WHERE (id = $1 OR id = (SELECT payment_id FROM billing.refund WHERE id = $1)) AND strpos(coalesce(look, ''), $2) = 0",
        )
        .bind(of)
        .bind(NOT_WRITTEN_DOWN)
        .execute(&app.pool)
        .await?;
    }
    Ok(all)
}

/// Boxed, since recording one leads back here, and the compiler gives up on futures that are nested too deep.
fn record_these(app: &App, answers: Vec<Uuid>) -> BoxFuture<'_, bool> {
    Box::pin(each_recorded(app, answers))
}

async fn each_recorded(app: &App, answers: Vec<Uuid>) -> bool {
    let mut all = true;
    for answer in answers {
        if let Err(e) = Box::pin(heard_file_until(app, answer, Until::request(), None)).await {
            tracing::error!(%answer, error = %e, "the answer of a provider could not be recorded");
            all = false;
        }
    }
    all
}

/// The same for a person who lets go, who must not miss one that no mark names.
pub(super) async fn record_all_that_waits(app: &App, pay: &Pay) -> Result<bool> {
    if !record_what_waits(app, pay.id).await? {
        return Ok(false);
    }
    let found = if leaves(app) { in_time(say_paid(app, &[(pay.id, pay.provider_ref.clone())])).await? } else { Vec::new() };
    Ok(record_these(app, found).await)
}

/// Why nobody may be charged again after somebody let go of a payment: news says that it was taken after all, or may say so.
pub const ANSWER_WAITS: &str = "The provider says that a payment somebody let go of was taken, and Harbor couldn't save that yet. Harbor tries again by itself. Until then it charges nothing.";
pub const NOTICES_WAIT: &str = "Harbor can't read some notices from the payment provider yet, and one of them could say that this was paid already. Most often a key is wrong. See the lines in Billing, fix the key, and try again when Harbor has read the notices.";

/// How long somebody waits for a look through all that waits. Later than that nobody knows, and nothing may be changed.
const LOOKS_AT_MOST: Duration = Duration::from_secs(10);

async fn in_time<T>(look: impl Future<Output = anyhow::Result<T>>) -> Result<T> {
    let broken = match tokio::time::timeout(LOOKS_AT_MOST, look).await {
        Ok(Ok(found)) => return Ok(found),
        Ok(Err(e)) => e.to_string(),
        Err(_) => "there was too much to read".into(),
    };
    tracing::error!(error = broken, "what waits from a provider could not be read");
    Err(Error::because(503, "not_stopped", NOT_STOPPED))
}

/// Reads many files at once and keeps those that `is` likes, whatever became of the others meanwhile.
async fn those<T>(app: &App, files: Vec<String>, is: impl Fn(&str, Vec<u8>) -> Option<T>) -> anyhow::Result<Vec<T>> {
    use futures_util::{StreamExt, TryStreamExt};
    let read = futures_util::stream::iter(files).map(|file| async move { anyhow::Ok((app.files.get(&file).await?, file)) }).buffer_unordered(32);
    let found: Vec<Option<T>> = read.map_ok(|(bytes, file)| bytes.and_then(|b| is(&file, b))).try_collect().await?;
    Ok(found.into_iter().flatten().collect())
}

/// The answers that are not recorded yet and say that one of these payments was taken or is on its way, whatever the marks say.
async fn say_paid(app: &App, of: &[(Uuid, Option<String>)]) -> anyhow::Result<Vec<Uuid>> {
    let one = |id: Option<Uuid>, its: &str| of.iter().any(|(payment, known)| id == Some(*payment) || known.as_deref() == Some(its));
    let taken = |o: &Outcome| matches!(o, Outcome::Paid { .. } | Outcome::Pending { .. });
    those(app, app.files.list("payments/answers").await?, |file, bytes| {
        let says = match serde_json::from_slice::<Heard>(&bytes) {
            Ok(Heard { ask, said: Said::Charge(o) }) => taken(&o) && one(ask.what.of(), ""),
            Ok(Heard { said: Said::Notices(all), .. }) => {
                all.iter().any(|n| matches!(&n.about, About::Charge { reference, provider_ref, outcome } if taken(outcome) && one(*reference, provider_ref)))
            }
            Ok(_) => false,
            // Nobody knows what it says, so its payment has to wait for whoever can read it.
            Err(_) => of.iter().any(|(payment, _)| String::from_utf8_lossy(&bytes).contains(&payment.to_string())),
        };
        provider::answer_of(file).filter(|_| says)
    })
    .await
}

/// A payment that somebody let go of or wants to.
#[derive(FromRow)]
pub(super) struct Gone {
    id: Uuid,
    provider: Option<String>,
    provider_ref: Option<String>,
    provider_account_id: Option<Uuid>,
    amount_minor: i64,
    currency: String,
    club_id: Uuid,
    created_at: DateTime<Utc>,
}

const GONE: &str =
    "SELECT p.id, p.provider, p.provider_ref, p.provider_account_id, p.amount_minor, p.currency::text, p.club_id, p.created_at FROM billing.payment p";

impl Gone {
    fn at(&self) -> &str {
        provider::name(self.provider.as_deref().unwrap_or("the provider"))
    }
}

/// Why nobody knows whether a payment was taken, although no question about it is out.
pub(super) enum Doubt {
    /// Something says so, and nobody goes past that.
    Taken(&'static str),
    /// So many notices came in that nobody can read and that name no payment. Anybody can send such a one, so a person who has
    /// looked at the provider goes past it. Harbor by itself waits. These are the payments it could be.
    Unread { of: Vec<Gone>, notices: usize },
}

/// How long notices are read for that do not say in their name what they are about. Anybody can send thousands of them, and what
/// is not read by then counts as one that may be about the payment.
const READS_FOR: Duration = Duration::from_secs(4);

/// What the notices of these accounts that nobody could read yet say about these payments: whether one is named, how many could be
/// about one of them, and which. One that names none counts only when it came after the payment was asked for, and after `since`.
/// All of these times are the database's.
async fn unread_about(app: &App, accounts: &[Uuid], of: &[Gone], since: Option<DateTime<Utc>>) -> anyhow::Result<(bool, usize, Vec<Uuid>)> {
    let from = |file: &str, at: DateTime<Utc>| super::waiting_work::made(file).is_none_or(|made| made.timestamp_millis() >= at.timestamp_millis());
    let late = |file: &str| since.is_none_or(|since| from(file, since));
    let after = |file: &str, p: &Gone| late(file) && from(file, p.created_at);
    let (mut files, mut full) = (Vec::new(), 0);
    for account in accounts {
        let unread = app.files.list(&format!("{}/{account}", provider::UNREAD)).await?;
        // With no more room the next ones are not kept, so what is there does not say what came.
        full += if unread.len() >= provider::KEEPS { unread.len() } else { 0 };
        files.extend(unread);
    }
    let waits = app.files.list("payments/asks").await?;
    files.extend(waits.into_iter().filter(|f| accounts.iter().any(|a| f.starts_with(&format!("{}{a}-", provider::NOTICE)))));
    let mut to_read = Vec::new();
    for file in files {
        let said: Vec<Option<May>> = of.iter().map(|p| provider::says_of_by_name(&file, p.id)).collect();
        if said.contains(&Some(May::Names)) {
            return Ok((true, 0, Vec::new()));
        }
        if said.contains(&None) {
            to_read.push(file);
        }
    }
    let unread: Vec<String> = to_read.iter().filter(|f| of.iter().any(|p| after(f, p))).cloned().collect();
    // What was found stays when the time is up.
    let named = AtomicBool::new(false);
    let read = those(app, to_read, |file, bytes| {
        let ask: Ask = serde_json::from_slice(&bytes).ok()?;
        let said = |p: &Gone| ask.says_of(p.id, p.provider_ref.as_deref());
        if of.iter().any(|p| said(p) == May::Names) {
            named.store(true, Ordering::Relaxed);
        }
        of.iter().any(|p| said(p) == May::Be && after(file, p)).then(|| file.to_owned())
    });
    let may_be = match tokio::time::timeout(READS_FOR, read).await {
        Ok(found) => found?,
        Err(_) => unread,
    };
    let which = of.iter().filter(|p| full > 0 || may_be.iter().any(|f| after(f, p))).map(|p| p.id).collect();
    Ok((named.load(Ordering::Relaxed), may_be.len().max(full), which))
}

async fn doubt(app: &App, tx: &mut PgConnection, mut of: Vec<Gone>, since: Option<DateTime<Utc>>) -> Result<Option<Doubt>> {
    if of.is_empty() || !leaves(app) {
        return Ok(None);
    }
    let mut accounts = Vec::new();
    for account in of.iter().filter_map(|p| p.provider_account_id).collect::<BTreeSet<_>>() {
        accounts.extend(same_place(tx, account).await?);
    }
    accounts.sort();
    accounts.dedup();
    let paid: Vec<(Uuid, Option<String>)> = of.iter().map(|p| (p.id, p.provider_ref.clone())).collect();
    let (said, (named, notices, which)) =
        in_time(async { Ok((!say_paid(app, &paid).await?.is_empty(), unread_about(app, &accounts, &of, since).await?)) }).await?;
    if said || named {
        return Ok(Some(Doubt::Taken(if said { ANSWER_WAITS } else { NOTICES_WAIT })));
    }
    of.retain(|p| which.contains(&p.id));
    Ok((notices > 0 && !of.is_empty()).then_some(Doubt::Unread { of, notices }))
}

/// Why nobody can let go of a payment yet.
pub(super) async fn unclear(app: &App, tx: &mut PgConnection, payment: Uuid) -> Result<Option<Doubt>> {
    let sql = format!("{GONE} WHERE p.id = $1");
    let one: Vec<Gone> = sqlx::query_as(fixed(sql)).bind(payment).fetch_all(&mut *tx).await?;
    doubt(app, tx, one, None).await
}

/// The same for a payer who is about to be charged, after somebody let go of a payment of theirs. Notices are kept for 30 days.
/// Of those that name no payment, the ones before `since` were looked into by whoever made the link to pay.
pub(super) async fn let_go_unclear(app: &App, tx: &mut PgConnection, payer: Uuid, since: Option<DateTime<Utc>>) -> Result<Option<Doubt>> {
    let sql = format!(
        "{GONE} JOIN billing.payment_failure f ON f.payment_id = p.id
         WHERE f.account_id = $1 AND f.code = $2 AND p.state = 'missed' AND f.created_at > now() - interval '60 days' ORDER BY p.created_at DESC"
    );
    let gone: Vec<Gone> = sqlx::query_as(fixed(sql)).bind(payer).bind(failures::LET_GO).fetch_all(&mut *tx).await?;
    doubt(app, tx, gone, since).await
}

/// Lets a person go past notices that nobody can read, once they have looked at the provider. Their name, the number of notices and
/// every payment it could be stand in Activity.
pub(super) async fn past_unread(tx: &mut PgConnection, caller: &Caller, person: Option<Uuid>, doubt: Option<Doubt>, despite: bool) -> Result<()> {
    let (of, notices) = match doubt {
        None => return Ok(()),
        Some(Doubt::Taken(why)) => return Err(Error::because(409, "notices_wait", why)),
        Some(Doubt::Unread { of, notices }) => (of, notices),
    };
    // A key cannot go past it, so it is not asked to.
    caller.person()?;
    if !despite {
        let (came, could) = if notices == 1 { ("1 notice".into(), "It") } else { (format!("{notices} notices"), "One of them") };
        let from = of.iter().map(Gone::at).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" and ");
        let money = |p: &Gone| crate::messages::facts::money(p.amount_minor, &p.currency);
        let what = match &of[..] {
            [p] => format!("this payment. Look it up at {from} first. It was for {}, and its reference is {}.", money(p), p.id),
            _ => {
                let each: Vec<String> = of.iter().map(|p| format!("{} at {}, {}", money(p), p.at(), p.id)).collect();
                format!("one of these {} payments. Look up each of them first: {}.", of.len(), each.join("; "))
            }
        };
        return Err(Error::invalid("despite_unread", format!("{came} from {from} came in that Harbor can't read. {could} could be about {what}")));
    }
    caller.proved_person()?;
    for p in of {
        let about = json!({ "notices": notices, "club_id": p.club_id, "amount_minor": p.amount_minor, "currency": p.currency });
        audit(tx, &caller.actor(), "payment.unread_passed", ("payment", p.id), person, None, Some(about)).await?;
    }
    Ok(())
}

/// Who asks for money.
#[derive(Clone, Copy)]
pub enum Who<'a> {
    /// Harbor by itself, which waits.
    Harbor,
    /// Somebody who can look at the provider.
    Staff { caller: &'a Caller, despite: bool },
    /// Somebody at the front desk, who cannot.
    Desk,
    /// The payer, by themselves or with a link that was made at `since`.
    Payer { since: Option<DateTime<Utc>> },
}

/// What a payer reads. Why is the club's to know.
pub const CLUB_CHECKS: &str = "The club is checking an earlier payment. Please see the front desk before you pay again.";

/// A payment that is about to be asked for.
pub(super) struct NewAsk<'a> {
    pub id: Uuid,
    pub invoice: Option<Uuid>,
    pub run_item: Option<Uuid>,
    pub method: Option<Uuid>,
    pub terminal: Option<Uuid>,
    pub account: Uuid,
    pub how: &'a str,
    pub amount: i64,
    pub cause: &'a str,
    pub provider: &'a str,
    pub actor: &'a Value,
}

pub(super) enum Saved {
    /// When it was asked for.
    At(DateTime<Utc>),
    /// The database has a reason of its own.
    Not,
    /// An earlier one may have been taken.
    Waits(&'static str),
    /// Another system charges them since a moment ago, as the database says when it is asked to save.
    NotOurs(sqlx::Error),
}

/// Saves a payment that a provider is about to be asked for. Every way of asking for money goes through here, so that none of them
/// takes it again while an earlier payment that somebody let go of may have been taken. The payer must be held.
pub(super) async fn save_new_payment(app: &App, tx: &mut PgConnection, payer: &Payer, who: Who<'_>, new: &NewAsk<'_>) -> Result<Saved> {
    let since = if let Who::Payer { since } = who { since } else { None };
    let waits = let_go_unclear(app, tx, payer.id, since).await?;
    match (who, waits) {
        (Who::Staff { caller, despite }, waits) => past_unread(tx, caller, payer.person_id, waits, despite).await?,
        (_, None) => {}
        (Who::Harbor, Some(Doubt::Taken(why))) => return Ok(Saved::Waits(why)),
        (Who::Harbor, Some(Doubt::Unread { .. })) => return Ok(Saved::Waits(NOTICES_WAIT)),
        (Who::Desk, Some(_)) => return Err(Error::conflict(super::desk::HOLD)),
        (Who::Payer { .. }, Some(_)) => return Err(Error::conflict(CLUB_CHECKS)),
    }
    let at: sqlx::Result<Option<DateTime<Utc>>> = sqlx::query_scalar(
        "INSERT INTO billing.payment (id, club_id, account_id, invoice_id, run_item_id, method_id, terminal_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'sent', $12, $13, $14) ON CONFLICT DO NOTHING RETURNING created_at",
    )
    .bind(new.id)
    .bind(payer.club_id)
    .bind(payer.id)
    .bind(new.invoice)
    .bind(new.run_item)
    .bind(new.method)
    .bind(new.terminal)
    .bind(new.account)
    .bind(new.how)
    .bind(new.amount)
    .bind(&payer.currency)
    .bind(new.cause)
    .bind(new.provider)
    .bind(new.actor)
    .fetch_optional(&mut *tx)
    .await;
    match at {
        Ok(at) => Ok(at.map_or(Saved::Not, Saved::At)),
        Err(e) if e.as_database_error().and_then(|e| e.code()).as_deref() == Some("HB014") => Ok(Saved::NotOurs(e)),
        Err(e) => Err(e.into()),
    }
}

pub(super) const NOT_WRITTEN_DOWN: &str = "The provider has answered, and Harbor could not write the answer down. It tries again every hour. Until then nobody can let go of this, and nothing else is charged. Tell whoever looks after Harbor.";

async fn marks(app: &App, of: Uuid) -> Result<provider::Asked> {
    provider::asked_for(&app.files, of, Utc::now()).await.map_err(|e| {
        tracing::error!(%of, error = %e, "the marks of a payment could not be read");
        Error::because(503, "not_stopped", NOT_STOPPED)
    })
}

/// Stops the charges and refunds without an answer that are wrong because of what was done in this transaction, for one
/// payer or for everybody. A payer's card can be charged for them at other clubs too. Gives back whether one of them is being asked for at this moment.
///
/// It comes right before the commit, whoever brought the news: a person, a provider or a report. When it fails, nothing
/// may be saved, so that the news is read again.
pub(crate) async fn stop_what_is_wrong(app: &App, tx: &mut PgConnection, payer: Option<Uuid>) -> Result<bool> {
    stop_wrong(app, tx, payer, false).await
}

/// The same for what a person does and for the regular work, which can both wait. While a charge is being asked for,
/// nothing may be saved that makes less owed than it asks for.
pub(crate) async fn stop_or_refuse(app: &App, tx: &mut PgConnection, payer: Option<Uuid>) -> Result<()> {
    stop_wrong(app, tx, payer, true).await.map(|_| ())
}

/// The same for the regular work at one payer. No means that nothing of it may be saved, and that their turn comes again in an hour.
pub(super) async fn may_settle(app: &App, tx: &mut PgConnection, payer: Uuid) -> Result<bool> {
    match stop_or_refuse(app, tx, Some(payer)).await {
        Ok(()) => Ok(true),
        Err(Error::Told(p)) if p.kind == BEING_ASKED => Ok(false),
        Err(e) => Err(e),
    }
}

/// Lets the regular work go on without somebody whose payment is being asked for at this moment.
pub(super) fn unless_asked(went: Result<()>) -> Result<()> {
    match went {
        Err(Error::Told(p)) if p.kind == BEING_ASKED => Ok(()),
        went => went,
    }
}

/// The kind of refusal that is over as soon as the provider has answered.
pub(super) const BEING_ASKED: &str = "being_asked";

const CHARGED_NOW: &str =
    "The card or bank account is being charged for this right now. Nothing was written down. Look again in a minute, and before you take other money.";

/// Says it to somebody who takes no money.
fn nothing_was_changed(no: Error) -> Error {
    match no {
        Error::Told(p) if p.detail == CHARGED_NOW => Error::because(
            p.status,
            &p.kind,
            "The card or bank account is being charged for this bill right now, so nothing was changed. Try again in a minute.",
        ),
        no => no,
    }
}

fn being_asked(asked: &provider::Asked, at_reader: bool) -> Option<Error> {
    let why = if !asked.answers.is_empty() {
        "The provider has just answered about a payment for this, and Harbor is writing that down. Nothing was changed. Look again in a minute, and before you take other money. If it still says this in an hour, tell whoever looks after Harbor."
    } else if !asked.now {
        return None;
    } else if at_reader {
        "The card reader is waiting for this payment. Cancel it there first. Nothing was written down."
    } else {
        CHARGED_NOW
    };
    Some(Error::because(409, BEING_ASKED, why))
}

async fn stop_wrong(app: &App, tx: &mut PgConnection, payer: Option<Uuid>, refuses: bool) -> Result<bool> {
    if !leaves(app) {
        return Ok(false);
    }
    // Whatever changes what a payer owes writes to the ledger, and a line is as old as its transaction.
    let owed = "EXISTS (SELECT 1 FROM billing.ledger_entry l WHERE l.account_id = p.account_id AND l.ledger_code IN ('receivable', 'credit') AND l.created_at = now())";
    let method = "EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.id = p.method_id AND m.updated_at = now() AND (m.ended_at IS NOT NULL OR m.finished IS NOT NULL))
       OR EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.next = 'person' AND f.updated_at = now() AND (f.method_id = ANY (billing.same_card(p.method_id)) OR f.account_id = p.account_id))";
    let theirs = "EXISTS (SELECT 1 FROM platform.run_by o WHERE o.club_id = p.club_id AND o.area = 'payments' AND o.since = now())";
    let back = "EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.updated_at = now())";
    let sql = format!(
        "SELECT p.id, NULL::uuid, p.terminal_id IS NOT NULL, p.account_id, p.amount_minor, {owed} FROM billing.payment p WHERE p.state IN ('sent', 'unknown') AND p.cause <> 'link' AND p.created_at < now()
           AND ($1::uuid IS NULL OR p.account_id = $1 OR p.method_id IN (SELECT unnest(billing.same_card(id)) FROM billing.payment_method WHERE account_id = $1)) AND ({owed} OR {method} OR {theirs})
         UNION ALL SELECT p.id, r.id, false, p.account_id, r.amount_minor, false FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.state IN ('sent', 'unknown') AND r.created_at < now() AND ($1::uuid IS NULL OR p.account_id = $1) AND ({owed} OR {back})"
    );
    let open: Vec<(Uuid, Option<Uuid>, bool, Uuid, i64, bool)> = sqlx::query_as(fixed(sql)).bind(payer).fetch_all(&mut *tx).await?;
    let mut wrong = Vec::new();
    for (payment, refund, at_reader, account, amount, owes_other) in open {
        let why = match refund {
            Some(refund) => not_given_back(tx, refund).await?,
            None => no_longer(tx, payment, false).await?,
        };
        if why.is_none() {
            continue;
        }
        let waits = refuses && owes_other && !still_owed(tx, payment, account, amount).await?;
        // Before any mark is written, so that a refusal leaves the charge as it was.
        if let Some(no) = if waits { being_asked(&marks(app, payment).await?, at_reader) } else { None } {
            return Err(no);
        }
        wrong.push((payment, refund, at_reader, waits));
    }
    let mut asking = false;
    for (payment, refund, at_reader, waits) in wrong {
        let asked = stop_and_read(app, refund.unwrap_or(payment)).await?;
        // It began since. The mark stays, since somebody else may count on it.
        if let Some(no) = if waits { being_asked(&asked, at_reader) } else { None } {
            return Err(no);
        }
        if !waits && refund.is_none() && (asked.open || !asked.answers.is_empty()) {
            sqlx::query("UPDATE billing.payment SET look = $2, version = version + 1 WHERE id = $1 AND look IS NULL")
                .bind(payment)
                .bind(ASKED_TOO_LATE)
                .execute(&mut *tx)
                .await?;
            asking = true;
        }
    }
    Ok(asking)
}

const ASKED_TOO_LATE: &str = "Harbor was asking for this payment when it became known that it should not be taken. It may still go through. Harbor does not ask for it again, and only looks for how it ended.";

async fn ask_now(app: App, ask: Ask) -> Result<Taken> {
    stops::here().await;
    let files = app.files.clone();
    let gate = if leaves(&app) { Gate::new(&files, ask.id, tokio::time::Instant::now() + provider::ASKS_FOR) } else { Gate::open() }.looking_again(&app);
    let said = if let Some(why) = provider::refused(&app, &ask.provider) {
        Said::refused(why)
    } else {
        provider::answer(&files, &provider::local_keys(), &ask, &gate).await.unwrap_or_else(|e| {
            tracing::error!(error = %e, "a question about money was not sent");
            Said::Unknown { why: "It was not sent this time.".into() }
        })
    };
    stops::here().await;
    let h = Heard { ask, said };
    let taken = record(app.clone(), Heard { ask: h.ask.clone(), said: h.said.clone() }).await?;
    gate.recorded(&h.ask.what, &h.said).await;
    if let Err(e) = provider::over(&files, &h.ask, &h.said).await {
        tracing::warn!(error = %e, "a note about a finished payment could not be removed");
    }
    Ok(taken)
}

/// Boxed, since an answer can lead to another question.
fn record(app: App, h: Heard) -> Pin<Box<dyn Future<Output = Result<Taken>> + Send>> {
    Box::pin(async move {
        let until = match (&h.ask.what, app.work) {
            (What::Notice { .. }, _) => Until::notice(),
            (_, Work::Queue) => Until::request(),
            // Only this program has the answer.
            _ => Until::long(),
        };
        match heard_until(&app, &h, until).await {
            // Nothing was written, and another connection can. The provider is not asked again.
            Err(e) if e.old_plan() => heard_until(&app, &h, until).await,
            done => done,
        }
    })
}

/// A question with its answer, as it comes back from the function outside the network.
#[derive(Serialize, Deserialize)]
pub struct Heard {
    pub ask: Ask,
    pub said: Said,
}

/// False when time ran out before all of it was recorded, and another job goes on.
pub async fn heard_file(app: &App, answer: Uuid, deadline: Option<Instant>) -> Result<bool> {
    heard_file_until(app, answer, Until::long(), deadline).await
}

async fn heard_file_until(app: &App, answer: Uuid, until: Until, deadline: Option<Instant>) -> Result<bool> {
    let key = format!("payments/answers/{answer}.json");
    // No file means it was recorded already.
    let Some(bytes) = app.files.get(&key).await? else { return Ok(true) };
    let h: Heard = serde_json::from_slice(&bytes)?;
    if !book_payouts(app, &h, until, deadline).await? {
        // Named like the first one, so that billing still says it waits if this one is given up.
        let next = format!("{}{}-{answer}-{}.json", provider::HEARD, h.ask.provider_account, Uuid::now_v7());
        app.files.put(&next, serde_json::to_vec(&Job::Heard(answer))?).await?;
        return Ok(false);
    }
    heard_until(app, &h, until).await?;
    let about = provider::settled(&h.ask.what, &h.said);
    sqlx::query(
        "UPDATE billing.payment SET look = nullif(btrim(replace(look, $2, '')), ''), version = version + 1
         WHERE id IN (SELECT unnest($1::uuid[]) UNION ALL SELECT payment_id FROM billing.refund WHERE id = ANY($1)) AND strpos(look, $2) > 0",
    )
    .bind(&about)
    .bind(NOT_WRITTEN_DOWN)
    .execute(&app.pool)
    .await?;
    app.files.remove(&key).await?;
    Ok(true)
}

/// Books the payouts an answer holds, one after the other. False when time ran out before the last.
async fn book_payouts(app: &App, h: &Heard, until: Until, deadline: Option<Instant>) -> Result<bool> {
    let payouts: Vec<&Payout> = match (&h.ask.what, &h.said) {
        (What::Payouts { .. }, Said::Payouts(payouts)) => payouts.iter().collect(),
        (What::Notice { .. }, Said::Notices(notices)) => {
            notices.iter().filter_map(|n| if let About::Payouts(payouts) = &n.about { Some(payouts) } else { None }).flatten().collect()
        }
        _ => return Ok(true),
    };
    matching::book(app, h.ask.id, h.ask.provider_account, &payouts, until, deadline).await
}

/// What became of an answer, for whoever sent a notice.
#[derive(Debug, PartialEq)]
pub enum Taken {
    Recorded,
    /// The signature was wrong or it could not be read.
    Refused,
    /// It could not be handled now, so it should be sent again.
    Later,
}

/// Until when it is tried to write down what a provider said. Nothing is lost when that is over: a notice is sent again, an
/// answer in the bucket stays there, and any other payment without an answer is asked about once more.
#[derive(Clone, Copy)]
pub(super) struct Until(Instant);

impl Until {
    /// Nobody waits for it.
    fn long() -> Self {
        Self(Instant::now() + Duration::from_secs(300))
    }

    /// A request waits, and a function that answers one ends after 29 seconds.
    fn request() -> Self {
        Self(Instant::now() + Duration::from_secs(20))
    }

    /// Whoever sends a notice waits ten seconds for its answer.
    fn notice() -> Self {
        Self(Instant::now() + Duration::from_secs(8))
    }

    /// A new start for each part of something that a job has until `deadline` for.
    pub(super) fn each(self, deadline: Option<Instant>) -> Self {
        deadline.map_or(self, |d| Self(d.min(Self::long().0)))
    }

    /// Writes down what a provider said. When it had to wait for somebody else for too long, or in a circle, nothing of it was
    /// saved, and it is written again. `write` is told how long it may wait each time.
    pub(super) async fn written<T, F: Future<Output = Result<T>>>(self, mut write: impl FnMut(Duration) -> F) -> Result<T> {
        loop {
            let left = self.0.saturating_duration_since(Instant::now());
            match write((left / 2).clamp(Duration::from_secs(1), Duration::from_secs(10))).await {
                Err(e) if e.gave_way() && self.0 > Instant::now() + Duration::from_secs(1) => tokio::time::sleep(Duration::from_millis(100)).await,
                done => return done,
            }
        }
    }
}

/// Records what a provider said. The same answer twice changes nothing the second time.
pub async fn heard(app: &App, h: &Heard) -> Result<Taken> {
    heard_until(app, h, Until::long()).await
}

async fn heard_until(app: &App, h: &Heard, until: Until) -> Result<Taken> {
    book_payouts(app, h, until, None).await?;
    if let What::Notice { .. } = h.ask.what {
        let notices = match &h.said {
            Said::Notices(notices) => notices,
            Said::Refused { why, .. } => {
                tracing::warn!(account = %h.ask.provider_account, why, "a payment notice was refused");
                return Ok(Taken::Refused);
            }
            _ => return Ok(Taken::Later),
        };
        for notice in notices {
            if let About::Disputes(rows) = &notice.about
                && !super::news::each(app, h.ask.provider_account, rows, true, until).await?
            {
                return Err(Error::Broken(anyhow::anyhow!("a part of a dispute report could not be written down")));
            }
            until.written(|wait| Box::pin(take_notice(app, h.ask.provider_account, notice, false, wait, until))).await?;
        }
        return Ok(Taken::Recorded);
    }
    if let What::Missed(asked) = &h.ask.what {
        return Box::pin(super::news::found(app, h, asked, until)).await;
    }
    let subject = until.written(|wait| Box::pin(write_answer(app, h, wait))).await?;
    if let Said::Charge(Outcome::Paid { provider_ref, .. }) = &h.said {
        look_again(app, h.ask.provider_account, Again::Paid { provider_ref, payment: Some(subject) }, until).await;
    }
    app.publish().await;
    super::runs::pause_on_trouble(app, subject).await?;
    super::runs::close_for(app, subject).await?;
    if let (Said::Works { .. }, Work::Queue) = (&h.said, app.work) {
        let club: Uuid =
            sqlx::query_scalar("SELECT club_id FROM billing.provider_account WHERE id = $1").bind(h.ask.provider_account).fetch_one(&app.pool).await?;
        app.start(Job::TryAgain { club, pressed: Utc::now() }).await?;
    }
    if let (What::Look(_), Work::Queue) = (&h.ask.what, app.work) {
        app.start(Job::Prove(subject)).await?;
    }
    // The provider never got the first question, so it is asked again under the same key.
    if let (
        What::ChargeState(_) | What::FindCharge(_) | What::RefundState(_) | What::FindRefund(_),
        Said::Charge(Outcome::Never) | Said::Refund(RefundOutcome::Never),
    ) = (&h.ask.what, &h.said)
    {
        Box::pin(again(app, subject, true)).await?;
    }
    Ok(Taken::Recorded)
}

/// Writes down the answer to a question, and says what the question was about.
async fn write_answer(app: &App, h: &Heard, wait: Duration) -> Result<Uuid> {
    let mut tx = app.pool.begin().await?;
    at_most(&mut tx, wait).await?;
    let subject: Option<Uuid> = sqlx::query_scalar("SELECT subject_id FROM billing.provider_ask WHERE id = $1").bind(h.ask.id).fetch_optional(&mut *tx).await?;
    let subject = subject.ok_or_else(|| Error::not_found("question"))?;
    // That a question was turned down says nothing about the money, unless it is the only one there ever was.
    let turned_down =
        h.said.turned_down().is_some() && (h.ask.what.only_asks() || (h.ask.what.moves_money() && asked_beside(&mut tx, &h.ask, subject).await?));
    let said = if turned_down { &h.said.clone().for_a_repeat() } else { &h.said };
    match (&h.ask.what, said) {
        (What::Charge(_) | What::ChargeState(_) | What::FindCharge(_), said) => Box::pin(charge_said(&mut tx, subject, said)).await?,
        (What::Refund(_) | What::RefundState(_) | What::FindRefund(_), said) => Box::pin(refund_said(&mut tx, subject, said)).await?,
        (What::StorePage(_), Said::Page { url, provider_ref }) => {
            sqlx::query("UPDATE billing.method_setup SET state = 'ready', url = $2, provider_ref = $3, updated_at = now() WHERE id = $1 AND state = 'asked'")
                .bind(subject)
                .bind(url)
                .bind(provider_ref)
                .execute(&mut *tx)
                .await?;
        }
        (What::StorePage(_), Said::Refused { why, .. } | Said::Unknown { why }) => {
            sqlx::query("UPDATE billing.method_setup SET state = 'failed', failure = $2, updated_at = now() WHERE id = $1 AND state = 'asked'")
                .bind(subject)
                .bind(why)
                .execute(&mut *tx)
                .await?;
        }
        (What::PayPage(_) | What::PayPageState(_) | What::PayPageClose(_), said) => Box::pin(pay_links::heard(&mut tx, subject, said)).await?,
        (What::DeskCharge(_) | What::DeskState(_), said) => Box::pin(charge_said(&mut tx, subject, said)).await?,
        (What::Look(look), said) => proving::heard(&mut tx, subject, h.ask.id, look, said).await?,
        (What::Payouts { until, .. }, Said::Payouts(payouts)) => matching::arrived(&mut tx, h.ask.provider_account, payouts, Some(*until)).await?,
        _ => {}
    }
    let short = match &h.said {
        Said::Charge(o) => match o {
            Outcome::Paid { .. } => "paid",
            Outcome::Pending { .. } => "pending",
            Outcome::Declined { .. } => "declined",
            Outcome::Never => "never",
            Outcome::NotKnown => "not_known",
            Outcome::Begun => "begun",
        },
        Said::Refund(RefundOutcome::Accepted { .. }) => "accepted",
        Said::Refund(RefundOutcome::Done { .. }) => "done",
        Said::Refund(RefundOutcome::Failed { .. }) => "failed",
        Said::Refund(RefundOutcome::Never) => "never",
        Said::Page { .. } => "page",
        Said::PageNow(PageNow::Open) => "page_open",
        Said::PageNow(PageNow::Paying) => "page_paying",
        Said::PageNow(PageNow::Done) => "page_done",
        Said::PageNow(PageNow::Closed) => "page_closed",
        Said::PageNow(PageNow::Ended) => "page_ended",
        Said::Payouts(_) => "payouts",
        Said::Notices(_) => "notices",
        Said::Missed { .. } => "missed",
        Said::Held(_) => "held",
        Said::Works { .. } => "works",
        Said::Refused { .. } => "refused",
        Said::Unknown { .. } => "unknown",
    };
    let note = match &h.said {
        Said::Works { note: why } | Said::Refused { why, .. } | Said::Unknown { why } => Some(why),
        _ => None,
    };
    // The same question can be answered twice, and what is certain stays.
    sqlx::query(
        "UPDATE billing.provider_ask SET answer = $2, note = $3, answered_at = now()
         WHERE id = $1 AND (answer IS NULL OR NOT $4 OR answer IN ('unknown', 'refused', 'begun', 'not_known'))",
    )
    .bind(h.ask.id)
    .bind(short)
    .bind(note)
    .bind(h.said.leaves_open())
    .execute(&mut *tx)
    .await?;
    match (&h.ask.what, &h.said) {
        // Money that came touches only its payer, and there are many of these at once.
        (_, Said::Charge(Outcome::Paid { .. } | Outcome::Pending { .. })) => {
            let payer = payer_of(&mut tx, subject).await?;
            stop_what_is_wrong(app, &mut tx, payer).await?;
        }
        (_, Said::Charge(_) | Said::Refund(_) | Said::Payouts(_)) => {
            stop_what_is_wrong(app, &mut tx, None).await?;
        }
        _ => {}
    }
    let refused = match (&h.ask.what, &h.said) {
        (What::Charge(_), Said::Refused { why, about: Whom::Club }) => {
            refusals::note(&mut tx, h.ask.provider_account, h.ask.id, why).await?;
            true
        }
        _ => false,
    };
    stops::here().await;
    tx.commit().await?;
    stops::here().await;
    if refused {
        refusals::stop_runs(app).await?;
    }
    Ok(subject)
}

async fn payer_of(tx: &mut PgConnection, payment: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE id = $1").bind(payment).fetch_optional(tx).await?)
}

/// Whether the same money was also asked for by another question, which may still be on its way. One that came before the
/// provider said that it never had any does not count. Whoever asks holds the payer, so that no question is added meanwhile.
async fn asked_beside(tx: &mut PgConnection, ask: &Ask, subject: Uuid) -> Result<bool> {
    let payment: Option<Uuid> = match ask.what {
        What::Refund(_) => sqlx::query_scalar("SELECT payment_id FROM billing.refund WHERE id = $1").bind(subject).fetch_optional(&mut *tx).await?,
        _ => Some(subject),
    };
    held(tx, payment.ok_or_else(|| Error::not_found("refund"))?).await?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.provider_ask o WHERE o.subject_id = $1 AND o.id <> $2
           AND (o.answered_at IS NULL OR NOT EXISTS (SELECT 1 FROM billing.provider_ask n WHERE n.subject_id = $1 AND n.answer = 'never' AND n.id >= o.id)))",
    )
    .bind(subject)
    .bind(ask.id)
    .fetch_one(tx)
    .await?)
}

pub async fn provider_account(db: &mut PgConnection, id: Uuid) -> Result<ProviderAccount> {
    let sql = format!("{PROVIDER} WHERE id = $1");
    sqlx::query_as(fixed(sql)).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("payment provider"))
}

/// The provider account as it was when something was first asked of it. A provider's regions do
/// not know each other's keys, so the same question at another address could take the money again.
pub(super) async fn where_it_was_asked(db: &mut PgConnection, account: Uuid, subject: Uuid) -> Result<ProviderAccount> {
    let now = provider_account(&mut *db, account).await?;
    let first: Option<Value> =
        sqlx::query_scalar("SELECT body -> 'settings' FROM billing.provider_ask WHERE subject_id = $1 AND provider_account_id = $2 ORDER BY id LIMIT 1")
            .bind(subject)
            .bind(account)
            .fetch_optional(db)
            .await?
            .flatten();
    Ok(ProviderAccount { settings: first.unwrap_or(now.settings), ..now })
}

/// Whether a charge belongs to what the payer agreed to pay at set times.
fn scheduled(cause: &str) -> bool {
    matches!(cause, "run" | "retry" | "installment")
}

async fn pretend_key(db: &mut PgConnection, account: Uuid) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT pretend_key FROM billing.provider_account WHERE id = $1").bind(account).fetch_one(db).await?)
}

/// Sends a notice the way the pretend provider would: signed, and through the same door.
pub(super) async fn pretend_notice(app: &App, account: Uuid, notice: &Notice) -> Result<()> {
    let body = serde_json::to_vec(notice)?;
    let key = pretend_key(&mut *app.pool.acquire().await?, account).await?;
    let mut headers = HeaderMap::new();
    let signature = provider::sign_demo_notice(&key, &body).parse().map_err(|_| Error::Broken(anyhow::anyhow!("a signature is not a header")))?;
    headers.insert("x-demo-signature", signature);
    self::notice(State(app.clone()), Path(account), headers, body.into()).await?;
    Ok(())
}

/// After this long without an answer a person looks for a charge at the provider.
pub(super) const NO_ANSWER: chrono::TimeDelta = chrono::TimeDelta::days(2);

/// How long a payment is usually on its way at most.
pub(super) const ON_ITS_WAY_AT_MOST: chrono::TimeDelta = chrono::TimeDelta::days(10);

pub(super) const READER_LOST_IT: &str = "The card reader does not know this payment. It may never have begun, or the reader was reset or exchanged since.";

/// Said when Harbor would take money that is not owed any more by asking once more.
const LESS_OWED: &str = "This has no answer, and less is owed by now. Sending it again could take the money, so Harbor does not.";

/// Said when the number somebody noted for a payment belongs to another one.
pub(super) const NOT_THIS_ONE: &str = "What somebody had found at the provider was another payment.";

/// Where a person finds a payment at Adyen, which cannot be asked for one by its reference.
pub(super) const LOOK_AT_ADYEN: &str = "In Adyen, open the merchant account {account} and look under Transactions, Payments for the merchant reference {id}. If it is there, note its PSP reference here. If it is not, let go of it. A notice can still come after that, and then the payment counts. Until then, nothing else is charged.";

pub(super) const NOBODY_KNOWS: &str =
    "Nobody knows whether this was taken. Look for it at the provider, and let go of it if it is not there. Until then, nothing else is charged.";

/// The merchant account a payment or refund was asked for at, as SQL, with the id of the thing in place of `{id}`.
pub(super) const ASKED_AT: &str =
    "coalesce((SELECT k.body -> 'settings' ->> 'merchant_account' FROM billing.provider_ask k WHERE k.subject_id = {id} ORDER BY k.id LIMIT 1), 'of the club')";

/// Whether a payment `p` has waited for so long that a person has to find out what became of it, as SQL. A page to pay
/// on says for itself when that is.
pub(super) fn late() -> String {
    format!(
        "(p.cause <> 'link' AND p.found_ref IS NULL AND p.state IN ('sent', 'unknown', 'pending') AND NOT (p.state = 'unknown' AND p.provider_ref IS NOT NULL)
          AND p.created_at < now() - CASE WHEN p.state = 'pending' THEN interval '{} hours' WHEN p.provider = 'adyen' AND p.terminal_id IS NULL THEN interval '{} hours' ELSE interval '{} hours' END)",
        ON_ITS_WAY_AT_MOST.num_hours(),
        asks_for(Some("adyen"), false).num_hours(),
        NO_ANSWER.num_hours()
    )
}

/// How long Harbor asks a provider what became of a charge before a person looks for it.
pub(super) fn asks_for(provider: Option<&str>, at_reader: bool) -> chrono::TimeDelta {
    if provider == Some("adyen") && !at_reader { provider::KEYS_LAST } else { NO_ANSWER }
}

/// Whether something was asked for so long ago that it must not be asked for again.
fn old(asked_at: DateTime<Utc>) -> bool {
    Utc::now() - asked_at > provider::KEYS_LAST
}

/// Asks what became of a charge or refund nobody heard back about. With `anew` the provider
/// said it never had it, so it is asked for again under the same key. That happens only for
/// one whose question may never have left. One that was asked and lost is given up instead.
///
/// Gives back the question it asked, if any.
async fn again(app: &App, id: Uuid, anew: bool) -> Result<Option<Uuid>> {
    let mut tx = app.pool.begin().await?;
    let sql = format!("{PAY} WHERE id = $1 AND state = ANY($2) FOR UPDATE");
    let open: Vec<&str> = if anew { vec!["sent"] } else { vec!["sent", "unknown", "pending"] };
    let pay: Option<Pay> = sqlx::query_as(fixed(sql)).bind(id).bind(&open).fetch_optional(&mut *tx).await?;
    let ask = if let Some(pay) = pay {
        if pay.cause == "link" || pay.took_other() || (pay.found_ref.is_some() && pay.terminal_id.is_none()) {
            // Links are followed on their own, and of the others it is known already what the provider has.
            return Ok(None);
        }
        if let (Some(terminal), Some(account)) = (pay.terminal_id, pay.provider_account_id) {
            // Nobody waits at the reader any more, so it is only ever asked what became of it.
            let account = where_it_was_asked(&mut tx, account, id).await?;
            let desk = terminals::at(&mut tx, terminal, &pay).await?;
            let ask = question(&mut tx, &account, "desk_state", id, What::DeskState(desk)).await?;
            tx.commit().await?;
            let asked = ask.id;
            send(app, ask).await?;
            return Ok(Some(asked));
        }
        let (Some(method), Some(account)) = (pay.method_id, pay.provider_account_id) else { return Ok(None) };
        let (token, payer, kind): (String, Option<String>, String) =
            sqlx::query_as("SELECT token_ref, payer_ref, kind FROM billing.payment_method WHERE id = $1").bind(method).fetch_one(&mut *tx).await?;
        let charge = Charge {
            reference: pay.id,
            token,
            payer,
            amount_minor: pay.amount_minor,
            currency: pay.currency,
            kind,
            asked_at: pay.created_at,
            scheduled: scheduled(&pay.cause),
        };
        let account = where_it_was_asked(&mut tx, account, id).await?;
        let (kind, what) = if anew { ("charge", What::Charge(charge)) } else { ("charge_state", What::ChargeState(charge)) };
        question(&mut tx, &account, kind, id, what).await?
    } else {
        #[derive(FromRow)]
        struct Back {
            amount_minor: i64,
            currency: String,
            created_at: DateTime<Utc>,
            provider_ref: Option<String>,
            provider_account_id: Option<Uuid>,
        }
        let row: Option<Back> = sqlx::query_as(
            "SELECT r.amount_minor, r.currency::text AS currency, r.created_at, p.provider_ref, p.provider_account_id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
             WHERE r.id = $1 AND r.state = ANY($2) FOR UPDATE OF r",
        )
        .bind(id)
        .bind(&open)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(Back { amount_minor, currency, created_at: asked_at, provider_ref: Some(payment_ref), provider_account_id: Some(account) }) = row else {
            return Ok(None);
        };
        let refund = RefundAsk { reference: id, payment_ref, amount_minor, currency, asked_at };
        let account = where_it_was_asked(&mut tx, account, id).await?;
        let (kind, what) = if anew { ("refund", What::Refund(refund)) } else { ("refund_state", What::RefundState(refund)) };
        question(&mut tx, &account, kind, id, what).await?
    };
    tx.commit().await?;
    let asked = ask.id;
    send(app, ask).await?;
    Ok(Some(asked))
}

/// How long a person waits for a card reader to say what became of a payment.
const READER_ANSWERS: Duration = Duration::from_secs(15);

/// Asks a card reader now what became of a payment, and records it. None when it gives no answer.
pub(super) async fn reader_says(app: &App, id: Uuid) -> Result<Option<String>> {
    let Some(ask) = again(app, id, false).await? else { return Ok(None) };
    let latest = tokio::time::Instant::now() + READER_ANSWERS;
    let until = asking::until().map_or(latest, |until| until.min(latest));
    loop {
        let said: Option<String> = sqlx::query_scalar("SELECT answer FROM billing.provider_ask WHERE id = $1").bind(ask).fetch_one(&app.pool).await?;
        if said.is_some() || tokio::time::Instant::now() >= until {
            return Ok(said.filter(|s| !["unknown", "refused"].contains(&s.as_str())));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Asks about every charge and refund of a club, or of one run, that is still open. Ones
/// asked a moment ago are left alone, since their answer may be on its way.
pub async fn loose_ends(app: &App, club: Uuid, run: Option<Uuid>) -> Result<()> {
    let wait = if app.work == Work::Caller { 0.0 } else { 600.0 };
    let open: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM billing.payment p LEFT JOIN billing.run_item i ON i.id = p.run_item_id
         WHERE p.club_id = $1 AND (p.state IN ('sent', 'unknown') OR ($2::uuid IS NULL AND p.state = 'pending')) AND p.created_at <= now() - make_interval(secs => $3) AND ($2::uuid IS NULL OR i.run_id = $2)
         UNION ALL SELECT r.id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
         WHERE p.club_id = $1 AND $2::uuid IS NULL AND r.state IN ('sent', 'unknown') AND r.created_at <= now() - make_interval(secs => $3)",
    )
    .bind(club)
    .bind(run)
    .bind(wait)
    .fetch_all(&app.pool)
    .await?;
    let mut went = Ok(());
    for id in open {
        let recorded = match record_what_waits(app, id).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(Error::Broken(anyhow::anyhow!("an answer of the provider could not be recorded"))),
            Err(e) => Err(e),
        };
        if recorded.is_err() {
            went = recorded;
            continue;
        }
        if let Err(e) = Box::pin(again(app, id, false)).await {
            tracing::error!(%id, error = %e, "could not ask what became of a payment");
            went = Err(e);
        }
    }
    went
}

/// Asks card readers every few minutes what became of payments without an end, and less often the older
/// a payment is. After a day only the hourly work asks. An answer that is still on its way is waited for.
pub async fn follow_readers(app: &App) -> Result<()> {
    let open: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM billing.payment p
         WHERE p.terminal_id IS NOT NULL AND p.state IN ('sent', 'unknown') AND p.created_at BETWEEN now() - interval '1 day' AND now() - make_interval(secs => $1)
           AND NOT EXISTS (SELECT 1 FROM billing.provider_ask k WHERE k.subject_id = p.id AND k.what = 'desk_state'
             AND k.created_at > now() - greatest((now() - p.created_at) / 10, CASE WHEN k.answered_at IS NULL THEN interval '15 minutes' ELSE interval '4 minutes' END))
         ORDER BY p.id LIMIT 100",
    )
    .bind(provider::READER_HEARS.num_seconds() as f64)
    .fetch_all(&app.pool)
    .await?;
    // At once, since a reader that is off the network takes minutes to give no answer.
    let mut asked = tokio::task::JoinSet::new();
    for id in open {
        let app = app.clone();
        asked.spawn(async move { (id, Box::pin(again(&app, id, false)).await) });
    }
    while let Some(done) = asked.join_next().await {
        if let (payment, Err(e)) = done.map_err(|e| Error::Broken(e.into()))? {
            tracing::error!(%payment, error = %e, "could not ask a card reader about a payment");
        }
    }
    Ok(())
}

pub struct Want<'a> {
    pub amount: i64,
    pub invoice: Option<Uuid>,
    pub run_item: Option<Uuid>,
    pub cause: &'a str,
    /// The default way to pay when left out.
    pub method: Option<Uuid>,
    pub actor: &'a Value,
}

pub enum Began {
    Asked(Uuid, Box<Ask>),
    /// Why nothing was asked.
    No(&'static str),
}

async fn tried_today(tx: &mut PgConnection, payer: &Payer, method: Uuid, want: &Want<'_>) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.tried_today($1, $2, $3, $4, $5)")
        .bind(payer.id)
        .bind(method)
        .bind(payer.club_id)
        .bind(want.cause)
        .bind(want.run_item)
        .fetch_one(tx)
        .await?)
}

/// Why the database did not save a payment that nothing was against. What is not saved is never sent.
pub(super) async fn not_saved(tx: &mut PgConnection, payer: Uuid) -> Result<&'static str> {
    let on_its_way: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = $1 AND state IN ('sent', 'unknown', 'pending'))")
            .bind(payer)
            .fetch_one(tx)
            .await?;
    if on_its_way {
        return Ok(ON_ITS_WAY);
    }
    tracing::error!(%payer, "the database saved no payment and did not say why");
    Ok(NOT_SAVED)
}

/// Saves a charge that Harbor is about to ask for by itself. The payer must be held.
pub fn begin_charge<'a>(app: &'a App, tx: &'a mut PgConnection, payer: &'a Payer, want: Want<'a>) -> BoxFuture<'a, Result<Began>> {
    begin_charge_for(app, tx, payer, want, Who::Harbor)
}

/// The same for somebody. The payer must be held.
pub fn begin_charge_for<'a>(app: &'a App, tx: &'a mut PgConnection, payer: &'a Payer, want: Want<'a>, who: Who<'a>) -> BoxFuture<'a, Result<Began>> {
    Box::pin(begin(app, tx, payer, want, who))
}

async fn begin(app: &App, tx: &mut PgConnection, payer: &Payer, want: Want<'_>, who: Who<'_>) -> Result<Began> {
    #[derive(FromRow)]
    struct Method {
        id: Uuid,
        provider: String,
        token_ref: String,
        payer_ref: Option<String>,
        kind: String,
    }
    if !may_charge(tx, payer.id).await? {
        return Ok(Began::No(NOT_OURS));
    }
    if let Some(why) = failures::cannot_charge(tx, payer.id, want.method, want.cause).await? {
        return Ok(Began::No(why));
    }
    let method: Option<Method> = sqlx::query_as(
        "SELECT id, provider, token_ref, payer_ref, kind FROM billing.payment_method WHERE account_id = $1 AND ended_at IS NULL AND CASE WHEN $2::uuid IS NULL THEN is_default ELSE id = $2 END",
    )
    .bind(payer.id)
    .bind(want.method)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(method) = method else { return Ok(Began::No(failures::says("none"))) };
    let sql = format!("{PROVIDER} WHERE club_id = $1 AND provider = $2 AND state = 'on' AND $3 = ANY(kinds)");
    let account: Option<ProviderAccount> =
        sqlx::query_as(fixed(sql)).bind(payer.club_id).bind(&method.provider).bind(&method.kind).fetch_optional(&mut *tx).await?;
    let Some(account) = account else { return Ok(Began::No(failures::says("off"))) };
    if refusals::is_open(tx, account.id).await? {
        return Ok(Began::No(REFUSED));
    }
    if tried_today(tx, payer, method.id, &want).await? {
        return Ok(Began::No(TRIED_TODAY));
    }
    let id = Uuid::now_v7();
    let mut saving = Connection::begin(&mut *tx).await?;
    let new = NewAsk {
        id,
        invoice: want.invoice,
        run_item: want.run_item,
        method: Some(method.id),
        terminal: None,
        account: account.id,
        how: &method.kind,
        amount: want.amount,
        cause: want.cause,
        provider: &method.provider,
        actor: want.actor,
    };
    let asked_at = match save_new_payment(app, &mut saving, payer, who, &new).await {
        Ok(Saved::At(at)) => Some(at),
        Ok(Saved::Not) => None,
        Ok(Saved::Waits(why)) => return Ok(Began::No(why)),
        Ok(Saved::NotOurs(_)) => {
            saving.rollback().await?;
            return Ok(Began::No(NOT_OURS));
        }
        Err(e) => return Err(e),
    };
    saving.commit().await?;
    let Some(asked_at) = asked_at else {
        // Something changed since the questions above, or the database has a reason of its own.
        let overtaken: bool = sqlx::query_scalar("SELECT billing.overtaken($1, $2, $3, $4, now())")
            .bind(payer.id)
            .bind(method.id)
            .bind(want.cause)
            .bind(want.actor)
            .fetch_one(&mut *tx)
            .await?;
        let why = match failures::cannot_charge(tx, payer.id, want.method, want.cause).await? {
            Some(why) => why,
            None if overtaken => failures::says("person"),
            None if tried_today(tx, payer, method.id, &want).await? => TRIED_TODAY,
            None => not_saved(tx, payer.id).await?,
        };
        return Ok(Began::No(why));
    };
    let charge = Charge {
        reference: id,
        token: method.token_ref,
        payer: method.payer_ref,
        amount_minor: want.amount,
        currency: payer.currency.clone(),
        kind: method.kind,
        asked_at,
        scheduled: scheduled(want.cause),
    };
    let ask = question(tx, &account, "charge", id, What::Charge(charge)).await?;
    stops::here().await;
    Ok(Began::Asked(id, Box::new(ask)))
}

/// Holds a payer at every club that has the same card, in the order in which everybody holds more than one.
pub(crate) async fn hold_card(tx: &mut PgConnection, account: Uuid, method: Option<Uuid>) -> Result<()> {
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 OR id IN (SELECT account_id FROM billing.payment_method WHERE id = ANY (billing.same_card($2))) ORDER BY id FOR UPDATE")
        .bind(account)
        .bind(method)
        .execute(tx)
        .await?;
    Ok(())
}

/// Holds the payer and then the payment, always in that order.
pub(crate) async fn held(tx: &mut PgConnection, id: Uuid) -> Result<(Payer, Pay)> {
    loop {
        let whose: Option<(Uuid, Option<Uuid>)> =
            sqlx::query_as("SELECT account_id, method_id FROM billing.payment WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?;
        let (account, method) = whose.ok_or_else(|| Error::not_found("payment"))?;
        // What is said about a card is said to the payer at every club that has it.
        hold_card(tx, account, method).await?;
        let payer = hold(tx, account).await?;
        let sql = format!("{PAY} WHERE id = $1 FOR UPDATE");
        let pay: Pay = sqlx::query_as(fixed(sql)).bind(id).fetch_one(&mut *tx).await?;
        // Two records of one person may have become one while this waited.
        if pay.account_id == payer.id {
            return Ok((payer, pay));
        }
    }
}

/// The ledger account money taken this way waits in.
fn waits_in(how: &str) -> &'static str {
    if matches!(how, "card" | "bank") { "clearing" } else { "undeposited" }
}

/// Records what a provider said about a charge.
pub(super) async fn charge_said(tx: &mut PgConnection, id: Uuid, said: &Said) -> Result<()> {
    let (payer, pay) = held(tx, id).await?;
    let club = settings::club(tx, pay.club_id).await?;
    let actor = provider_said(tx, pay.provider_account_id).await?;
    let open = matches!(pay.state.as_str(), "sent" | "unknown");
    if pay.cause == "link" {
        match said {
            Said::Charge(Outcome::Paid { provider_ref, amount_minor, currency }) if pay.state == "paid" && pay.provider_ref.as_ref() != Some(provider_ref) => {
                return pay_links::paid_again(tx, &payer, &pay, provider_ref, *amount_minor, currency).await;
            }
            // One that failed after it was paid can also be an older try that is heard of late, so a person looks.
            Said::Charge(Outcome::Declined { provider_ref, text, .. }) if pay.state == "paid" && *provider_ref == pay.provider_ref => {
                return note(tx, id, Some(&format!("The provider says that this failed after it was paid: {text} Look at the provider."))).await;
            }
            // The page lets the payer try again, so only the page itself says when it is over.
            Said::Charge(Outcome::Paid { .. }) => {}
            _ => return Ok(()),
        }
    }
    // Money moved, so nothing but the provider's word that it cancelled or took it makes this one end.
    if pay.took_other()
        && !matches!(said, Said::Charge(Outcome::Paid { .. }))
        && !matches!(said, Said::Charge(Outcome::Declined { code, .. }) if code == CANCELLED)
    {
        return Ok(());
    }
    // Somebody found it at the provider, so only the provider's own word about that payment ends it.
    if let Some(found) = pay.found_ref.as_deref().filter(|_| pay.state != "paid") {
        match said {
            Said::Charge(Outcome::Paid { .. } | Outcome::Pending { .. }) => {}
            Said::Charge(Outcome::Declined { provider_ref: Some(its), .. }) if its == found => {}
            _ => return Ok(()),
        }
    }
    let outcome = match said {
        Said::Charge(outcome) => outcome,
        Said::Refused { why, about } if open => {
            sqlx::query("UPDATE billing.payment SET state = 'missed', decline_text = $2, look = $2, settled_at = now(), version = version + 1 WHERE id = $1")
                .bind(id)
                .bind(why)
                .execute(&mut *tx)
                .await?;
            if *about == Whom::Club {
                return refusals::undo(tx, id, "club").await;
            }
            item_said(tx, &pay, "declined", Some(why)).await?;
            if ![NOT_OURS, REMOVED, HELD, SETTLED, STOPPED].contains(&why.as_str()) {
                // No bank said anything, so it is no debt until a person has looked.
                let code = if *about == Whom::Kind { "kind_off" } else { "refused" };
                failures::note(tx, &pay, failures::Heard { kind: "refused", code, answer_by: None }).await?;
                return Ok(());
            }
            return debts::look(tx, &club, payer.id).await;
        }
        Said::Unknown { .. } if pay.state == "sent" => {
            sqlx::query("UPDATE billing.payment SET state = 'unknown', version = version + 1 WHERE id = $1").bind(id).execute(&mut *tx).await?;
            return item_said(tx, &pay, "unknown", None).await;
        }
        _ => return Ok(()),
    };
    match outcome {
        Outcome::Paid { provider_ref, amount_minor, currency } => {
            if pay.state == "paid" {
                return paid_already(tx, &payer, &pay, provider_ref, *amount_minor, currency).await;
            }
            // A payment is cancelled after it was allowed, also when the two are heard of the other way round.
            let cancelled: bool = sqlx::query_scalar("SELECT state = 'declined' AND decline_code = $2 FROM billing.payment WHERE id = $1")
                .bind(id)
                .bind(CANCELLED)
                .fetch_one(&mut *tx)
                .await?;
            if cancelled || never_collected(tx, id, provider_ref).await? {
                return Ok(());
            }
            if *currency != pay.currency || *amount_minor <= 0 {
                // It was given back already.
                if pay.state == "missed" && pay.provider_ref.as_ref() == Some(provider_ref) {
                    return Ok(());
                }
                let look = format!(
                    "The provider says it took {} {currency}, and it was asked for {} {}.",
                    harbor_core::money::format(*amount_minor, currency),
                    harbor_core::money::format(pay.amount_minor, &pay.currency),
                    pay.currency
                );
                sqlx::query(
                    "UPDATE billing.payment SET state = 'unknown', look = $2, provider_ref = $3, found_ref = NULL, version = version + 1 WHERE id = $1",
                )
                .bind(id)
                .bind(look)
                .bind(provider_ref)
                .execute(&mut *tx)
                .await?;
                return item_said(tx, &pay, "unknown", None).await;
            }
            let surplus = pay.cause != "link" && !still_owed(tx, id, payer.id, pay.amount_minor).await?;
            let more = *amount_minor > pay.amount_minor;
            let look = if more {
                let less_owed = pay.cause == "link" && ledger::owes(tx, payer.id).await? < pay.amount_minor;
                Some(if less_owed { format!("{TOOK_MORE} {LINK_SURPLUS}") } else { TOOK_MORE.into() })
            } else if *amount_minor != pay.amount_minor {
                Some(format!(
                    "The provider took {} and was asked for {}.",
                    harbor_core::money::format(*amount_minor, currency),
                    harbor_core::money::format(pay.amount_minor, &pay.currency)
                ))
            } else if let Some(found) = pay.found_ref.as_ref().filter(|f| *f != provider_ref) {
                Some(format!("The provider took this as {provider_ref}, and somebody had found it there as {found}. See whether both were paid."))
            } else if pay.state == "missed" || pay.state == "declined" {
                Some("The provider took this after it had said it would not.".into())
            } else if pay.cause == "link" && ledger::owes(tx, payer.id).await? < *amount_minor {
                Some(LINK_SURPLUS.into())
            } else if pay.cause == "link" && paid_beside(tx, &pay).await? {
                Some("They paid with a link, and something else was taken from them while it was open. See whether the same was paid twice.".into())
            } else {
                None
            };
            let look = if surplus { Some(look.map_or_else(|| SURPLUS.into(), |look| format!("{look} {SURPLUS}"))) } else { look };
            sqlx::query("UPDATE billing.payment SET state = 'paid', taken_minor = $2, provider_ref = $3, look = CASE WHEN $5 THEN look ELSE $4 END, decline_code = NULL, decline_text = NULL, settled_at = now(), version = version + 1 WHERE id = $1")
                .bind(id)
                .bind(amount_minor)
                .bind(provider_ref)
                .bind(look)
                .bind(pay.took_other())
                .execute(&mut *tx)
                .await?;
            if let Some(method) = pay.method_id {
                works_here(tx, method).await?;
            }
            stops::here().await;
            if surplus || more {
                took_too_much(tx, &club, &payer, &pay, *amount_minor, &actor).await?;
            } else {
                took(tx, &club, &payer, &pay, *amount_minor, &actor).await?;
            }
            failures::over(tx, id, "The payment was taken after all.").await?;
            item_said(tx, &pay, "paid", None).await?;
            audit(tx, &actor, "payment.paid", ("payment", id), payer.person_id, None, Some(json!({ "amount_minor": amount_minor, "currency": pay.currency })))
                .await?;
            event(tx, &actor, "payment.paid", ("payment", id), pay.version + 1, json!({ "account_id": payer.id })).await?;
            if let Some(account) = pay.provider_account_id {
                waiting(tx, account, provider_ref, Some(id)).await?;
                matching::learned(tx, account, &format!("{NOT_COLLECTED}{provider_ref}")).await?;
                matching::learned(tx, account, provider_ref).await?;
            }
            debts::look(tx, &club, payer.id).await
        }
        Outcome::Pending { provider_ref } => {
            if open {
                sqlx::query("UPDATE billing.payment SET state = 'pending', provider_ref = $2, version = version + 1 WHERE id = $1")
                    .bind(id)
                    .bind(provider_ref)
                    .execute(&mut *tx)
                    .await?;
                item_said(tx, &pay, "pending", None).await?;
                event(tx, &actor, "payment.pending", ("payment", id), pay.version + 1, json!({ "account_id": payer.id })).await?;
            }
            Ok(())
        }
        Outcome::Declined { provider_ref, code, text } => {
            if pay.state == "paid" && pay.how == "bank" {
                // A bank payment that had cleared and was sent back.
                let back = format!("returned:{}", pay.provider_ref.as_deref().unwrap_or_default());
                let amount = pay.taken_minor.unwrap_or(0);
                return dispute_said(
                    tx,
                    &payer,
                    &pay,
                    TakenBack { provider_ref: &back, amount, state: "lost", reason: Some(text), code, answer_by: None, by: None, at: None },
                )
                .await;
            }
            if pay.state == "paid" && code == CANCELLED {
                let back = format!("cancelled:{}", pay.provider_ref.as_deref().unwrap_or_default());
                let amount = pay.taken_minor.unwrap_or(0);
                return dispute_said(
                    tx,
                    &payer,
                    &pay,
                    TakenBack { provider_ref: &back, amount, state: "lost", reason: Some(text), code, answer_by: None, by: None, at: None },
                )
                .await;
            }
            let heard = failures::Heard { kind: "declined", code, answer_by: None };
            if pay.state == "declined" {
                // The answer and the notice can each know something the other does not.
                failures::note(tx, &pay, heard).await?;
                return Ok(());
            }
            if !open && pay.state != "pending" {
                if pay.state == "missed" && code.split(' ').any(|c| c == CAPTURE_FAILED) {
                    sqlx::query("UPDATE billing.payment SET decline_code = $2, provider_ref = coalesce(provider_ref, $3), version = version + 1 WHERE id = $1")
                        .bind(id)
                        .bind(code)
                        .bind(provider_ref)
                        .execute(tx)
                        .await?;
                }
                return Ok(());
            }
            sqlx::query(
                "UPDATE billing.payment SET state = 'declined', provider_ref = coalesce($2, provider_ref), decline_code = $3, decline_text = $4, look = CASE WHEN $5 THEN look END, settled_at = now(),
                   version = version + 1 WHERE id = $1",
            )
            .bind(id)
            .bind(provider_ref)
            .bind(code)
            .bind(text)
            .bind(pay.took_other())
            .execute(&mut *tx)
            .await?;
            item_said(tx, &pay, "declined", Some(text)).await?;
            let cause = failures::note(tx, &pay, heard).await?;
            audit(tx, &actor, "payment.declined", ("payment", id), payer.person_id, None, Some(json!({ "code": code }))).await?;
            event(tx, &actor, "payment.declined", ("payment", id), pay.version + 1, json!({ "account_id": payer.id, "code": code, "cause": cause.name() }))
                .await?;
            debts::look(tx, &club, payer.id).await
        }
        Outcome::Never => {
            // One that is only 'sent' is asked for again by the caller, unless it is so old that the
            // provider may have forgotten its key.
            if pay.state != "unknown" && !(pay.state == "sent" && old(pay.created_at)) {
                return Ok(());
            }
            not_taken(tx, &club, &pay, "It never reached the provider, and nothing was taken.", "provider").await
        }
        Outcome::Begun | Outcome::NotKnown => {
            if open {
                // A reader that has it again is waited for, whatever it said before.
                let look = (*outcome == Outcome::NotKnown).then_some(READER_LOST_IT);
                sqlx::query("UPDATE billing.payment SET state = 'unknown', look = $2, version = version + 1 WHERE id = $1 AND (state, look) IS DISTINCT FROM ('unknown', $2)")
                    .bind(id)
                    .bind(look)
                    .execute(&mut *tx)
                    .await?;
                if look.is_some() {
                    failures::hangs(tx, id).await?;
                }
            }
            Ok(())
        }
    }
}

/// Whether the provider said already that it could not collect what it had allowed. That it was allowed is older news then.
async fn never_collected(tx: &mut PgConnection, id: Uuid, provider_ref: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment WHERE id = $1 AND state IN ('declined', 'missed') AND provider_ref = $2 AND $3 = ANY (string_to_array(decline_code, ' ')))",
    )
    .bind(id)
    .bind(provider_ref)
    .bind(CAPTURE_FAILED)
    .fetch_one(tx)
    .await?)
}

/// Whether anything else was taken from a payer since their page was opened.
async fn paid_beside(tx: &mut PgConnection, page: &Pay) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = $1 AND id <> $2 AND state = 'paid' AND coalesce(settled_at, created_at) >= $3)",
    )
    .bind(page.account_id)
    .bind(page.id)
    .bind(page.created_at)
    .fetch_one(tx)
    .await?)
}

/// A payment counts once. When the provider reports it paid again and means another one, a person looks.
async fn paid_already(tx: &mut PgConnection, payer: &Payer, pay: &Pay, provider_ref: &str, amount: i64, currency: &str) -> Result<()> {
    let took = format!("{} {currency}", harbor_core::money::format(amount, currency));
    let note = if pay.provider_ref.as_deref() != Some(provider_ref) {
        format!(
            "The provider says it took {took} for this once more, as {provider_ref}. Harbor counts one payment. Look at the provider, and give the second one back there."
        )
    } else if currency != pay.currency || Some(amount) != pay.taken_minor {
        format!("The provider now says that it took {took} for this. Look at the provider what was paid.")
    } else {
        return Ok(());
    };
    let new =
        sqlx::query("UPDATE billing.payment SET look = concat_ws(' ', look, $2), version = version + 1 WHERE id = $1 AND strpos(coalesce(look, ''), $2) = 0")
            .bind(pay.id)
            .bind(note)
            .execute(&mut *tx)
            .await?;
    if new.rows_affected() > 0 {
        event(tx, &harbor(), "payment.paid_twice", ("payment", pay.id), pay.version + 1, json!({ "account_id": payer.id })).await?;
    }
    Ok(())
}

/// Ends the wait for a charge that was not taken, and says by `code` what a failure of it means. The payer must be held.
pub(super) async fn not_taken(tx: &mut PgConnection, club: &Club, pay: &Pay, text: &str, code: &str) -> Result<()> {
    sqlx::query("UPDATE billing.payment SET state = 'missed', decline_text = $2, look = NULL, settled_at = now(), version = version + 1 WHERE id = $1")
        .bind(pay.id)
        .bind(text)
        .execute(&mut *tx)
        .await?;
    item_said(tx, pay, "declined", Some(text)).await?;
    failures::note(tx, pay, failures::Heard { kind: "declined", code, answer_by: None }).await?;
    debts::look(tx, club, pay.account_id).await
}

/// Posts money that was taken, and puts it against what the payer owes.
pub(super) async fn took(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, amount: i64, actor: &Value) -> Result<()> {
    let left = put(tx, payer.id, amount, "payment", pay.id, pay.invoice_id).await?;
    posted(tx, club, payer, pay, (amount, left), actor).await
}

/// What a payment leaves over that was taken after its bills were paid in another way.
pub const SURPLUS: &str = "Less was owed when the provider took this. What is left over is their credit, and Harbor puts it on no other bill by itself.";
const LINK_SURPLUS: &str = "They paid with a link, and less was owed by then. The rest is their credit. See whether it has to be given back.";
pub(super) const TWICE_ON_PAGE: &str = "They paid twice on the same page. What is not owed is their credit. Give one of the two back.";
const CAME_BACK: &str = "A refund came back and is kept as account credit.";
/// Said in its place once nothing of it is left.
const ALL_USED: &str = "A refund came back, and none of it is left as account credit.";
const TOOK_MORE: &str = "The provider took more than it was asked for. What is left over pays no other bill by itself.";
/// What is said for as long as the credit it speaks of is there.
const LEFT_OVER: [&str; 5] = [SURPLUS, LINK_SURPLUS, TWICE_ON_PAGE, CAME_BACK, TOOK_MORE];
/// Begins what is said when a payment came after all and the credit is from the other one.
const CAME_TWICE: &str = "The money came twice";

/// What Harbor puts on no other bill by itself, as SQL about a payment `p`. A refund that came back is theirs like any other
/// credit, so it pays what they owe before a card is charged.
pub(super) fn held_apart() -> String {
    held_apart_of("p")
}

fn held_apart_of(payment: &str) -> String {
    let marks = LEFT_OVER.into_iter().filter(|mark| *mark != CAME_BACK).chain([CAME_TWICE]);
    format!("({})", marks.map(|mark| format!("strpos(coalesce({payment}.look, ''), '{mark}') > 0")).collect::<Vec<_>>().join(" OR "))
}

/// What is left of the refunds of a payment `p` that came back. Whatever credit pays is taken from such refunds first, from the
/// oldest before the others. What was used before one came back was other credit. Null once their credit moved to another account.
fn left_of_returned() -> String {
    format!(
        "(WITH back AS (SELECT r.payment_id, min(l.created_at) AS since FROM billing.ledger_line l JOIN billing.refund r ON r.id = l.source_id JOIN billing.payment q ON q.id = r.payment_id
             WHERE l.account_id = p.account_id AND l.ledger_code = 'credit' AND l.kind = 'refund_returned' AND NOT {} GROUP BY r.payment_id),
           moved AS (SELECT b.payment_id, b.since, l.created_at, l.id, -l.amount_minor AS amount
             FROM billing.ledger_line l LEFT JOIN billing.refund r ON r.id = l.source_id AND l.kind IN ('refund', 'refund_returned') LEFT JOIN back b ON b.payment_id = r.payment_id
             WHERE l.account_id = p.account_id AND l.ledger_code = 'credit' AND (l.kind = 'credit_used' OR l.created_at >= b.since)),
           sums AS (SELECT sum(amount) OVER (ORDER BY created_at, id) AS has FROM moved),
           pool AS (SELECT (SELECT sum(amount) FROM moved) - least(0, min(has)) AS left_over FROM sums)
         SELECT greatest(0, least(m.own, pool.left_over - (SELECT coalesce(sum(o.amount), 0) FROM moved o WHERE (o.since, o.payment_id) > (m.since, p.id))))
         FROM (SELECT since, sum(amount) AS own FROM moved WHERE payment_id = p.id GROUP BY since) m, pool)",
        held_apart_of("q")
    )
}

/// The part of a payment `p` that came twice, was never asked for or came back from a refund, and is still account credit.
/// None once it was given back, used or kept, and for a payment that has no such note. No more is left of it than the least
/// credit they had since it came, so credit that somebody gave later is not taken for it.
/// When two records became one, that counts from the day the credit moved.
pub(super) fn twice() -> String {
    let says = |what: &str| format!("strpos(p.look, '{what}') > 0");
    let (any, came) = (LEFT_OVER.map(says).join(" OR "), says(CAME_TWICE));
    let (came_back, held, returned) = (says(CAME_BACK), held_apart(), left_of_returned());
    let only_more = format!("{} AND NOT ({})", says(TOOK_MORE), LEFT_OVER.into_iter().filter(|m| *m != TOOK_MORE).map(says).collect::<Vec<_>>().join(" OR "));
    format!(
        "CASE WHEN p.state = 'paid' AND ({any} OR {came}) AND NOT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = p.id AND state = 'lost') THEN nullif(greatest(least(
           p.taken_minor - (SELECT coalesce(sum(amount_minor), 0) FROM billing.refund WHERE payment_id = p.id AND state = 'done'),
           (SELECT coalesce(min(b.has), 0) FROM (SELECT created_at, -sum(amount_minor) OVER (ORDER BY created_at) AS has FROM billing.ledger_entry WHERE account_id = p.account_id AND ledger_code = 'credit') b
             WHERE b.created_at >= greatest(
               (SELECT max(e.created_at) FROM (SELECT 'payment' AS kind, p.id AS source_id UNION ALL SELECT 'refund_returned', id FROM billing.refund WHERE payment_id = p.id UNION ALL SELECT 'there_after_all', id FROM billing.dispute WHERE payment_id = p.id) s
                 JOIN billing.ledger_txn t ON t.kind = s.kind AND t.source_id = s.source_id JOIN billing.ledger_entry e ON e.txn_id = t.id AND e.ledger_code = 'credit' AND e.amount_minor < 0),
               (SELECT max(e.created_at) FROM billing.ledger_entry e WHERE e.account_id = p.account_id AND e.ledger_code = 'credit' AND e.amount_minor < 0 AND NOT EXISTS (SELECT 1 FROM billing.ledger_txn WHERE id = e.txn_id)))),
           CASE WHEN {came_back} AND NOT {held} THEN {returned} END,
           CASE WHEN {only_more} THEN p.taken_minor - p.amount_minor ELSE p.taken_minor END,
           CASE WHEN {came} THEN p.taken_minor ELSE (SELECT coalesce(-sum(e.amount_minor), 0)
             FROM (SELECT 'payment' AS kind, p.id AS source_id UNION ALL SELECT k.kind, r.id FROM billing.refund r CROSS JOIN (VALUES ('refund'), ('refund_returned')) k (kind) WHERE r.payment_id = p.id) s
             JOIN billing.ledger_txn t ON t.kind = s.kind AND t.source_id = s.source_id JOIN billing.ledger_entry e ON e.txn_id = t.id AND e.ledger_code = 'credit') END
         ), 0), 0)::bigint END"
    )
}

/// What such a note is about, for a sentence and in a few words.
fn why_over(look: &str) -> (&'static str, &'static str) {
    if look.contains(CAME_BACK) {
        ("Not given back", "A refund came back")
    } else if LEFT_OVER.iter().any(|mark| *mark != TOOK_MORE && look.contains(mark)) || look.contains(CAME_TWICE) {
        ("Paid twice", "Paid twice")
    } else {
        ("More was taken than was asked for", "Too much was taken")
    }
}

/// Says how much of it is left.
fn still_there(look: &str, minor: i64, currency: &str) -> String {
    let (what, _) = why_over(look);
    format!("{what}: {} {currency} is still on this account. Give it back, or keep it as credit.", harbor_core::money::format(minor, currency))
}

async fn still_twice(tx: &mut PgConnection, id: Uuid) -> Result<Option<i64>> {
    let sql = format!("SELECT {} FROM billing.payment p WHERE id = $1", twice());
    Ok(sqlx::query_scalar(fixed(sql)).bind(id).fetch_one(tx).await?)
}

/// What else a note says besides that money came twice.
fn besides_twice(look: &str) -> Option<String> {
    if look.contains(CAME_TWICE) {
        return None;
    }
    let rest = LEFT_OVER.iter().fold(look.to_string(), |rest, mark| rest.replace(mark, ""));
    Some(rest.trim().to_string()).filter(|rest| !rest.is_empty())
}

/// Says something new about a payment. That money came twice is said as well for as long as it is still there.
pub(super) async fn note(tx: &mut PgConnection, id: Uuid, look: Option<&str>) -> Result<()> {
    let before: Option<String> = sqlx::query_scalar("SELECT look FROM billing.payment WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    let before = before.unwrap_or_default();
    // What stood beside it already stays where it stood.
    let same = look.is_some() && besides_twice(&before).as_deref() == look;
    let mut all: Vec<&str> = look.into_iter().filter(|_| !same).collect();
    if same || before.contains(CAME_TWICE) && !look.is_some_and(|l| l.contains(CAME_TWICE)) {
        all.push(&before);
    } else {
        all.extend(LEFT_OVER.into_iter().filter(|mark| before.contains(mark) && !look.is_some_and(|l| l.contains(mark))));
    }
    let put = "UPDATE billing.payment SET look = nullif($2, ''), version = version + $3 WHERE id = $1";
    let said = all.join(" ");
    sqlx::query(put).bind(id).bind(&said).bind(1).execute(&mut *tx).await?;
    if said != look.unwrap_or_default() && still_twice(tx, id).await?.is_none() {
        sqlx::query(put).bind(id).bind(look.unwrap_or_default()).bind(0).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Posts money that was taken although less was owed or asked for. It pays only what it was asked for.
async fn took_too_much(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, amount: i64, actor: &Value) -> Result<()> {
    let left = invoices::put_on_its_own(tx, payer.id, amount, pay.id, pay.invoice_id, pay.created_at).await?;
    posted(tx, club, payer, pay, (amount, left), actor).await
}

async fn posted(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, (amount, left): (i64, i64), actor: &Value) -> Result<()> {
    let p = Post { club: club.id, kind: "payment", source: pay.id, on: club.today, currency: &pay.currency, memo: "Payment", actor };
    post(tx, p, &[(waits_in(&pay.how), None, amount), ("receivable", Some(payer.id), left - amount), ("credit", Some(payer.id), -left)]).await
}

async fn item_said(tx: &mut PgConnection, pay: &Pay, state: &str, note: Option<&str>) -> Result<()> {
    if let Some(item) = pay.run_item_id {
        sqlx::query("UPDATE billing.run_item SET state = $2, note = $3, updated_at = now() WHERE id = $1")
            .bind(item)
            .bind(state)
            .bind(note)
            .execute(tx)
            .await?;
    }
    Ok(())
}

#[derive(Default)]
struct Unsettled {
    opened: Vec<(Uuid, i64)>,
    /// What a gift card that was bought with it had been used for, which a refund never covers.
    card_spent: i64,
}

/// Takes money back off the invoices a payment had settled, the newest first.
async fn unsettle(tx: &mut PgConnection, pay: Uuid, amount: i64, kind: &str, source: Uuid) -> Result<Unsettled> {
    let settled: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT s.invoice_id, sum(s.amount_minor)::bigint FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id
         WHERE s.kind <> 'to_credit' AND (s.source_id = $1 OR s.source_id IN (SELECT id FROM billing.refund WHERE payment_id = $1 UNION ALL SELECT id FROM billing.dispute WHERE payment_id = $1))
         GROUP BY s.invoice_id, i.due_on, i.number HAVING sum(s.amount_minor) > 0 ORDER BY i.due_on DESC, i.number DESC",
    )
    .bind(pay)
    .fetch_all(&mut *tx)
    .await?;
    let (mut left, mut out) = (amount, Unsettled::default());
    for (invoice, most) in settled {
        // Never more than is settled now, since part of it may have become credit meanwhile.
        let now: i64 = sqlx::query_scalar("SELECT settled_minor FROM billing.invoice_standing WHERE id = $1").bind(invoice).fetch_one(&mut *tx).await?;
        let mut back = left.min(most).min(now);
        if let (true, Some((_, on_card))) = (kind == "refund", invoices::sold_card(tx, invoice).await?) {
            out.card_spent += (back - on_card).max(0);
            back = back.min(on_card);
        }
        if back > 0 {
            settle(tx, invoice, -back, kind, Some(source)).await?;
            out.opened.push((invoice, back));
            left -= back;
        }
    }
    out.card_spent = out.card_spent.min(left);
    Ok(out)
}

#[derive(FromRow)]
struct Back {
    payment_id: Uuid,
    amount_minor: i64,
    reason: String,
    owes_less: bool,
    state: String,
    actor: Value,
    created_at: DateTime<Utc>,
    provider_ref: Option<String>,
    version: i32,
}

/// What a provider says of a payment that was stopped before any money moved.
const CANCELLED: &str = "cancelled";

/// What is said of a refund without an end once the payment itself was taken back.
const MAY_BE_TWICE: &str = "This payment was taken back while a refund was on its way. The refund may still go out, and then the payer has the money twice. The provider's notice decides. Do not give it back again.";

const IS_TWICE: &str = "This was refunded and also taken back by the bank, so the payer may have the money twice.";

/// Records what a provider said about a refund.
async fn refund_said(tx: &mut PgConnection, id: Uuid, said: &Said) -> Result<()> {
    let payment: Option<Uuid> = sqlx::query_scalar("SELECT payment_id FROM billing.refund WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?;
    let (payer, pay) = held(tx, payment.ok_or_else(|| Error::not_found("refund"))?).await?;
    let back: Back = sqlx::query_as(
        "SELECT payment_id, amount_minor, reason, owes_less, state, actor, created_at, provider_ref, version FROM billing.refund WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let open = matches!(back.state.as_str(), "sent" | "unknown");
    let failed = |provider_ref: Option<String>, why: String| (provider_ref, why);
    let (provider_ref, why) = match said {
        Said::Refund(RefundOutcome::Done { provider_ref }) => {
            // Harbor gave this one up, and it went out after all. One the provider itself called failed came back.
            let crossed = back.state == "failed" && back.provider_ref.is_none();
            if open || crossed {
                sqlx::query(
                    "UPDATE billing.refund SET state = 'done', failure = NULL, provider_ref = $2, settled_at = now(), version = version + 1 WHERE id = $1",
                )
                .bind(id)
                .bind(provider_ref)
                .execute(&mut *tx)
                .await?;
                gave_back(tx, &payer, &pay, id, &back).await?;
                if let Some(account) = pay.provider_account_id {
                    matching::learned(tx, account, provider_ref).await?;
                }
                let look = if taken_back(tx, pay.id).await? {
                    Some(IS_TWICE)
                } else {
                    crossed.then_some("A refund that was given up went out after all. Look whether the payer got it twice.")
                };
                if look.is_some() {
                    note(tx, pay.id, look).await?;
                }
            }
            return Ok(());
        }
        Said::Refund(RefundOutcome::Accepted { provider_ref }) => {
            // It counts once the provider says that it went through.
            if open {
                sqlx::query("UPDATE billing.refund SET state = 'sent', provider_ref = $2, failure = CASE WHEN failure = $3 THEN $3 END, version = version + 1 WHERE id = $1 AND (state, provider_ref) IS DISTINCT FROM ('sent', $2)")
                    .bind(id)
                    .bind(provider_ref)
                    .bind(MAY_BE_TWICE)
                    .execute(tx)
                    .await?;
            }
            return Ok(());
        }
        Said::Refund(RefundOutcome::Failed { provider_ref, why }) => failed(provider_ref.clone(), why.clone()),
        Said::Refund(RefundOutcome::Never) if back.state == "unknown" || (back.state == "sent" && old(back.created_at)) => {
            failed(None, "It never reached the provider, and nothing was given back.".into())
        }
        Said::Refused { why, .. } if open => failed(None, why.clone()),
        // One the provider has taken is waited for, whatever a second question brought.
        Said::Unknown { .. } if back.state == "sent" && back.provider_ref.is_none() => {
            sqlx::query("UPDATE billing.refund SET state = 'unknown', version = version + 1 WHERE id = $1").bind(id).execute(tx).await?;
            return Ok(());
        }
        _ => return Ok(()),
    };
    if back.state == "failed" {
        return Ok(());
    }
    let actor = provider_said(tx, pay.provider_account_id).await?;
    sqlx::query("UPDATE billing.refund SET state = 'failed', provider_ref = coalesce($2, provider_ref), failure = $3, settled_at = now(), version = version + 1 WHERE id = $1")
        .bind(id)
        .bind(&provider_ref)
        .bind(&why)
        .execute(&mut *tx)
        .await?;
    if let (Some(account), Some(its)) = (pay.provider_account_id, provider_ref.as_ref().or(back.provider_ref.as_ref())) {
        matching::learned(tx, account, its).await?;
    }
    if back.state == "done" {
        // It was on its way and came back, so the club holds the member's money again.
        let club = settings::club(tx, pay.club_id).await?;
        let p = Post {
            club: club.id,
            kind: "refund_returned",
            source: id,
            on: club.today,
            currency: &pay.currency,
            memo: "A refund that came back, kept as account credit",
            actor: &actor,
        };
        post(tx, p, &[("clearing", None, back.amount_minor), ("credit", Some(payer.id), -back.amount_minor)]).await?;
        note(tx, pay.id, Some(&format!("{CAME_BACK} {why}"))).await?;
    } else {
        sqlx::query("UPDATE billing.payment SET look = replace(look, $3, $2), version = version + 1 WHERE id = $1 AND strpos(look, $3) > 0")
            .bind(pay.id)
            .bind(format!("This payment was taken back. The refund did not go out: {why}"))
            .bind(MAY_BE_TWICE)
            .execute(&mut *tx)
            .await?;
    }
    let about = json!({ "amount_minor": back.amount_minor, "currency": pay.currency, "why": why, "with_id": id });
    audit(tx, &actor, "refund.failed", ("payment", pay.id), payer.person_id, None, Some(about)).await?;
    event(tx, &actor, "refund.failed", ("payment", pay.id), back.version + 1, json!({ "account_id": payer.id, "refund_id": id })).await
}

/// Posts money that was given back. Credit that came from the same money goes first: what the
/// payment left as credit, then what credit notes on its invoices and corrections of billed
/// days gave, then what it had paid.
async fn gave_back(tx: &mut PgConnection, payer: &Payer, pay: &Pay, id: Uuid, back: &Back) -> Result<()> {
    let club = settings::club(tx, pay.club_id).await?;
    let amount = back.amount_minor;
    // What this payment left as credit and no refund has used yet, and how much of it came from refunds that were returned.
    let (own, returned): (i64, i64) = sqlx::query_as(
        "SELECT greatest(coalesce(-sum(l.amount_minor), 0), 0)::bigint, coalesce(-sum(l.amount_minor) FILTER (WHERE l.kind = 'refund_returned' AND r.owes_less), 0)::bigint
         FROM billing.ledger_line l LEFT JOIN billing.refund r ON r.id = l.source_id
         WHERE l.ledger_code = 'credit' AND ((l.kind = 'payment' AND l.source_id = $1) OR (l.kind IN ('refund', 'refund_returned') AND r.payment_id = $1))",
    )
    .bind(pay.id)
    .fetch_one(&mut *tx)
    .await?;
    let mut credit = ledger::credit(tx, payer.id).await?;
    let mut rest = amount;
    let from_own = rest.min(own).min(credit);
    // Credit that a credit note gave was the money once. When it is spent, they owe what is given back again.
    let mut spent = (rest.min(own) - from_own).min(returned);
    credit -= from_own;
    rest -= from_own + spent;
    // Credit notes on invoices this payment paid.
    let notes: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT s.invoice_id, least(coalesce(sum(s.amount_minor) FILTER (WHERE s.kind <> 'to_credit' AND s.source_id IN (SELECT $1::uuid UNION ALL SELECT id FROM billing.refund WHERE payment_id = $1
             UNION ALL SELECT id FROM billing.dispute WHERE payment_id = $1)), 0), coalesce(-sum(s.amount_minor) FILTER (WHERE s.kind = 'to_credit'), 0))::bigint AS left_minor
         FROM billing.settlement s WHERE s.invoice_id IN (SELECT invoice_id FROM billing.settlement WHERE source_id = $1) GROUP BY s.invoice_id ORDER BY s.invoice_id",
    )
    .bind(pay.id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .filter(|n: &(Uuid, i64)| n.1 > 0)
    .collect();
    let mut from_notes = 0;
    for (invoice, left) in notes {
        let part = left.min(rest);
        // The money leaves the invoice and the credit goes back to it, so no other refund counts it again.
        settle(tx, invoice, part, "to_credit", Some(id)).await?;
        settle(tx, invoice, -part, "refund", Some(id)).await?;
        from_notes += part;
        rest -= part;
    }
    spent += (from_notes - credit).max(0);
    from_notes = from_notes.min(credit);
    credit -= from_notes;
    let corrected: i64 = sqlx::query_scalar(
        "SELECT greatest(coalesce(-sum(amount_minor), 0), 0)::bigint FROM billing.ledger_line WHERE account_id = $1 AND ledger_code = 'credit' AND kind IN ('correction', 'correction_back')",
    )
    .bind(payer.id)
    .fetch_one(&mut *tx)
    .await?;
    let from_corrections = rest.min(corrected).min(credit);
    rest -= from_corrections;
    let from = if matches!(pay.how.as_str(), "card" | "bank") {
        "clearing"
    } else if crate::till::hand_out(tx, pay.id, id, amount).await? {
        "undeposited"
    } else {
        let deposited: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM billing.deposit_payment WHERE payment_id = $1").bind(pay.id).fetch_optional(&mut *tx).await?;
        if deposited.is_some() { "bank" } else { "undeposited" }
    };
    let p = |kind, memo| Post { club: club.id, kind, source: id, on: club.today, currency: &pay.currency, memo, actor: &back.actor };
    post(tx, p("refund", "Refund"), &[(from, None, -amount), ("credit", Some(payer.id), from_own), ("receivable", Some(payer.id), amount - from_own)]).await?;
    for (kind, part) in [("note_back", from_notes), ("correction_back", from_corrections)] {
        post(tx, p(kind, "Refunded from account credit"), &[("credit", Some(payer.id), part), ("receivable", Some(payer.id), -part)]).await?;
    }
    let Unsettled { opened, card_spent } = unsettle(tx, back.payment_id, rest, "refund", id).await?;
    if back.owes_less {
        for (invoice, amount) in &opened {
            invoices::credit_note(tx, &club, payer, *invoice, *amount, &back.reason, &back.actor).await?;
        }
        // It had paid something brought over from an old system, which has no invoice to credit.
        let other = rest - card_spent - opened.iter().map(|o| o.1).sum::<i64>();
        post(tx, p("refund_forgiven", "Refunded, and no longer owed"), &[("goodwill", None, other), ("receivable", Some(payer.id), -other)]).await?;
    }
    let look = match (spent, card_spent) {
        (0, 0) => None,
        (0, _) => Some("Part of the gift card was used before this refund went out, so the payer owes that part."),
        _ => Some("The payer had this money as account credit and used it before the refund went out, so they owe it again."),
    };
    let before: Option<String> = sqlx::query_scalar("SELECT look FROM billing.payment WHERE id = $1").bind(pay.id).fetch_one(&mut *tx).await?;
    let before = before.unwrap_or_default();
    let rest = besides_twice(&before);
    if look.is_some() || rest.as_deref().unwrap_or_default() != before {
        note(tx, pay.id, look.or(rest.as_deref())).await?;
    }
    audit(
        tx,
        &back.actor,
        "payment.refunded",
        ("payment", pay.id),
        payer.person_id,
        None,
        Some(json!({ "amount_minor": amount, "currency": pay.currency, "reason": back.reason, "club_id": club.id, "with_id": id })),
    )
    .await?;
    event(tx, &back.actor, "payment.refunded", ("payment", pay.id), pay.version + back.version, json!({ "account_id": payer.id, "refund_id": id })).await?;
    debts::look(tx, &club, payer.id).await
}

/// What becomes of a notice that nobody could act on. It is kept, and read again when the payment it names is known.
const KEPT: &[&str] = &["waiting", "not_ours", "other_club", "unknown", "left_out"];

/// Takes one notice, whatever order it comes in, and whether it arrived or was `found` in the provider's own list. Whichever comes first counts.
pub(super) async fn take_notice(app: &App, account: Uuid, notice: &Notice, found: bool, wait: Duration, until: Until) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    at_most(&mut tx, wait).await?;
    let id: String = notice.id.chars().take(200).collect();
    // It can arrive for one club and be found for another with the same key, in the same moment.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("notice {id}"))).execute(&mut *tx).await?;
    let same = same_place(&mut tx, account).await?;
    let known: Option<(Uuid, String)> =
        sqlx::query_as("SELECT provider_account_id, outcome FROM billing.provider_notice WHERE provider_account_id = ANY($1) AND notice_id = $2 LIMIT 1")
            .bind(&same)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let account = match known {
        // Nothing of it was done the first time, so the same row is taken again.
        Some((its, outcome)) if outcome == REPORT_ELSEWHERE && !matches!(notice.about, About::ReportElsewhere { .. }) => its,
        Some(_) => return Ok(()),
        None => {
            // The insert waits here while another copy of the same notice is being recorded.
            let fresh = sqlx::query(
                "INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, found) VALUES ($1, $2, $3, 'taken', $4) ON CONFLICT DO NOTHING",
            )
            .bind(account)
            .bind(&id)
            .bind(notice.kind.chars().take(100).collect::<String>())
            .bind(found)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if fresh == 0 {
                return Ok(());
            }
            account
        }
    };
    stops::here().await;
    let mut outcome = act_on(&mut tx, account, &notice.about, notice.seen.at).await?;
    let answered = outcome == ANSWERED;
    if outcome == "not_ours" {
        outcome = history::told(&mut tx, account, notice).await?;
    }
    let kept = KEPT.contains(&outcome) || ["several", "which_card", REPORT_ELSEWHERE].contains(&outcome);
    if outcome == "waiting" && matches!(notice.about, About::Dispute { .. }) {
        // Money left and nobody knows whose, which cannot wait.
        event(&mut tx, &harbor(), "notice.needs_a_person", ("provider_account", account), 1, json!({ "notice_id": id })).await?;
    }
    sqlx::query("UPDATE billing.provider_notice SET outcome = $3, about = $4, seen = $5 WHERE provider_account_id = $1 AND notice_id = $2")
        .bind(account)
        .bind(&id)
        .bind(outcome)
        .bind(if kept || answered { Some(serde_json::to_value(&notice.about)?) } else { None })
        .bind(if kept { Some(serde_json::to_value(&notice.seen)?) } else { None })
        .execute(&mut *tx)
        .await?;
    if answered {
        was_answered(&mut tx, account, &id, &notice.about, &notice.seen).await?;
    }
    if KEPT.contains(&outcome) && unread(&mut tx, account, &id, &notice.about, &notice.seen).await? {
        stop_what_is_wrong(app, &mut tx, None).await?;
    }
    match &notice.about {
        About::Charge { reference, provider_ref, outcome: Outcome::Paid { .. } | Outcome::Pending { .. } } => {
            let same = same_place(&mut tx, account).await?;
            let payer: Option<Uuid> =
                sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE provider_account_id = ANY($1) AND (provider_ref = $2 OR id = $3) LIMIT 1")
                    .bind(&same)
                    .bind(provider_ref)
                    .bind(reference)
                    .fetch_optional(&mut *tx)
                    .await?;
            if payer.is_some() {
                stop_what_is_wrong(app, &mut tx, payer).await?;
            }
        }
        About::Charge { .. } | About::Refund { .. } | About::Dispute { .. } | About::Warned { .. } | About::Gone { .. } | About::Payouts(_) => {
            stop_what_is_wrong(app, &mut tx, None).await?;
        }
        _ => {}
    }
    tx.commit().await?;
    stops::here().await;
    match &notice.about {
        About::Charge { reference, outcome: Outcome::Paid { provider_ref, .. }, .. } => {
            look_again(app, account, Again::Paid { provider_ref, payment: *reference }, until).await;
        }
        _ if outcome == "waiting" => {
            look_again(app, account, Again::Waits(&id), until).await;
        }
        _ => {}
    }
    app.publish().await;
    if notice.about == About::PayoutReady {
        let club = provider_account(&mut *app.pool.acquire().await?, account).await?.club_id;
        matching::ask_payouts(app, club).await?;
    }
    Ok(())
}

/// What became of a notice that says that a dispute was answered. It is kept with its payment, since nothing else says when.
pub(super) const ANSWERED: &str = "answered";
/// A report at an address that is not the provider's. It stays listed until it was read or a person closes it.
pub(super) const REPORT_ELSEWHERE: &str = "report_elsewhere";

async fn was_answered(tx: &mut PgConnection, account: Uuid, notice: &str, about: &About, seen: &Seen) -> Result<()> {
    let payment = named(tx, account, about, seen).await?;
    sqlx::query("UPDATE billing.provider_notice SET payment_id = $3 WHERE provider_account_id = $1 AND notice_id = $2")
        .bind(account)
        .bind(notice)
        .bind(payment)
        .execute(tx)
        .await?;
    Ok(())
}

/// The accounts of an install that are one at the provider. Several clubs can share a merchant account at Adyen, or a key
/// at Stripe, and its notices may all arrive at the address of one of them.
pub(super) async fn same_place(tx: &mut PgConnection, account: Uuid) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT b.id FROM billing.provider_account a JOIN billing.provider_account b ON b.id = a.id
           OR (b.provider = a.provider AND a.provider <> 'demo' AND b.key_name = a.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM a.settings ->> 'merchant_account') WHERE a.id = $1",
    )
    .bind(account)
    .fetch_all(tx)
    .await?)
}

/// The payment that a notice about money going back means: by the provider's reference for it, by
/// Harbor's own, or by the dispute that it goes on with.
async fn meant(tx: &mut PgConnection, same: &[Uuid], payment_ref: &str, dispute: Option<&str>) -> Result<Option<(Uuid, String)>> {
    let found: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, state FROM billing.payment WHERE provider_account_id = ANY($1) AND (provider_ref = $2 OR id = $3) LIMIT 1")
            .bind(same)
            .bind(payment_ref)
            .bind(payment_ref.parse::<Uuid>().ok())
            .fetch_optional(&mut *tx)
            .await?;
    let Some(dispute) = dispute.filter(|_| found.is_none()) else { return Ok(found) };
    Ok(sqlx::query_as(
        "SELECT p.id, p.state FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.provider_account_id = ANY($1) AND d.provider_ref = $2 LIMIT 1",
    )
    .bind(same)
    .bind(dispute.trim_end_matches("-second"))
    .fetch_optional(tx)
    .await?)
}

/// The payment that a notice names, at whichever club, whether or not the notice may speak for it.
async fn named(tx: &mut PgConnection, account: Uuid, about: &About, seen: &Seen) -> Result<Option<Uuid>> {
    let (mut payments, mut ids, mut refund, mut dispute) = (Vec::from_iter(seen.payment_ref.as_deref()), Vec::new(), (None, None), None);
    match about {
        About::Charge { reference, provider_ref, .. } => {
            payments = vec![provider_ref.as_str()];
            ids.extend(*reference);
        }
        About::Refund { reference, provider_ref, .. } => refund = (*reference, Some(provider_ref)),
        About::Dispute { payment_ref, provider_ref, .. } => {
            payments = vec![payment_ref.as_str()];
            dispute = Some(provider_ref.trim_end_matches("-second"));
        }
        About::Warned { payment_ref, .. } => payments = vec![payment_ref.as_str()],
        About::Unknown => {}
        _ => return Ok(None),
    }
    ids.extend(payments.iter().filter_map(|r| r.parse::<Uuid>().ok()));
    Ok(sqlx::query_scalar(
        "WITH at AS (SELECT provider FROM billing.provider_account WHERE id = $1)
         SELECT p.id FROM billing.payment p, at WHERE p.provider = at.provider AND p.provider_ref = ANY($2)
         UNION ALL SELECT p.id FROM billing.payment p, at WHERE p.id = ANY($3) AND p.provider = at.provider
         UNION ALL SELECT r.payment_id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id, at WHERE p.provider = at.provider AND (r.id = $4 OR r.provider_ref = $5)
         UNION ALL SELECT d.payment_id FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id, at WHERE p.provider = at.provider AND d.provider_ref = $6 LIMIT 1",
    )
    .bind(account)
    .bind(payments)
    .bind(ids)
    .bind(refund.0)
    .bind(refund.1)
    .bind(dispute)
    .fetch_optional(tx)
    .await?)
}

/// Whether news is about something that Harbor asked for or keeps.
pub(super) async fn is_ours(tx: &mut PgConnection, account: Uuid, notice: &Notice) -> Result<bool> {
    if named(tx, account, &notice.about, &notice.seen).await?.is_some() {
        return Ok(true);
    }
    let same = same_place(tx, account).await?;
    let (sql, name, id) = match &notice.about {
        // The payments an earlier system took are kept here too.
        About::Dispute { payment_ref, .. } | About::Warned { payment_ref, .. } => (
            "SELECT EXISTS (SELECT 1 FROM billing.old_payment o JOIN billing.provider_account v ON v.provider = o.provider WHERE v.id = ANY($1) AND o.payment_ref = $2 AND $3::uuid IS NULL)",
            Some(payment_ref),
            None,
        ),
        About::Gone { token, .. } | About::Renewed { token, .. } => (
            "SELECT EXISTS (SELECT 1 FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN billing.provider_account v ON v.club_id = a.club_id AND v.provider = m.provider
               WHERE v.id = ANY($1) AND m.token_ref = $2 AND $3::uuid IS NULL)",
            Some(token),
            None,
        ),
        About::Stored { reference, .. } => {
            ("SELECT EXISTS (SELECT 1 FROM billing.method_setup WHERE provider_account_id = ANY($1) AND $2::text IS NULL AND id = $3)", None, Some(*reference))
        }
        About::Charge { .. } | About::Refund { .. } | About::Unknown => return Ok(false),
        _ => return Ok(true),
    };
    Ok(sqlx::query_scalar(sql).bind(&same).bind(name).bind(id).fetch_one(tx).await?)
}

/// Whether a notice says something about payment `pay` that Harbor does not have. While a payment has no answer, Harbor asks for
/// it by itself, and nothing else is taken meanwhile.
async fn says_more(tx: &mut PgConnection, pay: &Pay, about: &About) -> Result<bool> {
    let state = pay.state.as_str();
    Ok(match about {
        About::Dispute { state, amount_minor: ..=0, .. } if state == ANSWERED => false,
        About::Charge { outcome, .. } => match outcome {
            _ if ["sent", "unknown"].contains(&state) => false,
            Outcome::Paid { .. } => state != "paid",
            Outcome::Declined { .. } => state != "declined",
            _ => false,
        },
        About::Refund { outcome: RefundOutcome::Accepted { .. }, .. } => false,
        About::Refund { reference, provider_ref, outcome } => {
            let is = if matches!(outcome, RefundOutcome::Done { .. }) { "done" } else { "failed" };
            !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM billing.refund WHERE payment_id = $1 AND (id = $2 OR provider_ref = $3) AND state = $4)",
            )
            .bind(pay.id)
            .bind(reference)
            .bind(provider_ref)
            .bind(is)
            .fetch_one(tx)
            .await?
        }
        _ => true,
    })
}

pub(super) const NOT_READ: &str = "The provider said something about this payment that Harbor could not act on. Look at it at the provider.";

/// What nobody could act on, although it names a payment of Harbor, is never left lying quietly. The card is charged no more by
/// itself until somebody at the club of the payment has looked. It is said once for each notice.
async fn unread(tx: &mut PgConnection, account: Uuid, notice: &str, about: &About, seen: &Seen) -> Result<bool> {
    let Some(payment) = named(tx, account, about, seen).await? else { return Ok(false) };
    let (payer, pay) = held(tx, payment).await?;
    if !says_more(tx, &pay, about).await? {
        return Ok(false);
    }
    let kind: Option<String> = sqlx::query_scalar(
        "UPDATE billing.provider_notice SET payment_id = $3 WHERE provider_account_id = $1 AND notice_id = $2 AND payment_id IS NULL AND outcome = ANY($4) RETURNING kind",
    )
    .bind(account)
    .bind(notice)
    .bind(payment)
    .bind(KEPT)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(kind) = kind else { return Ok(false) };
    // A refusal holds the card only at its own club, and with news about it money may have moved.
    let waits: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment_failure WHERE payment_id = $1 AND lifted_at IS NULL AND next IN ('person', 'stop') AND kind <> 'refused')",
    )
            .bind(payment)
            .fetch_one(&mut *tx)
            .await?;
    if !waits {
        failures::note(tx, &pay, failures::Heard { kind: "news", code: &kind, answer_by: None }).await?;
    }
    sqlx::query("UPDATE billing.payment SET look = concat_ws(' ', nullif(replace(coalesce(look, ''), $2, ''), ''), $2), version = version + 1 WHERE id = $1")
        .bind(payment)
        .bind(NOT_READ)
        .execute(&mut *tx)
        .await?;
    let actor = provider_said(tx, Some(account)).await?;
    audit(tx, &actor, "payment.news_not_read", ("payment", payment), payer.person_id, None, Some(json!({ "reason": kind }))).await?;
    Ok(true)
}

/// Takes the mark for news off a payment, once it has been read or somebody has looked at it.
pub(super) async fn news_is_read(tx: &mut PgConnection, payment: Uuid) -> Result<()> {
    sqlx::query("UPDATE billing.payment SET look = nullif(btrim(replace(look, $2, '')), ''), version = version + 1 WHERE id = $1 AND position($2 IN look) > 0")
        .bind(payment)
        .bind(NOT_READ)
        .execute(tx)
        .await?;
    Ok(())
}

/// Lets go of a card that was only held for news which has been read since.
async fn read_after_all(tx: &mut PgConnection, account: Uuid, notice: &str) -> Result<()> {
    let payment: Option<Uuid> = sqlx::query_scalar(
        "WITH was AS (SELECT payment_id FROM billing.provider_notice WHERE provider_account_id = $1 AND notice_id = $2 AND payment_id IS NOT NULL)
         UPDATE billing.provider_notice n SET payment_id = NULL FROM was WHERE n.provider_account_id = $1 AND n.notice_id = $2 AND n.payment_id IS NOT NULL RETURNING was.payment_id",
    )
    .bind(account)
    .bind(notice)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(payment) = payment else { return Ok(()) };
    let more: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_notice WHERE payment_id = $1 AND outcome <> 'answered')")
        .bind(payment)
        .fetch_one(&mut *tx)
        .await?;
    if more {
        return Ok(());
    }
    news_is_read(tx, payment).await?;
    sqlx::query(
        "UPDATE billing.payment_failure SET lifted_at = now(), lifted_by = $2, lifted_why = 'What the provider said was read later.', updated_at = now()
         WHERE payment_id = $1 AND kind = 'news' AND lifted_at IS NULL",
    )
    .bind(payment)
    .bind(harbor())
    .execute(tx)
    .await?;
    Ok(())
}

/// Whether news about payment `p` that Harbor could not act on still waits for somebody. The text on the payment can be replaced meanwhile, this cannot.
const NEWS_WAITS: &str = "EXISTS (SELECT 1 FROM billing.provider_notice n JOIN billing.payment_failure f ON f.payment_id = n.payment_id WHERE n.payment_id = p.id AND n.outcome <> 'answered' AND f.lifted_at IS NULL AND f.next IN ('person', 'stop'))";

/// Sets off the alarm while a notice about a payment could not be acted on and nobody has looked.
pub async fn left_unread(app: &App) -> Result<()> {
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing.provider_notice n JOIN billing.payment_failure f ON f.payment_id = n.payment_id WHERE n.outcome <> 'answered' AND f.lifted_at IS NULL AND f.next IN ('person', 'stop')",
    )
    .fetch_one(&app.pool)
    .await?;
    if left == 0 { Ok(()) } else { Err(Error::Broken(anyhow::anyhow!("{left} notices name a payment and could not be acted on"))) }
}

/// Acts on what the lines of a payout say, as on a notice that says the same.
pub(crate) fn told_by_payout<'a>(tx: &'a mut PgConnection, account: Uuid, about: &'a About) -> Pin<Box<dyn Future<Output = Result<&'static str>> + Send + 'a>> {
    Box::pin(act_on(tx, account, about, None))
}

/// `at` is when it happened, by the provider's clock.
async fn act_on(tx: &mut PgConnection, account: Uuid, about: &About, at: Option<DateTime<Utc>>) -> Result<&'static str> {
    let (same, at) = (same_place(tx, account).await?, at.map(as_kept));
    match about {
        About::Charge { reference, provider_ref, outcome } => {
            // Only a payment made through this same account, so one club cannot speak for another.
            let ours: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM billing.payment WHERE provider_account_id = ANY($2) AND (id = $1 OR provider_ref = $3) ORDER BY coalesce(provider_ref = $3, false) DESC LIMIT 1",
            )
            .bind(reference)
            .bind(&same)
            .bind(provider_ref)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(id) = ours else { return Ok("not_ours") };
            Box::pin(charge_said(tx, id, &Said::Charge(outcome.clone()))).await?;
        }
        About::Refund { reference, provider_ref, outcome } => {
            let ours: Option<Uuid> = sqlx::query_scalar(
                "SELECT r.id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.provider_account_id = ANY($1) AND (r.id = $2 OR r.provider_ref = $3) LIMIT 1",
            )
            .bind(&same)
            .bind(reference)
            .bind(provider_ref)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(id) = ours else { return Ok("not_ours") };
            Box::pin(refund_said(tx, id, &Said::Refund(outcome.clone()))).await?;
        }
        About::Dispute { payment_ref, provider_ref, amount_minor, state, reason, code, answer_by } => {
            let back = TakenBack {
                provider_ref,
                amount: *amount_minor,
                state,
                reason: reason.as_deref(),
                code: code.as_deref().unwrap_or("disputed"),
                answer_by: *answer_by,
                by: None,
                at,
            };
            if *amount_minor <= 0 && state == ANSWERED {
                // It opens nothing by itself.
                return Ok(if meant(tx, &same, payment_ref, Some(provider_ref)).await?.is_some() { ANSWERED } else { "left_out" });
            }
            if *amount_minor <= 0 {
                return Ok("waiting");
            }
            let ours = meant(tx, &same, payment_ref, Some(provider_ref)).await?;
            if ours.is_none() && history::disputed(tx, account, payment_ref, back).await? {
                return Ok("history");
            }
            // The payment itself may not have been heard of yet.
            let Some((id, _)) = ours.filter(|o| o.1 == "paid") else { return Ok("waiting") };
            let (payer, pay) = held(tx, id).await?;
            dispute_said(tx, &payer, &pay, back).await?;
            if state == ANSWERED {
                return Ok(ANSWERED);
            }
        }
        About::Warned { payment_ref, kind, code, answer_by } => {
            let ours = meant(tx, &same, payment_ref, None).await?;
            if ours.is_none() && history::warned(tx, account, payment_ref, kind).await? {
                return Ok("history");
            }
            let Some((id, _)) = ours.filter(|o| o.1 == "paid") else { return Ok("waiting") };
            let (payer, pay) = held(tx, id).await?;
            warned(tx, &payer, &pay, kind, code.as_deref().unwrap_or("disputed"), *answer_by).await?;
        }
        About::ReportElsewhere { .. } => return Ok(REPORT_ELSEWHERE),
        About::WhichCard { reference } => {
            sqlx::query("UPDATE billing.method_setup SET state = 'failed', failure = $2, updated_at = now() WHERE id = $1 AND state IN ('asked', 'ready')")
                .bind(reference)
                .bind("The provider has several ways to pay for this person and did not say which is the new one.")
                .execute(tx)
                .await?;
            return Ok("which_card");
        }
        About::Stored { reference, token, payer, kind, label, expires_on, same_account, at, current } => {
            let outcome = stored(tx, account, *reference, token, payer.as_deref(), kind, label, *expires_on, *at, current.as_deref()).await?;
            if let Some(same) = same_account {
                sqlx::query("UPDATE billing.payment_method SET same_account = $2 WHERE id = (SELECT method_id FROM billing.method_setup WHERE id = $1)")
                    .bind(reference)
                    .bind(same)
                    .execute(&mut *tx)
                    .await?;
            }
            return Ok(outcome);
        }
        About::Gone { token, payer } => return gone(tx, account, token, payer.as_deref()).await,
        About::Renewed { token, label, last_four, expires_on } => return renewed(tx, &same, token, label.as_deref(), last_four.as_deref(), *expires_on).await,
        About::NewDetails { payment_ref, payer, code } => return new_details(tx, &same, payment_ref.as_deref(), payer.as_deref(), code).await,
        // Its rows were taken one by one.
        About::Disputes(_) => return Ok("taken"),
        About::Payouts(payouts) => matching::arrived(tx, account, payouts, payouts.iter().map(|p| p.arrived_on).max()).await?,
        About::PayoutReady | About::Other => return Ok("not_needed"),
        About::Unknown => return Ok("unknown"),
    }
    Ok("taken")
}

/// Acts on what was heard of a payment before it was known to be paid. Says whether there was anything.
async fn waiting(tx: &mut PgConnection, account: Uuid, provider_ref: &str, payment: Option<Uuid>) -> Result<bool> {
    let same = same_place(tx, account).await?;
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT provider_account_id, notice_id FROM billing.provider_notice WHERE provider_account_id = ANY($1) AND outcome IN ('waiting', 'left_out') AND coalesce(about -> 'dispute' ->> 'payment_ref', about -> 'warned' ->> 'payment_ref') IN ($2, $3::text) ORDER BY received_at, notice_id",
    )
    .bind(&same)
    .bind(provider_ref)
    .bind(payment)
    .fetch_all(&mut *tx)
    .await?;
    let mut read = false;
    for (account, id) in rows {
        read |= read_again(tx, account, &id).await?;
    }
    Ok(read)
}

/// Reads a notice once more that could not be acted on, when the payment it names is known. Read twice it counts once.
async fn read_again(tx: &mut PgConnection, account: Uuid, notice: &str) -> Result<bool> {
    let kept: Option<(Value, Option<Value>)> = sqlx::query_as(
        "SELECT about, seen FROM billing.provider_notice WHERE provider_account_id = $1 AND notice_id = $2 AND outcome = ANY($3) AND about IS NOT NULL",
    )
    .bind(account)
    .bind(notice)
    .bind(KEPT)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((about, seen)) = kept else { return Ok(false) };
    // One that cannot be read holds nothing up. It stays on the list for a person.
    let Ok(about) = serde_json::from_value::<About>(about) else { return Ok(false) };
    let seen: Seen = seen.and_then(|s| serde_json::from_value(s).ok()).unwrap_or_default();
    let Some(payment) = named(tx, account, &about, &seen).await? else { return Ok(false) };
    let (_, pay) = held(tx, payment).await?;
    // What was heard of an earlier system's payment may be settled there already, so a person decides.
    if pay.cause == "history" {
        return Ok(false);
    }
    // Whoever held the payer before may have acted on it.
    let was: Option<String> =
        sqlx::query_scalar("SELECT outcome FROM billing.provider_notice WHERE provider_account_id = $1 AND notice_id = $2 AND outcome = ANY($3) FOR UPDATE")
            .bind(account)
            .bind(notice)
            .bind(KEPT)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(was) = was else { return Ok(false) };
    let outcome = Box::pin(act_on(tx, account, &about, seen.at)).await?;
    if KEPT.contains(&outcome) {
        // Harbor may have learned the same in another way meanwhile.
        if !says_more(tx, &pay, &about).await? {
            read_after_all(tx, account, notice).await?;
            return Ok(false);
        }
        if was == "left_out" {
            sqlx::query("UPDATE billing.provider_notice SET outcome = $3 WHERE provider_account_id = $1 AND notice_id = $2")
                .bind(account)
                .bind(notice)
                .bind(outcome)
                .execute(&mut *tx)
                .await?;
        }
        return unread(tx, account, notice, &about, &seen).await;
    }
    read_after_all(tx, account, notice).await?;
    sqlx::query(
        "UPDATE billing.provider_notice SET outcome = $3, about = CASE WHEN $3 = 'answered' THEN about END, seen = NULL WHERE provider_account_id = $1 AND notice_id = $2",
    )
    .bind(account)
    .bind(notice)
    .bind(outcome)
    .execute(&mut *tx)
    .await?;
    if outcome == ANSWERED {
        was_answered(tx, account, notice, &about, &seen).await?;
    }
    Ok(true)
}

/// Two notices about one payment can be saved in the same moment, and neither sees the other. So each looks
/// once more when it is saved, and the later one finds both. What this misses is left to the daily work.
async fn look_again(app: &App, account: Uuid, heard: Again<'_>, until: Until) -> bool {
    let done = until.written(|wait| async move {
        let mut tx = app.pool.begin().await?;
        at_most(&mut tx, wait).await?;
        let read = match heard {
            Again::Paid { provider_ref, payment } => waiting(&mut tx, account, provider_ref, payment).await?,
            Again::Waits(notice) => read_again(&mut tx, account, notice).await?,
        };
        if read {
            stop_what_is_wrong(app, &mut tx, None).await?;
        }
        tx.commit().await?;
        Ok::<_, Error>(())
    });
    match done.await {
        Ok(()) => true,
        Err(e) => {
            tracing::error!(%account, error = %e, "a payment notice that waits could not be read again");
            false
        }
    }
}

#[derive(Clone, Copy)]
enum Again<'a> {
    Paid { provider_ref: &'a str, payment: Option<Uuid> },
    Waits(&'a str),
}

/// Reads every notice once more that could not be acted on and names a payment that is known. Trouble with one does not hold up the
/// others. Those of payments nobody here made only get more, so they are left out by one question, and after 90 days for good.
pub async fn left_waiting(app: &App) -> Result<()> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT n.provider_account_id, n.notice_id FROM billing.provider_notice n JOIN billing.provider_account a ON a.id = n.provider_account_id,
         LATERAL (SELECT coalesce(n.about #>> '{charge,provider_ref}', n.about #>> '{dispute,payment_ref}', n.about #>> '{warned,payment_ref}', n.seen ->> 'payment_ref') AS payment,
           regexp_replace(n.about #>> '{dispute,provider_ref}', '(-second)+$', '') AS dispute, n.about #>> '{refund,provider_ref}' AS refund, (n.about #>> '{refund,reference}')::uuid AS refund_id) r,
         LATERAL (SELECT coalesce((n.about #>> '{charge,reference}')::uuid, CASE WHEN r.payment ~* '^[0-9a-f]{8}(-?[0-9a-f]{4}){3}-?[0-9a-f]{12}$' THEN r.payment::uuid END) AS id) i
         WHERE n.outcome IN ('waiting', 'not_ours', 'other_club', 'unknown', 'left_out') AND (n.outcome IN ('waiting', 'other_club') OR n.received_at > now() - interval '90 days') AND n.about IS NOT NULL AND (
           EXISTS (SELECT 1 FROM billing.payment p WHERE p.provider = a.provider AND p.provider_ref = r.payment)
           OR EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = i.id)
           OR r.dispute IN (SELECT provider_ref FROM billing.dispute)
           OR EXISTS (SELECT 1 FROM billing.refund f WHERE f.id = r.refund_id)
           OR r.refund IN (SELECT provider_ref FROM billing.refund))
         ORDER BY n.received_at, n.notice_id",
    )
    .fetch_all(&app.pool)
    .await?;
    let mut left = 0;
    for (account, notice) in rows {
        if !look_again(app, account, Again::Waits(&notice), Until::request()).await {
            left += 1;
        }
    }
    app.publish().await;
    if left == 0 { Ok(()) } else { Err(Error::Broken(anyhow::anyhow!("{left} payment notices could not be read"))) }
}

/// A stored way to pay was found or used where this club collects.
pub(crate) async fn works_here(tx: &mut PgConnection, method: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE billing.payment_method m SET works_at = billing.place(a.club_id, m.provider, m.kind) FROM billing.account a
         WHERE m.id = $1 AND a.id = m.account_id AND m.works_at IS DISTINCT FROM billing.place(a.club_id, m.provider, m.kind)",
    )
    .bind(method)
    .execute(tx)
    .await?;
    Ok(())
}

/// Ends a way to pay that the provider no longer has, at every club that has it.
async fn gone(tx: &mut PgConnection, account: Uuid, token: &str, payer: Option<&str>) -> Result<&'static str> {
    let rows: Vec<(Uuid, Uuid, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT m.id, m.account_id, m.label FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN billing.provider_account p ON p.club_id = a.club_id AND p.provider = m.provider
         WHERE p.id = ANY($1) AND m.token_ref = $2 AND ($3::text IS NULL OR m.payer_ref IS NULL OR m.payer_ref = $3) AND m.ended_at IS NULL ORDER BY m.account_id, m.id",
    )
    .bind(same_place(tx, account).await?)
    .bind(token)
    .bind(payer)
    .fetch_all(&mut *tx)
    .await?;
    let actor = provider_said(tx, Some(account)).await?;
    if rows.is_empty() {
        return Ok("not_needed");
    }
    let mut payers = Vec::new();
    for (_, account, _) in &rows {
        payers.push(hold(tx, *account).await?);
    }
    for ((id, account, label), payer) in rows.into_iter().zip(payers) {
        sqlx::query(
            "UPDATE billing.payment_method SET is_default = false, ended_at = now(), proof = 'not_found', version = version + 1, updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        audit(tx, &actor, "payment_method.ended", ("account", account), payer.person_id, None, Some(json!({ "label": label, "with_id": id }))).await?;
        event(tx, &actor, "payment_method.ended", ("account", account), 1, json!({ "payment_method_id": id })).await?;
    }
    Ok("taken")
}

/// A stored card was replaced by the network. It stays the same way to pay, with its history.
async fn renewed(
    tx: &mut PgConnection,
    same: &[Uuid],
    token: &str,
    label: Option<&str>,
    last_four: Option<&str>,
    expires_on: Option<NaiveDate>,
) -> Result<&'static str> {
    let changed: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "UPDATE billing.payment_method m SET label = coalesce($3, m.label), last_four = coalesce($4, m.last_four), expires_on = coalesce($5, m.expires_on),
           finished = CASE WHEN m.finished_cause = 'expired' AND $5 > platform.today(a.club_id) THEN NULL ELSE m.finished END,
           finished_cause = CASE WHEN m.finished_cause = 'expired' AND $5 > platform.today(a.club_id) THEN NULL ELSE m.finished_cause END, version = m.version + 1, updated_at = now()
         FROM billing.account a JOIN billing.provider_account p ON p.club_id = a.club_id
         WHERE a.id = m.account_id AND p.id = ANY($1) AND p.provider = m.provider AND m.token_ref = $2 AND m.ended_at IS NULL
           AND ($5::date IS NULL OR m.expires_on IS NULL OR $5 >= m.expires_on) RETURNING m.id, m.account_id, a.person_id",
    )
    .bind(same)
    .bind(token)
    .bind(label)
    .bind(last_four)
    .bind(expires_on)
    .fetch_all(&mut *tx)
    .await?;
    let actor = provider_said(tx, same.first().copied()).await?;
    for (method, account, person) in &changed {
        audit(tx, &actor, "payment_method.renewed", ("account", *account), *person, None, Some(json!({ "with_id": method, "expires_on": expires_on }))).await?;
        event(tx, &actor, "payment_method.renewed", ("account", *account), 1, json!({ "payment_method_id": method })).await?;
    }
    Ok(if changed.is_empty() { "not_needed" } else { "taken" })
}

/// The bank knows an account under new details. It is no failure, and only the payer can store
/// them, so they are asked to. The provider may have taken the new ones over by itself.
async fn new_details(tx: &mut PgConnection, same: &[Uuid], payment_ref: Option<&str>, payer: Option<&str>, code: &str) -> Result<&'static str> {
    let code: String = code.chars().take(20).collect();
    let changed: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "UPDATE billing.payment_method m SET new_details = $4, version = m.version + 1, updated_at = now() WHERE m.kind = 'bank' AND m.ended_at IS NULL
           AND (m.id = ANY (billing.same_card((SELECT method_id FROM billing.payment WHERE provider_account_id = ANY($1) AND provider_ref = $2 LIMIT 1)))
             OR (m.payer_ref = $3 AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE provider_account_id = ANY($1) AND provider_ref = $2)
               AND EXISTS (SELECT 1 FROM billing.account a JOIN billing.provider_account p ON p.club_id = a.club_id WHERE a.id = m.account_id AND p.id = ANY($1) AND p.provider = m.provider)))
         RETURNING m.id, m.account_id, (SELECT person_id FROM billing.account WHERE id = m.account_id)",
    )
    .bind(same)
    .bind(payment_ref)
    .bind(payer)
    .bind(&code)
    .fetch_all(&mut *tx)
    .await?;
    let actor = provider_said(tx, same.first().copied()).await?;
    for (method, account, person) in &changed {
        audit(tx, &actor, "payment_method.new_details", ("account", *account), *person, None, Some(json!({ "with_id": method, "code": code }))).await?;
        event(tx, &actor, "payment_method.new_details", ("account", *account), 1, json!({ "payment_method_id": method })).await?;
    }
    Ok(if changed.is_empty() { "not_ours" } else { "taken" })
}

/// Money that was taken back, or is about to be.
#[derive(Clone, Copy)]
pub(crate) struct TakenBack<'a> {
    pub provider_ref: &'a str,
    pub amount: i64,
    /// `open`, `won` or `lost`. `back` when the money returned and the bank can still object,
    /// `lost_again` when it had returned before it was lost, `ended` when only the time to
    /// answer is over, and `answered` when the bank has the answer and has not decided.
    pub state: &'a str,
    pub reason: Option<&'a str>,
    pub code: &'a str,
    /// Until when the provider takes an answer, if it says so.
    pub answer_by: Option<DateTime<Utc>>,
    /// Who said so, when it was not the provider.
    pub by: Option<&'a Value>,
    /// When it happened, by the provider's clock. None when nobody said.
    pub at: Option<DateTime<Utc>>,
}

impl TakenBack<'_> {
    /// What the dispute is after this: `open`, `won` or `lost`.
    pub(crate) fn outcome(&self) -> &str {
        match self.state {
            "back" => "won",
            "ended" | "lost_again" => "lost",
            ANSWERED => "open",
            state => state,
        }
    }
}

/// Somebody asks about a payment before any money has left. From then on nothing is charged by
/// itself, unless it is a bank debit on its way back that may be sent again.
async fn warned(tx: &mut PgConnection, payer: &Payer, pay: &Pay, kind: &str, code: &str, answer_by: Option<DateTime<Utc>>) -> Result<()> {
    if !["inquiry", "fraud_report", "incoming"].contains(&kind) || (pay.how == "bank" && kind == "incoming" && cause("bank", code).next() == Next::Again) {
        return Ok(());
    }
    // One that comes after the money had left says nothing new.
    let left: Option<i32> = sqlx::query_scalar("SELECT 1 FROM billing.dispute WHERE payment_id = $1 LIMIT 1").bind(pay.id).fetch_optional(&mut *tx).await?;
    if left.is_some() {
        return Ok(());
    }
    if kind == "inquiry" && failures::asked_already(tx, pay.id).await? {
        return failures::answer_until(tx, pay.id, answer_by).await;
    }
    failures::note(tx, pay, failures::Heard { kind, code, answer_by }).await?;
    let look = match kind {
        "inquiry" => "The bank asks about this payment. Answer it at the provider before the deadline.",
        "fraud_report" => "The card holder told the bank that this payment was fraud. Consider giving it back before it is disputed.",
        _ => "The bank is about to take this payment back.",
    };
    note(tx, pay.id, Some(look)).await?;
    let actor = provider_said(tx, pay.provider_account_id).await?;
    let about = json!({ "kind": kind, "amount_minor": pay.amount_minor, "currency": pay.currency });
    audit(tx, &actor, "payment.questioned", ("payment", pay.id), payer.person_id, None, Some(about)).await?;
    event(tx, &actor, "payment.questioned", ("payment", pay.id), pay.version + 1, json!({ "account_id": payer.id, "kind": kind })).await
}

pub(crate) fn dispute_said<'a>(tx: &'a mut PgConnection, payer: &'a Payer, pay: &'a Pay, back: TakenBack<'a>) -> BoxFuture<'a, Result<()>> {
    Box::pin(take_back(tx, payer, pay, back))
}

async fn take_back(tx: &mut PgConnection, payer: &Payer, pay: &Pay, back: TakenBack<'_>) -> Result<()> {
    let TakenBack { provider_ref, amount, state: said, reason: why, code, .. } = back;
    if amount <= 0 || !["open", "won", "lost", "back", "ended", "lost_again", ANSWERED].contains(&said) {
        return Ok(());
    }
    let state = back.outcome();
    let taken = pay.taken_minor.unwrap_or(0);
    let club = settings::club(tx, pay.club_id).await?;
    let actor = match back.by {
        Some(person) => person.clone(),
        None => provider_said(tx, pay.provider_account_id).await?,
    };
    let all = disputes(tx, pay.id).await?;
    let before = all.iter().find(|d| d.provider_ref == provider_ref);
    let mut unsure = false;
    if back.by.is_none() {
        match order(tx, pay.id, &back, before).await? {
            Order::Older => return Ok(()),
            Order::Later => {}
            Order::Unknown => unsure = true,
        }
    }
    let counted: i64 = all.iter().filter(|d| d.state != "won").map(|d| d.counted_minor).sum();
    let was_twice = still_twice(tx, pay.id).await?.is_some();
    let mut owed_again = false;
    let mut look: Option<String> = None;
    // The provider has the last word over what somebody here recorded.
    let recorded = match before {
        Some(d) if back.by.is_none() && d.state != "open" => recorded_by(tx, d).await?,
        _ => None,
    };
    unsure &= recorded.is_none();
    let only_recorded = said == "ended" && recorded.is_some() && failures::is_recorded(tx, pay.id).await?;
    let again = format!("{provider_ref}-second");
    let known = all.iter().find(|d| d.provider_ref == again);
    if state == "open" && before.is_some_and(|d| d.state == "open") {
        failures::answer_until(tx, pay.id, back.answer_by).await?;
    }
    match before {
        // Lost, as the provider had said against what was recorded, and then won.
        Some(d) if d.state == "won" && state == "won" && recorded.is_some() && known.is_some_and(|k| k.state == "lost") => {
            return Box::pin(dispute_said(tx, payer, pay, TakenBack { provider_ref: &again, ..back })).await;
        }
        // From here on it is the word of the provider, and only that the time to answer is over takes nothing back.
        Some(d) if d.state == "won" && state == "won" && recorded.is_some() => return failures::confirmed(tx, pay.id).await,
        // Won for good, after the money had come back already.
        Some(d) if d.state == "won" && said == "won" => return failures::over(tx, pay.id, "The dispute was won.").await,
        // The bank objected after the money had come back, so it leaves a second time.
        Some(d) if d.state == "won" && (["lost", "lost_again"].contains(&said) || only_recorded) && !provider_ref.ends_with("-second") => {
            let state = if said == "ended" { "lost" } else { said };
            Box::pin(dispute_said(tx, payer, pay, TakenBack { provider_ref: &again, state, ..back })).await?;
            if let (Some(recorded), None) = (recorded, known) {
                sqlx::query("UPDATE billing.payment SET look = concat_ws(' ', $2, look) WHERE id = $1")
                    .bind(pay.id)
                    .bind(format!("{recorded} The provider says lost."))
                    .execute(&mut *tx)
                    .await?;
            }
            if unsure {
                which_was_last(tx, pay.id).await?;
            }
            return Ok(());
        }
        // The same news again, after it has been counted.
        Some(d) if d.state == "won" && said == "ended" && known.is_some() => return Ok(()),
        Some(d) if d.state == "won" && said == "ended" => {
            let ran_out = "The time to answer the dispute ran out after the money had come back. Nothing was changed. See at the provider how it ended.";
            return note(tx, pay.id, Some(ran_out)).await;
        }
        // Every payment is collected, and that is only news after it had failed.
        None if state == "won" && provider_ref.starts_with("capture:") => return Ok(()),
        // The money is there after all, although it had been given up and is owed again.
        Some(d) if d.state == "lost" && state == "won" && !d.taken_again => {
            sqlx::query("UPDATE billing.dispute SET state = 'won', updated_at = now() WHERE id = $1").bind(d.id).execute(&mut *tx).await?;
            if d.counted_minor == 0 {
                return Ok(());
            }
            let there = there_after_all(tx, &club, payer, pay, d).await?;
            look = Some(recorded.map_or(there.clone(), |recorded| format!("{recorded} The provider says won. {there}")));
        }
        Some(d) if d.state == "lost" && said == "lost_again" => {
            sqlx::query("UPDATE billing.dispute SET taken_again = true, updated_at = now() WHERE id = $1").bind(d.id).execute(&mut *tx).await?;
            return Ok(());
        }
        Some(d) if d.state == "open" && state == "open" && why == Some(MISSING) => {
            sqlx::query("UPDATE billing.dispute SET reason = $2, updated_at = now() WHERE id = $1").bind(d.id).bind(why).execute(&mut *tx).await?;
            return Ok(());
        }
        // The end of a dispute is the end. A late notice that it was opened changes nothing.
        Some(d) if d.state != "open" || state == "open" => return Ok(()),
        Some(d) => {
            sqlx::query("UPDATE billing.dispute SET state = $2, reason = coalesce($3, reason), taken_again = $4, updated_at = now() WHERE id = $1")
                .bind(d.id)
                .bind(state)
                .bind(why)
                .bind(said == "lost_again")
                .execute(&mut *tx)
                .await?;
            if d.counted_minor > 0 {
                over_now(tx, &club, payer, pay, d.id, d.counted_minor, (state, back.by)).await?;
                owed_again = state == "lost";
                if state == "won" && provider_ref.starts_with(NOT_COLLECTED) {
                    let kept = ledger::credit(tx, payer.id).await?.min(d.counted_minor);
                    look = if kept > 0 {
                        taken_since(tx, pay, d, None, kept).await?.map(|since| format!("The provider collected this after all{since}"))
                    } else {
                        None
                    };
                }
            }
            if state == "lost" {
                owed_again |= first_is_lost(tx, &club, payer, pay, &all, d.same_as, d.amount_minor).await?;
            }
        }
        None => {
            // Above what was taken it is one that is known already, under a second name.
            let known = all.iter().filter(|d| d.state != "won" && d.counted_minor > 0).max_by_key(|d| (d.amount_minor == amount, d.state == "open"));
            let same = known.filter(|_| amount > taken - counted);
            let counts = if same.is_some() { 0 } else { amount.min(taken - counted).max(0) };
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, counted_minor, same_as, taken_again, reason, state, said_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)")
                .bind(id)
                .bind(pay.id)
                .bind(provider_ref)
                .bind(amount)
                .bind(counts)
                .bind(same.map(|d| d.id))
                .bind(said == "lost_again")
                .bind(why)
                .bind(state)
                .bind(back.at)
                .execute(&mut *tx)
                .await?;
            if counts > 0 {
                money_left(tx, &club, pay, id, counts).await?;
                if state != "open" {
                    over_now(tx, &club, payer, pay, id, counts, (state, back.by)).await?;
                    owed_again = state == "lost";
                }
            }
            if state == "lost" {
                owed_again |= first_is_lost(tx, &club, payer, pay, &all, same.map(|d| d.id), amount).await?;
            }
            if state != "won" && same.map_or(counts, |d| d.amount_minor) != amount {
                look = Some(format!(
                    "The provider says that {} of this payment was taken back. That does not fit with the {} that was paid and what was taken back before, so it was not counted in full. Look at it at the provider.",
                    harbor_core::money::format(amount, &pay.currency),
                    harbor_core::money::format(taken, &pay.currency)
                ));
            }
        }
    }
    if said == "won" {
        failures::over(tx, pay.id, "The dispute was won.").await?;
    } else if state != "won" {
        let kind = if pay.how == "bank" && state == "lost" { "returned" } else { "dispute" };
        failures::note(tx, pay, failures::Heard { kind, code, answer_by: back.answer_by }).await?;
    }
    if state == "won" && next_counts(tx, &club, payer, pay).await? {
        failures::note(tx, pay, failures::Heard { kind: "dispute", code: "disputed", answer_by: None }).await?;
        owed_again = true;
        look = Some("This payment was taken back.".into());
    }
    let refund = both_ways(tx, pay.id).await?.filter(|look| state == "lost" || (state == "open" && *look == MAY_BE_TWICE));
    let look = look.or_else(|| refund.map(String::from)).or_else(|| {
        let words = match state {
            "won" => return None,
            "open" if provider_ref.starts_with("capture:") => failures::NOT_COLLECTED,
            "open" => "The card holder disputes this payment.",
            _ if provider_ref.starts_with("cancelled:") => "This payment was cancelled at the provider, so nothing was taken and it is owed again.",
            _ => "This payment was taken back.",
        };
        Some(words.into())
    });
    note(tx, pay.id, look.as_deref()).await?;
    if unsure {
        which_was_last(tx, pay.id).await?;
    }
    audit(tx, &actor, &format!("dispute.{state}"), ("payment", pay.id), payer.person_id, None, Some(json!({ "amount_minor": amount, "reason": why }))).await?;
    event(tx, &actor, &format!("dispute.{state}"), ("payment", pay.id), pay.version + 1, json!({ "account_id": payer.id })).await?;
    if let Some(account) = pay.provider_account_id {
        matching::learned(tx, account, provider_ref).await?;
        if let Some(payment) = provider_ref.strip_prefix("returned:") {
            matching::learned(tx, account, &format!("{NOT_COLLECTED}{payment}")).await?;
        }
    }
    // What the bank left of money that came twice waits for nobody any more, so it pays what is owed. News is never refused
    // because of a charge, so beside one the credit is left to the regular work.
    if was_twice && still_twice(tx, pay.id).await?.is_none() && !on_its_way(tx, payer.id).await? {
        pay_with_kept(tx, &club, payer, pay.id, &harbor()).await?;
        owed_again &= debts::overdue(tx, payer.id, club.today + Days::new(1)).await? > 0;
    }
    if owed_again { debts::open(tx, &club, payer.id).await } else { debts::look(tx, &club, payer.id).await }
}

enum Order {
    /// It happened before what is known already, and is only heard of now.
    Older,
    Later,
    /// Nobody can tell, and the two do not fit together.
    Unknown,
}

/// When something happened that a provider says, next to what it said before. News comes late and in any order, so only the
/// provider's clock counts. What is known by then is written down for the next one.
async fn order(tx: &mut PgConnection, payment: Uuid, back: &TakenBack<'_>, before: Option<&Dispute>) -> Result<Order> {
    let (state, capture) = (back.outcome(), back.provider_ref.starts_with(NOT_COLLECTED));
    if capture && state == "won" {
        sqlx::query("UPDATE billing.payment SET collected_at = greatest(collected_at, $2) WHERE id = $1 AND $2 IS NOT NULL")
            .bind(payment)
            .bind(back.at)
            .execute(&mut *tx)
            .await?;
    }
    let Some(d) = before else {
        if !capture || state == "won" {
            return Ok(Order::Later);
        }
        // Every payment is collected, and that opens no dispute, so it stands on the payment.
        let collected: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT collected_at FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&mut *tx).await?;
        return Ok(match (back.at, collected) {
            (Some(at), Some(then)) if at < then => Order::Older,
            (Some(at), Some(then)) if at == then => Order::Unknown,
            // A payout comes long after that.
            (None, Some(_)) if back.reason != Some(MISSING) => Order::Unknown,
            _ => Order::Later,
        });
    };
    let over = d.state != "open";
    if let (Some(at), Some(then)) = (back.at, d.said_at)
        && at < then
        && (over || capture)
    {
        return Ok(Order::Older);
    }
    let again = d.state == "won" && state == "lost";
    if !again && !(over && state == "open") {
        sqlx::query("UPDATE billing.dispute SET said_at = greatest(said_at, $2) WHERE id = $1 AND $2 IS NOT NULL")
            .bind(d.id)
            .bind(back.at)
            .execute(&mut *tx)
            .await?;
    }
    let known = matches!((back.at, d.said_at), (Some(at), Some(then)) if at > then);
    // The kind of the news says by itself that it came after the money was back.
    let unclear = (again && back.state == "lost") || (capture && d.state == "open" && state == "won");
    Ok(if unclear && !known { Order::Unknown } else { Order::Later })
}

const WHICH_WAS_LAST: &str = "The provider has said the opposite too, and Harbor can't tell which of the two came last. Look at the provider.";

async fn which_was_last(tx: &mut PgConnection, payment: Uuid) -> Result<()> {
    sqlx::query("UPDATE billing.payment SET look = concat_ws(' ', look, $2), version = version + 1 WHERE id = $1 AND strpos(coalesce(look, ''), $2) = 0")
        .bind(payment)
        .bind(WHICH_WAS_LAST)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether money of a payer may be moving at this moment. A page they have open is closed when less is owed.
async fn on_its_way(tx: &mut PgConnection, account: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = $1 AND (state = 'pending' OR (state IN ('sent', 'unknown') AND cause <> 'link')))
           OR EXISTS (SELECT 1 FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.account_id = $1 AND r.state IN ('sent', 'unknown'))",
    )
    .bind(account)
    .fetch_one(tx)
    .await?)
}

#[derive(FromRow)]
struct Dispute {
    id: Uuid,
    provider_ref: String,
    amount_minor: i64,
    /// What it moved. Nothing when it is another one under a second name.
    counted_minor: i64,
    state: String,
    same_as: Option<Uuid>,
    taken_again: bool,
    created_at: DateTime<Utc>,
    /// When the provider said what it is now, by its own clock.
    said_at: Option<DateTime<Utc>>,
}

async fn disputes(tx: &mut PgConnection, payment: Uuid) -> Result<Vec<Dispute>> {
    Ok(sqlx::query_as("SELECT id, provider_ref, amount_minor, counted_minor, state, same_as, taken_again, created_at, said_at FROM billing.dispute WHERE payment_id = $1 ORDER BY id FOR UPDATE")
        .bind(payment)
        .fetch_all(tx)
        .await?)
}

/// What somebody at the club recorded about the end of a dispute, and when. None when the provider said it.
async fn recorded_by(tx: &mut PgConnection, d: &Dispute) -> Result<Option<String>> {
    if d.provider_ref.starts_with(NOT_COLLECTED) {
        return Ok(None);
    }
    let said: Option<(String, NaiveDate)> = sqlx::query_as(
        "SELECT coalesce(e.actor ->> 'name', 'Somebody'), e.entry_date FROM billing.ledger_txn t JOIN billing.ledger_entry e ON e.txn_id = t.id
         WHERE t.kind = 'dispute_' || $1 AND t.source_id = $2 AND e.actor ->> 'kind' = 'staff' LIMIT 1",
    )
    .bind(&d.state)
    .bind(d.id)
    .fetch_optional(tx)
    .await?;
    Ok(said.map(|(who, on)| format!("{who} recorded {} on {}.", d.state, on.format("%b %-d"))))
}

/// Posts that the money left, while nobody knows yet for how long.
async fn money_left(tx: &mut PgConnection, club: &Club, pay: &Pay, id: Uuid, amount: i64) -> Result<()> {
    let actor = harbor();
    let p = Post {
        club: club.id,
        kind: "dispute_open",
        source: id,
        on: club.today,
        currency: &pay.currency,
        memo: "Taken back while it is disputed",
        actor: &actor,
    };
    post(tx, p, &[("disputes", None, amount), ("clearing", None, -amount)]).await
}

/// Posts how it ended for money that had left.
async fn over_now(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, id: Uuid, amount: i64, (state, by): (&str, Option<&Value>)) -> Result<()> {
    let actor = by.cloned().unwrap_or_else(harbor);
    let (kind, memo) = if state == "won" { ("dispute_won", "Dispute won") } else { ("dispute_lost", "Payment taken back, owed again") };
    let p = Post { club: club.id, kind, source: id, on: club.today, currency: &pay.currency, memo, actor: &actor };
    if state == "won" {
        return post(tx, p, &[("clearing", None, amount), ("disputes", None, -amount)]).await;
    }
    post(tx, p, &[("receivable", Some(payer.id), amount), ("disputes", None, -amount)]).await?;
    unsettle(tx, pay.id, amount, "dispute", id).await?;
    Ok(())
}

/// What is lost under its second name is lost under its first.
async fn first_is_lost(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, all: &[Dispute], first: Option<Uuid>, amount: i64) -> Result<bool> {
    let Some(d) = all.iter().find(|d| Some(d.id) == first && d.state == "open" && d.amount_minor == amount) else { return Ok(false) };
    sqlx::query("UPDATE billing.dispute SET state = 'lost', updated_at = now() WHERE id = $1").bind(d.id).execute(&mut *tx).await?;
    over_now(tx, club, payer, pay, d.id, d.counted_minor, ("lost", None)).await?;
    Ok(true)
}

/// Once money has come back, a taking that seemed to be the same one counts for itself. True when
/// that is owed again.
async fn next_counts(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay) -> Result<bool> {
    let all = disputes(tx, pay.id).await?;
    let mut room = pay.taken_minor.unwrap_or(0) - all.iter().filter(|d| d.state != "won").map(|d| d.counted_minor).sum::<i64>();
    let mut lost = false;
    for d in all.iter().filter(|d| d.state != "won" && d.counted_minor == 0) {
        if d.amount_minor > room {
            continue;
        }
        room -= d.amount_minor;
        sqlx::query("UPDATE billing.dispute SET counted_minor = amount_minor, same_as = NULL, updated_at = now() WHERE id = $1")
            .bind(d.id)
            .execute(&mut *tx)
            .await?;
        money_left(tx, club, pay, d.id, d.amount_minor).await?;
        if d.state == "lost" {
            over_now(tx, club, payer, pay, d.id, d.amount_minor, ("lost", None)).await?;
            lost = true;
        }
    }
    Ok(lost)
}

/// Puts money back that was owed again and is there after all. Says what a person has to know.
async fn there_after_all(tx: &mut PgConnection, club: &Club, payer: &Payer, pay: &Pay, d: &Dispute) -> Result<String> {
    let actor = harbor();
    let opened: Option<Uuid> =
        sqlx::query_scalar("SELECT invoice_id FROM billing.settlement WHERE source_id = $1 AND amount_minor < 0 ORDER BY amount_minor, id LIMIT 1")
            .bind(d.id)
            .fetch_optional(&mut *tx)
            .await?;
    let amount = d.counted_minor;
    let rest = put(tx, payer.id, amount, "dispute", d.id, opened).await?;
    let p = Post {
        club: club.id,
        kind: "there_after_all",
        source: d.id,
        on: club.today,
        currency: &pay.currency,
        memo: "The money is there after all",
        actor: &actor,
    };
    post(tx, p, &[("clearing", None, amount), ("receivable", Some(payer.id), rest - amount), ("credit", Some(payer.id), -rest)]).await?;
    let say = if d.provider_ref.starts_with(NOT_COLLECTED) {
        "The provider collected this after all"
    } else {
        "The money for this came back after it was owed again"
    };
    Ok(format!("{say}{}", taken_since(tx, pay, d, opened, rest).await?.unwrap_or_else(|| ".".into())))
}

/// Names the payment that was made while the money of this one was missing: the one that paid the same bill, or one that is
/// credit now when no bill was open.
async fn taken_since(tx: &mut PgConnection, pay: &Pay, d: &Dispute, bill: Option<Uuid>, kept: i64) -> Result<Option<String>> {
    let other: Option<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM billing.payment p WHERE p.account_id = $1 AND p.id <> $2 AND p.created_at > $3 AND p.state IN ('sent', 'unknown', 'pending', 'paid')
           AND ($5 OR EXISTS (SELECT 1 FROM billing.ledger_line l WHERE l.kind = 'payment' AND l.source_id = p.id AND l.ledger_code = 'credit'))
         ORDER BY EXISTS (SELECT 1 FROM billing.settlement s WHERE s.source_id = p.id AND s.invoice_id = $4) DESC, p.created_at, p.id LIMIT 1",
    )
    .bind(pay.account_id)
    .bind(pay.id)
    .bind(d.created_at)
    .bind(bill)
    .bind(d.state == "lost")
    .fetch_optional(tx)
    .await?;
    Ok(other.map(|other| {
        let twice = if kept > 0 {
            format!("{CAME_TWICE}, and {} {} of it is account credit now. ", harbor_core::money::format(kept, &pay.currency), pay.currency)
        } else {
            String::new()
        };
        format!(
            ", and another payment was taken or is on its way since. {twice}See whether one of them has to be given back: payment {} or payment {other}.",
            pay.id
        )
    }))
}

async fn taken_back(tx: &mut PgConnection, payment: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = $1 AND state <> 'won')").bind(payment).fetch_one(tx).await?)
}

/// What to say when a payment was refunded and taken back as well. Only the provider knows whether a refund on its way
/// still goes out, so it stays open.
async fn both_ways(tx: &mut PgConnection, payment: Uuid) -> Result<Option<&'static str>> {
    let lost = taken_back(tx, payment).await?;
    let open = sqlx::query(
        "UPDATE billing.refund SET failure = CASE WHEN $2 THEN $3 END, version = version + 1 WHERE payment_id = $1 AND state IN ('sent', 'unknown') AND ($2 OR failure = $3)",
    )
    .bind(payment)
    .bind(lost)
    .bind(MAY_BE_TWICE)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let done: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.refund WHERE payment_id = $1 AND state = 'done')").bind(payment).fetch_one(tx).await?;
    Ok(match (lost, done, open) {
        (true, true, _) => Some(IS_TWICE),
        (true, false, 1..) => Some(MAY_BE_TWICE),
        _ => None,
    })
}

/// A time as the database gives it back, or one moment would count as later than itself.
fn as_kept(at: DateTime<Utc>) -> DateTime<Utc> {
    at.trunc_subsecs(6)
}

/// What a payer has when news of a stored card comes.
#[derive(Default, sqlx::FromRow)]
struct There {
    /// The reference of the one that is charged first.
    usual: Option<String>,
    /// When the newest one was stored that the provider still has.
    newest: Option<DateTime<Utc>>,
    /// When a person last chose one.
    chosen: Option<DateTime<Utc>>,
    /// The one that the news is about, if Harbor knows it.
    known: Option<Uuid>,
    /// When that one was removed.
    removed: Option<DateTime<Utc>>,
}

impl There {
    /// Whether a card that was stored `at` is charged first from now on. None when nobody can say, and then what is there stays.
    fn gives_way_to(&self, token: &str, at: Option<DateTime<Utc>>, current: Option<&str>) -> Option<bool> {
        if self.usual.as_deref() == Some(token) {
            return Some(true);
        }
        match (at, self.newest.max(self.chosen).max(self.removed)) {
            // The same second. What a person did counts, and otherwise what the provider uses itself.
            (Some(at), Some(last)) if at == last => Some(self.chosen.max(self.removed) < Some(at) && current == Some(token)),
            (Some(at), Some(last)) => Some(at > last),
            (Some(_), None) => Some(true),
            (None, Some(_)) => Some(false),
            (None, None) if self.usual.is_none() => Some(true),
            (None, None) => (current.is_some() && current == self.usual.as_deref()).then_some(false),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn stored(
    tx: &mut PgConnection,
    provider_account: Uuid,
    setup: Uuid,
    token: &str,
    payer: Option<&str>,
    kind: &str,
    label: &str,
    expires_on: Option<NaiveDate>,
    at: Option<DateTime<Utc>>,
    current: Option<&str>,
) -> Result<&'static str> {
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT s.account_id, s.state, p.provider FROM billing.method_setup s JOIN billing.provider_account p ON p.id = s.provider_account_id WHERE s.id = $1 AND p.id = ANY($2) FOR UPDATE OF s",
    )
    .bind(setup)
    .bind(same_place(tx, provider_account).await?)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((account, state, provider)) = row else { return Ok("not_ours") };
    let at = at.map(as_kept);
    if state == "done" {
        return Ok("not_needed");
    }
    let account = hold(tx, account).await?;
    let there: There = sqlx::query_as(
        "SELECT max(token_ref) FILTER (WHERE is_default AND ended_at IS NULL) AS usual,
           max(stored_at) FILTER (WHERE ended_at IS NULL OR proof IS DISTINCT FROM 'not_found') AS newest, max(chosen_at) FILTER (WHERE ended_at IS NULL) AS chosen,
           (array_agg(id) FILTER (WHERE provider = $2 AND token_ref = $3))[1] AS known, max(ended_at) FILTER (WHERE provider = $2 AND token_ref = $3) AS removed
         FROM billing.payment_method WHERE account_id = $1",
    )
    .bind(account.id)
    .bind(&provider)
    .bind(token)
    .fetch_one(&mut *tx)
    .await?;
    let usual = there.gives_way_to(token, at, current);
    let actor = harbor();
    if let (Some(id), Some(_), false) = (there.known, there.removed, usual == Some(true)) {
        // It was removed after the payer had stored it, and stays removed.
        was_stored(tx, setup, id).await?;
        return Ok("not_needed");
    }
    let mut saving = Connection::begin(&mut *tx).await?;
    if usual == Some(true) {
        sqlx::query("UPDATE billing.payment_method SET is_default = false, said_default = false, version = version + 1, updated_at = now() WHERE account_id = $1 AND (is_default OR said_default)")
            .bind(account.id)
            .execute(&mut *saving)
            .await?;
    }
    let id: sqlx::Result<Uuid> = sqlx::query_scalar(
        "INSERT INTO billing.payment_method AS m (id, account_id, provider, token_ref, payer_ref, kind, label, expires_on, is_default, last_four, proof, proved_at, stored_at, passed_over)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, substring($7 from '([0-9]{4})$'), 'matched', now(), $10, $11)
         ON CONFLICT (id) DO UPDATE SET is_default = excluded.is_default, ended_at = NULL, ended_on = NULL, new_details = NULL, expires_on = excluded.expires_on, proof = 'matched', proved_at = now(),
           stored_at = greatest(m.stored_at, excluded.stored_at), passed_over = excluded.passed_over, version = m.version + 1 RETURNING id",
    )
    .bind(there.known.unwrap_or_else(Uuid::now_v7))
    .bind(account.id)
    .bind(provider)
    .bind(token)
    .bind(payer)
    .bind(if kind == "bank" { "bank" } else { "card" })
    .bind(label)
    .bind(expires_on)
    .bind(usual == Some(true))
    .bind(at)
    .bind(usual.is_none())
    .fetch_one(&mut *saving)
    .await;
    let id = match id {
        Ok(id) => id,
        // Somebody else has it. What the payer had stays the usual one.
        Err(e) if e.as_database_error().is_some_and(|d| d.is_unique_violation()) => {
            saving.rollback().await?;
            return Ok("not_ours");
        }
        Err(e) => return Err(e.into()),
    };
    saving.commit().await?;
    // The payer has just agreed again, at this club.
    sqlx::query("UPDATE billing.payment_method SET finished = NULL, finished_cause = NULL WHERE id = $1 AND finished IS NOT NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    works_here(tx, id).await?;
    was_stored(tx, setup, id).await?;
    audit(tx, &actor, "payment_method.added", ("account", account.id), account.person_id, None, Some(json!({ "label": label, "with_id": id }))).await?;
    event(tx, &actor, "payment_method.added", ("account", account.id), 1, json!({ "payment_method_id": id })).await?;
    Ok("taken")
}

async fn was_stored(tx: &mut PgConnection, setup: Uuid, method: Uuid) -> Result<()> {
    sqlx::query("UPDATE billing.method_setup SET state = 'done', method_id = $2, updated_at = now() WHERE id = $1")
        .bind(setup)
        .bind(method)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE billing.agreement SET method_id = $2 WHERE setup_id = $1").bind(setup).bind(method).execute(tx).await?;
    Ok(())
}

/// Takes a notice from a provider. Anyone can call it, so nothing is believed before its
/// signature was checked, by whoever holds the keys.
pub async fn notice(State(app): State<App>, Path(id): Path<Uuid>, headers: HeaderMap, body: axum::body::Bytes) -> Result<StatusCode> {
    use base64::Engine;
    // Said before anything is looked up, and the same for every account.
    if let Some(why) = provider::refused(&app, provider::PRETEND) {
        return Err(Error::forbidden(why));
    }
    let mut account = provider_account(&mut *app.pool.acquire().await?, id).await?;
    // Its number holds when it came, and that is compared with when payments were saved, so both are the database's.
    let came: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()").fetch_one(&app.pool).await?;
    let came = uuid::Timestamp::from_unix(uuid::NoContext, came.timestamp().unsigned_abs(), came.timestamp_subsec_nanos());
    if account.provider == provider::PRETEND {
        let key = pretend_key(&mut *app.pool.acquire().await?, id).await?;
        account.settings = json!({ (provider::PRETEND_KEY): key });
    }
    let kept = ["stripe-signature", "hmacsignature", "x-demo-signature"];
    let headers = kept.iter().filter_map(|k| Some(((*k).to_string(), headers.get(*k)?.to_str().ok()?.to_string()))).collect();
    let what = What::Notice { headers, body: base64::prelude::BASE64_STANDARD.encode(&body) };
    let ask = Ask { id: Uuid::new_v7(came), provider_account: id, provider: account.provider, key_name: account.key_name, settings: account.settings, what };
    hear_notice(&app, ask).await.map(|taken| match taken {
        Taken::Recorded => StatusCode::OK,
        Taken::Refused => StatusCode::BAD_REQUEST,
        Taken::Later => StatusCode::SERVICE_UNAVAILABLE,
    })
}

/// Reads a notice, or leaves it in the bucket for the function that can.
pub(super) async fn hear_notice(app: &App, ask: Ask) -> Result<Taken> {
    // The pretend one needs no network, and answered here its key is never in a file.
    if app.work == Work::Queue && leaves(app) && ask.provider != provider::PRETEND {
        send(app, ask).await?;
        return Ok(Taken::Recorded);
    }
    Box::pin(ask_now(app.clone(), ask)).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PaymentFind {
    pub club_id: Option<Uuid>,
    pub account_id: Option<Uuid>,
    /// `paid`, `declined`, `open` for ones without an answer, or `look` for ones a person should look at.
    pub state: Option<String>,
    pub search: Option<String>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PaymentRow {
    pub id: Uuid,
    pub club_id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    /// `card`, `bank`, `cash`, `check` or `wire`.
    pub how: String,
    pub label: Option<String>,
    pub amount_minor: i64,
    pub taken_minor: Option<i64>,
    pub refunded_minor: i64,
    pub currency: String,
    /// `sent`, `unknown`, `pending`, `paid`, `declined` or `missed`.
    pub state: String,
    /// What is true of it now. For one that was paid `paid`, `partly_refunded`, `refunded`, `disputed`, `taken_back`, or `not_collected`
    /// while the provider may still collect it. For any other the same as `state`.
    pub standing: String,
    /// `run`, `retry`, `staff`, `installment`, `deposit`, `desk`, or `history` for one an old system took.
    pub cause: String,
    pub decline_text: Option<String>,
    pub reference: Option<String>,
    /// What happened that a person should look at. Without `billing.write` at its club, whether they may pay another way now.
    pub look: Option<String>,
    /// The same in a few words, or why it was declined or came back.
    #[sqlx(skip)]
    pub in_short: Option<String>,
    /// What came twice, was never asked for or came back from a refund, and is still account credit, neither given back nor used. Until somebody gives it back or keeps it as credit with a reason, the payment stays among those to look at. Only with `billing.write` at its club.
    pub twice_minor: Option<i64>,
    /// What a person has to do about a payment nobody knows the end of. Only with `billing.write` at its club.
    #[sqlx(skip)]
    pub to_do: Option<String>,
    /// The provider's number for it, from somebody who found it there while Harbor waits for the notice.
    pub found_ref: Option<String>,
    /// Until when the provider can still collect it, after it could not at first. From then on somebody has to
    /// decide, and marking it as looked at is not enough.
    pub collects_until: Option<DateTime<Utc>>,
    /// Since when the provider waits for money it had paid out already. It can still come, and somebody has to decide.
    pub missing_since: Option<DateTime<Utc>>,
    pub provider: Option<String>,
    pub provider_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub settled_at: Option<DateTime<Utc>>,
    pub version: i32,
    #[serde(skip)]
    pub time_zone: String,
    #[serde(skip)]
    pub late: bool,
    #[serde(skip)]
    pub terminal_id: Option<Uuid>,
    /// The merchant account and the key it was asked for with.
    #[serde(skip)]
    pub asked_at: Option<String>,
    #[serde(skip)]
    pub asked_with: Option<String>,
    #[serde(skip)]
    pub decline_code: Option<String>,
    /// Somebody let go of it, and nobody knows how it ended.
    #[serde(skip)]
    pub let_go: bool,
    /// The provider turned the club down, or everybody alike, and never looked at it.
    #[serde(skip)]
    pub untried: bool,
    #[serde(skip)]
    pub disputed: bool,
    #[serde(skip)]
    pub taken_back: bool,
    /// What the bank or the provider gave as the reason when the money went back.
    #[serde(skip)]
    pub back_code: Option<String>,
}

/// Why the money went back, in a few words. The codes are Stripe's words, Visa's numbers and the ones of returned bank payments.
pub(super) fn why_back(how: &str, code: &str) -> Option<&'static str> {
    Some(match code {
        "cancelled" => "Cancelled at the provider",
        "unrecognized" => "Payer did not recognize it",
        "fraudulent" | "10.1" | "10.2" | "10.3" | "10.4" | "10.5" => "Reported as fraud",
        "duplicate" | "12.6.1" => "Payer says charged twice",
        "product_not_received" | "13.1" => "Payer got nothing for it",
        "product_unacceptable" | "13.3" => "Payer was not satisfied",
        "subscription_canceled" | "13.2" | "13.7" => "Payer had cancelled",
        "credit_not_processed" | "13.6" => "A refund did not arrive",
        "customer_initiated" => "Payer asked for it back",
        "incorrect_account_details" => "Wrong account number",
        "account_closed" | "R02" => "Account closed",
        _ if how != "bank" => return None,
        _ => match cause(how, code) {
            Cause::NoMoney => "Not enough money",
            Cause::Closed => "Account cannot be used",
            Cause::WrongDetails => "Wrong account number",
            Cause::NoPermission => "Payer did not agree",
            _ => return None,
        },
    })
}

impl PaymentRow {
    /// Worked out whenever it is shown, so that nothing else that is said about a payment can stand in its way.
    fn what_to_do(&self) -> Option<String> {
        if self.cause == "link" || self.found_ref.is_some() {
            return None;
        }
        if self.state == "unknown" && self.provider_ref.is_some() {
            return Some("Give it back at the provider, and then say so here. Until then, nothing else is charged.".into());
        }
        let open = matches!(self.state.as_str(), "sent" | "unknown" | "pending");
        let never_asked_again = self.look.as_deref().is_some_and(|l| [LESS_OWED, READER_LOST_IT, NOT_THIS_ONE].iter().any(|why| l.contains(why)));
        if !(self.late || (open && never_asked_again)) {
            return None;
        }
        if self.state == "pending" {
            return Some(
                "Look at the provider what became of it, and let go of it if it was not collected. Until it is known, nothing else is charged.".into(),
            );
        }
        let provider = self.provider.as_deref().unwrap_or_default();
        if self.terminal_id.is_some() {
            return Some("Look for it at the provider, and let go of it if it is not there. Until then, nothing else is charged.".into());
        }
        if provider == "adyen" {
            return Some(LOOK_AT_ADYEN.replace("{account}", self.asked_at.as_deref().unwrap_or("of the club")).replace("{id}", &self.id.to_string()));
        }
        let by_itself = if provider::looks(provider) && !self.late {
            "Harbor looks for it there by itself. If this still stands here after two days, look yourself. "
        } else {
            ""
        };
        let account = self.asked_with.as_deref().filter(|k| !k.is_empty()).map_or("the account".into(), |k| format!("the account of the key {k}"));
        Some(format!(
            "{by_itself}In {}, open {account} and look for {}. If it is there, note its number here. If it is not, let go of it. Until then, nothing else is charged.",
            provider::name(provider),
            self.id
        ))
    }

    /// What it says on the day it is read, whole and in a few words.
    pub(super) fn told_at(self, now: DateTime<Utc>) -> Self {
        let mut told = self.told(now);
        told.in_short = told.few_words().map(Into::into);
        told
    }

    fn few_words(&self) -> Option<&'static str> {
        let back = self.back_code.iter().flat_map(|codes| codes.split_whitespace()).find_map(|code| why_back(&self.how, code));
        let says = |what: &str| self.look.as_deref().is_some_and(|l| l.contains(what));
        Some(match self.state.as_str() {
            _ if self.let_go => "Somebody let go of it",
            _ if self.missing_since.is_some() => "The money is missing",
            _ if self.collects_until.is_some() => "Not collected yet",
            "missed" if self.untried => "Provider refused the club",
            "missed" => "Never sent",
            "declined" => match self.decline_code.as_deref().map_or(Cause::Unknown, |code| cause(&self.how, code)) {
                Cause::Provider => "Provider problem",
                Cause::BankAway => "Bank not reached",
                Cause::NoMoney => "Not enough money",
                Cause::BankSaidNo => "The bank said no",
                Cause::TooOften => "Tried too often",
                Cause::NeedsPayer => "Payer has to confirm",
                Cause::Unknown => "No reason given",
                Cause::SuspectedFraud => "Suspected fraud",
                Cause::Expired if self.how == "card" => "Card expired",
                Cause::Expired => "Expired",
                Cause::WrongDetails => "Wrong number",
                Cause::Closed => "Closed, lost or stolen",
                Cause::Disputed => "Disputed earlier",
                Cause::NoPermission => "Payer did not agree",
            },
            "unknown" if self.provider_ref.is_some() => "Another amount was taken",
            "paid" if self.disputed && self.refunded_minor > 0 => "Refunded and disputed",
            "paid" if self.disputed => back.unwrap_or("The bank asks for it back"),
            "paid" if self.taken_back && self.refunded_minor > 0 => "Refunded and taken back",
            "paid" if self.taken_back => back.unwrap_or("By the bank"),
            _ if self.look.is_none() => return None,
            "paid" if self.twice_minor.is_some() => why_over(self.look.as_deref().unwrap_or_default()).1,
            "paid" if says(SURPLUS) => "Less was owed",
            "paid" if self.taken_minor != Some(self.amount_minor) => "Another amount was taken",
            "paid" => "To look at",
            _ if says(READER_LOST_IT) => "Card reader lost it",
            _ if self.late => "No answer for too long",
            _ => "To look at",
        })
    }

    /// Says what goes for a payment that was not collected on the day it is read.
    fn told(mut self, now: DateTime<Utc>) -> Self {
        if let Some(since) = self.missing_since {
            let day = since.with_timezone(&Zone::of_club(&self.time_zone)).format("%-d %B %Y");
            self.look = Some(format!(
                "The provider paid this out and took it back, because the money never reached it. It has been missing since {day} and can still arrive. If this is charged again now, the payer can pay twice. Until somebody decides, Harbor charges nothing by itself."
            ));
            return self;
        }
        self.to_do = self.what_to_do();
        if self.late && self.look.is_none() {
            let what = match (self.state.as_str(), self.provider.as_deref()) {
                ("pending", _) => "This has been on its way for much longer than usual.",
                (_, Some("adyen")) if self.terminal_id.is_none() => "Adyen gave no answer and cannot be asked any more.",
                _ => "Nobody knows whether this was taken.",
            };
            self.look = Some(what.into());
        }
        if let Some(minor) = self.twice_minor {
            let look = self.look.as_deref().unwrap_or_default();
            self.look = Some(format!("{} {look}", still_there(look, minor, &self.currency)));
        }
        if self.twice_minor.is_none() && self.look.as_deref().is_some_and(|look| look.contains(CAME_BACK)) {
            self.look = self.look.map(|look| look.replace(CAME_BACK, ALL_USED));
        }
        let Some(until) = self.collects_until else { return self };
        if until <= now {
            let reference = self.provider_ref.as_deref().unwrap_or_default();
            self.look = Some(format!(
                "{} The time to collect it is over, so ask the provider what became of payment {reference}. If it was collected after all, say so and it counts as paid. If it was not, say so and it is owed again, but not charged before you allow that. Until you decide, Harbor charges nothing by itself.",
                failures::NOT_COLLECTED
            ));
        } else if let Some(look) = self.look.as_deref().filter(|l| l.contains(failures::NOT_COLLECTED)) {
            let day = until.with_timezone(&Zone::of_club(&self.time_zone)).format("%-d %B");
            let until = format!("{} It can still manage by itself until {day}, so do not charge it again.", failures::NOT_COLLECTED);
            self.look = Some(look.replace(failures::NOT_COLLECTED, &until));
        }
        self
    }
}

/// What is true of payment `p` now. The word a list shows and the one it is filtered by are both read from this.
pub(super) fn standing(p: &str) -> String {
    let dispute = |which: &str| format!("EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = {p}.id AND {which})");
    format!(
        "CASE WHEN {p}.state <> 'paid' THEN {p}.state WHEN {} THEN 'not_collected' WHEN {} THEN 'disputed' WHEN {} THEN 'taken_back'
           ELSE coalesce((SELECT CASE WHEN sum(f.amount_minor) >= {p}.taken_minor THEN 'refunded' ELSE 'partly_refunded' END FROM billing.refund f WHERE f.payment_id = {p}.id AND f.state <> 'failed' HAVING count(*) > 0), 'paid') END",
        dispute("d.state = 'open' AND d.provider_ref LIKE 'capture:%'"),
        dispute("d.state = 'open'"),
        dispute("d.state = 'lost' AND d.counted_minor > 0")
    )
}

pub(super) fn rows() -> String {
    let (late, standing) = (late(), standing("p"));
    let asked = |what: &str| {
        format!("CASE WHEN p.state IN ('sent', 'unknown') THEN (SELECT {what} FROM billing.provider_ask k WHERE k.subject_id = p.id ORDER BY k.id LIMIT 1) END")
    };
    let (asked_at, asked_with) = (asked("k.body -> 'settings' ->> 'merchant_account'"), asked("k.body ->> 'key_name'"));
    let twice = twice();
    format!(
        "SELECT p.id, p.club_id, p.account_id, a.person_id, {PAYER} AS payer, p.how, m.label, p.amount_minor, p.taken_minor,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.refund WHERE payment_id = p.id AND state <> 'failed') AS refunded_minor,
           p.currency::text AS currency, p.state, {standing} AS standing, p.cause, p.decline_text, p.reference, p.look, {twice} AS twice_minor, p.found_ref, {COLLECTS_UNTIL} AS collects_until, {MISSING_SINCE} AS missing_since, p.provider, p.provider_ref, p.created_at, p.settled_at, p.version,
           (SELECT time_zone FROM platform.club WHERE id = p.club_id) AS time_zone, {late} AS late, p.terminal_id, {asked_at} AS asked_at, {asked_with} AS asked_with, p.decline_code,
           EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id AND f.code = 'let_go') AND p.state <> 'paid' AS let_go,
           p.state = 'missed' AND EXISTS (SELECT 1 FROM billing.untried k WHERE k.payment_id = p.id) AS untried,
           EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'open') AS disputed,
           EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'lost' AND d.counted_minor > 0) AS taken_back,
           coalesce((SELECT 'cancelled' FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'lost' AND d.provider_ref LIKE 'cancelled:%' LIMIT 1),
             (SELECT f.code FROM billing.payment_failure f WHERE f.payment_id = p.id AND f.kind IN ('dispute', 'returned'))) AS back_code
         FROM billing.payment p JOIN billing.account a ON a.id = p.account_id LEFT JOIN billing.payment_method m ON m.id = p.method_id"
    )
}

/// The payments a person has to look at, at the clubs for which `at` holds.
pub(super) fn to_look_at(at: &str) -> String {
    let late = late();
    let on_its_way = ON_ITS_WAY_AT_MOST.num_hours();
    let no_answer = asks_for(Some("adyen"), false).min(NO_ANSWER).num_hours();
    // The age stands beside `late` once more because only then the index on it is used.
    format!(
        "SELECT p.id FROM billing.payment p WHERE p.look IS NOT NULL AND {at}
         UNION SELECT p.id FROM billing.payment p WHERE p.state = 'pending' AND p.created_at < now() - interval '{on_its_way} hours' AND {late} AND {at}
         UNION SELECT p.id FROM billing.payment p WHERE p.state IN ('sent', 'unknown') AND p.created_at < now() - interval '{no_answer} hours' AND {late} AND {at}
         UNION SELECT p.id FROM billing.dispute x JOIN billing.payment p ON p.id = x.payment_id WHERE x.state = 'open' AND x.provider_ref LIKE 'capture:%' AND {COLLECTS_UNTIL} <= now() AND {at}"
    )
}

/// Whether a row stands after payment `$7` where money that came twice comes first.
fn after_twice(twice: &str, id: &str) -> String {
    format!("({twice}, {id}) < ((SELECT {} FROM billing.payment p WHERE p.id = $7) IS NOT NULL, $7)", self::twice())
}

/// Picks the page before anything is joined to it. With one payer or a search the page is only known afterwards, so then it picks all of them.
fn needs_a_look() -> String {
    let these = to_look_at("($1::uuid[] IS NULL OR p.club_id = ANY($1)) AND ($2::uuid IS NULL OR p.club_id = $2)");
    let (twice, after) = (twice(), after_twice("n.twice", "n.id"));
    format!(
        "WHERE p.id IN (SELECT n.id FROM (SELECT p.id, {twice} IS NOT NULL AS twice FROM billing.payment p WHERE p.id IN ({these})) n
           WHERE $7::uuid IS NULL OR {after} ORDER BY n.twice DESC, n.id DESC LIMIT CASE WHEN $3::uuid IS NULL AND $6::text IS NULL THEN $8 END)"
    )
}

/// The newest of each club and then of all of them. Asked for several clubs in one go, the database walks past the payments of
/// every other club until it has a page.
const NEWEST_OF_CLUBS: &str = "WHERE p.id IN (SELECT n.id FROM unnest($1::uuid[]) c (id) CROSS JOIN LATERAL (SELECT i.id FROM billing.payment i
    WHERE i.club_id = c.id AND ($4::text[] IS NULL OR i.state = ANY($4)) AND ($7::uuid IS NULL OR i.id < $7) ORDER BY i.id DESC LIMIT $8) n ORDER BY n.id DESC LIMIT $8)";

#[derive(Serialize, ToSchema)]
pub struct PaymentPage {
    pub payments: Vec<PaymentRow>,
    pub next: Option<Uuid>,
}

/// Find payments, newest first. Among those to look at, money that came twice stands first. With the account of one member it takes `accounts.read`, otherwise `billing.read`.
#[utoipa::path(get, path = "/v1/payments", operation_id = "findPayments", tag = "Billing", params(PaymentFind), responses((status = 200, body = PaymentPage)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<PaymentFind>) -> Result<Json<PaymentPage>> {
    let right = match q.account_id {
        Some(account) => accounts::shown_by(&mut *app.pool.acquire().await?, account).await?,
        None => "billing.read",
    };
    let clubs = caller.clubs(right)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let states = match q.state.as_deref() {
        None | Some("" | "look") => None,
        Some("paid") => Some(vec!["paid"]),
        Some("declined") => Some(vec!["declined", "missed"]),
        Some("open") => Some(vec!["sent", "unknown", "pending"]),
        Some(_) => return Err(Error::invalid("state", "That is not something payments can be filtered by.")),
    };
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let look = q.state.as_deref() == Some("look");
    let of_clubs = clubs.is_some() && q.club_id.is_none() && q.account_id.is_none() && search.is_none();
    let these = if look {
        needs_a_look()
    } else if of_clubs {
        NEWEST_OF_CLUBS.into()
    } else {
        String::new()
    };
    let (after, order) =
        if look { (after_twice("twice_minor IS NOT NULL", "id"), "twice_minor IS NOT NULL DESC, id DESC") } else { ("id < $7".into(), "id DESC") };
    let sql = format!(
        "SELECT * FROM ({} {}) x WHERE ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid IS NULL OR club_id = $2) AND ($3::uuid IS NULL OR account_id = $3) AND ($4::text[] IS NULL OR state = ANY($4))
         AND (NOT $5 OR look IS NOT NULL OR late OR collects_until <= now()) AND ($6::text IS NULL OR lower(payer) LIKE $6 OR lower(reference) LIKE $6)
         AND ($7::uuid IS NULL OR {after}) ORDER BY {order} LIMIT $8",
        rows(),
        these
    );
    let mut payments: Vec<PaymentRow> = sqlx::query_as(fixed(sql))
        .bind(&clubs)
        .bind(q.club_id)
        .bind(q.account_id)
        .bind(&states)
        .bind(look)
        .bind(&search)
        .bind(q.after)
        .bind(limit + 1)
        .fetch_all(&app.pool)
        .await?;
    let more = payments.len() as i64 > limit;
    payments.truncate(limit as usize);
    let next = payments.last().filter(|_| more).map(|p| p.id);
    let (now, sight) = (Utc::now(), Sight::of(&caller));
    Ok(Json(PaymentPage { payments: payments.into_iter().map(|p| sight.row(p.told_at(now))).collect(), next }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RefundRow {
    pub id: Uuid,
    pub amount_minor: i64,
    pub reason: String,
    pub owes_less: bool,
    /// `sent`, `unknown`, `done` or `failed`.
    pub state: String,
    pub failure: Option<String>,
    pub by: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct DisputeRow {
    pub amount_minor: i64,
    pub reason: Option<String>,
    /// `open`, `won` or `lost`.
    pub state: String,
    /// What it took from this payment. Nothing when it is another one told under a second name.
    pub counted_minor: i64,
    pub created_at: DateTime<Utc>,
}

/// An invoice a payment was put against.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Paid {
    pub invoice_id: Uuid,
    pub number: String,
    pub amount_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Payment {
    #[serde(flatten)]
    pub row: PaymentRow,
    pub paid: Vec<Paid>,
    /// What it left as account credit.
    pub to_credit_minor: i64,
    pub refunds: Vec<RefundRow>,
    pub disputes: Vec<DisputeRow>,
    /// The day it reached the bank, once it is known.
    pub in_bank_on: Option<NaiveDate>,
    /// What whoever recorded this has to know now. Only in the answer to recording it.
    pub note: Option<String>,
}

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<Payment> {
    let sql = format!("{} WHERE p.id = $1", rows());
    let row: PaymentRow = sqlx::query_as(fixed(sql)).bind(id).fetch_optional(&mut *db).await?.ok_or_else(|| Error::not_found("payment"))?;
    let paid = sqlx::query_as(
        "SELECT s.invoice_id, i.prefix || lpad(i.number::text, 5, '0') AS number, sum(s.amount_minor)::bigint AS amount_minor FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id
         WHERE s.source_id = $1 GROUP BY s.invoice_id, i.prefix, i.number ORDER BY i.number",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let to_credit_minor = sqlx::query_scalar(
        "SELECT coalesce(-sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE kind = 'payment' AND source_id = $1 AND ledger_code = 'credit'",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let refunds = sqlx::query_as(
        "SELECT id, amount_minor, reason, owes_less, state, failure, actor ->> 'name' AS by, created_at FROM billing.refund WHERE payment_id = $1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let disputes = sqlx::query_as("SELECT amount_minor, reason, state, counted_minor, created_at FROM billing.dispute WHERE payment_id = $1 ORDER BY id")
        .bind(id)
        .fetch_all(&mut *db)
        .await?;
    let in_bank_on = sqlx::query_scalar(
        "SELECT min(d) FROM (SELECT o.arrived_on AS d FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id WHERE l.payment_id = $1 AND l.kind = 'payment'
         UNION ALL SELECT d.received_on FROM billing.deposit_payment x JOIN billing.deposit d ON d.id = x.deposit_id WHERE x.payment_id = $1) x",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(Payment { row: row.told_at(Utc::now()), paid, to_credit_minor, refunds, disputes, in_bank_on, note: None })
}

/// One payment, with what it paid for and what was given back.
#[utoipa::path(get, path = "/v1/payments/{id}", operation_id = "readPayment", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = Payment), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Payment>> {
    caller.need_any(&["accounts.read"])?;
    let mut db = app.pool.acquire().await?;
    let payment = one(&mut db, id).await?;
    caller.need_of(accounts::shown_by(&mut db, payment.row.account_id).await?, payment.row.club_id, "payment")?;
    Ok(Json(Sight::of(&caller).payment(payment)))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPayment {
    pub account_id: Uuid,
    pub amount_minor: i64,
    /// `stored` for a way to pay on file, or `cash`, `check` or `wire`.
    pub how: String,
    /// Which one on file. The usual one when left out.
    pub method_id: Option<Uuid>,
    /// The invoice it is for. No more is taken than it has open. The oldest ones are paid when it is left out.
    pub invoice_id: Option<Uuid>,
    /// What they owed on the screen of whoever takes it. When that has changed meanwhile, nothing is taken.
    pub owed_minor: Option<i64>,
    /// Take the same amount although it was taken from them in the last ten minutes. With an invoice, one for another invoice does not count.
    #[serde(default)]
    pub again: bool,
    /// A check number or bank reference.
    pub reference: Option<String>,
    pub received_on: Option<NaiveDate>,
    /// Take more than they owe. The rest becomes account credit.
    #[serde(default)]
    pub more_than_owed: bool,
    /// Take cash, a check or a wire although a card or bank payment has no answer yet, so both may be taken. Not while Harbor is asking for it at this moment. Only for a person who signed in: sent with a key it changes nothing, and the answer is still `409`.
    #[serde(default)]
    pub even_if_open: bool,
    /// Why cash, a check or a wire is taken although they can still pay the same on a page that Harbor could not close, or the bank has a debit for it already. If that is paid too, they have paid twice and it has to be given back. Only for a person who has just signed in.
    pub open_reason: Option<String>,
    /// Charge them although notices came in that Harbor can't read, and one could be about a payment that somebody let go of. Look it up at the provider first. Only for a person who has just signed in.
    #[serde(default)]
    pub despite_unread: bool,
}

/// Uses up account credit, and refuses to take more than is owed then unless that is meant. For a bill it never takes more
/// than the bill has open, whatever is meant.
pub(crate) async fn not_too_much(tx: &mut PgConnection, club: &Club, payer: &Payer, bill: Option<Uuid>, amount: i64, meant: bool, actor: &Value) -> Result<()> {
    // First, since nothing may be owed any more once the bill is paid, and that is no reason to take more.
    if let Some(bill) = bill {
        still_open(tx, payer, bill).await?;
    }
    owed_after_credit(tx, club, payer, amount, meant, actor).await?;
    // Their credit may have paid it.
    match bill {
        Some(bill) => within_bill(tx, payer, bill, amount).await,
        None => Ok(()),
    }
}

async fn owed_after_credit(tx: &mut PgConnection, club: &Club, payer: &Payer, amount: i64, meant: bool, actor: &Value) -> Result<()> {
    let now = owed_now(tx, club, payer, actor).await?;
    if amount <= now.owed || meant { Ok(()) } else { Err(now.less(payer)) }
}

/// What a payer still owes once their credit is used up, and how much of it that took.
pub(super) struct OwedNow {
    pub owed: i64,
    used: i64,
}

pub(super) async fn owed_now(tx: &mut PgConnection, club: &Club, payer: &Payer, actor: &Value) -> Result<OwedNow> {
    let used = invoices::use_credit(tx, club, payer, actor).await?;
    Ok(OwedNow { owed: ledger::owes(tx, payer.id).await?.max(0), used })
}

impl OwedNow {
    /// Says that this is the most to take.
    pub fn less(&self, payer: &Payer) -> Error {
        let Self { owed, used } = *self;
        let shown = |minor| format!("{} {}", harbor_core::money::format(minor, &payer.currency), payer.currency);
        let after = if used > 0 { format!(" after {} of their account credit", shown(used)) } else { String::new() };
        Error::invalid("amount_minor", format!("They owe {}{after}. Take that or less, or say that more is meant.", shown(owed)))
    }
}

/// Two people who press at once are this far apart at most.
const JUST_NOW: chrono::TimeDelta = chrono::TimeDelta::minutes(10);

/// Says how much was taken from a payer a moment ago and not given back, when and by whom. With an amount, only when it is the same.
/// With a bill, one that was taken for another bill does not count.
async fn just_taken(tx: &mut PgConnection, payer: &Payer, bill: Option<Uuid>, amount: Option<i64>) -> Result<Option<String>> {
    let last: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT p.taken_minor, trim(to_char(platform.local(coalesce(p.settled_at, p.created_at), c.zone_moments, c.zone_offsets), 'FMHH12:MI AM')),
           CASE WHEN p.cause = 'link' THEN 'the payer, on a page' ELSE coalesce(p.actor ->> 'name', 'Harbor') END
         FROM billing.payment p JOIN platform.club c ON c.id = p.club_id
         WHERE p.account_id = $1 AND p.state = 'paid' AND ($2::bigint IS NULL OR p.taken_minor = $2) AND coalesce(p.settled_at, p.created_at) > $3
           AND ($4::uuid IS NULL OR p.invoice_id IS NULL OR p.invoice_id = $4)
           AND NOT EXISTS (SELECT 1 FROM billing.refund r WHERE r.payment_id = p.id AND r.state <> 'failed') AND NOT EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'lost')
         ORDER BY p.id DESC LIMIT 1",
    )
    .bind(payer.id)
    .bind(amount)
    .bind(Utc::now() - JUST_NOW)
    .bind(bill)
    .fetch_optional(tx)
    .await?;
    Ok(last.map(|(minor, at, by)| format!("{} {} was taken from them at {at} by {by}.", harbor_core::money::format(minor, &payer.currency), payer.currency)))
}

/// Refuses to charge a debt a moment after something else was taken, since what is due now is not what was seen.
pub(crate) async fn none_just_taken(tx: &mut PgConnection, payer: &Payer) -> Result<()> {
    match just_taken(tx, payer, None, None).await? {
        None => Ok(()),
        Some(took) => Err(Error::conflict(format!("{took} Nothing was taken now. Look at what they still owe, and take that as a payment."))),
    }
}

/// What whoever takes a payment saw and meant.
pub(crate) struct Meant {
    pub bill: Option<Uuid>,
    pub amount: i64,
    pub saw_owed: Option<i64>,
    pub again: bool,
}

/// Tells whoever takes a payment, before anything is taken, that somebody else was faster or that something new was billed.
pub(crate) async fn as_seen(tx: &mut PgConnection, payer: &Payer, m: &Meant) -> Result<()> {
    // First, since a bill that is paid takes nothing more, whatever they say to the question below.
    if let Some(bill) = m.bill {
        still_open(tx, payer, bill).await?;
    }
    let shown = |minor| format!("{} {}", harbor_core::money::format(minor, &payer.currency), payer.currency);
    let owed = ledger::owes(tx, payer.id).await?.max(0);
    if let Some(saw) = m.saw_owed.filter(|saw| *saw != owed) {
        let why = just_taken(tx, payer, None, None).await?.map(|took| format!("{took} ")).unwrap_or_default();
        return Err(Error::conflict(format!(
            "{why}They owe {} now, and it was {} when you looked. Nothing was taken now. Look again.",
            shown(owed),
            shown(saw)
        )));
    }
    if m.again {
        return Ok(());
    }
    if let Some(took) = just_taken(tx, payer, m.bill, Some(m.amount)).await? {
        return Err(Error::invalid("again", format!("{took} Nothing was taken now.")));
    }
    Ok(())
}

/// What a bill still has open. Refuses one that has nothing open, and says how that came.
async fn still_open(tx: &mut PgConnection, payer: &Payer, bill: Uuid) -> Result<i64> {
    let found: Option<(i64, bool, bool)> = sqlx::query_as(
        "SELECT s.open_minor, i.written_off_minor > 0, EXISTS (SELECT 1 FROM billing.settlement t WHERE t.invoice_id = i.id AND t.kind IN ('payment', 'balance', 'gift_card'))
         FROM billing.invoice_standing s JOIN billing.invoice i ON i.id = s.id WHERE s.id = $1 AND s.account_id = $2",
    )
        .bind(bill)
        .bind(payer.id)
        .fetch_optional(tx)
        .await?;
    match found {
        None => Err(Error::invalid("invoice_id", "This invoice belongs to somebody else.")),
        Some((open, ..)) if open > 0 => Ok(open),
        Some((_, true, _)) => Err(Error::conflict("Nothing was taken. This bill was written off, so nothing is open on it. Take the money for their account.")),
        Some((_, _, true)) => Err(Error::conflict("This bill has been paid already. Nothing was taken.")),
        Some(_) => Err(Error::conflict("Nothing was taken. All of this bill was taken off, so nothing is open on it.")),
    }
}

/// Refuses to take more for a bill than it has open. When two people press at once, the second would
/// otherwise pay for something else that is owed.
pub(crate) async fn within_bill(tx: &mut PgConnection, payer: &Payer, bill: Uuid, amount: i64) -> Result<()> {
    let open = still_open(tx, payer, bill).await?;
    if amount > open {
        return Err(Error::invalid(
            "amount_minor",
            format!("This bill has {} {} open. Take that or less, or leave the bill out.", harbor_core::money::format(open, &payer.currency), payer.currency),
        ));
    }
    Ok(())
}

/// Closes the page a payer may have open, so that they do not pay there as well.
async fn close_page(app: &App, caller: &Caller, account: Uuid, right: &str) -> Result<()> {
    let payer = invoices::payer(&mut *app.pool.acquire().await?, account).await?;
    caller.need_of(right, payer.club_id, "account")?;
    pay_links::close(app, account).await
}

fn page_open(payer: &Payer, minor: i64, then: &str) -> Error {
    Error::conflict(format!(
        "They have a page on which they can pay {} {}, or have just paid there. Harbor is closing it, and knows after half an hour at the earliest.{then}",
        harbor_core::money::format(minor, &payer.currency),
        payer.currency
    ))
}

const JUST_PAID: &str = "They have just paid this on their page. Nothing was written down.";
const PAGE_STILL_OPEN: &str = "A page to pay this is still open. Harbor is closing it. Nothing was written down.";
const MAY_BE_CONFIRMING: &str =
    "The page to pay this is closed. Whoever began to pay there may still confirm it with their bank for up to half an hour. Nothing was written down.";
const TAKEN_BESIDE: &str =
    "Other money was taken for this while it could still be paid. If it is paid as well, they have paid twice, and one of the two has to be given back.";

/// What whoever takes other money knows about a payment without an end, and says about it.
pub(crate) struct Beside {
    /// Taken although a payment has no answer. A program never knows how one ended, so only a person can say it.
    meant: bool,
    /// A program is asking.
    by_key: bool,
    /// Why it is taken beside a page that is still open, or a bank debit the bank has already.
    reason: Option<String>,
    /// The page was paid while Harbor was closing it.
    page_paid: bool,
}

/// Before other money is taken: closes the page a payer may have open, waits for what the provider says about that, and
/// records the answers that wait. Only a person who has just signed in can go on with a reason.
pub(crate) async fn before_other_money(app: &App, caller: &Caller, account: Uuid, meant: bool, reason: Option<&str>) -> Result<Beside> {
    let payer = invoices::payer(&mut *app.pool.acquire().await?, account).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    let reason = match reason {
        Some(reason) => {
            caller.proved_person()?;
            let reason = invoices::reason(reason).map_err(|_| Error::invalid("open_reason", "Say why, in up to 500 characters."))?;
            Some(reason.to_string())
        }
        None => None,
    };
    if leaves(app) {
        let open: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM billing.payment WHERE account_id = $1 AND state IN ('sent', 'unknown') AND cause <> 'link' ORDER BY id")
                .bind(account)
                .fetch_all(&app.pool)
                .await?;
        for id in open {
            record_what_waits(app, id).await?;
        }
    }
    let page_paid = pay_links::close_and_hear(app, account).await?;
    let by_key = caller.person().is_err();
    Ok(Beside { meant: meant && !by_key, by_key, reason, page_paid })
}

/// A payment without an end, beside which other money is about to be taken.
pub(crate) struct Open {
    id: Uuid,
    amount: i64,
    /// It can still be paid on its page, or was begun there.
    page: bool,
}

/// Refuses other money while a card payment has no answer or a page is open, unless that is meant. Gives back what has to be
/// looked at again with `go_on`, once the money is written down.
pub(crate) async fn none_open(tx: &mut PgConnection, payer: &Payer, beside: &Beside) -> Result<Vec<Open>> {
    if beside.page_paid {
        return Err(Error::conflict(JUST_PAID));
    }
    let page = pay_links::not_over(tx, payer.id).await?;
    if let Some(page) = &page {
        if page.done {
            return Err(Error::conflict(JUST_PAID));
        }
        if beside.reason.is_none() {
            return Err(Error::because(409, "page_open", if page.closed { MAY_BE_CONFIRMING } else { PAGE_STILL_OPEN }));
        }
    }
    let open: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id, amount_minor, state FROM billing.payment WHERE account_id = $1 AND state IN ('sent', 'unknown', 'pending') AND cause <> 'link' ORDER BY id DESC",
    )
    .bind(payer.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut later: Vec<Open> = page.into_iter().map(|p| Open { id: p.id, amount: p.amount_minor, page: true }).collect();
    for (id, amount, state) in open {
        if state != "pending" {
            if !beside.meant && beside.reason.is_none() {
                return Err(no_final_answer(payer, amount, beside));
            }
        } else if still_owed(tx, id, payer.id, amount).await? {
            later.push(Open { id, amount, page: false });
        } else if !beside.meant && beside.reason.is_none() {
            return Err(no_final_answer(payer, amount, beside));
        }
    }
    Ok(later)
}

fn no_final_answer(payer: &Payer, minor: i64, beside: &Beside) -> Error {
    let then = if beside.by_key {
        "To take other money for it as well: Only a person who signed in can do this. A key cannot."
    } else {
        "Wait for it, or say that this is taken as well."
    };
    Error::because(
        409,
        "no_final_answer",
        format!(
            "A payment of {} {} has no final answer yet and may still be taken. {then}",
            harbor_core::money::format(minor, &payer.currency),
            payer.currency
        ),
    )
}

/// Refuses money for what a bank debit pays that the bank has already, unless a person said why, and writes down what was
/// taken beside a payment that can still come. It comes after the money, which shows what the debit would still pay.
pub(crate) async fn go_on(
    tx: &mut PgConnection,
    payer: &Payer,
    beside: &Beside,
    open: Vec<Open>,
    taken: (&'static str, Uuid, i64),
    actor: &Value,
) -> Result<bool> {
    let mut any = false;
    for Open { id, amount, page } in open {
        if !page && still_owed(tx, id, payer.id, amount).await? {
            if !beside.meant && beside.reason.is_none() {
                return Err(no_final_answer(payer, amount, beside));
            }
            continue;
        }
        let Some(reason) = &beside.reason else {
            return Err(Error::because(
                409,
                "with_bank",
                format!(
                    "The bank already has a debit of {} {} for this, and Harbor cannot stop it. The bank usually needs two to five working days, and most of them are paid. Nothing was written down.",
                    harbor_core::money::format(amount, &payer.currency),
                    payer.currency
                ),
            ));
        };
        // News about it that nobody could read yet stays.
        sqlx::query("UPDATE billing.payment SET look = CASE WHEN strpos(look, $3) > 0 THEN $2 || ' ' || $3 ELSE $2 END, version = version + 1 WHERE id = $1 AND found_ref IS NULL")
            .bind(id)
            .bind(TAKEN_BESIDE)
            .bind(NOT_READ)
            .execute(&mut *tx)
            .await?;
        let (kind, subject, minor) = taken;
        let about = json!({ "reason": reason, "club_id": payer.club_id, "amount_minor": minor, "currency": payer.currency, "with_id": id });
        audit(tx, actor, "payment.taken_beside", (kind, subject), payer.person_id, None, Some(about)).await?;
        any = true;
    }
    Ok(any)
}

/// Closes the page a payer may have open before the desk takes their money.
pub(crate) async fn close_page_for_desk(app: &App, account: Uuid) -> Result<()> {
    pay_links::close(app, account).await
}

/// Which of these accounts have a payment that is owed again although the provider has said something else about it since. It
/// may have been paid after all, so whoever does not work on bills takes nothing for it. It is over once somebody has looked.
pub(crate) async fn news_waits(db: &mut PgConnection, accounts: &[Uuid]) -> Result<Vec<Uuid>> {
    let sql = format!(
        "SELECT DISTINCT p.account_id FROM billing.payment p WHERE p.account_id = ANY($1) AND {NEWS_WAITS}
           AND (p.state IN ('declined', 'missed') OR EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.counted_minor > 0))"
    );
    Ok(sqlx::query_scalar(fixed(sql)).bind(accounts).fetch_all(db).await?)
}

/// Refuses money at the desk while `news_waits` for this payer. The payer must be held.
pub(crate) async fn no_news(tx: &mut PgConnection, payer: &Payer) -> Result<()> {
    if news_waits(tx, &[payer.id]).await?.is_empty() { Ok(()) } else { Err(Error::conflict(super::desk::HOLD)) }
}

/// The same refusal at the desk, where nobody can say that both are meant.
pub(crate) async fn none_open_at_desk(tx: &mut PgConnection, payer: &Payer) -> Result<()> {
    no_news(tx, payer).await?;
    if let Some(asks) = pay_links::asks_for(tx, payer.id).await? {
        return Err(page_open(payer, asks, " Take nothing until then."));
    }
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT amount_minor FROM billing.payment WHERE account_id = $1 AND state IN ('sent', 'unknown', 'pending') ORDER BY id DESC LIMIT 1",
    )
    .bind(payer.id)
    .fetch_optional(tx)
    .await?;
    match open {
        None => Ok(()),
        Some(open) => Err(Error::conflict(format!(
            "Another payment of {} {} is still on its way. Take nothing until it is known how it ended.",
            harbor_core::money::format(open, &payer.currency),
            payer.currency
        ))),
    }
}

/// Take a payment. One on file is charged, which only a person can do, and the answer says how that went. A key can write down
/// what was paid by cash, check or wire. On a hosted install the answer can take a few seconds: read the payment again while it is `sent`.
#[utoipa::path(post, path = "/v1/payments", operation_id = "takePayment", tag = "Billing", request_body = NewPayment,
    responses((status = 201, body = Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn take(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewPayment>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    if body.how == "stored" {
        caller.person()?;
    }
    take_with(app, caller, headers, body, "billing.write", "POST /v1/payments").await
}

/// The same for whoever may take money at the desk. `right` is asked for at the club of the account.
pub(crate) async fn take_with(app: App, caller: Caller, headers: HeaderMap, body: NewPayment, right: &str, route: &str) -> Result<Answer> {
    caller.need_any(&[right])?;
    let sight = Sight::of(&caller);
    if body.amount_minor <= 0 || body.amount_minor > 1_000_000_000_000 {
        return Err(Error::invalid("amount_minor", "Choose an amount above zero."));
    }
    let beside = if body.how == "stored" {
        close_page(&app, &caller, body.account_id, right).await?;
        None
    } else {
        Some(before_other_money(&app, &caller, body.account_id, body.even_if_open, body.open_reason.as_deref()).await?)
    };
    let mut change = match crate::change::begin(&app, &caller, &headers, &body, route).await? {
        crate::change::Begin::New(change) => change,
        crate::change::Begin::Repeat(answer) => return fresh_for(&app, answer, |p| sight.payment(p)).await,
    };
    let tx = &mut change.tx;
    let payer = hold(tx, body.account_id).await?;
    caller.need_of(right, payer.club_id, "account")?;
    let club = settings::club(tx, payer.club_id).await?;
    let actor = caller.actor();
    let open = match &beside {
        Some(beside) => none_open(tx, &payer, beside).await?,
        None => Vec::new(),
    };
    if let (None, Some(asks)) = (&beside, pay_links::asks_for(tx, payer.id).await?) {
        return Err(page_open(&payer, asks, ""));
    }
    if right != "billing.write" {
        no_news(tx, &payer).await?;
    }
    as_seen(tx, &payer, &Meant { bill: body.invoice_id, amount: body.amount_minor, saw_owed: body.owed_minor, again: body.again }).await?;
    not_too_much(tx, &club, &payer, body.invoice_id, body.amount_minor, body.more_than_owed, &actor).await?;
    let (id, ask) = if body.how == "stored" {
        if body.amount_minor > ledger::owes(tx, payer.id).await? {
            let sql = format!("SELECT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = $1 AND {MISSING_SINCE} IS NOT NULL)");
            if sqlx::query_scalar(fixed(sql)).bind(payer.id).fetch_one(&mut **tx).await? {
                return Err(Error::conflict(
                    "The money of an earlier payment is missing at the provider and can still arrive, so this can take it twice. Say on that payment first that it did not come. It is owed again then, and you can charge it.",
                ));
            }
        }
        // Whoever stands at the desk cannot look at the provider.
        let who = if right == "billing.write" { Who::Staff { caller: &caller, despite: body.despite_unread } } else { Who::Desk };
        let want = Want { amount: body.amount_minor, invoice: body.invoice_id, run_item: None, cause: "staff", method: body.method_id, actor: &actor };
        match begin_charge_for(&app, tx, &payer, want, who).await? {
            Began::Asked(id, ask) => (id, Some(ask)),
            Began::No(why) => return Err(Error::conflict(why)),
        }
    } else {
        (
            by_hand(
                tx,
                &club,
                &payer,
                &ByHand {
                    how: &body.how,
                    amount: body.amount_minor,
                    invoice: body.invoice_id,
                    reference: body.reference.as_deref(),
                    received_on: body.received_on,
                    cause: "staff",
                },
                &actor,
            )
            .await?,
            None,
        )
    };
    audit(
        tx,
        &actor,
        "payment.taken",
        ("payment", id),
        payer.person_id,
        None,
        Some(json!({ "amount_minor": body.amount_minor, "currency": payer.currency, "how": body.how })),
    )
    .await?;
    let doubt = match &beside {
        Some(beside) => go_on(tx, &payer, beside, open, ("payment", id, body.amount_minor), &actor).await?,
        None => false,
    };
    let mut payment = sight.payment(one(tx, id).await?);
    payment.note = doubt.then(|| "This is recorded. The other payment can still come, and stays on the list until it has ended.".into());
    let answer = Answer::new(StatusCode::CREATED, payment.row.version, &payment)?;
    let answer = change.finish(&app, answer).await?;
    if let Some(ask) = ask {
        send_saved(&app, *ask).await;
        return fresh_for(&app, answer, |p| sight.payment(p)).await;
    }
    Ok(answer)
}

/// The same answer with the payment as it stands now, or as it stood when it was saved.
pub(crate) async fn fresh(app: &App, answer: Answer) -> Result<Answer> {
    fresh_for(app, answer, |p| p).await
}

/// As `fresh`, with what whoever asks may see of it.
async fn fresh_for(app: &App, mut answer: Answer, seen: impl FnOnce(Payment) -> Payment) -> Result<Answer> {
    if let Some(id) = answer.body.get("id").and_then(Value::as_str).and_then(|id| id.parse().ok()) {
        let now = async { one(&mut *app.pool.acquire().await?, id).await };
        match now.await {
            Ok(payment) => {
                let payment = seen(payment);
                answer.version = Some(payment.row.version);
                answer.body = serde_json::to_value(payment)?;
            }
            Err(e) => tracing::error!(payment = %id, error = %e, "a payment could not be read again after it was saved"),
        }
    }
    Ok(answer)
}

pub struct ByHand<'a> {
    pub how: &'a str,
    pub amount: i64,
    pub invoice: Option<Uuid>,
    pub reference: Option<&'a str>,
    pub received_on: Option<NaiveDate>,
    pub cause: &'a str,
}

/// Records money that was handed over or sent to the bank.
pub async fn by_hand(tx: &mut PgConnection, club: &Club, payer: &Payer, h: &ByHand<'_>, actor: &Value) -> Result<Uuid> {
    if !["cash", "check", "wire"].contains(&h.how) {
        return Err(Error::invalid("how", "Choose a way to pay on file, cash, check or wire."));
    }
    let on = h.received_on.unwrap_or(club.today);
    if on > club.today {
        return Err(Error::invalid("received_on", "This day has not come yet."));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, invoice_id, how, amount_minor, taken_minor, currency, state, cause, reference, received_on, actor, settled_at)
         VALUES ($1, $2, $3, $4, $5, $6, $6, $7, 'paid', $8, nullif(trim($9), ''), $10, $11, now())",
    )
    .bind(id)
    .bind(club.id)
    .bind(payer.id)
    .bind(h.invoice)
    .bind(h.how)
    .bind(h.amount)
    .bind(&payer.currency)
    .bind(h.cause)
    .bind(h.reference)
    .bind(on)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    let sql = format!("{PAY} WHERE id = $1");
    let pay: Pay = sqlx::query_as(fixed(sql)).bind(id).fetch_one(&mut *tx).await?;
    if h.cause == "deposit" {
        // The money is in the bank already, waiting to be told whose it is.
        let left = put(tx, payer.id, h.amount, "payment", id, h.invoice).await?;
        let p = Post { club: club.id, kind: "payment", source: id, on: club.today, currency: &payer.currency, memo: "Payment", actor };
        post(tx, p, &[("unmatched", None, h.amount), ("receivable", Some(payer.id), left - h.amount), ("credit", Some(payer.id), -left)]).await?;
    } else {
        took(tx, club, payer, &pay, h.amount, actor).await?;
    }
    event(tx, actor, "payment.paid", ("payment", id), 1, json!({ "account_id": payer.id })).await?;
    debts::look(tx, club, payer.id).await?;
    Ok(id)
}

/// Ask the provider again what became of a payment and its refunds.
#[utoipa::path(post, path = "/v1/payments/{id}/ask", operation_id = "askAboutPayment", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = Payment), (status = 404, body = Problem)))]
pub async fn ask_again(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Payment>> {
    caller.need_any(&["billing.write"])?;
    let payment = one(&mut *app.pool.acquire().await?, id).await?;
    caller.need_of("billing.write", payment.row.club_id, "payment")?;
    let open = |state: &str| matches!(state, "sent" | "unknown" | "pending");
    if payment.row.cause == "link" {
        pay_links::asked_by_staff(&app, payment.row.account_id).await?;
    } else if open(&payment.row.state) {
        again(&app, id, false).await?;
    }
    for refund in payment.refunds.iter().filter(|r| open(&r.state)) {
        again(&app, refund.id, false).await?;
    }
    Ok(Json(one(&mut *app.pool.acquire().await?, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRefund {
    /// All that is left of the payment when empty.
    pub amount_minor: Option<i64>,
    pub reason: String,
    /// Whether it also comes off the bill. When false they owe it again.
    #[serde(default = "yes")]
    pub owes_less: bool,
}

fn yes() -> bool {
    true
}

/// Give back a payment or part of it, the way it was paid. Only a person can.
#[utoipa::path(post, path = "/v1/payments/{id}/refunds", operation_id = "refundPayment", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewRefund,
    responses((status = 201, body = Payment), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn refund(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewRefund>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    caller.just_proved()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = match crate::change::begin(&app, &caller, &headers, &body, &format!("POST /v1/payments/{id}/refunds")).await? {
        crate::change::Begin::New(change) => change,
        crate::change::Begin::Repeat(answer) => return fresh(&app, answer).await,
    };
    let tx = &mut change.tx;
    let (payer, pay) = held(tx, id).await?;
    caller.need_of("billing.write", pay.club_id, "payment")?;
    let club = settings::club(tx, pay.club_id).await?;
    let Some(taken) = pay.taken_minor else { return Err(Error::conflict("This payment did not go through, so there is nothing to give back.")) };
    let disputed: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM billing.dispute WHERE payment_id = $1 AND state <> 'won' LIMIT 1").bind(id).fetch_optional(&mut **tx).await?;
    if disputed.is_some() {
        return Err(Error::conflict("The bank has this money while the payment is disputed, so it cannot be refunded as well."));
    }
    let before: i64 = sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.refund WHERE payment_id = $1 AND state <> 'failed'")
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
    let kept = cards_used(tx, id).await?;
    let left = (taken - before - kept).max(0);
    if left == 0 && kept > 0 {
        return Err(Error::conflict("The gift card this paid for has been used, so nothing is left to give back."));
    }
    if left == 0 {
        return Err(Error::conflict("All of this payment has been given back already."));
    }
    let amount = body.amount_minor.unwrap_or(left);
    if amount <= 0 || amount > left {
        return Err(Error::invalid(
            "amount_minor",
            format!("Choose an amount above zero and up to {} {}.", harbor_core::money::format(left, &pay.currency), pay.currency),
        ));
    }
    limit(&caller, &club, before + amount)?;
    let ask = give_back(tx, &payer, &pay, (amount, body.owes_less), why, &caller.actor()).await?;
    let payment = one(tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, payment.row.version, &payment)?;
    let answer = change.finish(&app, answer).await?;
    if let Some(ask) = ask {
        send_saved(&app, ask).await;
    }
    fresh(&app, answer).await
}

/// Writes down that a payment or a part of it is given back. What it returns is asked of the provider once this is saved.
pub(super) async fn give_back(
    tx: &mut PgConnection,
    payer: &Payer,
    pay: &Pay,
    (amount, owes_less): (i64, bool),
    why: &str,
    actor: &Value,
) -> Result<Option<Ask>> {
    let (id, refund, actor) = (pay.id, Uuid::now_v7(), actor.clone());
    let through = pay.provider_account_id.zip(pay.provider_ref.clone());
    let asked_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor, settled_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, CASE WHEN $8 = 'done' THEN now() END) RETURNING created_at",
    )
    .bind(refund)
    .bind(id)
    .bind(payer.id)
    .bind(amount)
    .bind(&pay.currency)
    .bind(why)
    .bind(owes_less)
    .bind(if through.is_some() { "sent" } else { "done" })
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await?;
    audit(tx, &actor, "refund.asked", ("payment", id), payer.person_id, None, Some(json!({ "amount_minor": amount, "currency": pay.currency, "reason": why })))
        .await?;
    Ok(match through {
        Some((account, payment_ref)) => {
            let account = where_it_was_asked(tx, account, id).await?;
            let what = What::Refund(RefundAsk { reference: refund, payment_ref, amount_minor: amount, currency: pay.currency.clone(), asked_at });
            Some(question(tx, &account, "refund", refund, what).await?)
        }
        None => {
            let back = Back {
                payment_id: id,
                amount_minor: amount,
                reason: why.into(),
                owes_less,
                state: "done".into(),
                actor,
                created_at: asked_at,
                provider_ref: None,
                version: 1,
            };
            gave_back(tx, payer, pay, refund, &back).await?;
            None
        }
    })
}

/// How much of the gift cards a payment paid for has been used. That part is never given back.
async fn cards_used(tx: &mut PgConnection, payment: Uuid) -> Result<i64> {
    let paid: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT s.invoice_id, sum(s.amount_minor)::bigint FROM billing.settlement s JOIN billing.gift_card g ON g.invoice_id = s.invoice_id
         WHERE s.kind <> 'to_credit' AND (s.source_id = $1 OR s.source_id IN (SELECT id FROM billing.refund WHERE payment_id = $1)) GROUP BY s.invoice_id ORDER BY s.invoice_id",
    )
    .bind(payment)
    .fetch_all(&mut *tx)
    .await?;
    let mut used = 0;
    for (invoice, paid) in paid {
        let left = invoices::sold_card(tx, invoice).await?.map_or(0, |c| c.1);
        used += (paid - left).max(0);
    }
    Ok(used)
}

const DISPUTED_NOW: &str = "The bank has this money while the payment is disputed. It stays listed until that has ended.";

/// Why nobody can say anything yet about money that came twice.
async fn on_its_way_back(tx: &mut PgConnection, id: Uuid) -> Result<Option<Error>> {
    let (disputed, sent): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = $1 AND state = 'open'), EXISTS (SELECT 1 FROM billing.refund WHERE payment_id = $1 AND state IN ('sent', 'unknown'))",
    )
    .bind(id)
    .fetch_one(tx)
    .await?;
    Ok(if disputed {
        Some(Error::conflict(DISPUTED_NOW))
    } else {
        sent.then(|| Error::conflict("A refund of this is on its way. It stays listed until the provider says how that ended."))
    })
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct KeepCredit {
    /// Why it is not given back.
    pub reason: String,
}

/// Keep what came twice, was never asked for or came back from a refund, as account credit, with a reason. It pays what they owe
/// first, and then the next bills, and the payment is no longer among those to look at. Only a person who signed in can do this.
#[utoipa::path(post, path = "/v1/payments/{id}/keep-credit", operation_id = "keepPaymentAsCredit", tag = "Billing", params(("id" = Uuid, Path)), request_body = KeepCredit,
    responses((status = 200, body = Payment), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn keep_credit(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<KeepCredit>) -> Result<Json<Payment>> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let reason = invoices::reason(&body.reason)?;
    let mut tx = app.pool.begin().await?;
    let (payer, pay) = held(&mut tx, id).await?;
    caller.need_of("billing.write", pay.club_id, "payment")?;
    let Some(minor) = still_twice(&mut tx, id).await? else {
        return Err(Error::conflict("Nothing that came twice is left of this payment."));
    };
    if let Some(no) = on_its_way_back(&mut tx, id).await? {
        return Err(no);
    }
    let before: Option<String> = sqlx::query_scalar("SELECT look FROM billing.payment WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE billing.payment SET look = $2, version = version + 1 WHERE id = $1")
        .bind(id)
        .bind(before.as_deref().and_then(besides_twice))
        .execute(&mut *tx)
        .await?;
    let about = json!({ "reason": reason, "club_id": pay.club_id, "amount_minor": minor, "currency": pay.currency });
    audit(&mut tx, &caller.actor(), "payment.kept_as_credit", ("payment", id), payer.person_id, None, Some(about)).await?;
    let club = settings::club(&mut tx, pay.club_id).await?;
    pay_with_kept(&mut tx, &club, &payer, id, &caller.actor()).await?;
    debts::look(&mut tx, &club, payer.id).await?;
    let payment = one(&mut tx, id).await?;
    stop_or_refuse(&app, &mut tx, Some(payer.id)).await.map_err(nothing_was_changed)?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(payment))
}

/// Uses their credit for what they owe, now that the money of a payment is part of it, and says what each part of it paid.
async fn pay_with_kept(tx: &mut PgConnection, club: &Club, payer: &Payer, payment: Uuid, actor: &Value) -> Result<()> {
    let source = Uuid::now_v7();
    let used = invoices::use_credit_as(tx, club, payer, source, actor).await?;
    let bills: Vec<(Uuid, i64)> =
        sqlx::query_as("SELECT invoice_id, amount_minor FROM billing.settlement WHERE source_id = $1 ORDER BY id").bind(source).fetch_all(&mut *tx).await?;
    // What came over from an old system has no bill.
    let rest = used - bills.iter().map(|b| b.1).sum::<i64>();
    let paid = bills.into_iter().map(|(bill, minor)| ("invoice", bill, minor)).chain((rest > 0).then_some(("account", payer.id, rest)));
    for (what, id, minor) in paid {
        let about = json!({ "club_id": club.id, "amount_minor": minor, "currency": payer.currency, "with_id": payment });
        audit(tx, actor, "credit.used", (what, id), payer.person_id, None, Some(about)).await?;
    }
    Ok(())
}

/// Clears the mark on a payment that somebody has looked at. Not while money that came twice is neither given back nor used:
/// that is given back, or kept as credit with a reason. Only a person can.
#[utoipa::path(post, path = "/v1/payments/{id}/looked", operation_id = "markPaymentLookedAt", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = Payment), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn looked(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Payment>> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let mut tx = app.pool.begin().await?;
    let (payer, pay) = held(&mut tx, id).await?;
    caller.need_of("billing.write", pay.club_id, "payment")?;
    let sql = format!("SELECT look, coalesce({COLLECTS_UNTIL} <= now(), false) FROM billing.payment p WHERE id = $1");
    let (before, over): (Option<String>, bool) = sqlx::query_as(fixed(sql)).bind(id).fetch_one(&mut *tx).await?;
    if over {
        return Err(Error::conflict("Nobody knows yet whether this payment was collected. Ask the provider, and say whether it was."));
    }
    if pay.took_other() {
        return Err(Error::conflict("The provider took money for this. Give it back there, and then let go of this payment."));
    }
    if pay.found_ref.is_some() && matches!(pay.state.as_str(), "sent" | "unknown" | "pending") {
        return Err(Error::conflict("Somebody found this at the provider. It stays listed until the provider's notice comes."));
    }
    if before.as_deref().is_some_and(|b| b.contains(TAKEN_BESIDE)) && matches!(pay.state.as_str(), "sent" | "unknown" | "pending") {
        return Err(Error::conflict("Other money was taken for this, and it can still be paid. It stays listed until it has ended."));
    }
    if let Some(minor) = still_twice(&mut tx, id).await? {
        let still = still_there(before.as_deref().unwrap_or_default(), minor, &pay.currency);
        return Err(on_its_way_back(&mut tx, id).await?.unwrap_or_else(|| Error::because(409, "paid_twice", still)));
    }
    if let Some(before) = before {
        sqlx::query("UPDATE billing.payment SET look = NULL, version = version + 1 WHERE id = $1").bind(id).execute(&mut *tx).await?;
        audit(&mut tx, &caller.actor(), "payment.looked_at", ("payment", id), payer.person_id, Some(json!({ "look": before })), None).await?;
    }
    let payment = one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(payment))
}

/// What the function outside the network does with one question from the bucket.
///
/// The bucket can announce one file twice, also at the same moment, and a question comes back when this stops halfway.
/// So a mark that only one can write comes before anything that moves money. Whoever finds it only asks what became of it.
///
/// It has to be over by `until`. A question that is not sent in time is left for the next try.
pub async fn tell_until(
    files: &crate::files::Files,
    keys: &std::collections::HashMap<String, provider::Keys>,
    key: &str,
    until: tokio::time::Instant,
) -> anyhow::Result<()> {
    // No file means it was answered already.
    let Some(bytes) = files.get(key).await? else { return Ok(()) };
    if key.starts_with(provider::KEYS) {
        let provider::ComparesKeys { look } = serde_json::from_slice(&bytes)?;
        put_back(files, keys, &look, until).await?;
        return files.remove(key).await;
    }
    let mut ask: Ask = serde_json::from_slice(&bytes)?;
    let (begun, ended) = (format!("payments/begun/{}", ask.id), format!("payments/begun/{}.end", ask.id));
    let first = !ask.what.moves_money() || files.put_new(&begun, Vec::new()).await?;
    // The second mark is written by whoever asks once more, or by the first when it was turned down. After that nobody asks
    // again, so only then is it certain that nothing was taken.
    let gate = Gate::new(files, ask.id, until);
    let closed = if first || files.put_new(&ended, serde_json::to_vec(&None::<Said>)?).await? { None } else { closed(files, &ended).await? };
    let said = match closed {
        Some(said) => said,
        None => {
            if !first {
                ask.what = ask.what.once_more();
            }
            let said = provider::answer(files, keys, &ask, &gate).await?;
            let alone = !ask.what.moves_money() || said.turned_down().is_none() || files.put_new(&ended, serde_json::to_vec(&Some(&said))?).await?;
            if alone { said } else { said.for_a_repeat() }
        }
    };
    if let (What::Notice { .. }, Said::Unknown { why }) = (&ask.what, &said) {
        provider::tried_with(files, keys, &ask).await?;
        anyhow::bail!("a notice could not be read yet: {why}");
    }
    if let (What::Notice { .. }, Said::Refused { .. }) = (&ask.what, &said) {
        provider::keep_unread(files, keys, &ask).await?;
    }
    // What a notice says was read. It can hold the number of an account, which goes no further.
    if let What::Notice { headers, body } = &mut ask.what {
        headers.clear();
        body.clear();
    }
    // Each answer has a file of its own, so none is written over before it is recorded.
    let answer = Uuid::now_v7();
    let heard = Heard { ask, said };
    files.put(&provider::answer_file(answer), serde_json::to_vec(&heard)?).await?;
    files.put(&format!("{}{}-{answer}.json", provider::HEARD, heard.ask.provider_account), serde_json::to_vec(&Job::Heard(answer))?).await?;
    gate.waits(&heard.ask.what, &heard.said, answer).await?;
    files.remove(key).await?;
    // The question is over, and nothing about the notices of others changes that.
    if let Err(e) = put_back(files, keys, &heard.ask, until).await {
        tracing::error!(error = %e, "notices from before the keys changed could not be put back yet");
    }
    Ok(())
}

/// Puts back what was refused with other keys, for a while. What is left then has its turn with the next question or look.
async fn put_back(
    files: &crate::files::Files,
    keys: &std::collections::HashMap<String, provider::Keys>,
    ask: &Ask,
    until: tokio::time::Instant,
) -> anyhow::Result<()> {
    let soon = (tokio::time::Instant::now() + provider::LOOKS_FOR).min(until - Duration::from_secs(5));
    tokio::time::timeout_at(soon, provider::read_again(files, keys, ask)).await.unwrap_or_else(|_| {
        tracing::warn!("time ran out before all notices from before the keys changed were put back");
        Ok(())
    })
}

/// The same for one that a queue announced, which can be days after it was made.
pub async fn tell_announced(
    files: &crate::files::Files,
    keys: &std::collections::HashMap<String, provider::Keys>,
    key: &str,
    until: tokio::time::Instant,
) -> anyhow::Result<()> {
    if key.starts_with(provider::KEYS) {
        return tell_until(files, keys, key, until).await;
    }
    let Some(bytes) = files.get(key).await? else { return Ok(()) };
    let ask: Ask = serde_json::from_slice(&bytes)?;
    // The release before gave a notice a name that does not say whose it is. Under its own it is announced anew.
    if matches!(ask.what, What::Notice { .. }) && key == provider::question_file(ask.id) {
        files.put(&provider::file_of(&ask), bytes).await?;
        return files.remove(key).await;
    }
    if ask.is_over(Utc::now()) {
        tracing::warn!(key, "a question to a payment provider came back too late and was dropped");
        return files.remove(key).await;
    }
    tell_until(files, keys, key, until).await
}

/// Gives the job for an answer the name that says whose it is, when the release before made it without. One without it
/// is on no list. False when it has that name, or when its answer is gone.
pub async fn name_anew(files: &crate::files::Files, key: &str, answer: Uuid) -> anyhow::Result<bool> {
    if key.starts_with(provider::HEARD) {
        return Ok(false);
    }
    let Some(bytes) = files.get(&provider::answer_file(answer)).await? else { return Ok(false) };
    let heard: Heard = serde_json::from_slice(&bytes)?;
    files.put(&format!("{}{}-{answer}.json", provider::HEARD, heard.ask.provider_account), serde_json::to_vec(&Job::Heard(answer))?).await?;
    files.remove(key).await?;
    Ok(true)
}

/// The same with all the time there is.
pub async fn tell(files: &crate::files::Files, keys: &std::collections::HashMap<String, provider::Keys>, key: &str) -> anyhow::Result<()> {
    tell_until(files, keys, key, tokio::time::Instant::now() + provider::ASKS_FOR).await
}

/// How a question was turned down for good. None when it was asked once more instead.
async fn closed(files: &crate::files::Files, ended: &str) -> anyhow::Result<Option<Said>> {
    Ok(serde_json::from_slice(&files.get(ended).await?.unwrap_or_else(|| b"null".to_vec()))?)
}

#[cfg(test)]
mod which_card {
    use super::*;

    fn at(second: i64) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(second, 0)
    }

    #[test]
    fn the_newest_by_the_providers_clock_or_the_one_a_person_chose() {
        let there = |newest, chosen| There { usual: Some("old".into()), newest, chosen, ..There::default() };
        for (newest, chosen, new, current, expected) in [
            (at(10), None, at(11), None, Some(true)),
            (at(10), None, at(9), None, Some(false)),
            // Nobody said when, on one side or on both.
            (None, None, at(9), None, Some(true)),
            (at(10), None, None, None, Some(false)),
            (at(10), None, None, Some("new"), Some(false)),
            (None, None, None, None, None),
            (None, None, None, Some("new"), None),
            (None, None, None, Some("old"), Some(false)),
            // The same second.
            (at(10), None, at(10), Some("new"), Some(true)),
            (at(10), None, at(10), Some("old"), Some(false)),
            (at(10), None, at(10), None, Some(false)),
            // A person chose the old one after the new one was stored, or before.
            (at(5), at(12), at(11), Some("new"), Some(false)),
            (at(5), at(11), at(11), Some("new"), Some(false)),
            (None, at(12), None, None, Some(false)),
            (at(5), at(8), at(11), None, Some(true)),
        ] {
            assert_eq!(there(newest, chosen).gives_way_to("new", new, current), expected, "{newest:?} {chosen:?} {new:?} {current:?}");
        }
        assert_eq!(there(at(10), at(12)).gives_way_to("old", None, None), Some(true), "it is the usual one already");
        assert_eq!(There::default().gives_way_to("new", None, None), Some(true), "the first one");
        assert_eq!(There { newest: at(10), ..There::default() }.gives_way_to("new", at(9), None), Some(false), "a newer one was removed");
        assert_eq!(There { removed: at(10), ..There::default() }.gives_way_to("new", at(9), None), Some(false), "it was removed itself since");
    }
}
