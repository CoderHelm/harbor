//! Memberships that the other system refused to end. They go on there with their charges, so each stays on the list of staff
//! until it has a last day there.

use std::time::Duration;

use chrono::{NaiveDate, TimeDelta, Utc};
use harbor_core::acting::{self, Act, Ask, Ended, Kind, Word};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::command::{COLUMNS, Command, locked, noted, tell};
use super::{link, members, wire};
use crate::app::App;
use crate::change::audit;
use crate::db::fixed;
use crate::error::Result;

pub const NO_RIGHT: &str = "no_right_there";
pub const HAS_TO_END_THERE: &str =
    "This has to be ended in the other system too, and Harbor has no right to do that. Until somebody does, the membership and its charges go on there.";

const SAYS_WITHIN: Duration = Duration::from_secs(10);
/// Seconds until the next look when the other system did not answer.
const NO_ANSWER: i64 = 3600;

/// What the other system shows of the membership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    Ended,
    GoesOn,
    /// It did not say.
    Nothing,
}

/// What is to say about the right to end memberships there. No system says beforehand whether Harbor has it.
pub async fn may_end(db: &mut PgConnection, club: Uuid, about: &acting::About) -> Result<Option<&'static str>> {
    if !about.passes(Kind::CancelMembership) {
        return Ok(None);
    }
    let last: Option<bool> = sqlx::query_scalar(
        "SELECT state = 'done' FROM platform.command WHERE club_id = $1 AND kind = 'cancel_membership'
           AND (state = 'done' AND settled_by IS NULL AND NOT here OR reason = $2) ORDER BY decided_at DESC LIMIT 1",
    )
    .bind(club)
    .bind(NO_RIGHT)
    .fetch_optional(&mut *db)
    .await?;
    let there: bool = sqlx::query_scalar("SELECT platform.runner($1, 'memberships') IS DISTINCT FROM 'here'").bind(club).fetch_one(db).await?;
    Ok(match last {
        _ if !there => None,
        Some(true) => None,
        Some(false) => Some("Harbor has no right to end memberships there. Each one has to be ended there by hand, and stays on the list until it is."),
        None => Some("Harbor only learns whether it may end memberships there when it first tries."),
    })
}

/// Holds what is on the list about the same membership. The daily look holds that first and then the membership, so whoever
/// settles a cancellation does too. The other way round the two would stop each other.
pub async fn hold(tx: &mut PgConnection, command: &Command) -> Result<()> {
    sqlx::query("SELECT id FROM platform.command WHERE club_id = $1 AND subject_id = $2 AND to_end_there AND id <> $3 ORDER BY id FOR UPDATE")
        .bind(command.club_id)
        .bind(command.subject_id)
        .bind(command.id)
        .execute(tx)
        .await?;
    Ok(())
}

/// Puts a cancellation that was refused onto the list. The latest one about a membership is the only one there.
pub async fn after(tx: &mut PgConnection, command: &Command, refused: bool, reason: Option<&str>) -> Result<()> {
    // Nothing that was never tried says that the other system refuses it.
    if refused && (command.sent_at.is_none() || matches!(reason, Some("not_reachable" | "already_cancelled"))) {
        return Ok(());
    }
    sqlx::query("UPDATE platform.command SET to_end_there = false, look_at = NULL WHERE club_id = $1 AND subject_id = $2 AND to_end_there")
        .bind(command.club_id)
        .bind(command.subject_id)
        .execute(&mut *tx)
        .await?;
    if refused {
        sqlx::query("UPDATE platform.command SET to_end_there = true, look_at = now(), looked = 0 WHERE id = $1").bind(command.id).execute(tx).await?;
    }
    Ok(())
}

/// Looks there, once a day.
pub async fn look(app: &App, id: Uuid) -> Result<Shows> {
    let mine: Option<Command> = sqlx::query_as(fixed(format!(
        "UPDATE platform.command SET looked = looked + 1, look_at = now() + interval '1 day' WHERE id = $1 AND to_end_there AND look_at <= now() RETURNING {COLUMNS}"
    )))
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some(command) = mine else { return Ok(Shows::Nothing) };
    let Act::CancelMembership { membership, person, .. } = &command.act.0 else { return Ok(Shows::Nothing) };
    let Some(link) = link(&mut *app.pool.acquire().await?, command.club_id).await? else { return Ok(Shows::Nothing) };
    let ask = Ask::Goes { membership: membership.clone(), person: person.clone() };
    match wire::ask(app, &link, &ask, SAYS_WITHIN).await {
        Ended::Said(Word::Goes { last_day: Some(day), .. }) => {
            let mut tx = app.pool.begin().await?;
            sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
            ended(&mut tx, id, day).await?;
            tx.commit().await?;
            app.publish().await;
            Ok(Shows::Ended)
        }
        Ended::Said(Word::Goes { last_day: None, next_charge_on, next_charge_minor }) => {
            sqlx::query("UPDATE platform.command SET next_charge_on = $2, next_charge_minor = $3 WHERE id = $1 AND to_end_there")
                .bind(id)
                .bind(next_charge_on)
                .bind(next_charge_minor)
                .execute(&app.pool)
                .await?;
            Ok(Shows::GoesOn)
        }
        Ended::Said(_) => Ok(Shows::Nothing),
        Ended::NotReached(why) | Ended::NotKnown(why) => {
            tracing::warn!(command = %id, why, "the other system did not say whether a membership ended");
            sqlx::query("UPDATE platform.command SET look_at = now() + make_interval(secs => $2) WHERE id = $1 AND to_end_there")
                .bind(id)
                .bind(NO_ANSWER as f64)
                .execute(&app.pool)
                .await?;
            app.wake(Utc::now() + TimeDelta::seconds(NO_ANSWER)).await?;
            Ok(Shows::Nothing)
        }
    }
}

async fn off(tx: &mut PgConnection, id: Uuid) -> Result<()> {
    sqlx::query("UPDATE platform.command SET to_end_there = false, look_at = NULL, next_charge_on = NULL, next_charge_minor = NULL WHERE id = $1")
        .bind(id)
        .execute(tx)
        .await?;
    Ok(())
}

/// The copy follows what the other system shows.
async fn copied(tx: &mut PgConnection, command: &Command, day: NaiveDate) -> Result<()> {
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await?;
    members::ended(tx, command, day).await?;
    sqlx::query("SELECT set_config('harbor.follows', 'off', true)").execute(tx).await?;
    Ok(())
}

/// It has a last day there, whoever set it.
async fn ended(tx: &mut PgConnection, id: Uuid, day: NaiveDate) -> Result<()> {
    let command = locked(tx, id).await?;
    if !command.to_end_there {
        return Ok(());
    }
    // It ended there, whatever becomes of the copy. The next update brings what could not be written now.
    sqlx::query("SAVEPOINT copy").execute(&mut *tx).await?;
    if let Err(e) = copied(tx, &command, day).await {
        tracing::warn!(command = %id, error = %e, "a last day there could not be written here");
        sqlx::query("ROLLBACK TO SAVEPOINT copy").execute(&mut *tx).await?;
    }
    off(tx, id).await?;
    noted(tx, &command, "ended_there", None).await?;
    tell(tx, &command, &command.actor, "done", None).await
}

/// A person says that it was ended there, or that it goes on after all.
pub async fn said(tx: &mut PgConnection, command: &Command, done: bool, actor: &Value, note: &str) -> Result<()> {
    if let (true, Act::CancelMembership { last_day, .. }) = (done, &command.act.0) {
        ended(tx, command.id, *last_day).await?;
    } else {
        off(tx, command.id).await?;
    }
    sqlx::query("UPDATE platform.command SET settled_by = $2, note = $3 WHERE id = $1").bind(command.id).bind(actor).bind(note).execute(&mut *tx).await?;
    let after = json!({ "club_id": command.club_id, "done": done, "reason": note });
    audit(tx, actor, "request.settled", ("request", command.id), command.person_id, None, Some(after)).await
}
