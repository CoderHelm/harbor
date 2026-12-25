//! What a finished action changes here: the copy, when the other system did it, or everything, when Harbor does it now.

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
