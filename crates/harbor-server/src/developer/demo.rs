//! The app of the invented club, so examples/club-site works as soon as the demo is loaded.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::Result;

/// Only ever for sites on this machine, so having it in the open does nothing for anybody.
pub const KEY: &str = "hbp_tidewater_demo";

/// Adds it to a database that holds nothing but the invented clubs, and lets their members sign in.
pub async fn add(pool: &PgPool) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Nobody else comes in between the look and the switch.
    sqlx::query("LOCK TABLE platform.club, people.person IN SHARE MODE").execute(&mut *tx).await?;
    crate::demo::only_invented(&mut *tx).await?;
    let sites = ["http://127.0.0.1:4620", "http://localhost:4620"].map(String::from);
    let back: Vec<String> = sites.iter().flat_map(|s| [format!("{s}/"), format!("{s}/account.html")]).collect();
    let made = sqlx::query(
        "INSERT INTO members.app (id, name, key, origins, redirects, scopes, may_join, made_by)
         VALUES ($1, 'Tidewater website', $2, $3, $4, ARRAY['profile', 'bookings', 'membership', 'documents', 'billing'], true, $5) ON CONFLICT (key) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(KEY)
    .bind(sites)
    .bind(back)
    .bind(json!({ "kind": "command", "name": "Command line" }))
    .execute(&mut *tx)
    .await?;
    // Once, so a switch that somebody turned off stays off.
    if made.rows_affected() == 1 {
        sqlx::query("UPDATE members.setting SET open = true").execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
