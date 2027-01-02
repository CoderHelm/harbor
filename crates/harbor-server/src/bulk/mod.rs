//! Doing one thing to many rows. First a look, which changes nothing and says exactly what would happen. Then the same again,
//! with the mark of that look, and only while it is still true.

pub mod actions;

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, begin_change};
use crate::db;
use crate::error::{Error, Problem, Result, Sent};
use crate::list_kinds::kind;
use crate::lists::{self, Ask, Asked};
use crate::long_jobs::{self, Held};
use actions::{ACTIONS, ALREADY, Action, Choice, Looked, Part, Seen, action};

/// More than this is not done at once.
const MOST: usize = 10_000;
const TOO_MANY: &str = "Choose fewer than 10,000 rows, for example one region.";
/// So many are done before the answer, and in one transaction.
const PART: usize = 100;

/// Which rows: by their ids, or all that a question finds.
#[derive(Deserialize, Serialize, ToSchema)]
pub struct BulkSelect {
    pub ids: Option<Vec<Uuid>>,
    /// The name of the list, with `scope`, `search`, `where` and `sort` as its page takes them.
    pub list: Option<String>,
    pub scope: Option<String>,
    pub search: Option<String>,
    #[serde(default, rename = "where")]
    pub filters: Vec<String>,
    pub sort: Option<String>,
    /// Rows of the question that are not meant.
    #[serde(default)]
    pub except: Vec<Uuid>,
}

#[derive(Deserialize, Serialize, ToSchema)]
pub struct BulkAsk {
    pub select: BulkSelect,
    /// What to do, as the action takes it.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub set: Value,
    /// Only look. Nothing changes.
    #[serde(default)]
    pub dry_run: bool,
    /// Which rows the look shows: `can`, or the `key` of a reason. `can` when it is left out.
    pub show: Option<String>,
    /// How many rows the look shows, 5 when it is left out and 200 at most.
    pub limit: Option<usize>,
    /// The `mark` of the look. Needed to do it.
    pub mark: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct BulkReason {
    pub key: String,
    pub why: String,
    pub count: usize,
}

#[derive(Serialize, ToSchema)]
pub struct BulkEffect {
    pub name: String,
    pub value: String,
}

#[derive(Serialize, ToSchema)]
pub struct BulkRow {
    pub id: Uuid,
    pub name: String,
    pub detail: Option<String>,
    /// How it is now.
    pub was: Option<String>,
    /// How it will be.
    pub value: Option<String>,
    pub note: Option<String>,
}

/// What would happen. `can` and the counts of `cannot` add up to `count`.
#[derive(Serialize, ToSchema)]
pub struct BulkLook {
    pub count: usize,
    pub can: usize,
    /// Why some are left out. Each row counts for one reason, the first that holds.
    pub cannot: Vec<BulkReason>,
    pub effect: Vec<BulkEffect>,
    pub rows: Vec<BulkRow>,
    /// Send this to do it. It lasts an hour. Null when there is nothing to do, or when the look shows the rows of a reason.
    pub mark: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct BulkStart {
    /// The work, to be followed at `/v1/jobs/{id}`. Up to 100 rows are done already.
    pub job_id: Uuid,
}

/// What you may do to many rows of a list at once. `export` is writing them to a file, and the others are sent to `/v1/bulk/{action}`.
#[utoipa::path(get, path = "/v1/bulk", operation_id = "listBulkActions", tag = "Lists", responses((status = 200, body = Vec<String>)))]
pub async fn list(caller: Caller) -> Result<Json<Vec<&'static str>>> {
    if caller.person().is_err() {
        return Ok(Json(Vec::new()));
    }
    let export = caller.clubs("export.read").is_ok().then_some("export");
    Ok(Json(export.into_iter().chain(ACTIONS.iter().filter(|a| a.offered(&caller)).map(|a| a.name)).collect()))
}

/// The ids of a choice, in the order of the list.
async fn chosen(db: &mut PgConnection, caller: &Caller, action: &Action, select: &BulkSelect) -> Result<Vec<Uuid>> {
    if let Some(ids) = &select.ids {
        let mut known = HashSet::new();
        let ids: Vec<Uuid> = ids.iter().copied().filter(|id| known.insert(*id)).collect();
        return if ids.len() > MOST { Err(Error::invalid("select", TOO_MANY)) } else { Ok(ids) };
    }
    if select.list.as_deref() != Some(action.list) {
        return Err(Error::invalid("select", format!("Send the ids, or a question for the list {}.", action.list)));
    }
    let kind = kind(action.list)?;
    let sees = kind.clubs(caller, &select.filters, select.sort.as_deref())?;
    let clean = |text: &String| text.replace('\0', "");
    let some = |text: &Option<String>| text.as_ref().map(clean).filter(|t| !t.trim().is_empty());
    let ask = Ask {
        scope: select.scope.clone(),
        search: some(&select.search),
        filters: select.filters.iter().map(clean).collect(),
        sort: some(&select.sort),
        ..Ask::default()
    };
    let at = lists::scope(&mut *db, select.scope.as_deref(), sees.as_deref()).await?;
    let asked = kind.read(&mut *db, caller, at.as_deref().or(sees.as_deref()), &ask, sees.clone()).await?;
    let except: HashSet<Uuid> = select.except.iter().copied().take(MOST).collect();
    asked.begin(db).await?;
    let mut ids = Asked::go_on(db, (MOST + except.len() + 1) as i64).await?;
    ids.retain(|id| !except.contains(id));
    if ids.len() > MOST { Err(Error::invalid("select", TOO_MANY)) } else { Ok(ids) }
}

/// Every chosen row, in the order of the choice. One that the action does not know of is not there for this person.
async fn look_at(db: &mut PgConnection, caller: &Caller, action: &Action, choice: Choice<'_>) -> Result<Looked> {
    let ids = choice.ids;
    let looked = (action.look)(db, caller, choice).await?;
    let mut known: BTreeMap<Uuid, Seen> = looked.rows.into_iter().map(|r| (r.id, r)).collect();
    let gone = |id| Seen {
        id,
        name: "Not there".into(),
        detail: None,
        was: None,
        value: None,
        note: None,
        cannot: Some(("gone".into(), "Not there any more, or your role does not cover it".into())),
    };
    Ok(Looked { rows: ids.iter().map(|id| known.remove(id).unwrap_or_else(|| gone(*id))).collect(), effect: looked.effect })
}

/// Do one thing to many rows.
///
/// First with `dry_run`: nothing changes, and the answer says what would happen, to whom, and who is left out and why. Then the same
/// with the `mark` of that answer. When something has changed since, the answer is `409`, and you look again.
#[utoipa::path(post, path = "/v1/bulk/{action}", operation_id = "doToMany", tag = "Lists", params(("action" = String, Path)), request_body = BulkAsk,
    responses((status = 200, description = "A look, with `dry_run`", body = BulkLook), (status = 202, body = BulkStart), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, Path(name): Path<String>, body: Sent<BulkAsk>) -> Result<Response> {
    let me = caller.person()?;
    let action = action(&name)?;
    action.allow(&caller)?;
    let Json(body) = body?;
    if body.dry_run {
        Ok(Json(look(&app, &caller, me, action, &body).await?).into_response())
    } else {
        Ok(start(&app, &caller, &headers, me, action, &body).await?.into_response())
    }
}

async fn look(app: &App, caller: &Caller, me: Uuid, action: &Action, body: &BulkAsk) -> Result<BulkLook> {
    let mut tx = db::one_moment(&app.pool).await?;
    let ids = chosen(&mut tx, caller, action, &body.select).await?;
    let Looked { rows, effect } = look_at(&mut tx, caller, action, Choice { set: &body.set, ids: &ids, chosen: &ids }).await?;
    drop(tx);
    let mut cannot: Vec<BulkReason> = Vec::new();
    for (key, why) in rows.iter().filter_map(|r| r.cannot.as_ref()) {
        match cannot.iter_mut().find(|c| c.key == *key) {
            Some(c) => c.count += 1,
            None => cannot.push(BulkReason { key: key.clone(), why: why.clone(), count: 1 }),
        }
    }
    let can: Vec<Uuid> = rows.iter().filter(|r| r.cannot.is_none()).map(|r| r.id).collect();
    let show = body.show.as_deref().unwrap_or("can");
    let mut effect: Vec<BulkEffect> = effect.into_iter().map(|(name, value)| BulkEffect { name: name.into(), value }).collect();
    if can.len() > PART {
        effect.push(BulkEffect { name: "Goes on by itself".into(), value: format!("In about {} parts", can.len().div_ceil(PART)) });
    }
    let mut mark = None;
    if show == "can" && !can.is_empty() {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO platform.bulk_look (id, made_by, action, ask, chosen, can) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(id)
            .bind(me)
            .bind(action.name)
            .bind(json!({ "select": body.select, "set": body.set }))
            .bind(&ids)
            .bind(&can)
            .execute(&app.pool)
            .await?;
        mark = Some(id);
    }
    let shown = rows.into_iter().filter(|r| r.cannot.as_ref().map_or("can", |c| c.0.as_str()) == show).take(body.limit.unwrap_or(5).min(200));
    let rows = shown.map(|Seen { id, name, detail, was, value, note, .. }| BulkRow { id, name, detail, was, value, note }).collect();
    Ok(BulkLook { count: ids.len(), can: can.len(), cannot, effect, rows, mark })
}

fn look_again() -> Error {
    Error::because(409, "look_again", "This has changed since you looked. Look at it again, and then do it.")
}

async fn start(app: &App, caller: &Caller, headers: &HeaderMap, me: Uuid, action: &Action, body: &BulkAsk) -> Result<Answer> {
    if action.fresh {
        caller.just_proved()?;
    }
    let mark = body.mark.ok_or_else(|| Error::invalid("mark", "Look first, with dry_run, and send the mark of that answer."))?;
    let mut change = begin_change!(*app, *caller, *headers, *body, &format!("POST /v1/bulk/{}", action.name));
    let tx = &mut *change.tx;
    let known: Option<(Vec<Uuid>, Vec<Uuid>)> = sqlx::query_as(
        "DELETE FROM platform.bulk_look WHERE id = $1 AND made_by = $2 AND action = $3 AND ask = $4 AND created_at > now() - interval '1 hour' RETURNING chosen, can",
    )
    .bind(mark)
    .bind(me)
    .bind(action.name)
    .bind(json!({ "select": body.select, "set": body.set }))
    .fetch_optional(&mut *tx)
    .await?;
    let (was_chosen, was_can) = known.ok_or_else(look_again)?;
    let ids = chosen(&mut *tx, caller, action, &body.select).await?;
    let rows = look_at(&mut *tx, caller, action, Choice { set: &body.set, ids: &ids, chosen: &ids }).await?.rows;
    let can: Vec<&Seen> = rows.iter().filter(|r| r.cannot.is_none()).collect();
    let same = |a: &[Uuid], b: Vec<Uuid>| a.iter().copied().collect::<HashSet<_>>() == b.into_iter().collect::<HashSet<_>>();
    if !same(&was_chosen, ids) || !same(&was_can, can.iter().map(|r| r.id).collect()) {
        return Err(look_again());
    }
    let can: Vec<(Uuid, String)> = can.iter().map(|r| (r.id, r.name.clone())).collect();
    let id = put_down(tx, caller, action.name, &body.set, &can).await?;
    let answer = change.finish(app, Answer::unversioned(StatusCode::ACCEPTED, &BulkStart { job_id: id })?).await?;
    begin(app, id, can.len()).await?;
    Ok(answer)
}

/// Writes down the work of doing one thing to these rows. Nothing of it is done before `begin`, which comes after the commit.
pub async fn put_down(tx: &mut PgConnection, caller: &Caller, name: &str, set: &Value, rows: &[(Uuid, String)]) -> Result<Uuid> {
    let action = action(name)?;
    let (me, id) = (action.allow(caller)?, Uuid::now_v7());
    let session = if let Caller::Staff { session, .. } = caller { Some(*session) } else { None };
    sqlx::query(
        "INSERT INTO platform.long_job (id, kind, name, asked_by, identity_id, ask, total)
         VALUES ($1, 'bulk', $2, $3, (SELECT identity_id FROM platform.staff_session WHERE id = $4), $5, $6)",
    )
    .bind(id)
    .bind(action.title)
    .bind(me)
    .bind(session)
    .bind(json!({ "action": action.name, "set": set }))
    .bind(rows.len() as i64)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO platform.long_job_row (job_id, n, row_id, name) SELECT $1, n, id, name FROM unnest($2::uuid[], $3::text[]) WITH ORDINALITY AS r (id, name, n)")
        .bind(id)
        .bind(rows.iter().map(|r| r.0).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>())
        .execute(&mut *tx)
        .await?;
    Ok(id)
}

/// Does a few rows now and leaves more to the worker. What is not done here is done by the worker, also when this stops half way.
pub async fn begin(app: &App, id: Uuid, rows: usize) -> Result<()> {
    if rows > PART {
        app.start(Job::Long(id)).await?;
    } else if let Err(e) = long_jobs::run(app, id, None).await {
        tracing::error!(error = %e, job = %id, "work on a few rows was left to the worker");
    }
    Ok(())
}

#[derive(Deserialize)]
struct Doing {
    action: String,
    set: Value,
}

/// Goes on with the rows that wait, a part at a time. True when none is left.
pub async fn work(app: &App, job: &Held, deadline: Option<Instant>) -> Result<bool> {
    let doing: Doing = serde_json::from_value(job.ask.clone())?;
    let action = action(&doing.action)?;
    loop {
        let waits: Vec<Uuid> = sqlx::query_scalar("SELECT row_id FROM platform.long_job_row WHERE job_id = $1 AND state = 'waiting' ORDER BY n LIMIT $2")
            .bind(job.id)
            .bind(PART as i64)
            .fetch_all(&app.pool)
            .await?;
        if waits.is_empty() {
            return finish(app, job).await.map(|()| true);
        }
        // One row that fails takes its whole part back. Then each is tried by itself.
        if let Err(e) = part(app, job, action, &doing.set, &waits).await {
            if long_jobs::ends_it(&e) {
                return Err(e);
            }
            for id in &waits {
                match part(app, job, action, &doing.set, &[*id]).await {
                    Err(e) if long_jobs::ends_it(&e) => return Err(e),
                    Err(e) => cannot(app, job, *id, e).await?,
                    Ok(()) => {}
                }
            }
        }
        if deadline.is_some_and(|d| d <= Instant::now() + Duration::from_secs(60)) {
            return Ok(false);
        }
    }
}

/// These rows in one transaction, with their count on the job. So a row that is done is never done again.
async fn part(app: &App, job: &Held, action: &Action, set: &Value, ids: &[Uuid]) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    // The job is held until the end, so nobody else can be at the same rows.
    let count: Option<i64> = sqlx::query_scalar("SELECT total FROM platform.long_job WHERE id = $1 AND tries = $2 AND state = 'running' FOR UPDATE")
        .bind(job.id)
        .bind(job.tries)
        .fetch_optional(&mut *tx)
        .await?;
    let count = count.ok_or_else(long_jobs::taken_over)?;
    let caller = job.caller(&mut tx).await?;
    action.allow(&caller).map_err(|_| long_jobs::went_wrong("Your role no longer lets you do this. What was done until now stays."))?;
    let chosen: Vec<Uuid> = sqlx::query_scalar("SELECT row_id FROM platform.long_job_row WHERE job_id = $1").bind(job.id).fetch_all(&mut *tx).await?;
    let rows = look_at(&mut tx, &caller, action, Choice { set, ids, chosen: &chosen }).await?.rows;
    let can: Vec<Uuid> = rows.iter().filter(|r| r.cannot.is_none()).map(|r| r.id).collect();
    if !can.is_empty() {
        (action.act)(&mut tx, &caller, Choice { set, ids: &can, chosen: &chosen }, Part { of: job.id, count }).await?;
    }
    let not: Vec<(Uuid, String)> = rows.into_iter().filter_map(|r| r.cannot.filter(|c| c.0 != ALREADY).map(|c| (r.id, c.1))).collect();
    sqlx::query(
        "UPDATE platform.long_job_row r SET state = CASE WHEN n.why IS NULL THEN 'done' ELSE 'failed' END, why = n.why
         FROM (SELECT i.id, w.why FROM unnest($2::uuid[]) i (id) LEFT JOIN unnest($3::uuid[], $4::text[]) w (id, why) ON w.id = i.id) n WHERE r.job_id = $1 AND r.row_id = n.id",
    )
    .bind(job.id)
    .bind(ids)
    .bind(not.iter().map(|n| n.0).collect::<Vec<_>>())
    .bind(not.iter().map(|n| n.1.clone()).collect::<Vec<_>>())
    .execute(&mut *tx)
    .await?;
    counted(&mut tx, job, ids.len() - not.len(), not.len()).await?;
    tx.commit().await?;
    Ok(())
}

async fn counted(tx: &mut PgConnection, job: &Held, done: usize, failed: usize) -> Result<()> {
    let mine =
        sqlx::query("UPDATE platform.long_job SET done = done + $3, failed = failed + $4, beat_at = now() WHERE id = $1 AND tries = $2 AND state = 'running'")
            .bind(job.id)
            .bind(job.tries)
            .bind(done as i64)
            .bind(failed as i64)
            .execute(tx)
            .await?;
    if mine.rows_affected() == 0 { Err(long_jobs::taken_over()) } else { Ok(()) }
}

/// Writes down why one row was not done.
async fn cannot(app: &App, job: &Held, id: Uuid, why: Error) -> Result<()> {
    let why = match why {
        Error::Told(p) => p.detail,
        e => {
            tracing::error!(error = %e, job = %job.id, row = %id, "one of many could not be done");
            "Something went wrong in Harbor. This one is as it was.".into()
        }
    };
    let mut tx = app.pool.begin().await?;
    counted(&mut tx, job, 0, 1).await?;
    sqlx::query("UPDATE platform.long_job_row SET state = 'failed', why = $3 WHERE job_id = $1 AND row_id = $2 AND state = 'waiting'")
        .bind(job.id)
        .bind(id)
        .bind(why)
        .execute(&mut *tx)
        .await?;
    Ok(tx.commit().await?)
}

async fn finish(app: &App, job: &Held) -> Result<()> {
    sqlx::query("UPDATE platform.long_job SET state = 'done', finished_at = now(), beat_at = now() WHERE id = $1 AND tries = $2 AND state = 'running'")
        .bind(job.id)
        .bind(job.tries)
        .execute(&app.pool)
        .await?;
    Ok(())
}
