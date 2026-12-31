//! Harbor in front of a club's current system. Each action goes to whoever decides: to Harbor's own code, or as a
//! command to the other system, which answers for it.

pub mod apply;
pub mod area;
pub mod classes;
pub mod clubs;
pub mod command;
pub mod debits;
pub mod door;
pub mod ends;
pub mod entry;
pub mod members;
pub mod mine;
pub mod pass;
pub mod pay;
pub mod people;
pub mod quiet;
pub mod rehearsal;
pub mod reply;
pub mod setting;
pub mod wire;

use std::sync::Arc;

use chrono::{DateTime, Utc};
use harbor_core::acting::{Connector, Settings, find};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::moves::owner;

/// How Harbor reaches the current system of one club, and what the club set for it.
#[derive(Clone)]
pub struct Link {
    pub club: Uuid,
    pub connection: Uuid,
    /// The short name of the system, the same as in its imports.
    pub source: String,
    pub connector: Arc<dyn Connector>,
    pub settings: Settings,
    /// The clock of this club. The clubs of one connection can have several.
    pub time_zone: String,
    pub areas: Vec<String>,
    pub door_ms: i32,
    pub fresh_minutes: i32,
    pub copy_hours: i32,
    /// `copy` or `desk`.
    pub without_answer: String,
    pub gates_without_id: bool,
    /// The booking rules in Harbor say when booking for a class opens.
    pub opens_by_rules: bool,
    /// A switch is under way, and nothing new is sent.
    pub holding: bool,
}

#[derive(FromRow)]
struct Row {
    connection: Uuid,
    source: String,
    connector: String,
    settings: Json<Settings>,
    time_zone: String,
    areas: Vec<String>,
    door_ms: i32,
    fresh_minutes: i32,
    copy_hours: i32,
    without_answer: String,
    gates_without_id: bool,
    opens_by_rules: bool,
    holding_until: Option<DateTime<Utc>>,
}

/// The link of a club, when it has one and Harbor knows how to act there.
pub async fn link(db: &mut PgConnection, club: Uuid) -> Result<Option<Link>> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT a.id AS connection, f.source, a.connector, a.settings, k.time_zone, c.areas, c.door_ms, c.fresh_minutes, c.copy_hours, c.without_answer, c.gates_without_id, c.opens_by_rules, c.holding_until
         FROM platform.connected c JOIN platform.app_connection a ON a.id = c.connection_id JOIN platform.feed f ON f.id = a.feed_id
         JOIN platform.club k ON k.id = c.club_id WHERE c.club_id = $1",
    )
    .bind(club)
    .fetch_optional(db)
    .await?;
    Ok(row.and_then(|r| {
        Some(Link {
            club,
            connection: r.connection,
            source: r.source,
            connector: find(&r.connector)?,
            settings: r.settings.0,
            time_zone: r.time_zone,
            areas: r.areas,
            door_ms: r.door_ms,
            fresh_minutes: r.fresh_minutes,
            copy_hours: r.copy_hours,
            without_answer: r.without_answer,
            gates_without_id: r.gates_without_id,
            opens_by_rules: r.opens_by_rules,
            holding: r.holding_until.is_some_and(|t| t > Utc::now()),
        })
    }))
}

/// What an action is about, as far as it says who decides.
#[derive(Clone, Copy, Debug)]
pub struct About {
    pub club: Uuid,
    pub area: &'static str,
    pub person: Option<Uuid>,
    pub activity: Option<Uuid>,
}

/// Where an action goes. This is asked in one place, so that no route decides it by itself.
pub enum Way {
    /// Harbor decides.
    Here,
    /// The current system decides, and Harbor passes it on.
    There(Box<Link>),
}

/// Who decides about this now. It stands until the end of the transaction. Refuses what the current system decides and
/// Harbor cannot pass on.
pub async fn way(db: &mut PgConnection, about: About) -> Result<Way> {
    sqlx::query("SELECT platform.steady()").execute(&mut *db).await?;
    way_now(db, about).await
}

/// The same for somebody who only reads. It never waits for a switch that is being made, so a door does not either.
pub async fn way_now(db: &mut PgConnection, about: About) -> Result<Way> {
    let Err(followed) = owner::may_write(&mut *db, about.club, about.area, about.person, about.activity).await else { return Ok(Way::Here) };
    match link(db, about.club).await? {
        Some(link) if link.areas.iter().any(|a| a == about.area) => Ok(Way::There(Box::new(link))),
        _ => Err(followed),
    }
}

/// Something that Harbor cannot say to the current system. It is refused in words, and never left out quietly.
fn not_there(words: &str) -> Error {
    Error::because(409, "not_possible_there", words)
}

/// The id a row has in the other system. Without one Harbor cannot name it there.
pub async fn their_id(db: &mut PgConnection, source: &str, file: &str, id: Uuid) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT source_key FROM platform.import_record WHERE source = $1 AND file = $2 AND target_id = $3 ORDER BY updated_at DESC LIMIT 1")
        .bind(source)
        .bind(file)
        .bind(id)
        .fetch_optional(db)
        .await?)
}
