//! What a finished action changes here: the copy, when the other system did it, or everything, when Harbor does it now.

use chrono::{DateTime, Utc};
use harbor_core::acting::Made;
use sqlx::PgConnection;

use super::command::Command;
use super::{classes, door, members, people};
use crate::error::{Error, Result};

/// Writes what the other system did into the copy.
pub async fn done(db: &mut PgConnection, command: &Command, made: &Made) -> Result<()> {
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *db).await?;
    let written = match command.kind.as_str() {
        // A visit is in Harbor's own entry log from the start.
        "write_visit" => Ok(()),
        "give_card" => door::card_given(db, command).await,
        "end_card" => Ok(()),
        // What somebody owes there comes with the next update, which counts everything.
        "pay" => Ok(()),
        "book" | "cancel_booking" | "show_up" => classes::done(db, command, made).await,
        "add_person" | "change_person" => people::done(db, command, made).await,
        "cancel_membership" => members::done(db, command).await,
        _ => Err(Error::conflict("It is done in the other system, and shows here after the next update.")),
    };
    sqlx::query("SELECT set_config('harbor.follows', 'off', true)").execute(db).await?;
    written
}

/// The file of an update that brings what became of an action.
const BROUGHT_BY: [(&str, &[&str]); 5] = [
    ("class_bookings", &["book", "cancel_booking", "show_up"]),
    ("people", &["add_person", "change_person"]),
    ("memberships", &["join", "cancel_membership"]),
    ("freezes", &["freeze", "end_freeze"]),
    ("old_ids", &["give_card"]),
];

/// An update has brought these files. What was done there before they were taken and could not be written here is here now.
pub async fn arrived(db: &mut PgConnection, source: &str, files: &[&str], taken: DateTime<Utc>) -> Result<()> {
    let kinds: Vec<&str> = BROUGHT_BY.iter().filter(|(file, _)| files.contains(file)).flat_map(|(_, kinds)| kinds.iter().copied()).collect();
    sqlx::query(
        "UPDATE platform.command c SET arrived_at = now() FROM platform.connected o JOIN platform.app_connection a ON a.id = o.connection_id JOIN platform.feed f ON f.id = a.feed_id
         WHERE o.club_id = c.club_id AND f.source = $1 AND c.kind = ANY($2) AND c.copy_problem IS NOT NULL AND c.arrived_at IS NULL AND c.decided_at < $3",
    )
    .bind(source)
    .bind(kinds)
    .bind(taken)
    .execute(db)
    .await?;
    Ok(())
}

/// Does in Harbor what was held while the club switched.
pub async fn here(db: &mut PgConnection, command: &Command) -> Result<()> {
    match command.kind.as_str() {
        // It is in the entry log, which is the only one now.
        "write_visit" => Ok(()),
        // Harbor has given it out or switched it off already.
        "give_card" | "end_card" => Ok(()),
        "book" | "cancel_booking" | "show_up" => classes::here(db, command).await,
        "add_person" | "change_person" => people::here(db, command).await,
        _ => Err(Error::conflict("The club changed its system in between. Ask again.")),
    }
}
