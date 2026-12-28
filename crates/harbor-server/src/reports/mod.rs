//! What happened on a day, at every club: a few numbers, each against a week and a year before, and the rows behind them.
//!
//! A day is the club's own day. A number only counts clubs where the caller may see reports and read what it is made of.

mod attendance;
mod coaches;
mod members;
mod mend;
mod numbers;
mod overview;
mod rows;
mod span;
mod staying;
mod sums;

pub use attendance::*;
pub use coaches::*;
pub use members::*;
pub use mend::mend;
pub use numbers::{Also, NUMBERS, Number};
pub use overview::*;
pub use rows::*;
pub use staying::*;
pub use sums::{keep, once_more};

use axum::Json;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::error::{Error, Result};

/// The clubs somebody may read one number at. None is every club.
type Reach = Option<Vec<Uuid>>;

/// The clubs somebody may see reports of, and read there what a report is made of.
fn may(caller: &Caller, permission: &str) -> Result<Reach> {
    Ok(overlap(caller.clubs("reports.read")?, caller.clubs(permission)?))
}

/// The clubs somebody may see the hours of coaches at. Pay is worked out from them, so reports are enough, and so is planning the classes.
fn hours(caller: &Caller) -> Result<Reach> {
    caller.clubs_of(&["reports.read", "schedule.write"])
}

/// The numbers this caller may see somewhere, and where.
fn seen(caller: &Caller) -> Result<Vec<(&'static Number, Reach)>> {
    caller.need_any(&["reports.read"])?;
    let all: Vec<_> = NUMBERS.iter().filter_map(|n| Some((n, may(caller, n.needs).ok().filter(|at| at.as_ref().is_none_or(|at| !at.is_empty()))?))).collect();
    if all.is_empty() {
        caller.need_any(&[NUMBERS[0].needs])?;
    }
    Ok(all)
}

fn reaches(reach: &Reach, club: Uuid) -> bool {
    reach.as_ref().is_none_or(|at| at.contains(&club))
}

/// `club:<id>`. A club the caller may not see is answered like one that does not exist.
async fn scope(db: &mut PgConnection, asked: Option<&str>, reaches_it: impl Fn(Uuid) -> bool) -> Result<Option<Uuid>> {
    let Some(asked) = asked else { return Ok(None) };
    let unknown = || Error::invalid("scope", "There is no such club. Choose another one.");
    let club: Uuid = asked.strip_prefix("club:").and_then(|id| id.parse().ok()).filter(|id| reaches_it(*id)).ok_or_else(unknown)?;
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.club WHERE id = $1)").bind(club).fetch_one(db).await?;
    if there { Ok(Some(club)) } else { Err(unknown()) }
}

/// Everything in one answer is read at one moment, so a number and its parts belong together.
async fn moment(app: &App) -> Result<Transaction<'static, Postgres>> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    Ok(tx)
}

/// The numbers you may see, and what each of them means.
#[utoipa::path(get, path = "/v1/reports", operation_id = "listReportNumbers", tag = "Reports", responses((status = 200, body = [Number])))]
pub async fn list(caller: Caller) -> Result<Json<Vec<&'static Number>>> {
    Ok(Json(seen(&caller)?.into_iter().map(|(n, _)| n).collect()))
}
