//! An invented club halfway through its move, made from the files in examples/moving, and the one of the demo that begins it.

use chrono::{Days, Months, NaiveDate, Utc};
use harbor_core::check::Folder;
use harbor_core::moving::{Size, example};
use serde_json::json;
use uuid::Uuid;

use super::{MoveChoice, alone, begin_move};
use crate::app::App;
use crate::billing::owed::month_of;
use crate::demo;
use crate::error::Result;
use crate::imports;

pub const CLUB: &str = "Tidewater North";
pub const SOURCE: &str = "old-system";

const RECIPE: &str = r#"version = 1
source = "old-system"
engine = "postgres"

[fresh]
select = "SELECT max(finished_at) FROM reports.refreshes"
at_most_minutes = 120

[files.people]
select = """
SELECT member_no AS id, first AS first_name, last AS last_name, born AS birth_date, changed AS _changed
FROM reports.members
"""
"#;

/// Starts the move, follows the old system and loads its files. Does nothing when the club is there already.
pub async fn fill(app: &App) -> Result<()> {
    let today = demo::day_at(Utc::now());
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
    // Tried and not started, because there is no such server.
    sqlx::query(
        "INSERT INTO platform.connection (id, feed_id, engine, host, port, database_name, user_name, recipe, may_write, found)
         SELECT gen_random_uuid(), f.id, 'postgres', 'reports.old-system.example', 5432, 'reports', 'harbor_reader', $2, false,
           jsonb_build_object('at', now() - interval '20 minutes', 'refreshed', true, 'whole', true, 'files',
             (SELECT coalesce(jsonb_agg(jsonb_build_object('file', r.file, 'rows', r.rows) ORDER BY r.rows DESC, r.file), '[]')
              FROM (SELECT file, count(*) AS rows FROM platform.import_record WHERE source = $1 GROUP BY file) r))
         FROM platform.feed f WHERE f.source = $1 ON CONFLICT DO NOTHING",
    )
    .bind(SOURCE)
    .bind(RECIPE)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Starts the move of a club that is here already, as staff do under Move data. From then on its other system runs it.
pub async fn begin(app: &App, club: &str, source: &str, today: NaiveDate) -> Result<()> {
    let id: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = $1").bind(club).fetch_one(&app.pool).await?;
    // In the week after a billing day, and far enough ahead for every step.
    let next = month_of(today).0 + Months::new(1);
    let bills = if next - today < chrono::TimeDelta::days(17) { next + Months::new(1) } else { next };
    let choice = MoveChoice {
        name: club.into(),
        club_id: Some(id),
        source: Some(source.into()),
        size: Size::Small,
        switch_on: bills + Days::new(4),
        billing_day: 1,
        lead: "Omar Haddad".into(),
        sample: None,
        keep_files: false,
    };
    let mut tx = app.pool.begin().await?;
    alone(&mut tx, false).await?;
    begin_move(&mut tx, &json!({ "kind": "staff", "name": "Petra Holm" }), Uuid::now_v7(), &choice).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(())
}

/// The files of one export, with the columns already matched.
pub fn exports(all: &Folder) -> Folder {
    all.iter()
        .filter_map(|(name, bytes)| Some((name.strip_prefix("exports/").or((name == "mapping.json").then_some(name))?.to_string(), bytes.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_recipe_of_the_demo_can_be_read() {
        assert_eq!(harbor_core::connect::Recipe::parse(super::RECIPE).map(|r| r.source), Ok(super::SOURCE.into()));
    }
}
