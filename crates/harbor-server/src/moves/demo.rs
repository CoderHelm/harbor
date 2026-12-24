//! An invented club halfway through its move, made from the files in examples/moving.

use chrono::{Days, NaiveDate, Utc};
use harbor_core::check::Folder;
use harbor_core::moving::{Size, example};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{MoveChoice, alone, begin_move};
use crate::app::App;
use crate::error::Result;
use crate::imports;

pub const CLUB: &str = "Tidewater North";
pub const SOURCE: &str = "old-system";

/// Starts the move, follows the old system and loads its files. Does nothing when the club is there already.
pub async fn fill(app: &App) -> Result<()> {
    let today = Utc::now().date_naive();
    let actor = json!({ "kind": "command", "name": "Command line" });
    let choice = MoveChoice {
        name: CLUB.into(),
        club_id: None,
        source: Some(SOURCE.into()),
        size: Size::Small,
        switch_on: today + Days::new(12),
        billing_day: 1,
        lead: "Noor Hale".into(),
        sample: Some(12),
        keep_files: false,
    };
    let mut tx = app.pool.begin().await?;
    alone(&mut tx, false).await?;
    let there: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.move WHERE name = $1 AND state <> 'dropped')").bind(CLUB).fetch_one(&mut *tx).await?;
    if there {
        return Ok(());
    }
    begin_move(&mut tx, &actor, Uuid::now_v7(), &choice).await?;
    sqlx::query("INSERT INTO platform.feed (id, source, every_minutes, full_every_days, shrink_percent) VALUES ($1, $2, 1440, 7, 10) ON CONFLICT DO NOTHING")
        .bind(Uuid::now_v7())
        .bind(SOURCE)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    imports::run_folder(app, &exports(&example(today)), "Exports of the old system", false, &actor).await?;
    Ok(())
}

/// The move of a club that is in Harbor and that its own system still charges.
pub(crate) async fn planned(tx: &mut PgConnection, club: Uuid, source: &str, switch_on: NaiveDate) -> Result<()> {
    alone(tx, false).await?;
    let choice = MoveChoice {
        name: sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(club).fetch_one(&mut *tx).await?,
        club_id: Some(club),
        source: Some(source.into()),
        size: Size::Small,
        switch_on,
        billing_day: 1,
        lead: "Noor Hale".into(),
        sample: Some(20),
        keep_files: false,
    };
    begin_move(tx, &json!({ "kind": "command", "name": "Command line" }), Uuid::now_v7(), &choice).await
}

/// The files of one export, with the columns already matched.
pub fn exports(all: &Folder) -> Folder {
    all.iter()
        .filter_map(|(name, bytes)| Some((name.strip_prefix("exports/").or((name == "mapping.json").then_some(name))?.to_string(), bytes.clone())))
        .collect()
}
