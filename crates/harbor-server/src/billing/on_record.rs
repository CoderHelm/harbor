//! What the billing runs of a club started and asked for, kept outside the database as well. Everything is written here only
//! after the database has it. So when the database does not know something that stands here, it was put back to an earlier state,
//! and whoever was billed since then would be billed again.

use std::sync::{Mutex, PoisonError};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::app::App;
use crate::error::Result;

/// The newest payments and bills that are kept. Far more than are on their way at once, so whichever moment a copy is from,
/// one that came after it is among them.
const KEPT: usize = 64;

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

enum Found {
    Nothing,
    Known(Record),
    /// What the database does not know, and whether a person has let it go on since.
    Unknown(Uuid, bool),
}

async fn look(app: &App, db: &mut PgConnection, club: Uuid) -> Result<Found> {
    let (kept, let_go): (bool, Option<Uuid>) =
        sqlx::query_as("SELECT kept, let_go FROM billing.on_record WHERE club_id = $1").bind(club).fetch_optional(&mut *db).await?.unwrap_or_default();
    let Some(bytes) = app.files.get(&file(club)).await? else {
        // The database knows that there was one, so these are the files of another install.
        return Ok(if kept { Found::Unknown(Uuid::nil(), let_go == Some(Uuid::nil())) } else { Found::Nothing });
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
    Ok(if known { Found::Known(record) } else { Found::Unknown(record.mark, let_go == Some(record.mark)) })
}

/// Something was started or asked for that the database does not know, and nobody has let it go on since.
pub(super) async fn unknown(app: &App, db: &mut PgConnection, club: Uuid) -> Result<Option<Uuid>> {
    Ok(match look(app, db, club).await? {
        Found::Unknown(mark, false) => Some(mark),
        _ => None,
    })
}

/// A person is told now. True the first time.
pub(super) async fn told(tx: &mut PgConnection, club: Uuid, mark: Uuid) -> Result<bool> {
    let sql = "INSERT INTO billing.on_record (club_id, told) VALUES ($1, $2) ON CONFLICT (club_id) DO UPDATE SET told = excluded.told WHERE on_record.told IS DISTINCT FROM excluded.told";
    Ok(sqlx::query(sql).bind(club).bind(mark).execute(tx).await?.rows_affected() > 0)
}

/// A person who was told lets the billing of the club go on.
pub(super) async fn let_go(tx: &mut PgConnection, club: Uuid) -> Result<()> {
    sqlx::query("UPDATE billing.on_record SET let_go = told WHERE club_id = $1 AND told IS NOT NULL").bind(club).execute(tx).await?;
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

/// Writes down that a run started, before it charges anybody. Err is what the database does not know. With `after` the run is
/// over and only what it held back is charged, so the last start that stands there stays.
pub(super) async fn begin(app: &App, club: Uuid, month: NaiveDate, run: Uuid, after: bool) -> Result<std::result::Result<Writing<'_>, Uuid>> {
    let mut tx = alone(app, club).await?;
    let found = match look(app, &mut tx, club).await? {
        Found::Unknown(mark, false) => return Ok(Err(mark)),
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
    Ok(Ok(writing))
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
        let tx = alone(self.app, self.club).await?;
        let found = match self.app.files.get(&file(self.club)).await? {
            Some(bytes) => Some(serde_json::from_slice(&bytes)?),
            None => None,
        };
        // They stay on the list until they are written, also when this one dies.
        let (upto, all) = self.waiting.lock().unwrap_or_else(PoisonError::into_inner).clone();
        self.put(found, &all).await?;
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).1.drain(..all.len());
        *written = upto;
        tx.commit().await?;
        Ok(())
    }
}
