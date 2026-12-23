//! Where a member is signed in, for the staff who look after the record.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit};
use crate::error::{Error, Problem, Result};
use crate::people;

/// One website or app a member is signed in on.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberSignIn {
    pub id: Uuid,
    /// The website or app.
    #[schema(example = "Tidewater website")]
    pub app: String,
    /// The browser and the device, as far as they are known.
    #[schema(example = "Safari on iPhone")]
    pub device: String,
    pub signed_in_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// It does nothing as long as this person is kept from signing in, and works again after that.
    pub blocked: bool,
    /// Whether it works on this device only. A copy of one that is not tied works elsewhere too.
    pub tied: bool,
}

/// Where a member is signed in. For somebody who is kept from signing in, that is where they are signed in again when that ends.
#[utoipa::path(get, path = "/v1/people/{id}/sign-ins", operation_id = "listMemberSignIns", tag = "People", params(("id" = Uuid, Path)),
    responses((status = 200, body = [MemberSignIn]), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<MemberSignIn>>> {
    let mine = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &mine).await?;
    Ok(Json(
        sqlx::query_as(
            "SELECT s.id, a.name AS app, s.device, s.created_at AS signed_in_at, s.last_used_at, NOT l.works AS blocked, l.key_point IS NOT NULL AS tied FROM members.kept_sign_in l JOIN members.session s ON s.id = l.session_id JOIN members.app a ON a.id = s.app_id
             WHERE l.person_id = $1 ORDER BY s.last_used_at DESC NULLS LAST, s.id",
        )
        .bind(id)
        .fetch_all(&mut *db)
        .await?,
    ))
}

/// Sign a member out everywhere. Every website and app asks them to sign in again.
#[utoipa::path(delete, path = "/v1/people/{id}/sign-ins", operation_id = "endMemberSignIns", tag = "People", params(("id" = Uuid, Path)),
    responses((status = 204, description = "Signed out"), (status = 404, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let mut change = match change::begin(&app, &caller, &headers, &id, "DELETE /v1/people/sign-ins").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &mine).await?;
    // Waits for a sign-in of this person that is being finished, so that one ends too.
    if sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?.is_none() {
        return Err(Error::not_found("person"));
    }
    let ended: i64 = sqlx::query_scalar("SELECT members.end_sessions($1, 'by_staff')").bind(id).fetch_one(&mut **tx).await?;
    if ended > 0 {
        audit(tx, &caller.actor(), "member.signed_out_everywhere", ("person", id), Some(id), None, Some(json!({ "count": ended }))).await?;
    }
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &())?).await
}
