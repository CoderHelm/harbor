//! A list with its filters under a name: one's own, or shared with everybody who may see the list.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, expected_version};
use crate::error::{Error, Problem, Result, Sent};
use crate::list_kinds::{KINDS, Kind, kind};

/// One person has at most this many of one list.
const MOST: i64 = 100;
const LONGEST: usize = 4000;

#[derive(Serialize, ToSchema)]
pub struct ListView {
    pub id: Uuid,
    pub list: String,
    pub name: String,
    /// Whether everybody who may see the list has it.
    pub shared: bool,
    /// Whether you made it.
    pub mine: bool,
    /// What the list is asked for: `where`, `search` and `sort`, as in its address.
    pub query: String,
    /// The fields that were left out of `query`, because you may not use them or the list no longer has them.
    pub left_out: Vec<String>,
    pub version: i32,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    list: String,
    name: String,
    shared: bool,
    query: String,
    made_by: Uuid,
    version: i32,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListViewFind {
    /// The name of the list, such as `people`.
    pub list: String,
}

#[derive(Deserialize, Serialize, ToSchema)]
pub struct NewListView {
    pub list: String,
    pub name: String,
    #[serde(default)]
    pub shared: bool,
    pub query: String,
}

#[derive(Deserialize, Serialize, ToSchema)]
pub struct ListViewChange {
    pub name: Option<String>,
    pub shared: Option<bool>,
    pub query: Option<String>,
}

/// What this person can ask of the list, and the fields that had to go.
fn usable(kind: &Kind, caller: &Caller, query: &str) -> Result<(String, Vec<String>)> {
    let mine = caller.clubs(kind.right)?;
    let (mut out, mut left_out) = (url::form_urlencoded::Serializer::new(String::new()), Vec::new());
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match &*name {
            "where" => {
                let field = value.split(':').next().unwrap_or_default().to_string();
                let kept = Some(value.to_string()).filter(|v| kind.list.takes(v) && kind.may_ask(caller, v, mine.as_deref()));
                match kept.and_then(|v| their_clubs(v, mine.as_deref())) {
                    Some((filter, whole)) => {
                        out.append_pair("where", &filter);
                        if !whole {
                            left_out.push(field);
                        }
                    }
                    None => left_out.push(field),
                }
            }
            "sort" if value.split(',').all(|f| kind.may_ask(caller, f, mine.as_deref())) && kind.list.sorts(&value) => {
                out.append_pair("sort", &value);
            }
            "sort" => left_out.push(value.split(',').next().unwrap_or_default().trim_start_matches('-').to_string()),
            "search" => {
                out.append_pair("search", &value);
            }
            _ => {}
        }
    }
    left_out.sort();
    left_out.dedup();
    Ok((out.finish(), left_out))
}

/// A filter by club without the clubs somebody does not look after, and whether it is still all of it.
fn their_clubs(filter: String, mine: Option<&[Uuid]>) -> Option<(String, bool)> {
    let (Some(mine), Some((how, ids))) = (mine, filter.strip_prefix("club_id:").and_then(|f| f.split_once(':'))) else { return Some((filter, true)) };
    if how == "empty" {
        return Some((filter, true));
    }
    let all: Vec<&str> = ids.split(',').map(str::trim).collect();
    let theirs: Vec<&str> = all.iter().copied().filter(|id| id.parse().is_ok_and(|id| mine.contains(&id))).collect();
    if theirs.is_empty() { None } else { Some((format!("club_id:{how}:{}", theirs.join(",")), theirs.len() == all.len())) }
}

/// Only what the list can be asked for is kept, and all of it has to be right when it is saved.
fn to_keep(kind: &Kind, caller: &Caller, query: &str) -> Result<String> {
    let (query, left_out) = usable(kind, caller, &query.replace('\0', ""))?;
    if !left_out.is_empty() {
        return Err(Error::invalid("query", format!("This list cannot be asked for {}.", left_out.join(", "))));
    }
    if query.len() > LONGEST {
        return Err(Error::invalid("query", "These filters are too long to be saved. Take some of them out."));
    }
    Ok(query)
}

fn named(name: &str) -> Result<String> {
    let name = name.replace('\0', "").trim().to_string();
    if name.is_empty() || name.chars().count() > 60 { Err(Error::invalid("name", "Give it a name of up to 60 characters.")) } else { Ok(name) }
}

fn may_share(caller: &Caller) -> Result<()> {
    caller.need("settings.manage").map_err(|_| Error::forbidden("A shared view is for everybody, so your role has to include the settings of every club."))
}

impl Row {
    fn shown(self, caller: &Caller) -> Result<ListView> {
        let (query, left_out) = usable(kind(&self.list)?, caller, &self.query)?;
        let Row { id, list, name, shared, made_by, version, .. } = self;
        Ok(ListView { id, list, name, shared, mine: made_by == caller.id(), query, left_out, version })
    }

    fn noted(&self) -> Value {
        json!({ "name": self.name, "list": self.list, "shared": self.shared })
    }
}

/// The views of a list: yours, and those that are shared.
#[utoipa::path(get, path = "/v1/views", operation_id = "listViews", tag = "Lists", params(ListViewFind), responses((status = 200, body = Vec<ListView>), (status = 422, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<ListViewFind>) -> Result<Json<Vec<ListView>>> {
    let me = caller.person()?;
    caller.clubs(kind(&q.list)?.right)?;
    let rows: Vec<Row> = sqlx::query_as("SELECT * FROM platform.list_view WHERE list = $1 AND (shared OR made_by = $2) ORDER BY shared, lower(name), id")
        .bind(&q.list)
        .bind(me)
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(rows.into_iter().map(|r| r.shown(&caller)).collect::<Result<_>>()?))
}

/// Save what a list is asked for as a view.
#[utoipa::path(post, path = "/v1/views", operation_id = "addView", tag = "Lists", request_body = NewListView,
    responses((status = 201, body = ListView), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewListView>) -> Result<Answer> {
    let me = caller.person()?;
    caller.need_any(&KINDS.iter().map(|k| k.right).collect::<Vec<_>>())?;
    let Json(body) = body?;
    let kind = kind(&body.list)?;
    let query = to_keep(kind, &caller, &body.query)?;
    let name = named(&body.name)?;
    if body.shared {
        may_share(&caller)?;
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/views");
    let tx = &mut *change.tx;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("views of {me}"))).execute(&mut *tx).await?;
    let there: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.list_view WHERE made_by = $1 AND list = $2").bind(me).bind(&body.list).fetch_one(&mut *tx).await?;
    if there >= MOST {
        return Err(Error::conflict(format!("You have {MOST} views of this list already. Remove one first.")));
    }
    let row: Option<Row> = sqlx::query_as(
        "INSERT INTO platform.list_view (id, list, name, shared, query, made_by) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (made_by, list, lower(name)) DO NOTHING RETURNING *",
    )
    .bind(Uuid::now_v7())
    .bind(&body.list)
    .bind(name)
    .bind(body.shared)
    .bind(query)
    .bind(me)
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or_else(name_taken)?;
    audit(tx, &caller.actor(), "view.saved", ("list_view", row.id), None, None, Some(row.noted())).await?;
    let answer = Answer::new(StatusCode::CREATED, row.version, &row.shown(&caller)?)?;
    change.finish(&app, answer).await
}

fn name_taken() -> Error {
    Error::conflict("You have a view of this list with that name already.")
}

/// The view, when this person may change it: their own, and a shared one with the settings of every club.
async fn theirs(tx: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<Row> {
    let me = caller.person()?;
    let row: Option<Row> =
        sqlx::query_as("SELECT * FROM platform.list_view WHERE id = $1 AND (shared OR made_by = $2) FOR UPDATE").bind(id).bind(me).fetch_optional(tx).await?;
    let row = row.filter(|r| kind(&r.list).and_then(|k| caller.clubs(k.right)).is_ok()).ok_or_else(|| Error::not_found("view"))?;
    if row.shared {
        may_share(caller)?;
    }
    Ok(row)
}

/// Rename a view, change what it asks for, or share it.
#[utoipa::path(patch, path = "/v1/views/{id}", operation_id = "changeView", tag = "Lists", params(("id" = Uuid, Path)), request_body = ListViewChange,
    responses((status = 200, body = ListView), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, headers: HeaderMap, Path(id): Path<Uuid>, body: Sent<ListViewChange>) -> Result<Answer> {
    caller.person()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PATCH /v1/views/{id}"));
    let tx = &mut *change.tx;
    let was = theirs(tx, &caller, id).await?;
    if was.version != expected {
        return Err(Error::stale());
    }
    if body.shared == Some(true) {
        may_share(&caller)?;
    }
    let name = body.name.as_deref().map(named).transpose()?;
    let query = body.query.as_deref().map(|q| to_keep(kind(&was.list)?, &caller, q)).transpose()?;
    let same: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.list_view WHERE made_by = $1 AND list = $2 AND lower(name) = lower($3) AND id <> $4)")
            .bind(was.made_by)
            .bind(&was.list)
            .bind(&name)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if same {
        return Err(name_taken());
    }
    let now: Row = sqlx::query_as(
        "UPDATE platform.list_view SET name = coalesce($2, name), shared = coalesce($3, shared), query = coalesce($4, query), version = version + 1, updated_at = $5 WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(name)
    .bind(body.shared)
    .bind(query)
    .bind(Utc::now())
    .fetch_one(&mut *tx)
    .await?;
    audit(tx, &caller.actor(), "view.changed", ("list_view", id), None, Some(was.noted()), Some(now.noted())).await?;
    let answer = Answer::new(StatusCode::OK, now.version, &now.shown(&caller)?)?;
    change.finish(&app, answer).await
}

/// Remove a view. The list itself stays as it is.
#[utoipa::path(delete, path = "/v1/views/{id}", operation_id = "removeView", tag = "Lists", params(("id" = Uuid, Path)), responses((status = 200), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Answer> {
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("DELETE /v1/views/{id}"));
    let tx = &mut *change.tx;
    let was = theirs(tx, &caller, id).await?;
    sqlx::query("DELETE FROM platform.list_view WHERE id = $1").bind(id).execute(&mut *tx).await?;
    audit(tx, &caller.actor(), "view.removed", ("list_view", id), None, Some(was.noted()), None).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await
}
