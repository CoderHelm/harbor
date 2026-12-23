//! Files of a move from another system: whoever is erased is taken out of them, and all of them go after the time the club chose.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde_json::Value;
use uuid::Uuid;

use crate::app::App;
use crate::error::Result;

async fn remove(app: &App, id: Uuid) -> Result<()> {
    for key in app.files.list(&format!("moves/{id}/")).await? {
        app.files.remove(&key).await?;
    }
    sqlx::query("UPDATE platform.move SET files_gone_at = now() WHERE id = $1").bind(id).execute(&app.pool).await?;
    Ok(())
}

/// Moves that were closed before this day. There is no going back after a move is closed, so nothing reads the files
/// any more. The days, amounts and who confirmed them are in the tables of the move and of billing.
pub async fn clear(app: &App, before: NaiveDate) -> Result<i64> {
    let due: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.move WHERE state = 'closed' AND closed_at < $1 AND files_gone_at IS NULL ORDER BY id")
        .bind(before)
        .fetch_all(&app.pool)
        .await?;
    for id in &due {
        remove(app, *id).await?;
    }
    Ok(due.len() as i64)
}

/// Takes people out of the files of every move. A closed move does not need its files. An open one can still go back,
/// so it keeps what it has about everybody else. The files of the last import are in the shape of the other system and
/// cannot be cut safely, so they go whole.
pub async fn take_out(app: &App, people: &[Uuid]) -> Result<()> {
    let moves: Vec<(Uuid, bool)> =
        sqlx::query_as("SELECT id, state = 'closed' FROM platform.move WHERE files_gone_at IS NULL ORDER BY id").fetch_all(&app.pool).await?;
    let people: Vec<String> = people.iter().map(Uuid::to_string).collect();
    for (id, closed) in moves {
        if closed {
            remove(app, id).await?;
            continue;
        }
        let keep = format!("moves/{id}/last-import/");
        for key in app.files.list(&format!("moves/{id}/")).await? {
            if key.starts_with(&keep) {
                app.files.remove(&key).await?;
            } else if let Some(bytes) = app.files.get(&key).await? {
                let mut all: BTreeMap<String, BTreeMap<String, Value>> = serde_json::from_slice(&bytes)?;
                let names = |text: &str| people.iter().any(|p| text.contains(p));
                let before: usize = all.values().map(BTreeMap::len).sum();
                all.values_mut().for_each(|rows| rows.retain(|key, row| !names(key) && !names(&row.to_string())));
                if all.values().map(BTreeMap::len).sum::<usize>() < before {
                    app.files.put(&key, serde_json::to_vec(&all)?).await?;
                }
            }
        }
    }
    Ok(())
}
