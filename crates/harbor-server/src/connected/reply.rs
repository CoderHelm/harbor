//! Tells whoever asked what came of a request to the other system, and says the same when they ask again with the same
//! key. An answer that is not here yet is 202 with the request itself, and so is one that Harbor's copy cannot show yet.

use axum::http::StatusCode;
use chrono::{TimeDelta, Utc};
use futures_util::future::try_join_all;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::command::{self, Command};
use crate::app::App;
use crate::change::{Answer, Change};
use crate::error::{Error, Result};
use crate::people;
use crate::schedule::{bookings, full};

/// Begins a change that may be passed on. A repeat hears how the first one stands now.
macro_rules! begin {
    ($app:expr, $caller:expr, $headers:expr, $body:expr, $route:expr) => {
        match $crate::change::begin($app, $caller, $headers, $body, $route).await? {
            $crate::change::Begin::New(change) => change,
            $crate::change::Begin::Repeat(answer) => return $crate::connected::reply::again($app, answer).await,
        }
    };
}
pub(crate) use begin;

/// Where the requests are in an answer that is kept for a repeat.
const ASKED: &str = "requests";

/// Saves the change with its requests, and then sends them. Nothing is sent that is not saved.
pub async fn finish(app: &App, change: Change, asked: &[Command]) -> Result<Answer> {
    let ids: Vec<Uuid> = asked.iter().map(|c| c.id).collect();
    app.wake(Utc::now() + TimeDelta::seconds(15)).await?;
    change.finish(app, Answer::unversioned(StatusCode::ACCEPTED, &json!({ ASKED: ids }))?).await?;
    now(app, &ids).await
}

/// The kept answer, or how its requests stand now.
pub async fn again(app: &App, kept: Answer) -> Result<Answer> {
    let ids = kept.body.get(ASKED).filter(|_| kept.status == StatusCode::ACCEPTED).cloned();
    match ids {
        Some(ids) => now(app, &serde_json::from_value::<Vec<Uuid>>(ids)?).await,
        None => Ok(kept),
    }
}

/// By now it is saved, and may have been sent. Should Harbor fail here, nobody may hear that nothing was done. The same
/// key asks how it stands, and the request itself goes on.
async fn now(app: &App, ids: &[Uuid]) -> Result<Answer> {
    stands(app, ids).await.unwrap_or_else(|e| {
        tracing::error!(error = %e, "nobody could be told how a request stands");
        Err(Error::because(503, "still_checking", "We are checking whether this went through. Please do not do it again yet."))
    })
}

/// The answer, or the refusal it ended with. Any other failure on the way says nothing about how it ended.
async fn stands(app: &App, ids: &[Uuid]) -> Result<Result<Answer>> {
    let ended = try_join_all(ids.iter().map(|id| command::settled(app, *id))).await?;
    let mut db = app.pool.acquire().await?;
    if let [one] = ended.as_slice()
        && let Some(no) = one.refusal()
    {
        // The same name that Harbor gives it, so that a program can offer the waitlist.
        return Ok(Err(if one.reason.as_deref() == Some("class_full") { full(&one.words.clone().unwrap_or_default()) } else { no }));
    }
    let all = ended.iter().all(|c| c.state == "done" && !c.behind);
    if all && let Some(answer) = shown(&mut db, &ended).await? {
        return Ok(Ok(answer));
    }
    let mut open = Vec::new();
    for id in ids {
        open.push(command::shown(&mut db, *id).await?);
    }
    match (open.as_slice(), ended.first().map(|c| c.kind.as_str())) {
        ([one], kind) if kind != Some("show_up") => Ok(Answer::unversioned(StatusCode::ACCEPTED, one)),
        _ => Ok(Answer::unversioned(StatusCode::ACCEPTED, &open)),
    }
}

/// What Harbor would have answered itself, from the copy that was just brought up to date.
async fn shown(db: &mut PgConnection, done: &[Command]) -> Result<Option<Answer>> {
    let Some(first) = done.first() else { return Ok(None) };
    Ok(Some(match first.kind.as_str() {
        "book" | "cancel_booking" => {
            let id = match booking(db, first).await? {
                Some(id) => id,
                None => return Ok(None),
            };
            let place = bookings::place(db, id).await?;
            Answer::new(if first.kind == "book" { StatusCode::CREATED } else { StatusCode::OK }, place.version, &place)?
        }
        "show_up" => {
            let session = serde_json::from_value(first.asked["session_id"].clone()).map_err(Error::from)?;
            let (version, roster) = bookings::roster(db, session).await?;
            Answer::new(StatusCode::OK, version, &roster)?
        }
        "add_person" | "change_person" => {
            let id = person(db, first).await?;
            let person = people::profile(db, id, false).await?;
            Answer::new(if first.kind == "add_person" { StatusCode::CREATED } else { StatusCode::OK }, person.version, &person)?
        }
        _ => return Ok(None),
    }))
}

/// The same for a new person.
async fn person(db: &mut PgConnection, command: &Command) -> Result<Uuid> {
    let brought: Option<Uuid> = sqlx::query_scalar(
        "SELECT r.target_id FROM platform.command c JOIN platform.connected x ON x.club_id = c.club_id JOIN platform.app_connection a ON a.id = x.connection_id
           JOIN platform.feed f ON f.id = a.feed_id JOIN platform.import_record r ON r.source = f.source AND r.file = 'people' AND r.source_key = c.made ->> 'id'
         WHERE c.id = $1 AND c.kind = 'add_person'",
    )
    .bind(command.id)
    .fetch_optional(db)
    .await?;
    Ok(brought.unwrap_or(command.subject_id))
}

/// An update may have brought the booking in before Harbor heard that it was made. Then it is here under another id.
pub(super) async fn booking(db: &mut PgConnection, command: &Command) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM bookings.booking WHERE id = $1 OR (session_id = ($2 ->> 'session_id')::uuid AND person_id = $3 AND state <> 'cancelled') ORDER BY id = $1 DESC LIMIT 1",
    )
    .bind(command.subject_id)
    .bind(&command.asked)
    .bind(command.person_id)
    .fetch_optional(db)
    .await?)
}
