//! Planned sessions become public in one action, after a look at exactly what will appear.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::sessions::{SESSION, Session, kept_there};
use super::{By, begin, event, lock_schedule};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

/// A club, a span of days, and as much of the schedule as you name.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct Publishing {
    pub club_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub group_id: Option<Uuid>,
    pub space_id: Option<Uuid>,
    pub instructor_id: Option<Uuid>,
    pub offering_id: Option<Uuid>,
    /// Only say what would appear.
    #[serde(default)]
    pub dry_run: bool,
    /// The `seen` of the review this follows. If anything is different by now, nothing is published.
    pub seen: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Item {
    pub session: Session,
    /// What to look at first, such as a session nobody teaches yet.
    pub concerns: Vec<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = PublishReview)]
pub struct Review {
    pub items: Vec<Item>,
    pub seen: String,
    pub published: bool,
}

/// Publish planned sessions, or with `dry_run` see which they are. Classes that another system still runs are never among them.
#[utoipa::path(post, path = "/v1/schedule/publish", operation_id = "publishSchedule", tag = "Schedule", request_body = Publishing,
    responses((status = 200, body = Review), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn publish(State(app): State<App>, caller: Caller, mut headers: HeaderMap, body: Sent<Publishing>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    if body.to < body.from {
        return Err(Error::invalid("to", "This is before the first day."));
    }
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/schedule/publish");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    lock_schedule(tx, body.club_id).await?;
    let sql = format!(
        "{SESSION} WHERE s.club_id = $1 AND s.on_date BETWEEN $2 AND $3 AND s.state = 'planned' AND s.starts_at > now()
           AND ($4::uuid IS NULL OR a.group_id = $4) AND ($5::uuid IS NULL OR s.space_id = $5) AND ($6::uuid IS NULL OR s.offering_id = $6)
           AND ($7::uuid IS NULL OR EXISTS (SELECT 1 FROM bookings.session_staff WHERE session_id = s.id AND instructor_id = $7 AND removed_at IS NULL))
           AND NOT {}
         ORDER BY s.starts_at, s.id",
        kept_there()
    );
    let sessions: Vec<Session> = sqlx::query_as(fixed(sql))
        .bind(body.club_id)
        .bind(body.from)
        .bind(body.to)
        .bind(body.group_id)
        .bind(body.space_id)
        .bind(body.offering_id)
        .bind(body.instructor_id)
        .fetch_all(&mut **tx)
        .await?;
    let unseen: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT o.id FROM bookings.offering o JOIN bookings.season n ON n.id = o.season_id WHERE n.club_id = $1 AND (o.state = 'planned' OR n.state = 'planned')",
    )
    .bind(body.club_id)
    .fetch_all(&mut **tx)
    .await?;
    let seen = auth::hash(&sessions.iter().map(|s| format!("{} {}\n", s.id, s.version)).collect::<String>());
    let items: Vec<Item> = sessions
        .into_iter()
        .map(|session| {
            let mut concerns = Vec::new();
            if session.needs_coach && session.staff.is_empty() {
                concerns.push("Nobody teaches it yet".into());
            }
            if session.space_id.is_none() {
                concerns.push("It has no room".into());
            }
            for t in session.staff.iter() {
                if let Some(reason) = &t.reason {
                    concerns.push(format!("{} is not qualified for it: {reason}", t.name));
                }
                if t.cover_id.is_some() {
                    concerns.push(format!("{} has asked for cover", t.name));
                }
            }
            if session.offering_id.is_some_and(|o| unseen.contains(&(o,))) {
                concerns.push("Its program is still planned".into());
            }
            Item { session, concerns }
        })
        .collect();
    if body.dry_run {
        return Answer::new(StatusCode::OK, 0, &Review { items, seen, published: false });
    }
    if body.seen.as_ref().is_some_and(|s| *s != seen) {
        return Err(Error::stale());
    }
    let ids: Vec<Uuid> = items.iter().map(|i| i.session.id).collect();
    sqlx::query("UPDATE bookings.session SET state = 'published', published_at = now(), version = version + 1, updated_at = now() WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&mut **tx)
        .await?;
    for i in &items {
        event(tx, &actor, "session.published", ("session", i.session.id), i.session.version + 1, json!({ "club_id": body.club_id })).await?;
    }
    if !ids.is_empty() {
        let about = json!({ "sessions": ids.len(), "from": body.from, "to": body.to });
        audit(tx, &actor, "schedule.published", ("club", body.club_id), None, None, Some(about)).await?;
    }
    let answer = Answer::new(StatusCode::OK, 0, &Review { items, seen, published: true })?;
    change.finish(&app, answer).await
}
