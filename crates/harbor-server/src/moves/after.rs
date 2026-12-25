//! The first weeks after a switch: a look every day, the first bills, and closing the move.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Days, NaiveDate, Utc};
use harbor_core::moving::billing_days;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Move, MoveRow, Why, hold, joins, one, whole};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};

/// How long somebody looks every day.
const DAYS: u64 = 7;

/// What still has to happen before a move can close, and a word on where it stands.
pub(crate) async fn left(db: &mut PgConnection, about: &MoveRow) -> Result<(Vec<String>, String)> {
    let Some(since) = about.switched_at else { return Ok((Vec::new(), "Opens after the switch.".into())) };
    let mut left = Vec::new();
    let confirmed: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM platform.move_turn WHERE move_id = $1 AND NOT rehearsal AND what <> 'classes' AND state = 'switched' AND confirmed_at IS NULL)",
    )
    .bind(about.id)
    .fetch_one(&mut *db)
    .await?;
    if !confirmed {
        left.push("Nobody confirmed yet that your current system stopped billing. Until then Harbor charges nobody.".into());
    }
    let looked: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.move_day WHERE move_id = $1").bind(about.id).fetch_one(&mut *db).await?;
    if looked < DAYS as i64 {
        left.push(format!("{looked} of the {DAYS} daily checks are done."));
    }
    let (from, today): (NaiveDate, NaiveDate) =
        sqlx::query_as("SELECT platform.local($2::timestamptz, zone_moments, zone_offsets)::date, platform.today(id) FROM platform.club WHERE id = $1")
            .bind(about.club()?)
            .bind(since)
            .fetch_one(&mut *db)
            .await?;
    if let Some(day) = billing_days(about.billing_day.unsigned_abs(), from, from + Days::new(62)).first().copied() {
        if today <= day {
            left.push(format!("The first bills from Harbor go out on {day}."));
        } else if joins::first_bills(db, about.club()?, since).await? == 0 {
            left.push(format!("The first billing day was {day}, and Harbor has billed nobody."));
        }
    }
    let again: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM platform.move_change c JOIN platform.move_turn t ON t.id = c.turn_id
         WHERE c.move_id = $1 AND c.file = 'membership_changes' AND c.state = 'harbor' AND c.after ->> 'again' = 'true' AND NOT t.rehearsal",
    )
    .bind(about.id)
    .fetch_one(&mut *db)
    .await?;
    if again > 0 {
        left.push(format!("Changes to memberships from the last time Harbor ran this club that have to be made again: {again}."));
    }
    let open = super::turn::unanswered(db, about).await?;
    if open > 0 {
        left.push(format!("Days nobody has billed: {open} still to answer for."));
    }
    let parts = super::shares::open(db, about.id).await?;
    if parts > 0 {
        left.push(format!("Parts of bills nobody has billed: {parts} still to bill or to let go."));
    }
    let evidence = if left.is_empty() {
        "Everything is done. Somebody can close the move.".into()
    } else {
        format!("Switched {} days ago.", (Utc::now() - since).num_days())
    };
    Ok((left, evidence))
}

/// What Harbor saw on one day after the switch.
#[derive(Serialize, FromRow, ToSchema)]
pub struct DayNow {
    pub day: NaiveDate,
    /// Staff who signed in at least once.
    pub staff: i64,
    /// Changes made to members of this club.
    pub changes: i64,
    /// Changes that still arrived from the previous system and were not applied.
    pub incoming: i64,
    pub note: Option<String>,
    pub looked_by: Option<String>,
}

/// The days since the switch, for the daily check.
#[utoipa::path(get, path = "/v1/moves/{id}/days", operation_id = "listMoveDays", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [DayNow])))]
pub async fn days(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<DayNow>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "imports.run", id).await?;
    let (Some(club), Some(since)) = (about.club_id, about.switched_at) else { return Ok(Json(Vec::new())) };
    let rows = sqlx::query_as(
        "SELECT d::date AS day,
           (SELECT count(DISTINCT s.staff_user_id) FROM platform.staff_session s WHERE platform.local(s.created_at, c.zone_moments, c.zone_offsets)::date = d::date) AS staff,
           (SELECT count(*) FROM platform.audit_log a WHERE platform.local(a.occurred_at, c.zone_moments, c.zone_offsets)::date = d::date AND a.person_id IN (SELECT person_id FROM platform.club_people($1))) AS changes,
           (SELECT count(*) FROM platform.incoming_change i WHERE i.club_id = $1 AND platform.local(i.first_at, c.zone_moments, c.zone_offsets)::date = d::date) AS incoming, m.note, m.actor ->> 'name' AS looked_by
         FROM platform.club c CROSS JOIN LATERAL generate_series(platform.local($2::timestamptz, c.zone_moments, c.zone_offsets)::date, platform.local(now(), c.zone_moments, c.zone_offsets)::date, interval '1 day') d
         LEFT JOIN platform.move_day m ON m.move_id = $3 AND m.day = d::date WHERE c.id = $1 ORDER BY 1 LIMIT 60",
    )
    .bind(club)
    .bind(since)
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(rows))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DayNote {
    #[serde(default)]
    pub note: String,
}

/// Say that you looked at a day.
#[utoipa::path(put, path = "/v1/moves/{id}/days/{day}", operation_id = "lookAtDay", tag = "Moving data", params(("id" = Uuid, Path), ("day" = String, Path)), request_body = DayNote, responses((status = 200, body = DayNote), (status = 409, body = Problem)))]
pub async fn look(State(app): State<App>, caller: Caller, Path((id, day)): Path<(Uuid, NaiveDate)>, headers: HeaderMap, body: Sent<DayNote>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/days/{day}"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "imports.run", id).await?;
    let fits: bool = match (about.state.as_str(), about.club_id, about.switched_at) {
        ("switched", Some(club), Some(since)) => sqlx::query_scalar(
            "SELECT $2::date BETWEEN platform.local($3::timestamptz, zone_moments, zone_offsets)::date AND platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE id = $1",
        )
        .bind(club)
        .bind(day)
        .bind(since)
        .fetch_one(&mut **tx)
        .await?,
        _ => false,
    };
    if !fits {
        return Err(Error::conflict("Choose a day between the switch and today."));
    }
    sqlx::query("INSERT INTO platform.move_day (move_id, day, note, actor) VALUES ($1, $2, $3, $4) ON CONFLICT (move_id, day) DO UPDATE SET note = excluded.note, actor = excluded.actor, at = now()")
        .bind(id)
        .bind(day)
        .bind(body.note.trim())
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    audit(tx, &caller.actor(), "move.day_checked", ("move", id), None, None, Some(json!({ "day": day }))).await?;
    let answer = Answer::new(StatusCode::OK, 1, &body)?;
    change.finish(&app, answer).await
}

/// Close a move once everything after the switch is done. With something left it needs a reason, and there is no going back after it.
#[utoipa::path(post, path = "/v1/moves/{id}/close", operation_id = "closeMove", tag = "Moving data", params(("id" = Uuid, Path)), request_body = Why, responses((status = 200, body = Move), (status = 409, body = Problem)))]
pub async fn close(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Why>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/close"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "settings.manage", id).await?;
    if about.state != "switched" {
        return Err(Error::conflict("Only a club that has switched can close its move."));
    }
    let parts = super::shares::open(tx, id).await?;
    if parts > 0 {
        return Err(Error::conflict(format!("Parts of bills nobody has billed: {parts}. Bill each of them, or let it go with a reason. Then close the move.")));
    }
    let (left, _) = left(tx, &about).await?;
    if let (Some(first), true) = (left.first(), body.reason.trim().chars().count() < 10) {
        return Err(Error::conflict(format!("Something is left: {first} Say why the move can close all the same.")));
    }
    sqlx::query("UPDATE platform.move SET state = 'closed', closed_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE platform.move_turn SET state = 'closed' WHERE move_id = $1 AND state = 'switched'").bind(id).execute(&mut **tx).await?;
    let told: Value = json!({ "reason": body.reason.trim(), "left": left });
    audit(tx, &caller.actor(), "move.closed", ("move", id), None, None, Some(told)).await?;
    event(tx, &caller.actor(), "move.closed", ("move", id), 1, json!({ "club_id": about.club_id })).await?;
    let about = one(tx, &caller, "settings.manage", id).await?;
    let answer = Answer::new(StatusCode::OK, about.version, &whole(tx, about).await?)?;
    change.finish(&app, answer).await
}
