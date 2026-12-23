//! Hands saved events out as files. On AWS a function outside the database's
//! network picks each file up and puts its events on the bus.

use chrono::Utc;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::files::Files;

const BATCH: i64 = 500;

/// Writes out every event not yet handed on. Safe to run twice and at the same time. On a
/// server with many teams each event says whose it is.
pub async fn publish(pool: &PgPool, files: &Files, team: Option<Uuid>) -> anyhow::Result<usize> {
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
            let mut event = json!({
                "id": id,
                "type": r.get::<String, _>("type"),
                "version": r.get::<i32, _>("version"),
                "occurred_at": r.get::<chrono::DateTime<Utc>, _>("occurred_at"),
                "subject": { "type": r.get::<String, _>("subject_type"), "id": r.get::<Uuid, _>("subject_id") },
                "sequence": r.get::<i32, _>("sequence"),
                "actor": r.get::<Value, _>("actor"),
                "data": r.get::<Value, _>("data"),
            });
            if let Some(team) = team {
                event["team"] = json!(team);
            }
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

/// The team a file of events belongs to, from its place in the store. Every event in it has to say
/// the same, or none of them is handed on.
pub fn of_team(key: &str, event: &Value) -> anyhow::Result<Option<Uuid>> {
    let place = key.strip_prefix("events/").and_then(|k| k.split('/').next()).and_then(|p| Uuid::parse_str(p).ok());
    let said = event.get("team").map(|t| serde_json::from_value::<Uuid>(t.clone())).transpose()?;
    anyhow::ensure!(place == said, "an event is in the wrong place");
    Ok(place)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_is_only_handed_on_from_where_its_team_keeps_them() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (mine, nobodys) = (json!({ "team": a }), json!({}));
        assert_eq!(of_team(&format!("events/{a}/2026/01/01/00/x.ndjson"), &mine).unwrap(), Some(a));
        assert_eq!(of_team("events/2026/01/01/00/x.ndjson", &nobodys).unwrap(), None);
        assert!(of_team(&format!("events/{b}/2026/01/01/00/x.ndjson"), &mine).is_err());
        assert!(of_team("events/2026/01/01/00/x.ndjson", &mine).is_err());
        assert!(of_team(&format!("events/{a}/2026/01/01/00/x.ndjson"), &nobodys).is_err());
    }
}
