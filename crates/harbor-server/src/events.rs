//! Hands saved events out as files. On AWS a function outside the database's
//! network picks each file up and puts its events on the bus.

use chrono::Utc;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::files::Files;

const BATCH: i64 = 500;

/// Writes out every event not yet handed on. Safe to run twice and at the same time.
pub async fn publish(pool: &PgPool, files: &Files) -> anyhow::Result<usize> {
    let mut total = 0;
    loop {
        let mut tx = pool.begin().await?;
        let rows = sqlx::query(
            "SELECT id, occurred_at, type, version, subject_type, subject_id, sequence, actor, data
             FROM platform.outbox_event WHERE published_at IS NULL ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED",
        )
        .bind(BATCH)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(total);
        }
        let mut lines = String::new();
        let mut ids: Vec<Uuid> = Vec::with_capacity(rows.len());
        for r in &rows {
            let id: Uuid = r.get("id");
            let event = json!({
                "id": id,
                "type": r.get::<String, _>("type"),
                "version": r.get::<i32, _>("version"),
                "occurred_at": r.get::<chrono::DateTime<Utc>, _>("occurred_at"),
                "subject": { "type": r.get::<String, _>("subject_type"), "id": r.get::<Uuid, _>("subject_id") },
                "sequence": r.get::<i32, _>("sequence"),
                "actor": r.get::<Value, _>("actor"),
                "data": r.get::<Value, _>("data"),
            });
            lines.push_str(&event.to_string());
            lines.push('\n');
            ids.push(id);
        }
        let key = format!("events/{}/{}.ndjson", Utc::now().format("%Y/%m/%d/%H"), Uuid::now_v7());
        // Stored before it is marked, so a stop in between sends events twice and never loses one.
        files.put(&key, lines.into_bytes()).await?;
        sqlx::query("UPDATE platform.outbox_event SET published_at = now() WHERE id = ANY($1)").bind(&ids).execute(&mut *tx).await?;
        tx.commit().await?;
        total += ids.len();
    }
}
