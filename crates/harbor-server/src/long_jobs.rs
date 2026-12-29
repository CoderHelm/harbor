//! Longer work that somebody asked for and waits for. Everybody sees their own: how far it is, what went wrong, and the file.

use std::time::Instant;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures_util::stream;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use tokio::io::AsyncReadExt;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::{self, Caller};
use crate::bulk;
use crate::change::{Answer, audit, begin_change};
use crate::db;
use crate::error::{Error, Problem, Result};
use crate::export::FileLink;
use crate::list_export::{self, ListExportAsk};
use crate::list_kinds::{all_of, covers, kind};

/// One that was cut off is begun again this often.
const TRIES: i32 = 3;
const PIECE: usize = 64 * 1024;
/// A row, with whether its file can still be had. A file is kept for a day.
const ROWS: &str = "SELECT id, kind, name, state, done, failed, total, problem, clubs_left_out, created_at, started_at, finished_at, fetched_at IS NOT NULL AS fetched,
    state = 'done' AND object_key IS NOT NULL AND file_removed_at IS NULL AND finished_at > now() - interval '1 day' AS has_file
  FROM platform.long_job WHERE asked_by = $1 AND put_away_at IS NULL AND (finished_at IS NULL OR finished_at > now() - interval '1 day') AND ($2::uuid IS NULL OR id = $2)
  ORDER BY created_at DESC, id DESC LIMIT 100";

#[derive(Serialize, ToSchema)]
pub struct LongJob {
    pub id: Uuid,
    /// `export` for a list that is written to a file, `bulk` for one thing done to many rows.
    pub kind: String,
    pub name: String,
    /// `waiting`, `running`, `done` or `failed`.
    pub state: String,
    /// How many rows are done.
    pub done: i64,
    /// How many rows could not be done. `/v1/jobs/{id}/problems` says which, and why.
    pub failed: i64,
    /// How many there are. About so many until it is done.
    pub total: Option<i64>,
    /// What went wrong, when it failed.
    pub problem: Option<String>,
    /// Clubs whose rows are not in it, because your role does not let you take data out of them.
    pub clubs_left_out: i64,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Where to get the file, for a day after it was written.
    pub file: Option<String>,
    /// Whether you have opened the file.
    pub fetched: bool,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    name: String,
    state: String,
    done: i64,
    failed: i64,
    total: Option<i64>,
    problem: Option<String>,
    clubs_left_out: i64,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
    fetched: bool,
    has_file: bool,
}

impl From<Row> for LongJob {
    fn from(r: Row) -> Self {
        let Row { id, kind, name, state, done, failed, total, problem, clubs_left_out, created_at, started_at, finished_at, fetched, has_file } = r;
        let file = has_file.then(|| format!("/v1/jobs/{id}/file"));
        Self { id, kind, name, state, done, failed, total, problem, clubs_left_out, created_at, started_at, finished_at, file, fetched }
    }
}

/// A job this program has taken on.
#[derive(FromRow)]
pub struct Held {
    pub id: Uuid,
    kind: String,
    pub ask: Value,
    pub tries: i32,
    asked_by: Uuid,
    identity_id: Option<Uuid>,
}

const GAVE_UP: &str = "gave_up";

/// Ends a job with these words for whoever asked for it.
pub fn went_wrong(words: &str) -> Error {
    Error::because(409, GAVE_UP, words)
}

/// Whether this ends the whole job, and is not about one of its rows.
pub fn ends_it(e: &Error) -> bool {
    matches!(e, Error::Told(p) if p.kind == GAVE_UP || p.kind == TAKEN_OVER)
}

impl Held {
    /// Whoever asked for it, with the rights they have now.
    pub async fn caller(&self, db: &mut PgConnection) -> Result<Caller> {
        auth::away(db, self.asked_by, self.identity_id).await?.ok_or_else(|| went_wrong("The person who asked for this can no longer sign in."))
    }

    /// Writes down how far it is. False when somebody else has taken it over.
    pub async fn beat(&self, app: &App, done: i64) -> Result<bool> {
        let mine = sqlx::query("UPDATE platform.long_job SET done = $3, beat_at = now() WHERE id = $1 AND tries = $2 AND state = 'running'")
            .bind(self.id)
            .bind(self.tries)
            .bind(done)
            .execute(&app.pool)
            .await?;
        Ok(mine.rows_affected() > 0)
    }
}

const TAKEN_OVER: &str = "taken_over";

/// Somebody else goes on with this job.
pub fn taken_over() -> Error {
    Error::because(409, TAKEN_OVER, "Another part of Harbor is continuing this.")
}
pub fn lost(e: &Error) -> bool {
    matches!(e, Error::Told(p) if p.kind == TAKEN_OVER)
}

/// Does a job, unless it is done or somebody is at it.
pub async fn run(app: &App, id: Uuid, deadline: Option<Instant>) -> Result<()> {
    let held: Option<Held> = sqlx::query_as(
        "UPDATE platform.long_job SET state = 'running', tries = tries + 1, done = CASE kind WHEN 'export' THEN 0 ELSE done END, beat_at = now(), started_at = coalesce(started_at, now())
         WHERE id = $1 AND (state = 'waiting' OR (state = 'running' AND beat_at < now() - interval '5 minutes')) RETURNING id, kind, ask, tries, asked_by, identity_id",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some(held) = held else { return Ok(()) };
    let done = if held.tries > TRIES {
        Err(went_wrong("Harbor was interrupted several times. Start it again."))
    } else if held.kind == "bulk" {
        Box::pin(bulk::work(app, &held, deadline)).await
    } else {
        Box::pin(list_export::write(app, &held, deadline)).await.map(|()| true)
    };
    let words = match done {
        Ok(true) => return Ok(()),
        // The time was not enough. It goes on where it stopped, and that is no interruption.
        Ok(false) => {
            let left = "UPDATE platform.long_job SET state = 'waiting', tries = tries - 1, beat_at = now() WHERE id = $1 AND tries = $2 AND state = 'running'";
            sqlx::query(left).bind(id).bind(held.tries).execute(&app.pool).await?;
            return app.start(Job::Long(id)).await;
        }
        Err(e) if lost(&e) => return Ok(()),
        Err(Error::Told(p)) => p.detail,
        Err(e) => {
            tracing::error!(error = %e, job = %id, "longer work failed");
            "Something went wrong in Harbor. Start it again.".into()
        }
    };
    sqlx::query("UPDATE platform.long_job SET state = 'failed', problem = $3, finished_at = now() WHERE id = $1 AND tries = $2 AND state = 'running'")
        .bind(id)
        .bind(held.tries)
        .bind(words)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Begins again what was cut off, or never begun, and removes files whose day is over.
pub async fn carry_on(app: &App) -> Result<()> {
    clear(app).await?;
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform.long_job WHERE state IN ('waiting', 'running') AND beat_at < now() - interval '5 minutes' ORDER BY beat_at LIMIT 20",
    )
    .fetch_all(&app.pool)
    .await?;
    for id in left {
        app.start(Job::Long(id)).await?;
    }
    Ok(())
}

/// Removes files after a day.
async fn clear(app: &App) -> Result<()> {
    let old: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, object_key FROM platform.long_job WHERE file_removed_at IS NULL AND object_key IS NOT NULL AND finished_at < now() - interval '1 day'",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, key) in old {
        app.files.remove(&key).await?;
        sqlx::query("UPDATE platform.long_job SET file_removed_at = now() WHERE id = $1").bind(id).execute(&app.pool).await?;
    }
    Ok(())
}

/// Forgets after a month what else is known of the work.
pub async fn tidy(app: &App) -> Result<()> {
    clear(app).await?;
    sqlx::query("DELETE FROM platform.bulk_look WHERE created_at < now() - interval '1 hour'").execute(&app.pool).await?;
    sqlx::query("DELETE FROM platform.long_job WHERE finished_at < now() - interval '30 days' AND (object_key IS NULL OR file_removed_at IS NOT NULL)")
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// What you asked for and is not done yet, and what was done in the last day.
#[utoipa::path(get, path = "/v1/jobs", operation_id = "listJobs", tag = "Lists", responses((status = 200, body = Vec<LongJob>)))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<LongJob>>> {
    let rows: Vec<Row> = sqlx::query_as(ROWS).bind(caller.person()?).bind(None::<Uuid>).fetch_all(&app.pool).await?;
    Ok(Json(rows.into_iter().map(LongJob::from).collect()))
}

#[utoipa::path(get, path = "/v1/jobs/{id}", operation_id = "readJob", tag = "Lists", params(("id" = Uuid, Path)), responses((status = 200, body = LongJob), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<LongJob>> {
    let row: Option<Row> = sqlx::query_as(ROWS).bind(caller.person()?).bind(id).fetch_optional(&app.pool).await?;
    Ok(Json(row.ok_or_else(|| Error::not_found("job"))?.into()))
}

/// Where the file of somebody's own job lies, and what it is called, while their role still covers all that is in it.
async fn theirs(app: &App, caller: &Caller, id: Uuid) -> Result<(String, String)> {
    let known: Option<(String, Value, Option<Vec<Uuid>>, Vec<String>)> = sqlx::query_as(
        "SELECT object_key, ask, clubs, rights FROM platform.long_job WHERE id = $1 AND asked_by = $2 AND state = 'done' AND object_key IS NOT NULL AND file_removed_at IS NULL
           AND put_away_at IS NULL AND finished_at > now() - interval '1 day'",
    )
    .bind(id)
    .bind(caller.person()?)
    .fetch_optional(&app.pool)
    .await?;
    let (key, ask, clubs, rights) = known.ok_or_else(|| Error::not_found("file"))?;
    let ask: ListExportAsk = serde_json::from_value(ask)?;
    let kind = kind(&ask.list)?;
    let sees = kind.mine(caller).is_ok_and(|mine| all_of(mine.as_deref(), clubs.as_deref()));
    if !sees || !rights.iter().all(|right| covers(caller, right, clubs.as_deref())) {
        return Err(Error::forbidden("Your role no longer covers everything in this file."));
    }
    if kind.personal {
        caller.proved_person()?;
    }
    let day = db::today(&mut *app.pool.acquire().await?, None).await?;
    Ok((key, format!("{}-{day}.csv", kind.title.to_lowercase())))
}

async fn fetched(app: &App, id: Uuid) -> Result<()> {
    sqlx::query("UPDATE platform.long_job SET fetched_at = coalesce(fetched_at, now()) WHERE id = $1").bind(id).execute(&app.pool).await?;
    Ok(())
}

/// Where a browser can download the file from.
#[utoipa::path(get, path = "/v1/jobs/{id}/link", operation_id = "linkJobFile", tag = "Lists", params(("id" = Uuid, Path)),
    responses((status = 200, body = FileLink), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn link(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<FileLink>> {
    let (key, name) = theirs(&app, &caller, id).await?;
    let Some(url) = app.files.link(&key, &name).await? else { return Ok(Json(FileLink { url: format!("/v1/jobs/{id}/file") })) };
    fetched(&app, id).await?;
    Ok(Json(FileLink { url }))
}

/// The file. Only whoever asked for it can open it, while their role still covers all that is in it.
/// One about people opens only for somebody who signed in within the last ten minutes.
#[utoipa::path(get, path = "/v1/jobs/{id}/file", operation_id = "readJobFile", tag = "Lists", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "text/csv", body = Vec<u8>), (status = 303, description = "Where the file is"), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let (key, name) = theirs(&app, &caller, id).await?;
    let answer = if let Some(url) = app.files.link(&key, &name).await? {
        (StatusCode::SEE_OTHER, [(header::LOCATION, url)]).into_response()
    } else {
        let file = app.files.open(&key).await?.ok_or_else(|| Error::not_found("file"))?;
        let pieces = stream::try_unfold(file, |mut file| async move {
            let mut piece = vec![0; PIECE];
            let read = file.read(&mut piece).await?;
            piece.truncate(read);
            Ok::<_, std::io::Error>((read > 0).then(|| (Bytes::from(piece), file)))
        });
        let head = [(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))];
        (head, Body::from_stream(pieces)).into_response()
    };
    fetched(&app, id).await?;
    Ok(answer)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LongJobProblem {
    /// The row it could not be done to.
    pub id: Uuid,
    pub name: String,
    pub why: String,
}

/// The rows a job could not do, and why. The first 1,000.
#[utoipa::path(get, path = "/v1/jobs/{id}/problems", operation_id = "listJobProblems", tag = "Lists", params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<LongJobProblem>), (status = 404, body = Problem)))]
pub async fn problems(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<LongJobProblem>>> {
    let known: Option<Row> = sqlx::query_as(ROWS).bind(caller.person()?).bind(id).fetch_optional(&app.pool).await?;
    known.ok_or_else(|| Error::not_found("job"))?;
    let rows = sqlx::query_as("SELECT row_id AS id, name, why FROM platform.long_job_row WHERE job_id = $1 AND state = 'failed' ORDER BY n LIMIT 1000")
        .bind(id)
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(rows))
}

/// Take something that is done off the list, and its file with it.
#[utoipa::path(delete, path = "/v1/jobs/{id}", operation_id = "removeJob", tag = "Lists", params(("id" = Uuid, Path)), responses((status = 200), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Answer> {
    let me = caller.person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("DELETE /v1/jobs/{id}"));
    let tx = &mut *change.tx;
    let was: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT state, name, object_key FROM platform.long_job WHERE id = $1 AND asked_by = $2 AND put_away_at IS NULL FOR UPDATE")
            .bind(id)
            .bind(me)
            .fetch_optional(&mut *tx)
            .await?;
    let (state, name, key) = was.ok_or_else(|| Error::not_found("job"))?;
    if state == "waiting" || state == "running" {
        return Err(Error::conflict("This is still running. Wait until it is finished."));
    }
    if let Some(key) = &key {
        app.files.remove(key).await?;
    }
    sqlx::query("UPDATE platform.long_job SET put_away_at = now(), file_removed_at = CASE WHEN object_key IS NOT NULL THEN coalesce(file_removed_at, now()) END WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit(tx, &caller.actor(), "job.removed", ("long_job", id), None, Some(json!({ "name": name })), None).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await
}
