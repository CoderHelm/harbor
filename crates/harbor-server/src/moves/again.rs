//! A switch or a way back whose job was lost is begun again. Each is one transaction, so a lost one has changed nothing.
//! Whoever is at one holds its lock, which is always taken before `alone`.

use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::hold;
use super::turn::{Turn, turn};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{lock_key, not_long};
use crate::error::{Error, Problem, Result};

/// It takes seconds, so one that nobody is at after this time was lost.
const STILL: Duration = Duration::from_secs(5 * 60);
const TRIES: i16 = 3;
const LOST: &str = "Harbor began this three times and never came to the end. Press Go on. If it stops again, ask whoever runs Harbor to look in its log.";

fn key(turn: Uuid) -> i64 {
    lock_key(&format!("turn {turn}"))
}

/// Held until the end of the transaction. The database ends one within two minutes when its program is gone without a word.
pub(super) async fn at_it(db: &mut PgConnection, turn: Uuid) -> Result<()> {
    sqlx::raw_sql("SET LOCAL tcp_keepalives_idle = 60; SET LOCAL tcp_keepalives_interval = 15; SET LOCAL tcp_keepalives_count = 4").execute(&mut *db).await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(key(turn)).execute(db).await?;
    Ok(())
}

async fn nobody_at_it(db: &mut PgConnection, turn: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)").bind(key(turn)).fetch_one(db).await?)
}

/// Begins what was lost again. `all` is for the start of a program that does its own jobs, when none can be under way.
pub async fn take_up(app: &App, all: bool) -> Result<()> {
    let still = if all { Duration::ZERO } else { STILL };
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform.move_turn WHERE state IN ('switching', 'returning') AND taken_up < $1 AND begun_at <= now() - make_interval(secs => $2) ORDER BY begun_at",
    )
    .bind(TRIES)
    .bind(still.as_secs_f64())
    .fetch_all(&app.pool)
    .await?;
    for id in left {
        // One that cannot be begun must not keep the others waiting.
        if let Err(e) = take_up_one(app, id, still).await {
            tracing::error!(error = ?e, turn = %id, "a switch that stood still could not be begun again");
        }
    }
    Ok(())
}

#[derive(FromRow)]
struct Lost {
    taken_up: i16,
    move_id: Uuid,
    club_id: Option<Uuid>,
    what: String,
    rehearsal: bool,
    state: String,
}

async fn take_up_one(app: &App, id: Uuid, still: Duration) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    if !nobody_at_it(&mut tx, id).await? {
        return Ok(());
    }
    let lost: Option<Lost> = sqlx::query_as(
        "UPDATE platform.move_turn t SET taken_up = t.taken_up + 1, begun_at = now(), failure = CASE WHEN t.taken_up + 1 < $2 THEN t.failure ELSE coalesce(t.failure, $4) END
         FROM platform.move m WHERE m.id = t.move_id AND t.id = $1 AND t.state IN ('switching', 'returning') AND t.taken_up < $2 AND t.begun_at <= now() - make_interval(secs => $3)
         RETURNING t.taken_up, t.move_id, m.club_id, t.what, t.rehearsal, t.state",
    )
    .bind(id)
    .bind(TRIES)
    .bind(still.as_secs_f64())
    .bind(LOST)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(lost) = lost else { return Ok(()) };
    let again = lost.taken_up < TRIES;
    if !again {
        let actor = json!({ "kind": "system", "name": "Harbor" });
        let what = json!({ "turn": id, "what": lost.what, "club_id": lost.club_id, "rehearsal": lost.rehearsal, "state": lost.state });
        audit(&mut tx, &actor, "move.stands_still", ("move", lost.move_id), None, None, Some(what.clone())).await?;
        event(&mut tx, &actor, "move.stands_still", ("move", lost.move_id), 1, what).await?;
    }
    tx.commit().await?;
    tracing::warn!(turn = %id, state = lost.state, tries = lost.taken_up, again, "a switch stood still");
    if again {
        app.start(Job::Turn(id)).await?;
    }
    Ok(())
}

/// Go on with a switch or a way back that stands still. It does what was asked for before, and nothing twice.
#[utoipa::path(post, path = "/v1/moves/{id}/turns/{turn}/go-on", operation_id = "goOnWithSwitch", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 202, body = Turn), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn go_on(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>, headers: HeaderMap) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.proved_person()?;
    let mut change = begin_change!(app, caller, headers, (), &format!("POST /v1/moves/{id}/turns/{at}/go-on"));
    let tx = &mut change.tx;
    not_long(tx).await?;
    if !nobody_at_it(tx, at).await? {
        return Err(Error::conflict("Harbor is at it right now. Wait a moment."));
    }
    hold(tx, &caller, "imports.run", id).await?;
    let state = turn(tx, id, at).await?.state;
    if !matches!(state.as_str(), "switching" | "returning") {
        return Err(Error::conflict("It has come to its end already, so there is nothing to go on with."));
    }
    sqlx::query("UPDATE platform.move_turn SET taken_up = 0, begun_at = now(), failure = NULL WHERE id = $1").bind(at).execute(&mut **tx).await?;
    audit(tx, &caller.actor(), "move.gone_on", ("move", id), None, None, Some(json!({ "turn": at, "state": state }))).await?;
    let answer = Answer::new(StatusCode::ACCEPTED, 1, &turn(tx, id, at).await?)?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Turn(at)).await?;
    Ok(answer)
}

/// A switch or a way back that a person has to look at.
#[derive(Serialize, FromRow, ToSchema)]
pub struct StandsStill {
    pub move_id: Uuid,
    pub turn_id: Uuid,
    pub club: String,
    /// `switching` or `returning`.
    pub state: String,
    pub rehearsal: bool,
    pub since: DateTime<Utc>,
    pub failure: Option<String>,
}

/// Those of these clubs, or of all.
pub async fn standing(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<StandsStill>> {
    Ok(sqlx::query_as(
        "SELECT t.move_id, t.id AS turn_id, m.name AS club, t.state, t.rehearsal, t.begun_at AS since, t.failure FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id
         WHERE platform.stands_still(t) AND ($1::uuid[] IS NULL OR m.club_id = ANY($1)) ORDER BY t.begun_at, t.id",
    )
    .bind(clubs)
    .fetch_all(db)
    .await?)
}
