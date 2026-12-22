//! The app of the invented club, so examples/club-site works as soon as the demo is loaded.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::Result;

/// Only ever for sites on this machine, so having it in the open does nothing for anybody.
pub const KEY: &str = "hbp_tidewater_demo";

pub async fn add(pool: &PgPool) -> Result<()> {
    let sites = ["http://127.0.0.1:4620", "http://localhost:4620"].map(String::from);
    let back: Vec<String> = sites.iter().flat_map(|s| [format!("{s}/"), format!("{s}/account.html")]).collect();
    sqlx::query(
        "INSERT INTO members.app (id, name, key, origins, redirects, scopes, may_join, made_by)
         VALUES ($1, 'Tidewater website', $2, $3, $4, ARRAY['profile', 'bookings', 'membership', 'documents', 'billing', 'entry'], true, $5) ON CONFLICT (key) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(KEY)
    .bind(sites)
    .bind(back)
    .bind(json!({ "kind": "command", "name": "Command line" }))
    .execute(pool)
    .await?;
    Ok(())
}
