//! Whether this database is the one that asked for the last payment.
//!
//! A database that was put back to an earlier time says nothing about it, and would charge again what was
//! charged since. So before a question that can move money leaves, a mark is kept beside the files with what
//! was asked. A database that does not know the last mark is older than it. It then takes no payment until
//! what it does not know is on the list and a person says that Harbor goes on.

use crate::billing::ledger::PAYER;
use crate::db::fixed;
use crate::files::Files;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool};
use tokio::sync::Mutex;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices::hold;
use super::provider::{Ask, PRETEND, What};
use super::{harbor, payments, stops};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result};

/// Whoever asks for a payment meanwhile is told this, also the payer.
pub const STOPPED: &str = "No payments are taken at the moment. Somebody at the club has to look at Billing first.";

const NOW: &str = "asked/now.json";
const GONE: &str = "asked/gone.json";

fn list(mark: Uuid) -> String {
    format!("asked/{mark}.json")
}

/// Kept beside the files: the last mark.
#[derive(Serialize, Deserialize)]
struct Last {
    mark: Uuid,
}

/// Kept beside the files for each mark: what was asked under it, and the mark before.
#[derive(Serialize, Deserialize)]
struct Under {
    before: Option<Uuid>,
    asks: Vec<Asked>,
}

/// Enough to put a payment or refund on the list again. Holds no name and nothing a card could be charged with.
#[derive(Clone, Serialize, Deserialize, FromRow)]
struct Asked {
    /// The payment or refund.
    id: Uuid,
    provider_account_id: Uuid,
    provider: Option<String>,
    club_id: Option<Uuid>,
    account_id: Uuid,
    amount_minor: i64,
    currency: String,
    asked_at: DateTime<Utc>,
    /// For a refund, the payment it gives back.
    refund_of: Option<Uuid>,
    owes_less: Option<bool>,
    cause: Option<String>,
    how: Option<String>,
    invoice_id: Option<Uuid>,
    method_id: Option<Uuid>,
    terminal_id: Option<Uuid>,
}

/// Whether this Harbor keeps marks. The demo takes no real money, and neither do invented people.
fn watched(app: &App) -> bool {
    app.place.is_none() && app.team.as_ref().is_none_or(|t| !t.invents())
}

/// Asking what became of a charge can send it again, so that counts too.
fn moves_money(ask: &Ask) -> bool {
    ask.provider != PRETEND
        && matches!(ask.what, What::Charge(_) | What::ChargeState(_) | What::Refund(_) | What::RefundState(_) | What::DeskCharge(_) | What::PayPage(_))
}

const ASKED_BEFORE: &str = "This was asked for before the database was put back, and Harbor does not send it again. Look for {id} at the provider, and say here what became of it. Until then, nothing else is charged.";

/// Whether this payment or refund was asked for before the database was put back. What became of it may be known only to
/// the database that is gone, so it is looked for and never sent again.
pub(super) async fn from_before(db: &mut PgConnection, id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.put_back_ask WHERE id = $1)").bind(id).fetch_one(db).await?)
}

/// Whether a refund of this payment is not on the list yet.
pub(super) async fn refund_waits(db: &mut PgConnection, payment: Uuid) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM billing.put_back_ask WHERE state <> 'listed' AND outcome IS DISTINCT FROM 'not_done' AND asked ->> 'refund_of' = $1::uuid::text)";
    Ok(sqlx::query_scalar(sql).bind(payment).fetch_one(db).await?)
}

/// Kept beside the files: until when questions belong to a database that is gone.
#[derive(Serialize, Deserialize)]
struct Gone {
    until: DateTime<Utc>,
}

/// Whether a question that lies beside the files is from before a person said go on. It is for whoever has no database.
pub(super) async fn left_behind(files: &Files, ask: &Ask) -> anyhow::Result<bool> {
    let Some(bytes) = files.get(GONE).await? else { return Ok(false) };
    let gone: Gone = serde_json::from_slice(&bytes)?;
    let made = ask.id.get_timestamp().map(|t| t.to_unix());
    Ok(made.is_none_or(|(at, nanos)| (at.cast_signed(), nanos) <= (gone.until.timestamp(), gone.until.timestamp_subsec_nanos())))
}

pub(crate) async fn is_put_back(db: &mut PgConnection) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.is_put_back()").fetch_one(db).await?)
}

/// The last mark, if there is one, and what the file has to be still when another takes its place.
type Seen = (Option<Uuid>, Option<String>);

/// Reads the last mark, and says why this database may not be the one that made it.
async fn compare(app: &App, came_back: bool) -> Result<(Seen, Option<&'static str>)> {
    // Asked before the file is read, or the first mark of all could be placed in between.
    let placed: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.mark WHERE placed_at IS NOT NULL)").fetch_one(&app.pool).await?;
    let Some((bytes, tag)) = app.files.tagged(NOW).await? else {
        let real = "SELECT EXISTS (SELECT 1 FROM billing.provider_account WHERE provider <> $1 AND state = 'on')";
        let gone = placed || (came_back && sqlx::query_scalar(real).bind(PRETEND).fetch_one(&app.pool).await?);
        return Ok(((None, None), gone.then_some("elsewhere")));
    };
    let last: Last = serde_json::from_slice(&bytes).map_err(|e| Error::Broken(e.into()))?;
    Ok(((Some(last.mark), Some(tag)), (!knows(&app.pool, last.mark).await?).then_some("older")))
}

async fn knows(pool: &PgPool, mark: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.mark WHERE id = $1)").bind(mark).fetch_one(pool).await?)
}

/// Whether this install was made from a snapshot. Its files are new, so nothing else says it.
fn from_snapshot() -> bool {
    std::env::var("HARBOR_FROM_SNAPSHOT").is_ok_and(|v| !v.is_empty())
}

/// Notes that this database is not the one that asked last. `asking` is a question that was about to leave now, so it is
/// known that this one never did.
async fn found(app: &App, why: &str, asking: Option<Uuid>) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let id = Uuid::now_v7();
    let new = sqlx::query(
        "INSERT INTO billing.put_back (id, why, knows_until) VALUES ($1, $2, (SELECT max(occurred_at) FROM platform.audit_log)) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(why)
    .execute(&mut *tx)
    .await?;
    if new.rows_affected() == 1 {
        put_open_on_the_list(&mut tx, id, asking).await?;
        tracing::error!(why, "this database is not the one that asked for the last payment, so none are taken until a person says so");
        audit(&mut tx, &harbor(), "billing.put_back", ("put_back", id), None, None, Some(json!({ "why": why }))).await?;
        event(&mut tx, &harbor(), "billing.put_back", ("put_back", id), 1, json!({})).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// What had no answer at the time this database is from may have been taken since. Nobody knows, so from here on it is
/// only asked about, as `unknown`, and never sent as if it were new. It is named to the person who says go on.
async fn put_open_on_the_list(tx: &mut PgConnection, put_back: Uuid, asking: Option<Uuid>) -> Result<()> {
    let payments = "WITH open AS (UPDATE billing.payment SET state = 'unknown', look = replace($3, '{id}', id::text), version = version + 1
           WHERE state IN ('sent', 'unknown') AND provider <> $2 AND provider_account_id IS NOT NULL AND (method_id IS NOT NULL OR terminal_id IS NOT NULL)
             AND id NOT IN (SELECT subject_id FROM billing.provider_ask WHERE id = $4 AND what IN ('charge', 'desk_charge'))
           RETURNING id, provider_account_id, account_id, amount_minor, currency, created_at)
         INSERT INTO billing.put_back_ask (id, put_back_id, asked_at, was_open, asked)
         SELECT id, $1, created_at, true, jsonb_build_object('id', id, 'provider_account_id', provider_account_id, 'account_id', account_id, 'amount_minor', amount_minor,
           'currency', currency, 'asked_at', created_at) FROM open
         ON CONFLICT (id) DO UPDATE SET put_back_id = excluded.put_back_id, was_open = true, state = 'waiting'";
    sqlx::query(payments).bind(put_back).bind(PRETEND).bind(ASKED_BEFORE).bind(asking).execute(&mut *tx).await?;
    let refunds = "WITH open AS (UPDATE billing.refund r SET state = 'unknown', version = r.version + (r.state <> 'unknown')::int FROM billing.payment p
           WHERE p.id = r.payment_id AND r.state IN ('sent', 'unknown') AND p.provider <> $2 AND p.provider_account_id IS NOT NULL
             AND r.id NOT IN (SELECT subject_id FROM billing.provider_ask WHERE id = $3 AND what = 'refund')
           RETURNING r.id, r.account_id, r.amount_minor, r.currency, r.created_at, r.payment_id, r.owes_less, p.provider_account_id)
         INSERT INTO billing.put_back_ask (id, put_back_id, asked_at, was_open, asked)
         SELECT id, $1, created_at, true, jsonb_build_object('id', id, 'provider_account_id', provider_account_id, 'account_id', account_id, 'amount_minor', amount_minor,
           'currency', currency, 'asked_at', created_at, 'refund_of', payment_id, 'owes_less', owes_less) FROM open
         ON CONFLICT (id) DO UPDATE SET put_back_id = excluded.put_back_id, was_open = true, state = 'waiting'";
    sqlx::query(refunds).bind(put_back).bind(PRETEND).bind(asking).execute(tx).await?;
    Ok(())
}

/// Lets payments wait for a person after something that Harbor itself did, if there ever was a payment provider.
pub(crate) async fn wait(db: &mut PgConnection, why: &str) -> Result<()> {
    let id = Uuid::now_v7();
    let sql = "INSERT INTO billing.put_back (id, why, knows_until) SELECT $1, $2, (SELECT max(occurred_at) FROM platform.audit_log) WHERE EXISTS (SELECT 1 FROM billing.provider_account WHERE provider <> $3) ON CONFLICT DO NOTHING";
    if sqlx::query(sql).bind(id).bind(why).bind(PRETEND).execute(&mut *db).await?.rows_affected() == 1 {
        put_open_on_the_list(db, id, None).await?;
    }
    Ok(())
}

/// Whether payments wait for a person. Looks at the mark, and puts what is missing on the list.
pub async fn look(app: &App) -> Result<bool> {
    look_as(app, from_snapshot()).await
}

/// The same, for an install that `came_back` from a snapshot or not.
pub async fn look_as(app: &App, came_back: bool) -> Result<bool> {
    if !watched(app) {
        return Ok(false);
    }
    if !is_put_back(&mut *app.pool.acquire().await?).await? {
        let (_, Some(why)) = compare(app, came_back).await? else {
            put_on_the_list(app).await?;
            return Ok(false);
        };
        found(app, why, None).await?;
    }
    read_marks(app).await?;
    put_on_the_list(app).await?;
    Ok(true)
}

/// Before a question leaves: keeps a mark for it, if this is still the database that made the last one.
/// The same mark stands for everything that waits to leave with it.
pub(super) async fn may_leave(app: &App, ask: &Ask) -> Result<bool> {
    if watched(app) && moves_money(ask) { keep_mark(app, Some(ask.id)).await } else { Ok(true) }
}

/// The same for something that is sent another way than to a payment provider. What it was is not on the
/// list afterwards, so whoever sends it finds that out.
pub async fn may_send(app: &App) -> Result<bool> {
    if watched(app) { keep_mark(app, None).await } else { Ok(true) }
}

async fn keep_mark(app: &App, ask: Option<Uuid>) -> Result<bool> {
    // One at a time here. Other programs with the same database are told apart by the file itself.
    static TURN: Mutex<()> = Mutex::const_new(());
    let _turn = TURN.lock().await;
    for wait in 0..40u64 {
        if is_put_back(&mut *app.pool.acquire().await?).await? {
            return Ok(false);
        }
        // Whoever left before may have kept a mark for this one too.
        let kept: Option<bool> =
            sqlx::query_scalar("SELECT m.placed_at IS NOT NULL FROM billing.provider_ask k JOIN billing.mark m ON m.id = k.mark_id WHERE k.id = $1")
                .bind(ask)
                .fetch_optional(&app.pool)
                .await?;
        if kept == Some(true) {
            return Ok(true);
        }
        let ((last, tag), why) = compare(app, from_snapshot()).await?;
        if let Some(why) = why {
            found(app, why, ask).await?;
            return Ok(false);
        }
        let mark = Uuid::now_v7();
        let asks = under(&app.pool, mark, ask).await?;
        stops::here().await;
        if place(app, mark, Under { before: last, asks }, tag.as_deref()).await? {
            return Ok(true);
        }
        // Another program was faster, so its mark is looked at first. If it was kept after all and only the word of
        // that was lost, one more mark does no harm.
        tokio::time::sleep(std::time::Duration::from_millis(20 * (wait + 1).min(10))).await;
    }
    Err(Error::Broken(anyhow::anyhow!("a payment could not be marked, because others were always faster")))
}

/// Keeps a mark that is saved in the database as the last one, unless another took that place meanwhile.
async fn place(app: &App, mark: Uuid, under: Under, tag: Option<&str>) -> Result<bool> {
    let bytes = |v: serde_json::Result<Vec<u8>>| v.map_err(|e| Error::Broken(e.into()));
    app.files.put(&list(mark), bytes(serde_json::to_vec(&under))?).await?;
    stops::here().await;
    let kept = app.files.swap(NOW, bytes(serde_json::to_vec(&Last { mark }))?, tag).await?;
    if kept {
        stops::here().await;
        placed_now(app, mark).await?;
        stops::here().await;
    }
    Ok(kept)
}

async fn placed_now(app: &App, mark: Uuid) -> Result<()> {
    sqlx::query("UPDATE billing.mark SET placed_at = coalesce(placed_at, now()) WHERE id = $1").bind(mark).execute(&app.pool).await?;
    Ok(())
}

/// Puts a question, and those that no mark stands for yet, under a new one. Saved before the mark is kept, so
/// whoever knows the mark knows them too.
async fn under(pool: &PgPool, mark: Uuid, ask: Option<Uuid>) -> Result<Vec<Asked>> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO billing.mark (id) VALUES ($1)").bind(mark).execute(&mut *tx).await?;
    sqlx::query(
        "UPDATE billing.provider_ask SET mark_id = $1 WHERE id = $2 OR id IN (
           SELECT k.id FROM billing.provider_ask k JOIN billing.provider_account v ON v.id = k.provider_account_id
           WHERE k.mark_id IS NULL AND k.answered_at IS NULL AND k.created_at > now() - interval '1 hour' AND v.provider <> $3
             AND k.what IN ('charge', 'charge_state', 'refund', 'refund_state', 'desk_charge', 'pay_page') ORDER BY k.id LIMIT 500 FOR UPDATE OF k SKIP LOCKED)",
    )
    .bind(mark)
    .bind(ask)
    .bind(PRETEND)
    .execute(&mut *tx)
    .await?;
    let asks = sqlx::query_as(
        "SELECT p.id, p.provider_account_id, p.provider, p.club_id, p.account_id, p.amount_minor, p.currency::text AS currency, p.created_at AS asked_at, NULL::uuid AS refund_of, NULL::boolean AS owes_less,
           p.cause, p.how, p.invoice_id, p.method_id, p.terminal_id
         FROM billing.payment p WHERE p.provider_account_id IS NOT NULL AND p.id IN (SELECT subject_id FROM billing.provider_ask WHERE mark_id = $1)
         UNION ALL
         SELECT r.id, p.provider_account_id, p.provider, p.club_id, r.account_id, r.amount_minor, r.currency::text, r.created_at, r.payment_id, r.owes_less, NULL, NULL, NULL, NULL, NULL
         FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
         WHERE p.provider_account_id IS NOT NULL AND r.id IN (SELECT subject_id FROM billing.provider_ask WHERE mark_id = $1)",
    )
    .bind(mark)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(asks)
}

/// Goes back from the last mark to one this database knows, and notes what was asked in between.
async fn read_marks(app: &App) -> Result<()> {
    let row: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, mark_id FROM billing.put_back WHERE went_on_at IS NULL").fetch_optional(&app.pool).await?;
    let Some((id, read)) = row else { return Ok(()) };
    let ((Some(last), _), _) = compare(app, false).await? else { return Ok(()) };
    if read == Some(last) {
        return Ok(());
    }
    let (mut at, mut all_known, mut asks) = (Some(last), true, Vec::new());
    while let Some(mark) = at {
        if knows(&app.pool, mark).await? {
            break;
        }
        let Some(bytes) = app.files.get(&list(mark)).await? else {
            all_known = false;
            break;
        };
        let under: Under = serde_json::from_slice(&bytes).map_err(|e| Error::Broken(e.into()))?;
        asks.extend(under.asks);
        at = under.before;
    }
    // Nothing that it knows came up, down to the first mark of all.
    let before_first = all_known && at.is_none();
    let mut tx = app.pool.begin().await?;
    for a in asks {
        sqlx::query(
            "INSERT INTO billing.put_back_ask (id, put_back_id, asked, asked_at)
             SELECT $1, $2, $3, $4 WHERE NOT EXISTS (SELECT 1 FROM billing.payment WHERE id = $1) AND NOT EXISTS (SELECT 1 FROM billing.refund WHERE id = $1) ON CONFLICT DO NOTHING",
        )
        .bind(a.id)
        .bind(id)
        .bind(sqlx::types::Json(&a))
        .bind(a.asked_at)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE billing.put_back SET mark_id = $2, all_known = $3, before_first = $4 WHERE id = $1")
        .bind(id)
        .bind(last)
        .bind(all_known && !before_first)
        .bind(before_first)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Puts what was asked for among the payments, without an answer. From there on it goes the way of every payment
/// nobody heard back about, and its payer is charged for nothing else before it has an end.
pub(super) async fn put_on_the_list(app: &App) -> Result<()> {
    let waiting: Vec<Uuid> =
        sqlx::query_scalar(
        // One for a person comes back here when the payer or the payment it belongs to has become known after all.
        "SELECT id FROM billing.put_back_ask k WHERE state = 'waiting'
           OR state = 'by_hand' AND outcome IS NULL AND asked ->> 'refund_of' IS NULL AND EXISTS (SELECT 1 FROM billing.account WHERE id = (k.asked ->> 'account_id')::uuid)
           OR state = 'by_hand' AND outcome IS DISTINCT FROM 'not_done' AND EXISTS (SELECT 1 FROM billing.payment WHERE id = (k.asked ->> 'refund_of')::uuid AND taken_minor IS NOT NULL)
         ORDER BY asked_at, id",
    )
    .fetch_all(&app.pool)
    .await?;
    let mut listed = Vec::new();
    for id in waiting {
        // One that cannot be written keeps its place and its payer held, and is tried again next time. The others go on.
        match one_on_the_list(app, id).await {
            Ok(true) => listed.push(id),
            Ok(false) => {}
            Err(e) => tracing::error!(payment = %id, error = %e, "could not put a payment from before on the list"),
        }
    }
    // Only now, because every answer comes back here for what was waiting for it.
    for id in listed {
        if let Err(e) = payments::what_became_of(app, id).await {
            tracing::error!(payment = %id, error = %e, "could not ask what became of a payment");
        }
    }
    Ok(())
}

/// Whether it came onto the list just now.
async fn one_on_the_list(app: &App, id: Uuid) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    // Somebody else may have put it there meanwhile.
    let one: Option<(sqlx::types::Json<Asked>, bool)> =
        sqlx::query_as("SELECT asked, was_open FROM billing.put_back_ask WHERE id = $1 AND state <> 'listed' FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((sqlx::types::Json(a), was_open)) = one else { return Ok(false) };
    let state = if was_open {
        "listed"
    } else if a.refund_of.is_some() {
        refund_listed(&mut tx, &a).await?
    } else {
        payment_listed(&mut tx, &a).await?
    };
    sqlx::query("UPDATE billing.put_back_ask SET state = $2 WHERE id = $1").bind(id).bind(state).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(state == "listed")
}

async fn payment_listed(tx: &mut PgConnection, a: &Asked) -> Result<&'static str> {
    let payer: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.account WHERE id = $1)").bind(a.account_id).fetch_one(&mut *tx).await?;
    if !payer {
        return Ok("by_hand");
    }
    hold(tx, a.account_id).await?;
    let saved = sqlx::query(
        // What it was paid with may be newer than this database. The payer is held all the same.
        "INSERT INTO billing.payment (id, club_id, account_id, invoice_id, method_id, terminal_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor, created_at, look, tried_on)
         SELECT $1, a.club_id, a.id, (SELECT id FROM billing.invoice WHERE id = $3 AND account_id = a.id), (SELECT id FROM billing.payment_method WHERE id = $4 AND account_id = a.id),
           (SELECT id FROM billing.terminal WHERE id = $5), v.id, $6, $7, $8, 'unknown', $9, coalesce(v.provider, $14), $10, $11, replace($12, '{id}', $1::uuid::text),
           CASE WHEN $9 IN ('run', 'retry', 'installment') THEN ($11 AT TIME ZONE c.time_zone)::date END
         FROM billing.account a JOIN platform.club c ON c.id = a.club_id LEFT JOIN billing.provider_account v ON v.id = $13 AND v.club_id = a.club_id WHERE a.id = $2 ON CONFLICT DO NOTHING",
    )
    .bind(a.id)
    .bind(a.account_id)
    .bind(a.invoice_id)
    .bind(a.method_id)
    .bind(a.terminal_id)
    .bind(&a.how)
    .bind(a.amount_minor)
    .bind(&a.currency)
    .bind(&a.cause)
    .bind(harbor())
    .bind(a.asked_at)
    .bind(ASKED_BEFORE)
    .bind(a.provider_account_id)
    .bind(&a.provider)
    .execute(tx)
    .await?;
    // Another payment of the same payer is open, and only one can be at a time.
    Ok(if saved.rows_affected() == 1 { "listed" } else { "waiting" })
}

async fn refund_listed(tx: &mut PgConnection, a: &Asked) -> Result<&'static str> {
    let payment: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT state, taken_minor FROM billing.payment WHERE id = $1 FOR UPDATE").bind(a.refund_of).fetch_optional(&mut *tx).await?;
    match payment {
        // The payment itself has to be known as paid first.
        Some((state, None)) if matches!(state.as_str(), "sent" | "unknown" | "pending") => return Ok("waiting"),
        None => {
            let comes: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.put_back_ask WHERE id = $1 AND state = 'waiting')")
                .bind(a.refund_of)
                .fetch_one(&mut *tx)
                .await?;
            return Ok(if comes { "waiting" } else { "by_hand" });
        }
        Some((_, None)) => return Ok("by_hand"),
        Some((_, Some(_))) => {}
    }
    sqlx::query(
        "INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor, created_at)
         SELECT $1, p.id, p.account_id, $3, $4, 'Asked for before the database was put back', $5, 'unknown', $6, $7 FROM billing.payment p WHERE p.id = $2 ON CONFLICT DO NOTHING",
    )
    .bind(a.id)
    .bind(a.refund_of)
    .bind(a.amount_minor)
    .bind(&a.currency)
    .bind(a.owes_less.unwrap_or(false))
    .bind(harbor())
    .bind(a.asked_at)
    .execute(tx)
    .await?;
    Ok("listed")
}

#[derive(Serialize, ToSchema)]
pub struct PaymentsNow {
    /// Why no payments are taken. Nothing when they are.
    pub put_back: Option<PutBack>,
}

#[derive(Serialize, ToSchema)]
pub struct PutBack {
    pub id: Uuid,
    /// `older` when payments were asked for after the time this database is from, or `elsewhere` when it
    /// is not beside the files it was used with, so that Harbor cannot tell.
    pub why: String,
    pub found_at: DateTime<Utc>,
    /// The last thing this database knows is from then. What was done since, such as cash that was taken, is not in it.
    pub knows_until: Option<DateTime<Utc>>,
    /// Whether Harbor could read everything that was asked for since.
    pub all_known: bool,
    /// Whether this database is from before Harbor kept a list at all. What was asked for before that is not on it.
    pub before_first: bool,
    /// Payments and refunds that wait for another one of the same payer to end.
    pub waiting: i64,
    /// How many there are at the clubs of whoever asks, and how many of them have no end yet.
    pub total: i64,
    pub open: i64,
    /// The first 200 of them. The others are read with `listPutBackAsks`.
    pub asked: Vec<PutBackAsk>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PutBackAsk {
    /// The payment or refund.
    pub id: Uuid,
    /// Who was asked to pay, or got it back. Nobody when they are not in this database.
    pub payer: Option<String>,
    /// The payment to open, when it is on the list.
    pub payment_id: Option<Uuid>,
    pub is_refund: bool,
    pub amount_minor: i64,
    pub currency: String,
    pub asked_at: DateTime<Utc>,
    /// `waiting`, `listed`, or `by_hand` when only a person can look for it at the provider.
    pub state: String,
    /// How the payment or refund stands, when it is on the list.
    pub stands: Option<String>,
    /// Whether this database knew it already, and only not what became of it.
    pub was_open: bool,
    /// What a person found out about one that is `by_hand`: `done` or `not_done`.
    pub outcome: Option<String>,
}

#[derive(Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AsksFind {
    pub club_id: Option<Uuid>,
    /// Those that have an end too.
    #[serde(default)]
    pub all: bool,
    /// The last one of the page before.
    pub after: Option<Uuid>,
    /// Up to 200. Without it 50.
    pub limit: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct PutBackAsks {
    /// How many there are in all, whichever page this is.
    pub total: i64,
    pub asks: Vec<PutBackAsk>,
    pub next: Option<Uuid>,
}

/// Where one belongs. Empty when neither its payer nor its club is in this database.
const CLUB: &str = "coalesce(a.club_id, (SELECT id FROM platform.club WHERE id = (k.asked ->> 'club_id')::uuid))";
const JOINED: &str = "billing.put_back_ask k LEFT JOIN billing.payment p ON p.id = k.id LEFT JOIN billing.refund r ON r.id = k.id
           LEFT JOIN billing.account a ON a.id = (k.asked ->> 'account_id')::uuid";
/// Whether it still needs an end.
const OPEN: &str =
    "(k.state = 'waiting' OR k.state = 'by_hand' AND k.outcome IS NULL OR k.state = 'listed' AND coalesce(p.state, r.state) IN ('sent', 'unknown', 'pending'))";

/// How many wait for a person because their payer or payment is not in this database. One without a club counts at each.
pub(super) async fn by_hand(db: &mut PgConnection, club: Uuid) -> Result<i64> {
    let sql = format!("SELECT count(*) FROM {JOINED} WHERE k.state = 'by_hand' AND k.outcome IS NULL AND coalesce({CLUB}, $1) = $1");
    Ok(sqlx::query_scalar(fixed(sql)).bind(club).fetch_one(db).await?)
}

/// Those of one time the database was put back, or of all, with the ones for a person first.
async fn asks(db: &mut PgConnection, clubs: Option<&[Uuid]>, put_back: Option<Uuid>, q: &AsksFind, limit: i64) -> Result<Vec<PutBackAsk>> {
    let sql = format!(
        "SELECT k.id, {PAYER} AS payer, coalesce(p.id, r.payment_id) AS payment_id, k.asked ->> 'refund_of' IS NOT NULL AS is_refund, (k.asked ->> 'amount_minor')::bigint AS amount_minor, k.asked ->> 'currency' AS currency,
           k.asked_at, k.state, coalesce(p.state, r.state) AS stands, k.was_open, k.outcome
         FROM {JOINED}
         WHERE ($1::uuid IS NULL OR k.put_back_id = $1) AND ($2::uuid[] IS NULL OR {CLUB} IS NULL OR {CLUB} = ANY($2)) AND ($3::uuid IS NULL OR coalesce({CLUB}, $3) = $3) AND ($4 OR {OPEN})
           AND ($5::uuid IS NULL OR (k.state <> 'by_hand', k.asked_at, k.id) > (SELECT l.state <> 'by_hand', l.asked_at, l.id FROM billing.put_back_ask l WHERE l.id = $5))
         ORDER BY k.state <> 'by_hand', k.asked_at, k.id LIMIT $6"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(put_back).bind(clubs).bind(q.club_id).bind(q.all).bind(q.after).bind(limit).fetch_all(db).await?)
}

/// How many there are, and how many of them have no end yet.
async fn how_many(db: &mut PgConnection, clubs: Option<&[Uuid]>, put_back: Option<Uuid>, club: Option<Uuid>) -> Result<(i64, i64)> {
    let sql = format!(
        "SELECT count(*), count(*) FILTER (WHERE {OPEN}) FROM {JOINED}
         WHERE ($1::uuid IS NULL OR k.put_back_id = $1) AND ($2::uuid[] IS NULL OR {CLUB} IS NULL OR {CLUB} = ANY($2)) AND ($3::uuid IS NULL OR coalesce({CLUB}, $3) = $3)"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(put_back).bind(clubs).bind(club).fetch_one(db).await?)
}

async fn now(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<PaymentsNow> {
    let row: Option<(Uuid, String, DateTime<Utc>, Option<DateTime<Utc>>, bool, bool)> =
        sqlx::query_as("SELECT id, why, found_at, knows_until, all_known, before_first FROM billing.put_back WHERE went_on_at IS NULL")
            .fetch_optional(&mut *db)
            .await?;
    let Some((id, why, found_at, knows_until, all_known, before_first)) = row else { return Ok(PaymentsNow { put_back: None }) };
    let waiting =
        sqlx::query_scalar("SELECT count(*) FROM billing.put_back_ask WHERE put_back_id = $1 AND state = 'waiting'").bind(id).fetch_one(&mut *db).await?;
    let asked = asks(&mut *db, clubs, Some(id), &AsksFind { all: true, ..Default::default() }, 200).await?;
    let (total, open) = how_many(db, clubs, Some(id), None).await?;
    Ok(PaymentsNow { put_back: Some(PutBack { id, why, found_at, knows_until, all_known, before_first, waiting, total, open, asked }) })
}

/// Whether payments wait because the database was put back to an earlier time.
#[utoipa::path(get, path = "/v1/billing/put-back", operation_id = "readPutBack", tag = "Billing", responses((status = 200, body = PaymentsNow), (status = 403, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<PaymentsNow>> {
    let clubs = caller.clubs("billing.read")?;
    Ok(Json(now(&mut *app.pool.acquire().await?, clubs.as_deref()).await?))
}

/// What was asked for before the database was put back and has no end yet, page by page. Those that only a person can look up come first.
#[utoipa::path(get, path = "/v1/billing/put-back/asks", operation_id = "listPutBackAsks", tag = "Billing", params(AsksFind), responses((status = 200, body = PutBackAsks), (status = 403, body = Problem)))]
pub async fn list_asks(State(app): State<App>, caller: Caller, Query(q): Query<AsksFind>) -> Result<Json<PutBackAsks>> {
    let clubs = caller.clubs("billing.read")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut db = app.pool.acquire().await?;
    let mut asks = asks(&mut db, clubs.as_deref(), None, &q, limit + 1).await?;
    let (total, open) = how_many(&mut db, clubs.as_deref(), None, q.club_id).await?;
    let more = asks.len() as i64 > limit;
    asks.truncate(limit as usize);
    let next = asks.last().filter(|_| more).map(|a| a.id);
    Ok(Json(PutBackAsks { total: if q.all { total } else { open }, asks, next }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskLookedUp {
    /// Whether the provider has it: the payment was taken, or the refund went out.
    pub there: bool,
    /// The provider's number for it, when it is there.
    pub provider_ref: Option<String>,
    /// What was found, and what was done about it.
    pub reason: String,
}

/// Say what became of a payment or refund whose payer or payment is not in this database. It is then off the list. Takes a person who just signed in.
#[utoipa::path(post, path = "/v1/billing/put-back/asks/{id}/looked-up", operation_id = "lookedUpPutBackAsk", tag = "Billing", params(("id" = Uuid, Path)), request_body = AskLookedUp,
    responses((status = 200, body = PutBackAsk), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn looked_up(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<AskLookedUp>) -> Result<Answer> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
    let club: Option<Option<Uuid>> =
        sqlx::query_scalar(fixed(format!("SELECT {CLUB} FROM {JOINED} WHERE k.id = $1"))).bind(id).fetch_optional(&app.pool).await?;
    match club.ok_or_else(|| Error::not_found("payment"))? {
        Some(club) => caller.need_of("billing.refund", club, "payment")?,
        None => caller.need("billing.refund")?,
    }
    let reason = super::invoices::reason(&body.reason)?;
    let number = body.provider_ref.as_deref().map(str::trim);
    if body.there != number.is_some() || number.is_some_and(|n| n.is_empty() || n.len() > 100 || n.contains(char::is_whitespace)) {
        return Err(Error::invalid("provider_ref", "Copy the number from the provider when it is there, and leave it out when it is not."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/put-back/asks/{id}/looked-up"));
    let tx = &mut change.tx;
    let actor: Value = caller.actor();
    let done = sqlx::query(
        "UPDATE billing.put_back_ask SET outcome = $2, provider_ref = $3, reason = $4, decided_at = now(), decided_by = $5 WHERE id = $1 AND state = 'by_hand' AND outcome IS NULL",
    )
    .bind(id)
    .bind(if body.there { "done" } else { "not_done" })
    .bind(number)
    .bind(reason)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict("This is among the payments, or somebody has said already what became of it."));
    }
    let what = json!({ "there": body.there, "provider_ref": number, "reason": reason, "club_id": club.flatten() });
    audit(tx, &actor, "billing.asked_looked_up", ("put_back_ask", id), None, None, Some(what)).await?;
    let one = format!(
        "SELECT k.id, {PAYER} AS payer, r.payment_id, k.asked ->> 'refund_of' IS NOT NULL AS is_refund, (k.asked ->> 'amount_minor')::bigint AS amount_minor, k.asked ->> 'currency' AS currency,
           k.asked_at, k.state, r.state AS stands, k.was_open, k.outcome FROM {JOINED} WHERE k.id = $1"
    );
    let one: PutBackAsk = sqlx::query_as(fixed(one)).bind(id).fetch_one(&mut **tx).await?;
    let answer = Answer::unversioned(StatusCode::OK, &one)?;
    change.finish(&app, answer).await
}

/// Take payments again after the database was put back. From then on no other copy of it does. Takes a person who just signed in.
#[utoipa::path(post, path = "/v1/billing/put-back/{id}/go-on", operation_id = "goOnAfterPutBack", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = PaymentsNow), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn go_on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.need("billing.write")?;
    caller.proved_person()?;
    let open: Option<bool> = sqlx::query_scalar("SELECT went_on_at IS NULL FROM billing.put_back WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    if open.ok_or_else(|| Error::not_found("stop"))? {
        // Payments may have ended since the last look, or another copy may still have taken some.
        look(&app).await?;
        let read: Option<Uuid> = sqlx::query_scalar("SELECT mark_id FROM billing.put_back WHERE id = $1").bind(id).fetch_one(&app.pool).await?;
        let ((last, tag), _) = compare(&app, false).await?;
        let mark = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.mark (id) VALUES ($1)").bind(mark).execute(&app.pool).await?;
        // A mark of this database that a stopped try left is as good as the one that was read.
        let same = last == read
            || match last {
                Some(m) => knows(&app.pool, m).await?,
                None => true,
            };
        if !same || !place(&app, mark, Under { before: last, asks: vec![] }, tag.as_deref()).await? {
            return Err(Error::conflict("Another copy of this database is still taking payments. Stop it, and look at the list again."));
        }
        app.files.put(GONE, serde_json::to_vec(&Gone { until: Utc::now() }).map_err(|e| Error::Broken(e.into()))?).await?;
    }
    let mut change = begin_change!(app, caller, headers, (), &format!("POST /v1/billing/put-back/{id}/go-on"));
    let tx = &mut change.tx;
    let actor: Value = caller.actor();
    let went = sqlx::query("UPDATE billing.put_back SET went_on_at = now(), went_on_by = $2 WHERE id = $1 AND went_on_at IS NULL")
        .bind(id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    if went.rows_affected() == 1 {
        audit(tx, &actor, "billing.went_on", ("put_back", id), None, None, None).await?;
        event(tx, &actor, "billing.went_on", ("put_back", id), 2, json!({})).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &now(tx, None).await?)?;
    change.finish(&app, answer).await
}
