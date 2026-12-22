//! What Harbor would have said itself, next to what the club's current system said. It changes nothing for anybody.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result};

/// What Harbor would say to a request.
pub struct Would {
    /// `booked`, `waiting` or `refused`.
    pub says: &'static str,
    pub words: Option<String>,
}

/// Keeps it with the request, once.
pub async fn keep(db: &mut PgConnection, command: Uuid, would: &Would) -> Result<()> {
    sqlx::query("UPDATE platform.command SET would = $2, would_words = $3 WHERE id = $1 AND would IS NULL")
        .bind(command)
        .bind(would.says)
        .bind(&would.words)
        .execute(db)
        .await?;
    Ok(())
}

/// How often both said the same.
#[derive(Debug, Serialize, ToSchema)]
pub struct Rehearsed {
    pub compared: i64,
    pub agreed: i64,
    /// Where they did not, and nobody has looked at it. The oldest first, at most 200.
    pub open: Vec<Differs>,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Differs {
    /// The request it is about.
    pub id: Uuid,
    /// Such as `book`.
    pub what: String,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub asked_at: DateTime<Utc>,
    /// `booked`, `waiting` or `refused`.
    pub there: String,
    pub there_words: Option<String>,
    pub harbor: String,
    pub harbor_words: Option<String>,
}

/// How many differences nobody has looked at.
pub async fn open(db: &mut PgConnection, club: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM platform.compared WHERE club_id = $1 AND NOT agreed AND NOT looked").bind(club).fetch_one(db).await?)
}

pub async fn no_open(db: &mut PgConnection, club: Uuid) -> Result<()> {
    match open(db, club).await? {
        0 => Ok(()),
        1 => Err(Error::conflict("Harbor would have said something else than your current system once, and nobody has looked at it.")),
        n => Err(Error::conflict(format!("Harbor would have said something else than your current system {n} times, and nobody has looked at them."))),
    }
}

async fn all(db: &mut PgConnection, club: Uuid) -> Result<Rehearsed> {
    let (compared, agreed): (i64, i64) =
        sqlx::query_as("SELECT count(*), count(*) FILTER (WHERE agreed) FROM platform.compared WHERE club_id = $1").bind(club).fetch_one(&mut *db).await?;
    let open = sqlx::query_as(
        "SELECT c.id, c.kind AS what, c.person_id, p.first_name || ' ' || p.last_name AS person, c.asked_at, c.there, c.words AS there_words, c.would AS harbor, c.would_words AS harbor_words
         FROM platform.compared c LEFT JOIN people.person p ON p.id = c.person_id WHERE c.club_id = $1 AND NOT c.agreed AND NOT c.looked ORDER BY c.asked_at LIMIT 200",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(Rehearsed { compared, agreed, open })
}

/// What Harbor would have said itself, compared with what the current system said.
#[utoipa::path(get, path = "/v1/clubs/{id}/front/compared", operation_id = "listCompared", tag = "Working in front", params(("id" = Uuid, Path)),
    responses((status = 200, body = Rehearsed), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>) -> Result<Json<Rehearsed>> {
    caller.need_of("imports.run", club, "club")?;
    Ok(Json(all(&mut *app.pool.acquire().await?, club).await?))
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct LookedAt {
    /// Why they differ, or what was changed.
    pub note: String,
}

/// Say why the two differed. It is not in the way of a switch any more.
#[utoipa::path(post, path = "/v1/clubs/{id}/front/compared/{request}/look", operation_id = "lookAtDifference", tag = "Working in front",
    params(("id" = Uuid, Path), ("request" = Uuid, Path)), request_body = LookedAt,
    responses((status = 200, body = Rehearsed), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn look(
    State(app): State<App>,
    caller: Caller,
    Path((club, request)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<LookedAt>,
) -> Result<Answer> {
    caller.need_of("imports.run", club, "club")?;
    let note = body.note.trim();
    if note.is_empty() {
        return Err(Error::invalid("note", "Say in a sentence why they differ."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{club}/front/compared/{request}/look"));
    let tx = &mut change.tx;
    let actor = caller.actor();
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.compared WHERE id = $1 AND club_id = $2 AND NOT agreed)")
        .bind(request)
        .bind(club)
        .fetch_one(&mut **tx)
        .await?;
    if !there {
        return Err(Error::not_found("difference"));
    }
    sqlx::query("UPDATE platform.command SET would_note = $2, would_looked_by = $3 WHERE id = $1")
        .bind(request)
        .bind(note)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "difference.looked_at", ("request", request), None, None, Some(json!({ "club_id": club, "reason": note }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &all(tx, club).await?)?;
    change.finish(&app, answer).await
}
