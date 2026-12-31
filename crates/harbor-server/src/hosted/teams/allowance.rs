//! What one team may use. Every limit on a team is decided here and nowhere else, so a team
//! that should have more, for whatever reason, is a change to this file alone.

use super::Team;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowance {
    /// Jobs done at once. The others wait their turn.
    pub jobs: i64,
    /// Connections to the team's database, from all functions together.
    pub connections: i32,
    /// How long one question to the database may take: for a page, and for a job.
    pub page_seconds: u32,
    pub job_seconds: u32,
    /// Emails in a day from the address all teams share.
    pub emails_a_day: i64,
}

const EVERYONE: Allowance = Allowance { jobs: 2, connections: 20, page_seconds: 25, job_seconds: 840, emails_a_day: 5000 };

/// Teams one person can have made.
const TEAMS_EACH: i64 = 5;
/// Teams made from one address on the internet in a day. An office may share one.
const TEAMS_FROM_ONE: i64 = 10;

/// What this team may use. The same for all today.
pub fn of(_team: &Team) -> Allowance {
    EVERYONE
}

/// What a database is set up with before any team has it.
pub const fn at_first() -> Allowance {
    EVERYONE
}

/// Whether somebody who made this many teams can make one more.
pub fn one_more(made: i64) -> Result<()> {
    if made < TEAMS_EACH {
        return Ok(());
    }
    Err(Error::conflict(format!("You have created {TEAMS_EACH} organizations, which is the limit for one person.")))
}

/// Whether one more can be made from where this many were made today.
pub fn one_more_from(made: i64) -> Result<()> {
    if made < TEAMS_FROM_ONE {
        Ok(())
    } else {
        Err(Error::because(429, "enough", "Too many organizations were created from your network today. Try again tomorrow."))
    }
}
