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
use crate::error::{Error, Problem, Result, Sent};

/// What Harbor would say to a request.
pub struct Would {
    /// `booked`, `waiting` or `refused`, or what it costs: `free`, `fee` or `lose_session`.
    pub says: &'static str,
    pub words: Option<String>,
    pub minor: Option<i64>,
}

/// Keeps it with the request, once.
pub async fn keep(db: &mut PgConnection, command: Uuid, would: &Would) -> Result<()> {
    sqlx::query("UPDATE platform.command SET would = $2, would_words = $3, would_minor = $4 WHERE id = $1 AND would IS NULL")
        .bind(command)
        .bind(would.says)
        .bind(&would.words)
        .bind(would.minor)
        .execute(db)
        .await?;
    Ok(())
}

/// How often both said the same.
#[derive(Debug, Serialize, ToSchema)]
pub struct Rehearsed {
    /// How often the current system did not say what a late cancel or not coming cost. These are not compared.
    pub cost_not_said: i64,
    /// What Harbor would have charged for them. Check some of them there before the switch.
    pub cost_not_said_minor: i64,
    pub currency: String,
    pub compared: i64,
    pub agreed: i64,
    /// Differences that have not been reviewed, oldest first, at most 200.
    pub open: Vec<DecidedDifferently>,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct DecidedDifferently {
    /// The request it is about.
    pub id: Uuid,
    /// Such as `book`, `cancel_booking` or `show_up`.
    pub what: String,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub asked_at: DateTime<Utc>,
    /// `booked`, `waiting` or `refused`, or what it cost: `free`, `fee` or `lose_session`.
    pub there: String,
    pub there_words: Option<String>,
    pub there_minor: Option<i64>,
    pub harbor: String,
    pub harbor_words: Option<String>,
    pub harbor_minor: Option<i64>,
}

/// How many differences nobody has looked at, for the whole club or for some types of class.
pub async fn open(db: &mut PgConnection, club: Uuid, of: Option<&[Uuid]>) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM platform.compared WHERE club_id = $1 AND NOT agreed AND NOT not_said AND NOT looked AND ($2::uuid[] IS NULL OR activity_id = ANY($2))")
        .bind(club)
        .bind(of)
        .fetch_one(db)
        .await?)
}

pub async fn no_open(db: &mut PgConnection, club: Uuid, of: Option<&[Uuid]>) -> Result<()> {
    match open(db, club, of).await? {
        0 => Ok(()),
        1 => Err(Error::conflict("Harbor's rules gave a different result than your current system once. The difference has not been reviewed.")),
        n => {
            Err(Error::conflict(format!("Harbor's rules gave a different result than your current system {n} times. The differences have not been reviewed.")))
        }
    }
}

async fn all(db: &mut PgConnection, club: Uuid) -> Result<Rehearsed> {
    let (compared, agreed, cost_not_said, cost_not_said_minor, currency): (i64, i64, i64, i64, String) = sqlx::query_as(
        "SELECT count(c.id) FILTER (WHERE NOT c.not_said), count(c.id) FILTER (WHERE c.agreed), count(c.id) FILTER (WHERE c.not_said),
           coalesce(sum(c.would_minor) FILTER (WHERE c.not_said), 0)::bigint, k.currency::text
         FROM platform.club k LEFT JOIN platform.compared c ON c.club_id = k.id WHERE k.id = $1 GROUP BY k.id",
    )
    .bind(club)
    .fetch_one(&mut *db)
    .await?;
    let open = sqlx::query_as(
        "SELECT c.id, c.kind AS what, c.person_id, p.first_name || ' ' || p.last_name AS person, c.asked_at, c.there, c.words AS there_words, c.there_minor, c.would AS harbor, c.would_words AS harbor_words, c.would_minor AS harbor_minor
         FROM platform.compared c LEFT JOIN people.person p ON p.id = c.person_id WHERE c.club_id = $1 AND NOT c.agreed AND NOT c.not_said AND NOT c.looked ORDER BY c.asked_at LIMIT 200",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(Rehearsed { cost_not_said, cost_not_said_minor, currency, compared, agreed, open })
}

/// The result of Harbor's own rules, compared with the result in the current system.
#[utoipa::path(get, path = "/v1/clubs/{id}/front/compared", operation_id = "listCompared", tag = "Connected systems", params(("id" = Uuid, Path)),
    responses((status = 200, body = Rehearsed), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>) -> Result<Json<Rehearsed>> {
    caller.need_any(&["imports.run"])?;
    caller.need_of("imports.run", club, "club")?;
    Ok(Json(all(&mut *app.pool.acquire().await?, club).await?))
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct LookedAt {
    /// Why they differ, or what was changed.
    pub note: String,
}

/// Record the reason for a difference. It no longer blocks a switch. It takes a person who is signed in.
#[utoipa::path(post, path = "/v1/clubs/{id}/front/compared/{request}/look", operation_id = "lookAtDifference", tag = "Connected systems",
    params(("id" = Uuid, Path), ("request" = Uuid, Path)), request_body = LookedAt,
    responses((status = 200, body = Rehearsed), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn look(
    State(app): State<App>,
    caller: Caller,
    Path((club, request)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<LookedAt>,
) -> Result<Answer> {
    // Somebody looked at it. A program has not.
    caller.person()?;
    caller.need_any(&["imports.run"])?;
    caller.need_of("imports.run", club, "club")?;
    let Json(body) = body?;
    let note = body.note.trim();
    if note.is_empty() {
        return Err(Error::invalid("note", "Enter the reason for the difference."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{club}/front/compared/{request}/look"));
    let tx = &mut change.tx;
    let actor = caller.actor();
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.compared WHERE id = $1 AND club_id = $2 AND NOT agreed AND NOT not_said)")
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
