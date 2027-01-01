//! What the billing runs of a club started and asked for, kept outside the database as well. Everything is written here only
//! after the database has it. So when the database does not know something that stands here, it was put back to an earlier state,
//! and whoever was billed since then would be billed again.

use std::sync::{Mutex, PoisonError};

use chrono::{DateTime, NaiveDate, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, FromRow, PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::app::App;
use crate::error::Result;

/// The newest payments and bills that are kept. Far more than are on their way at once, so whichever moment a copy is from,
/// one that came after it is among them.
const KEPT: usize = 64;
/// How long each batch of payments stays in a file of its own. A backup is at most 35 days old.
pub(super) const DAYS: i64 = 40;

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    /// Another one each time it is written.
    mark: Uuid,
    club: Uuid,
    month: NaiveDate,
    run: Uuid,
    written_at: DateTime<Utc>,
    /// Payments right before they are asked for, and bills nobody is charged for.
    asked: Vec<Uuid>,
}

fn file(club: Uuid) -> String {
    format!("moves/by-itself/{club}.json")
}

/// The same for what is asked for beside the runs.
fn beside(club: Uuid) -> String {
    format!("moves/asked/{club}.json")
}

/// A batch of payments that are about to be asked for, by the day. Nobody writes it a second time.
fn batch(day: NaiveDate, club: Uuid) -> String {
    format!("{BATCHES}/{day}/{club}/{}.json", Uuid::now_v7())
}

const BATCHES: &str = "moves/batches";

/// A payment or a refund that is about to be asked for, with what it takes to write it down again when the provider says what
/// became of it.
#[derive(Clone, Serialize, Deserialize, FromRow)]
pub(super) struct Asked {
    pub id: Uuid,
    /// When it was written down here.
    pub at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub account_id: Uuid,
    pub invoice_id: Option<Uuid>,
    pub method_id: Option<Uuid>,
    pub terminal_id: Option<Uuid>,
    pub provider_account_id: Option<Uuid>,
    pub provider: Option<String>,
    pub how: String,
    pub amount_minor: i64,
    pub currency: String,
    pub cause: String,
    /// What a refund gives back. Nothing for a payment.
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub back: Back,
}

#[derive(Clone, Default, Serialize, Deserialize, FromRow)]
#[sqlx(default)]
pub(super) struct Back {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_id: Option<Uuid>,
    /// How the provider calls that payment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_ref: Option<String>,
    /// Whether it comes off the bill too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owes_less: Option<bool>,
}

const ASKED: &str = "SELECT id, clock_timestamp() AS at, created_at, account_id, invoice_id, method_id, terminal_id, provider_account_id, provider, how, amount_minor, currency::text AS currency, cause
   FROM billing.payment WHERE id = ANY($1) ORDER BY id";
const ASKED_BACK: &str = "SELECT r.id, clock_timestamp() AS at, r.created_at, r.account_id, NULL::uuid AS invoice_id, NULL::uuid AS method_id, NULL::uuid AS terminal_id, p.provider_account_id, p.provider, p.how,
     r.amount_minor, r.currency::text AS currency, 'refund' AS cause, r.payment_id, p.provider_ref AS payment_ref, r.owes_less
   FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.id = $1";

/// The file of a batch. It has to be there before the first of them is asked for.
async fn keep_batch(app: &App, club: Uuid, asked: &[Asked]) -> anyhow::Result<()> {
    if asked.is_empty() {
        return Ok(());
    }
    app.files.put_new(&batch(Utc::now().date_naive(), club), serde_json::to_vec(asked)?).await.map(drop)
}

/// Every payment and refund that was asked for on a day, with its club.
pub(super) async fn batches(app: &App, day: NaiveDate) -> Result<Vec<(Uuid, Asked)>> {
    let files = app.files.list(&format!("{BATCHES}/{day}")).await?;
    let read = stream::iter(files).map(|key| async move {
        let club: Uuid = key.split('/').nth(3).and_then(|id| id.parse().ok()).ok_or_else(|| anyhow::anyhow!("a file of payments has no club in its name"))?;
        let bytes = app.files.get(&key).await?.ok_or_else(|| anyhow::anyhow!("a file of payments is gone"))?;
        anyhow::Ok(serde_json::from_slice::<Vec<Asked>>(&bytes)?.into_iter().map(|a| (club, a)).collect::<Vec<_>>())
    });
    let all: Vec<Vec<(Uuid, Asked)>> = read.buffer_unordered(32).try_collect().await?;
    Ok(all.into_iter().flatten().collect())
}

/// Whether the database knows of files that are not there. Then it came without them.
pub(super) async fn files_are_gone(app: &App) -> Result<bool> {
    let known: Vec<(Uuid, bool, bool)> =
        sqlx::query_as("SELECT club_id, kept, asked_kept FROM billing.on_record WHERE kept OR asked_kept ORDER BY club_id").fetch_all(&app.pool).await?;
    for (club, kept, asked_kept) in known {
        if (kept && app.files.get(&file(club)).await?.is_none()) || (asked_kept && app.files.get(&beside(club)).await?.is_none()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Deletes batches nobody will look for any more. While the database stands after a restore, all of them stay.
pub(super) async fn forget_batches(app: &App) -> Result<()> {
    if super::put_back::is_put_back(&mut *app.pool.acquire().await?).await? {
        return Ok(());
    }
    let oldest = Utc::now().date_naive() - chrono::Days::new(DAYS as u64 + 1);
    // Whatever a day left behind while nothing ran goes on one of the next.
    for day in oldest.iter_days().rev().take(7) {
        for key in app.files.list(&format!("{BATCHES}/{day}")).await? {
            app.files.remove(&key).await?;
        }
    }
    Ok(())
}

enum Found {
    Nothing,
    Known(Record),
    /// What the database does not know, and whether a person has resumed since.
    Unknown(bool),
}

#[derive(FromRow)]
struct Kept {
    kept: bool,
    asked_kept: bool,
    let_go: Option<Uuid>,
    /// What was written before this has been compared by a person.
    resumed_at: Option<DateTime<Utc>>,
}

async fn kept(db: &mut PgConnection, club: Uuid) -> Result<Kept> {
    Ok(sqlx::query_as(
        "SELECT coalesce(r.kept, false) AS kept, coalesce(r.asked_kept, false) AS asked_kept, r.let_go, (SELECT max(resumed_at) FROM billing.put_back) AS resumed_at
         FROM (SELECT $1::uuid AS club) c LEFT JOIN billing.on_record r ON r.club_id = c.club",
    )
    .bind(club)
    .fetch_one(db)
    .await?)
}

async fn look(app: &App, db: &mut PgConnection, club: Uuid, kept: &Kept) -> Result<Found> {
    let Some(bytes) = app.files.get(&file(club)).await? else {
        // The database knows that there was one, so these are the files of another install.
        return Ok(if kept.kept { Found::Unknown(false) } else { Found::Nothing });
    };
    let record: Record = serde_json::from_slice(&bytes)?;
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.run WHERE id = $1 AND started_at IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM unnest($2::uuid[]) a(id) WHERE NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = a.id) AND NOT EXISTS (SELECT 1 FROM billing.invoice i WHERE i.id = a.id))",
    )
    .bind(record.run)
    .bind(&record.asked)
    .fetch_one(db)
    .await?;
    Ok(if known { Found::Known(record) } else { Found::Unknown(kept.let_go == Some(record.mark) || kept.resumed_at.is_some_and(|at| record.written_at <= at)) })
}

pub(super) async fn read_beside(app: &App, club: Uuid) -> Result<Option<Vec<Asked>>> {
    let bytes = app.files.get(&beside(club)).await?;
    Ok(bytes.map(|b| serde_json::from_slice(&b)).transpose()?)
}

/// Whether the database knows everything that was asked for beside the runs, or a person has resumed since.
async fn knows_beside(db: &mut PgConnection, kept: &Kept, asked: Option<&[Asked]>) -> Result<bool> {
    let Some(asked) = asked else { return Ok(!kept.asked_kept) };
    let since: Vec<Uuid> = asked.iter().filter(|a| kept.resumed_at.is_none_or(|at| a.at > at)).map(|a| a.id).collect();
    Ok(sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM unnest($1::uuid[]) a(id) WHERE NOT EXISTS (SELECT 1 FROM billing.payment WHERE id = a.id) AND NOT EXISTS (SELECT 1 FROM billing.refund WHERE id = a.id))")
        .bind(since)
        .fetch_one(db)
        .await?)
}

/// Something was started or asked for at a club that the database does not know, and nobody has resumed since.
pub(super) async fn unknown(app: &App, club: Uuid) -> Result<bool> {
    let mut db = app.pool.acquire().await?;
    let kept = kept(&mut db, club).await?;
    if matches!(look(app, &mut db, club, &kept).await?, Found::Unknown(false)) {
        return Ok(true);
    }
    let asked = read_beside(app, club).await?;
    Ok(!knows_beside(&mut db, &kept, asked.as_deref()).await?)
}

/// A person has compared the payments, so a file that is missing stops nothing any more until another one was written.
pub(super) async fn begin_anew(tx: &mut PgConnection) -> Result<()> {
    sqlx::query("UPDATE billing.on_record SET kept = false, asked_kept = false WHERE kept OR asked_kept").execute(tx).await?;
    Ok(())
}

/// Writes down a payment or a refund that is about to be asked for beside the runs. False when the files hold one that the database does not
/// know, and then nothing is written. With `stopped` it is written in any case.
pub(super) async fn ask_beside(app: &App, club: Uuid, id: Uuid, stopped: bool) -> Result<bool> {
    let mut tx = alone(app, club).await?;
    let found = read_beside(app, club).await?;
    let kept = kept(&mut tx, club).await?;
    if !stopped && !knows_beside(&mut tx, &kept, found.as_deref()).await? {
        return Ok(false);
    }
    let payment: Option<Asked> = sqlx::query_as(ASKED).bind([id]).fetch_optional(&mut *tx).await?;
    let this = match payment {
        Some(payment) => payment,
        None => sqlx::query_as(ASKED_BACK).bind(id).fetch_one(&mut *tx).await?,
    };
    let mut asked = found.unwrap_or_default();
    asked.retain(|a| a.id != id);
    asked.push(this.clone());
    asked.drain(..asked.len().saturating_sub(KEPT));
    let (newest, this) = (serde_json::to_vec(&asked)?, [this]);
    let file = beside(club);
    tokio::try_join!(app.files.put(&file, newest), keep_batch(app, club, &this))?;
    sqlx::query("INSERT INTO billing.on_record (club_id, asked_kept) VALUES ($1, true) ON CONFLICT (club_id) DO UPDATE SET asked_kept = true WHERE NOT on_record.asked_kept")
        .bind(club)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Writes a payment down again that was asked for before the database was put back, now that the provider says what became of it.
/// When the database refuses it, the notice is kept as one about a payment nobody knows.
pub(super) async fn bring_back(app: &App, tx: &mut PgConnection, accounts: &[Uuid], payment: Uuid) -> Result<()> {
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT club_id FROM billing.provider_account WHERE id = ANY($1) AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE id = $2)",
    )
    .bind(accounts)
    .bind(payment)
    .fetch_all(&mut *tx)
    .await?;
    if clubs.is_empty() {
        return Ok(());
    }
    let written: Option<(Uuid, Option<Value>, Option<Uuid>, String)> =
        sqlx::query_as("SELECT club_id, asked, account_id, state FROM billing.lost_payment WHERE id = $1").bind(payment).fetch_optional(&mut *tx).await?;
    for club in clubs {
        let lost: Option<Asked> = match &written {
            // Somebody has sorted it out another way, so the notice is kept and books nothing.
            Some((.., state)) if state == "settled" => None,
            // Two payers can have become one since.
            Some((at, Some(asked), Some(payer), _)) if *at == club => Some(Asked { account_id: *payer, ..serde_json::from_value(asked.clone())? }),
            Some(_) => None,
            None => read_beside(app, club).await?.unwrap_or_default().into_iter().find(|a| a.id == payment),
        };
        let Some(lost) = lost else { continue };
        let mut saving = Connection::begin(&mut *tx).await?;
        let saved = sqlx::query(
            "INSERT INTO billing.payment (id, created_at, club_id, account_id, invoice_id, method_id, terminal_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
             SELECT $1, $2, $3, a.id, (SELECT id FROM billing.invoice WHERE id = $5 AND account_id = a.id), (SELECT id FROM billing.payment_method WHERE id = $6), (SELECT id FROM billing.terminal WHERE id = $7),
               v.id, $9, $10, $11, 'sent', $12, $13, $14 FROM billing.account a, billing.provider_account v WHERE a.id = $4 AND a.club_id = $3 AND v.id = $8 AND v.id = ANY($15)
             ON CONFLICT DO NOTHING",
        )
        .bind(lost.id)
        .bind(lost.created_at)
        .bind(club)
        .bind(lost.account_id)
        .bind(lost.invoice_id)
        .bind(lost.method_id)
        .bind(lost.terminal_id)
        .bind(lost.provider_account_id)
        .bind(&lost.how)
        .bind(lost.amount_minor)
        .bind(&lost.currency)
        .bind(&lost.cause)
        .bind(&lost.provider)
        .bind(super::harbor())
        .bind(accounts)
        .execute(&mut *saving)
        .await;
        match saved {
            Ok(saved) => {
                if saved.rows_affected() > 0 {
                    sqlx::query("UPDATE billing.lost_payment SET state = 'booked', answered_at = now() WHERE id = $1")
                        .bind(payment)
                        .execute(&mut *saving)
                        .await?;
                }
                saving.commit().await?;
            }
            Err(e) => {
                saving.rollback().await?;
                tracing::warn!(%payment, error = %e, "a payment from before the restore could not be written down again");
            }
        }
        return Ok(());
    }
    Ok(())
}

/// The record while one run is billed.
pub(super) struct Writing<'a> {
    app: &'a App,
    club: Uuid,
    month: NaiveDate,
    run: Uuid,
    after: bool,
    /// How many asked so far, and the ids that are not written yet.
    waiting: Mutex<(u64, Vec<Uuid>)>,
    written: tokio::sync::Mutex<u64>,
}

/// One at a time writes the record of a club, wherever it runs.
async fn alone(app: &App, club: Uuid) -> Result<Transaction<'static, Postgres>> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('billing on record ' || $1::text, 0))").bind(club).execute(&mut *tx).await?;
    Ok(tx)
}

/// Writes down that a run started, before it charges anybody. Nothing when the files hold what the database does not know. With `after` the run is
/// over and only what it held back is charged, so the last start that stands there stays.
pub(super) async fn begin(app: &App, club: Uuid, month: NaiveDate, run: Uuid, after: bool) -> Result<Option<Writing<'_>>> {
    let mut tx = alone(app, club).await?;
    let kept = kept(&mut tx, club).await?;
    let found = match look(app, &mut tx, club, &kept).await? {
        Found::Unknown(false) => return Ok(None),
        Found::Known(r) => Some(r),
        _ => None,
    };
    let writing = Writing { app, club, month, run, after, waiting: Mutex::default(), written: tokio::sync::Mutex::new(0) };
    writing.put(found, &[]).await?;
    sqlx::query("INSERT INTO billing.on_record (club_id, kept) VALUES ($1, true) ON CONFLICT (club_id) DO UPDATE SET kept = true WHERE NOT on_record.kept")
        .bind(club)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(writing))
}

impl Writing<'_> {
    async fn put(&self, found: Option<Record>, ids: &[Uuid]) -> Result<()> {
        let (month, run) = found.as_ref().filter(|_| self.after).map_or((self.month, self.run), |r| (r.month, r.run));
        let mut asked = found.map(|r| r.asked).unwrap_or_default();
        asked.retain(|id| !ids.contains(id));
        asked.extend(ids);
        asked.drain(..asked.len().saturating_sub(KEPT));
        let record = Record { mark: Uuid::now_v7(), club: self.club, month, run, written_at: Utc::now(), asked };
        self.app.files.put(&file(self.club), serde_json::to_vec(&record)?).await?;
        Ok(())
    }

    /// Writes these down. The database has them already, and nobody was asked for them yet.
    pub(super) async fn asks(&self, ids: &[Uuid]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mine = {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            waiting.0 += 1;
            waiting.1.extend(ids);
            waiting.0
        };
        let mut written = self.written.lock().await;
        // Whoever wrote last wrote this down as well.
        if *written >= mine {
            return Ok(());
        }
        let mut tx = alone(self.app, self.club).await?;
        let found = match self.app.files.get(&file(self.club)).await? {
            Some(bytes) => Some(serde_json::from_slice(&bytes)?),
            None => None,
        };
        // They stay on the list until they are written, also when this one dies.
        let (upto, all) = self.waiting.lock().unwrap_or_else(PoisonError::into_inner).clone();
        // A bill nobody is charged for is no payment.
        let payments: Vec<Asked> = sqlx::query_as(ASKED).bind(&all).fetch_all(&mut *tx).await?;
        let batch = async { Ok(keep_batch(self.app, self.club, &payments).await?) };
        tokio::try_join!(self.put(found, &all), batch)?;
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).1.drain(..all.len());
        *written = upto;
        tx.commit().await?;
        Ok(())
    }
}
