//! The run sheet of a switch: who does what, and when. What Harbor can see, it ticks by itself.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Days, NaiveDate, NaiveTime, Utc};
use harbor_core::moving::{Measured, SHEET};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{csv_file, hold, one};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, expected_version};
use crate::error::{Error, Problem, Result, Sent};

/// Fills both sheets with Harbor's own lines. The rehearsal is two days before the switch.
pub(crate) async fn seed(db: &mut PgConnection, move_id: Uuid, switch_on: NaiveDate) -> Result<()> {
    for rehearsal in [true, false] {
        let day = if rehearsal { switch_on - Days::new(2) } else { switch_on };
        for l in SHEET.iter().filter(|l| l.rehearsal.is_none_or(|r| r == rehearsal)) {
            sqlx::query("INSERT INTO platform.move_line (id, move_id, rehearsal, key, title, detail, day, starts_at, minutes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
                .bind(Uuid::now_v7())
                .bind(move_id)
                .bind(rehearsal)
                .bind(l.key)
                .bind(l.title)
                .bind(l.detail)
                .bind(day + chrono::Duration::days(l.day.into()))
                .bind(NaiveTime::from_hms_opt(l.hour, l.minute, 0))
                .bind(l.minutes)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(())
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct SheetLine {
    pub id: Uuid,
    /// Empty for a line the club added.
    pub key: Option<String>,
    pub title: String,
    pub detail: String,
    pub day: NaiveDate,
    /// On the club's own clock.
    #[schema(value_type = String, example = "06:30:00")]
    pub starts_at: NaiveTime,
    pub minutes: i32,
    pub owner: String,
    pub done_at: Option<DateTime<Utc>>,
    pub done_by: Option<String>,
    /// Harbor ticks this line itself.
    #[sqlx(skip)]
    pub measured: bool,
    pub version: i32,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Which {
    /// The sheet of the rehearsal instead of the switch.
    #[serde(default)]
    pub rehearsal: bool,
}

const LINES: &str = "SELECT id, key, title, detail, day, starts_at, minutes, owner, done_at, done_by ->> 'name' AS done_by, version FROM platform.move_line WHERE ended_at IS NULL";

async fn lines(db: &mut PgConnection, move_id: Uuid, rehearsal: bool) -> Result<Vec<SheetLine>> {
    let sql = crate::db::fixed(format!("{LINES} AND move_id = $1 AND rehearsal = $2 ORDER BY day, starts_at, id"));
    let mut lines: Vec<SheetLine> = sqlx::query_as(sql).bind(move_id).bind(rehearsal).fetch_all(&mut *db).await?;
    // A rehearsal thaws the club again, so what it did is read from its turn.
    type Seen = Option<DateTime<Utc>>;
    let (frozen, last, agrees, switched, back, follows): (Seen, Seen, bool, Seen, Seen, Seen) = sqlx::query_as(
        "SELECT coalesce(m.frozen_at, t.switched_at), b.finished_at, coalesce((b.reconcile ->> 'agrees')::boolean, false), t.switched_at, t.returned_at,
           (SELECT min(d.finished_at) FROM platform.import_batch d WHERE d.source = m.source AND d.feed_id IS NOT NULL AND d.state = 'done' AND d.finished_at > t.returned_at)
         FROM platform.move m
         LEFT JOIN platform.import_batch b ON b.id = m.last_import_id
         LEFT JOIN LATERAL (SELECT switched_at, CASE WHEN state = 'back' THEN returned_at END AS returned_at FROM platform.move_turn
           WHERE move_id = m.id AND what = 'club' AND rehearsal = $2 AND (rehearsal OR state IN ('switched', 'closed')) ORDER BY started_at DESC LIMIT 1) t ON true WHERE m.id = $1",
    )
    .bind(move_id)
    .bind(rehearsal)
    .fetch_one(db)
    .await?;
    for l in &mut lines {
        let what = l.key.as_deref().and_then(|k| SHEET.iter().find(|s| s.key == k)).map_or(Measured::ByHand, |s| s.measured);
        l.measured = what != Measured::ByHand;
        if l.measured {
            l.done_at = match what {
                Measured::Freeze => frozen,
                Measured::LastImport => last,
                Measured::Reconcile => last.filter(|_| agrees),
                Measured::Switch => switched,
                Measured::Back => back,
                Measured::Follows => follows,
                Measured::ByHand => None,
            };
            l.done_by = l.done_at.map(|_| "Harbor".into());
        }
    }
    Ok(lines)
}

/// The run sheet.
#[utoipa::path(get, path = "/v1/moves/{id}/sheet", operation_id = "readRunSheet", tag = "Moving data", params(("id" = Uuid, Path), Which), responses((status = 200, body = [SheetLine])))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<Which>) -> Result<Json<Vec<SheetLine>>> {
    let mut db = app.pool.acquire().await?;
    one(&mut db, &caller, "imports.run", id).await?;
    Ok(Json(lines(&mut db, id, q.rehearsal).await?))
}

/// The run sheet as a spreadsheet, to print.
#[utoipa::path(get, path = "/v1/moves/{id}/sheet.csv", operation_id = "runSheetFile", tag = "Moving data", params(("id" = Uuid, Path), Which), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<Which>) -> Result<Response> {
    let mut db = app.pool.acquire().await?;
    one(&mut db, &caller, "imports.run", id).await?;
    let lines = lines(&mut db, id, q.rehearsal).await?;
    let rows = lines
        .into_iter()
        .map(|l| vec![l.day.to_string(), l.starts_at.format("%H:%M").to_string(), l.minutes.to_string(), l.owner, l.title, l.detail, String::new()]);
    csv_file("run-sheet.csv", &["day", "at", "minutes", "who", "what", "how", "done"], rows)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LineChoice {
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub day: NaiveDate,
    /// On the club's own clock, such as 06:30.
    pub starts_at: String,
    pub minutes: i32,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub done: bool,
    /// Take a line you added off the sheet.
    #[serde(default)]
    pub remove: bool,
}

impl LineChoice {
    fn at(&self) -> Result<NaiveTime> {
        if self.title.trim().is_empty() {
            return Err(Error::invalid("title", "Say what has to be done."));
        }
        if !(1..=1440).contains(&self.minutes) {
            return Err(Error::invalid("minutes", "Say how many minutes it may take."));
        }
        ["%H:%M", "%H:%M:%S"]
            .iter()
            .find_map(|f| NaiveTime::parse_from_str(&self.starts_at, f).ok())
            .ok_or_else(|| Error::invalid("starts_at", "Write the time as 06:30."))
    }
}

async fn line(db: &mut PgConnection, move_id: Uuid, id: Uuid) -> Result<SheetLine> {
    let rehearsal: Option<bool> =
        sqlx::query_scalar("SELECT rehearsal FROM platform.move_line WHERE id = $1 AND move_id = $2").bind(id).bind(move_id).fetch_optional(&mut *db).await?;
    let missing = || Error::not_found("line");
    lines(db, move_id, rehearsal.ok_or_else(missing)?).await?.into_iter().find(|l| l.id == id).ok_or_else(missing)
}

/// A line of the sheet for the activity log, where `title` is a whole sentence.
fn told(mut line: serde_json::Value) -> serde_json::Value {
    line["line"] = line["title"].take();
    line
}

/// Add a line of your own.
#[utoipa::path(post, path = "/v1/moves/{id}/sheet", operation_id = "addSheetLine", tag = "Moving data", params(("id" = Uuid, Path), Which), request_body = LineChoice, responses((status = 201, body = SheetLine), (status = 422, body = Problem)))]
pub async fn add(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    Query(q): Query<Which>,
    headers: HeaderMap,
    body: Sent<LineChoice>,
) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    let at = body.at()?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/sheet {}", q.rehearsal));
    let tx = &mut change.tx;
    hold(tx, &caller, "imports.run", id).await?;
    let new = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.move_line (id, move_id, rehearsal, title, detail, day, starts_at, minutes, owner) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(new)
    .bind(id)
    .bind(q.rehearsal)
    .bind(body.title.trim())
    .bind(body.detail.trim())
    .bind(body.day)
    .bind(at)
    .bind(body.minutes)
    .bind(body.owner.trim())
    .execute(&mut **tx)
    .await?;
    audit(tx, &caller.actor(), "move.sheet_added", ("move", id), None, None, Some(told(json!(body)))).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &line(tx, id, new).await?)?;
    change.finish(&app, answer).await
}

/// Give a line its owner and time, or tick it.
#[utoipa::path(put, path = "/v1/moves/{id}/sheet/{line}", operation_id = "changeSheetLine", tag = "Moving data", params(("id" = Uuid, Path), ("line" = Uuid, Path)), request_body = LineChoice, responses((status = 200, body = SheetLine), (status = 204), (status = 412, body = Problem)))]
pub async fn update(
    State(app): State<App>,
    caller: Caller,
    Path((id, at_line)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<LineChoice>,
) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    let at = body.at()?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/sheet/{at_line}"));
    let tx = &mut change.tx;
    hold(tx, &caller, "imports.run", id).await?;
    let before = line(tx, id, at_line).await?;
    if expected_version(&headers)? != before.version {
        return Err(Error::stale());
    }
    if before.measured && body.done && before.done_at.is_none() {
        return Err(Error::conflict("Harbor ticks this line itself, once it has happened."));
    }
    if before.key.is_some() && body.remove {
        return Err(Error::conflict("This line is part of every switch, so it stays."));
    }
    sqlx::query(
        "UPDATE platform.move_line SET title = $2, detail = $3, day = $4, starts_at = $5, minutes = $6, owner = $7, ended_at = CASE WHEN $9 THEN now() END,
           done_at = CASE WHEN $8 THEN coalesce(done_at, now()) END, done_by = CASE WHEN $8 THEN coalesce(done_by, $10) END, version = version + 1 WHERE id = $1",
    )
    .bind(at_line)
    .bind(body.title.trim())
    .bind(body.detail.trim())
    .bind(body.day)
    .bind(at)
    .bind(body.minutes)
    .bind(body.owner.trim())
    .bind(body.done && !before.measured)
    .bind(body.remove)
    .bind(caller.actor())
    .execute(&mut **tx)
    .await?;
    let answer = if body.remove {
        audit(tx, &caller.actor(), "move.sheet_removed", ("move", id), None, Some(told(json!(before))), None).await?;
        Answer::unversioned(StatusCode::NO_CONTENT, &serde_json::Value::Null)?
    } else {
        let now = line(tx, id, at_line).await?;
        let action = if now.done_at.is_some() && before.done_at.is_none() { "move.sheet_ticked" } else { "move.sheet_changed" };
        audit(tx, &caller.actor(), action, ("move", id), None, Some(told(json!(before))), Some(told(json!(now)))).await?;
        Answer::new(StatusCode::OK, now.version, &now)?
    };
    change.finish(&app, answer).await
}
