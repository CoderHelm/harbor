//! Seals over the audit log. Each covers a stretch of it and the seal before, and a copy lies where the storage
//! refuses to change it. A row that is changed, added late or taken away no longer fits.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{audit, event};
use crate::db::lock_key;
use crate::error::Result;

#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct AuditSeal {
    pub number: i32,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub rows_total: i64,
    pub seal: String,
}

#[derive(Serialize, ToSchema)]
pub struct AuditSeals {
    /// Everything before this moment is sealed.
    pub sealed_until: Option<DateTime<Utc>>,
    pub seals: i64,
    /// When the one looked at longest ago was looked at.
    pub checked_at: Option<DateTime<Utc>>,
    /// Stretches of the log that no longer fit their seal.
    pub broken: Vec<AuditSeal>,
}

/// The seal is part of the name, so a copy never stands in the way of another database's.
fn file(s: &AuditSeal) -> String {
    format!("seals/{:08}-{}.json", s.number, s.seal.get(..16).unwrap_or_default())
}

/// The seal of a stretch that something was taken out of, when somebody was erased.
#[derive(Serialize, Deserialize, FromRow)]
struct Cut {
    number: i32,
    cut_at: DateTime<Utc>,
    cut_rows: i64,
    cut_seal: String,
}

fn cut_file(c: &Cut) -> String {
    format!("seals/{:08}-{}-erased.json", c.number, c.cut_seal.get(..16).unwrap_or_default())
}

/// Puts the seals made after an erasing where nobody can change them.
pub async fn store_cuts(app: &App) -> Result<()> {
    let new: Vec<Cut> = sqlx::query_as(
        "SELECT number, cut_at, cut_rows, cut_seal FROM platform.audit_seal WHERE cut_seal IS NOT NULL AND cut_stored_at IS NULL ORDER BY number LIMIT 500",
    )
    .fetch_all(&app.pool)
    .await?;
    for c in new {
        if app.files.get(&cut_file(&c)).await?.is_none() {
            app.files.keep(&cut_file(&c), serde_json::to_vec(&c)?, Utc::now() + Duration::days(7 * 365)).await?;
        }
        sqlx::query("UPDATE platform.audit_seal SET cut_stored_at = now() WHERE number = $1 AND cut_seal = $2")
            .bind(c.number)
            .bind(&c.cut_seal)
            .execute(&app.pool)
            .await?;
    }
    Ok(())
}

/// Seals what is older than an hour. Nothing that is still being written is that old.
async fn add(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key("audit seal")).execute(&mut *tx).await?;
    sqlx::query(
        "WITH last AS (SELECT number, until, seal FROM platform.audit_seal ORDER BY number DESC LIMIT 1),
              span AS (SELECT coalesce((SELECT number FROM last), 0) + 1 AS number, coalesce((SELECT until FROM last), '2000-01-01 00:00+00') AS since,
                date_trunc('minute', now() - interval '1 hour') AS until, coalesce((SELECT seal FROM last), '') AS before)
         INSERT INTO platform.audit_seal (number, since, until, rows_total, seal)
         SELECT s.number, s.since, s.until, p.rows_total, p.seal FROM span s CROSS JOIN LATERAL platform.audit_print(s.since, s.until, s.before) p WHERE s.until > s.since AND p.rows_total > 0",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let new: Vec<AuditSeal> =
        sqlx::query_as("SELECT number, since, until, rows_total, seal FROM platform.audit_seal WHERE stored_at IS NULL ORDER BY number LIMIT 500")
            .fetch_all(&app.pool)
            .await?;
    for s in new {
        // A copy from a try that was cut short is there already, and nothing can replace it.
        if app.files.get(&file(&s)).await?.is_none() {
            app.files.keep(&file(&s), serde_json::to_vec(&s)?, Utc::now() + Duration::days(7 * 365)).await?;
        }
        sqlx::query("UPDATE platform.audit_seal SET stored_at = now() WHERE number = $1").bind(s.number).execute(&app.pool).await?;
    }
    Ok(())
}

/// Whether the log still fits one seal, and the seal still is what its copy in the storage says.
async fn fits(app: &App, db: &mut PgConnection, s: &AuditSeal) -> Result<bool> {
    let same: bool = sqlx::query_scalar(
        "SELECT p.rows_total = coalesce(a.cut_rows, $4) AND p.seal = coalesce(a.cut_seal, $5) FROM platform.audit_seal a
           CROSS JOIN LATERAL platform.audit_print($2, $3, coalesce((SELECT seal FROM platform.audit_seal WHERE number = $1 - 1), '')) p WHERE a.number = $1",
    )
    .bind(s.number)
    .bind(s.since)
    .bind(s.until)
    .bind(s.rows_total)
    .bind(&s.seal)
    .fetch_one(&mut *db)
    .await?;
    let joins: bool = sqlx::query_scalar("SELECT $1 = 1 OR EXISTS (SELECT 1 FROM platform.audit_seal WHERE number = $1 - 1 AND until = $2)")
        .bind(s.number)
        .bind(s.since)
        .fetch_one(&mut *db)
        .await?;
    let stored: bool = sqlx::query_scalar("SELECT stored_at IS NOT NULL FROM platform.audit_seal WHERE number = $1").bind(s.number).fetch_one(&mut *db).await?;
    let copy = app.files.get(&file(s)).await?.and_then(|b| serde_json::from_slice::<AuditSeal>(&b).ok());
    let cut: Option<Cut> = sqlx::query_as("SELECT number, cut_at, cut_rows, cut_seal FROM platform.audit_seal WHERE number = $1 AND cut_stored_at IS NOT NULL")
        .bind(s.number)
        .fetch_optional(&mut *db)
        .await?;
    if let Some(cut) = cut {
        let kept = app.files.get(&cut_file(&cut)).await?.and_then(|b| serde_json::from_slice::<Cut>(&b).ok());
        if !kept.is_some_and(|k| k.cut_seal == cut.cut_seal) {
            return Ok(false);
        }
    }
    Ok(same && joins && (!stored || copy.is_some_and(|c| c.seal == s.seal)))
}

async fn check(app: &App, seals: Vec<AuditSeal>) -> Result<Vec<AuditSeal>> {
    let mut broken = Vec::new();
    for s in seals {
        let mut tx = app.pool.begin().await?;
        let fits = fits(app, &mut tx, &s).await?;
        let new: Option<bool> = sqlx::query_scalar(
            "UPDATE platform.audit_seal a SET checked_at = now(), broken_at = CASE WHEN $2 THEN a.broken_at ELSE coalesce(a.broken_at, now()) END
             FROM platform.audit_seal b WHERE a.number = $1 AND b.number = a.number RETURNING b.broken_at IS NULL AND a.broken_at IS NOT NULL",
        )
        .bind(s.number)
        .bind(fits)
        .fetch_optional(&mut *tx)
        .await?;
        if new == Some(true) {
            tracing::error!(seal = s.number, "the audit log no longer fits its seal");
            let actor = json!({ "kind": "clock", "name": "Harbor" });
            let id = Uuid::now_v7();
            let what = json!({ "number": s.number, "since": s.since, "until": s.until });
            audit(&mut tx, &actor, "audit.broken", ("audit_seal", id), None, None, Some(what.clone())).await?;
            event(&mut tx, &actor, "audit.broken", ("audit_seal", id), 1, what).await?;
        }
        tx.commit().await?;
        if !fits {
            broken.push(s);
        }
    }
    Ok(broken)
}

/// Adds a seal, and looks again at the newest ones and at those not looked at for longest.
pub async fn run(app: &App) -> Result<()> {
    add(app).await?;
    store_cuts(app).await?;
    let some = sqlx::query_as(
        "SELECT number, since, until, rows_total, seal FROM platform.audit_seal WHERE number IN (SELECT number FROM platform.audit_seal ORDER BY number DESC LIMIT 6)
           OR number IN (SELECT number FROM platform.audit_seal ORDER BY checked_at, number LIMIT 24) ORDER BY number",
    )
    .fetch_all(&app.pool)
    .await?;
    check(app, some).await?;
    Ok(())
}

/// Looks at all of them.
pub async fn check_all(app: &App) -> Result<Vec<AuditSeal>> {
    let all = sqlx::query_as("SELECT number, since, until, rows_total, seal FROM platform.audit_seal ORDER BY number").fetch_all(&app.pool).await?;
    check(app, all).await
}

/// How far the audit log is sealed, and whether it still fits.
#[utoipa::path(get, path = "/v1/audit/seals", operation_id = "readAuditSeals", tag = "Audit", responses((status = 200, body = AuditSeals)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<AuditSeals>> {
    caller.need("audit.read")?;
    let (sealed_until, seals, checked_at): (Option<DateTime<Utc>>, i64, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT max(until), count(*), min(checked_at) FROM platform.audit_seal").fetch_one(&app.pool).await?;
    let broken = sqlx::query_as("SELECT number, since, until, rows_total, seal FROM platform.audit_seal WHERE broken_at IS NOT NULL ORDER BY number")
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(AuditSeals { sealed_until, seals, checked_at, broken }))
}
