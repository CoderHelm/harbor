//! Writing a draft, and a second person's answer to it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{NaiveDate, Utc};
use harbor_core::content::{self, Values};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{By, ItemAnswer, Kinds, Stored, by_code, covers, differs, hold, ids_in, item, kind_of, known_links, names, reach, said, stored, title, who};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = NewContent)]
pub struct NewItem {
    pub kind: String,
    /// By field name, as listed for the kind.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: Values,
    /// Another record with a draft that this one goes out with. Both join one release.
    pub goes_with: Option<Uuid>,
}

fn shaped(kinds: &Kinds, kind: &str, values: &Values) -> Result<Values> {
    content::shape(kind_of(kinds, kind)?, values).map_err(|w| Error::invalid(&w.field, w.message))
}

/// Puts a draft of these values in place. The caller has checked that there is none.
#[allow(clippy::too_many_arguments)]
async fn insert(
    tx: &mut PgConnection,
    item: Uuid,
    title: &str,
    values: &Values,
    retires: bool,
    based_on: Option<i32>,
    restored_from: Option<i32>,
    actor: &Value,
) -> Result<bool> {
    let made = sqlx::query(
        "INSERT INTO catalog.draft (item_id, title, body, retires, based_on, restored_from, writers) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (item_id) DO NOTHING",
    )
    .bind(item)
    .bind(title)
    .bind(Value::Object(values.clone()))
    .bind(retires)
    .bind(based_on)
    .bind(restored_from)
    .bind(json!([who(actor)]))
    .execute(tx)
    .await?;
    Ok(made.rows_affected() > 0)
}

/// Start a new record. Nothing is published.
#[utoipa::path(post, path = "/v1/content", operation_id = "addContent", tag = "Content", request_body = NewItem,
    responses((status = 201, body = ItemAnswer), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewItem>) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/content").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let kinds = by_code(tx).await?;
    let kind = kind_of(&kinds, &body.kind)?;
    let mut values = kind.start();
    let sent = shaped(&kinds, &body.kind, &body.values)?;
    known_links(tx, &caller, kind, &sent).await?;
    values.extend(sent);
    // Somebody who looks after some clubs starts with those and not with every club.
    if let (Some(mine), true) = (caller.clubs("content.write")?, content::clubs(&values).is_empty()) {
        values.insert("clubs".into(), json!(mine));
    }
    covers(&caller, "content.write", &content::clubs(&values))?;
    let id = Uuid::now_v7();
    let title = title(kind, &values, &names(tx, &ids_in(&values)).await?);
    let actor = caller.actor();
    sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(id).bind(&kind.code).execute(&mut **tx).await?;
    insert(tx, id, &title, &values, false, None, None, &actor).await?;
    if let Some(with) = body.goes_with {
        super::release::join(tx, &caller, with, id).await?;
    }
    audit(tx, &actor, "content.started", ("content", id), None, None, Some(said(&kind.code, &title, &values, Value::Null))).await?;
    event(tx, &actor, "content.started", ("content", id), 1, json!({ "kind": kind.code })).await?;
    let made = item(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

/// Begin a change to something that is published. Members see nothing of it. When there is a
/// draft already, that one is answered.
#[utoipa::path(post, path = "/v1/content/{id}/draft", operation_id = "beginContentDraft", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = ItemAnswer), (status = 404, body = Problem)))]
pub async fn begin_draft(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let mut change = match change::begin(&app, &caller, &headers, &(), &format!("POST /v1/content/{id}/draft")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    reach(tx, &caller, "content.write", id).await?;
    let mut begun = false;
    match stored(tx, id, false).await? {
        // It may never have been published, and then there is nothing else to begin from.
        Some(_) => {}
        None => {
            let from = newest(tx, id).await?;
            let actor = caller.actor();
            // Somebody else may begin at the same moment. Then theirs is the one.
            begun = insert(tx, id, &from.title, &from.values, false, Some(from.newest), None, &actor).await?;
            if begun {
                audit(tx, &actor, "content.draft_started", ("content", id), None, None, Some(said(&from.kind, &from.title, &from.values, Value::Null))).await?;
            }
        }
    }
    let made = item(tx, &caller, id).await?;
    let version = made.draft.as_ref().map_or(1, |d| d.version);
    let answer = Answer::new(StatusCode::OK, version, &made)?;
    if !begun {
        change.nothing_new();
    }
    change.finish(&app, answer).await
}

struct From {
    kind: String,
    title: String,
    values: Values,
    newest: i32,
}

/// What a new draft starts from: the newest version that was not called off.
async fn newest(tx: &mut PgConnection, id: Uuid) -> Result<From> {
    let row: Option<(String, String, Value, i32)> = sqlx::query_as(
        "SELECT kind, title, body, (SELECT max(number) FROM catalog.version WHERE item_id = $1) FROM catalog.standing_version WHERE item_id = $1 ORDER BY number DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    match row {
        Some((kind, title, Value::Object(body), newest)) => {
            let kinds = by_code(tx).await?;
            Ok(From { values: fitting(&kinds, &kind, body)?, kind, title, newest })
        }
        _ => Err(Error::not_found("published record")),
    }
}

/// Values of an earlier time, without what its kind no longer has.
fn fitting(kinds: &Kinds, kind: &str, values: Values) -> Result<Values> {
    let kind = kind_of(kinds, kind)?;
    let one = |k: &String, v: &Value| content::shape(kind, &Values::from_iter([(k.clone(), v.clone())])).ok();
    Ok(values.iter().filter_map(|(k, v)| one(k, v)).flatten().collect())
}

/// Only the fields you send are changed. Send null to clear one.
#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentDraftChange)]
pub struct DraftChange {
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: Values,
    /// True makes publishing this draft take the record away.
    pub retires: Option<bool>,
}

/// Save a draft. It may be unfinished: what is left to do is in the answer. Needs `If-Match` with
/// the version of the draft you read. An approval counts only for the version it was given for.
#[utoipa::path(patch, path = "/v1/content/{id}/draft", operation_id = "changeContentDraft", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = DraftChange,
    responses((status = 200, body = ItemAnswer), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_draft(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<DraftChange>) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/content/{id}/draft {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    reach(tx, &caller, "content.write", id).await?;
    let before = hold(tx, id, expected).await?;
    let kinds = by_code(tx).await?;
    let mut values = before.body.clone();
    let clean = shaped(&kinds, &before.kind, &body.values)?;
    known_links(tx, &caller, kind_of(&kinds, &before.kind)?, &clean).await?;
    for name in body.values.keys() {
        match clean.get(name) {
            Some(v) => values.insert(name.clone(), v.clone()),
            None => values.remove(name),
        };
    }
    covers(&caller, "content.write", &content::clubs(&values))?;
    let retires = body.retires.unwrap_or(before.retires);
    let mut version = before.version;
    // Saving the same again changes nothing, so an approval stays good. Saving after an import
    // changed the record says that the person has seen it.
    let mut told = false;
    if values != before.body || retires != before.retires || before.outdated() {
        version += 1;
        told = write(tx, &kinds, &before, &values, retires, &caller.actor()).await?;
    }
    let made = item(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::OK, version, &made)?;
    if !told {
        change.nothing_new();
    }
    change.finish(&app, answer).await
}

/// Whether it left a line. Within one sitting the first line stands for what follows.
async fn write(tx: &mut PgConnection, kinds: &Kinds, before: &Stored, values: &Values, retires: bool, actor: &Value) -> Result<bool> {
    let me = who(actor);
    let same_sitting = before.writers.last() == Some(&me) && Utc::now() - before.updated_at < chrono::Duration::minutes(10);
    let writers: Vec<&By> = before.writers.iter().filter(|w| w.id != me.id).chain([&me]).collect();
    let kind = kind_of(kinds, &before.kind)?;
    let known = names(tx, &[ids_in(values), ids_in(&before.body)].concat()).await?;
    let title = title(kind, values, &known);
    sqlx::query(
        "UPDATE catalog.draft SET title = $2, body = $3, retires = $4, writers = $5, based_on = $6, restored_from = NULL, version = version + 1, updated_at = now() WHERE item_id = $1",
    )
    .bind(before.item_id)
    .bind(&title)
    .bind(Value::Object(values.clone()))
    .bind(retires)
    .bind(json!(writers))
    .bind(before.newest)
    .execute(&mut *tx)
    .await?;
    // A form saves itself every few words. One entry for a sitting says as much as fifty.
    if !same_sitting {
        let more = json!({ "changed": differs(kind, &before.body, values, &known) });
        audit(tx, actor, "content.draft_changed", ("content", before.item_id), None, None, Some(said(&before.kind, &title, values, more))).await?;
    }
    Ok(!same_sitting)
}

/// Throw a draft away. What is published stays as it is.
#[utoipa::path(delete, path = "/v1/content/{id}/draft", operation_id = "dropContentDraft", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Dropped), (status = 412, body = Problem)))]
pub async fn drop_draft(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &(), &format!("DELETE /v1/content/{id}/draft {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    reach(tx, &caller, "content.write", id).await?;
    let draft = hold(tx, id, expected).await?;
    sqlx::query("DELETE FROM catalog.draft WHERE item_id = $1").bind(id).execute(&mut **tx).await?;
    // The words are kept in the log, so nothing written is ever quite gone.
    audit(
        tx,
        &caller.actor(),
        "content.draft_dropped",
        ("content", id),
        None,
        Some(json!({ "kind": draft.kind, "title": draft.title, "values": draft.body })),
        Some(said(&draft.kind, &draft.title, &draft.body, Value::Null)),
    )
    .await?;
    let answer = Answer::unversioned(StatusCode::OK, &Dropped { published: draft.newest.is_some() })?;
    change.finish(&app, answer).await
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentDropped)]
pub struct Dropped {
    /// Whether the record is still there, as it was published.
    pub published: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentAskReview)]
pub struct AskReview {
    /// What the second person should know.
    pub note: Option<String>,
}

fn note(text: &Option<String>) -> Result<Option<String>> {
    let text = text.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if text.is_some_and(|t| t.chars().count() > 2_000) {
        return Err(Error::invalid("note", "This is longer than 2,000 characters."));
    }
    Ok(text.map(Into::into))
}

/// Ask a second person to look at a draft.
#[utoipa::path(post, path = "/v1/content/{id}/ask", operation_id = "askContentReview", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AskReview,
    responses((status = 200, body = ItemAnswer), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn ask_review(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<AskReview>) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let expected = change::expected_version(&headers)?;
    let note = note(&body.note)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/content/{id}/ask {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    reach(tx, &caller, "content.write", id).await?;
    let draft = hold(tx, id, expected).await?;
    let kinds = by_code(tx).await?;
    if let Some(first) = content::problems(kind_of(&kinds, &draft.kind)?, &draft.body).into_iter().next().filter(|_| !draft.retires) {
        return Err(Error::invalid(&first.field, first.message));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE catalog.draft SET asked = $2 WHERE item_id = $1")
        .bind(id)
        .bind(json!({ "by": who(&actor), "at": Utc::now(), "note": note, "draft_version": draft.version }))
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "content.review_asked", ("content", id), None, None, Some(said(&draft.kind, &draft.title, &draft.body, json!({ "reason": note }))))
        .await?;
    event(tx, &actor, "content.review_asked", ("content", id), draft.version, json!({ "kind": draft.kind })).await?;
    let made = item(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::OK, draft.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentReviewAnswer)]
pub struct ReviewAnswer {
    pub approved: bool,
    /// Needed when it is sent back.
    pub note: Option<String>,
}

/// Why the caller may not answer for this draft, in words for them. None when they may.
pub(super) fn cannot_answer(caller: &Caller, draft: &Stored) -> Option<String> {
    if !matches!(caller, Caller::Staff { .. }) {
        return Some("A person has to look at this. A key cannot approve.".into());
    }
    if draft.wrote(caller.id()) {
        return Some("You wrote part of this, so somebody else has to look at it.".into());
    }
    covers(caller, "content.publish", &draft.clubs()).err().map(|e| e.to_string())
}

/// Approve a draft or send it back. Needs `If-Match` with the version of the draft you looked at:
/// your answer is for exactly that. Nobody can approve what they wrote any part of.
#[utoipa::path(post, path = "/v1/content/{id}/answer", operation_id = "answerContentReview", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ReviewAnswer,
    responses((status = 200, body = ItemAnswer), (status = 403, body = Problem), (status = 412, body = Problem)))]
pub async fn answer_review(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<ReviewAnswer>) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let expected = change::expected_version(&headers)?;
    let note = note(&body.note)?;
    if !body.approved && note.is_none() {
        return Err(Error::invalid("note", "Say what should change."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/content/{id}/answer {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    reach(tx, &caller, "content.publish", id).await?;
    let draft = hold(tx, id, expected).await?;
    if let Some(why) = cannot_answer(&caller, &draft) {
        return Err(Error::forbidden(why));
    }
    let actor = caller.actor();
    sqlx::query(
        "INSERT INTO catalog.approval (id, item_id, draft_version, approved, body, retires, note, by, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, clock_timestamp())",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(draft.version)
    .bind(body.approved)
    .bind(Value::Object(draft.body.clone()))
    .bind(draft.retires)
    .bind(&note)
    .bind(json!(who(&actor)))
    .execute(&mut **tx)
    .await?;
    let what = if body.approved { "content.approved" } else { "content.sent_back" };
    audit(tx, &actor, what, ("content", id), None, None, Some(said(&draft.kind, &draft.title, &draft.body, json!({ "reason": note })))).await?;
    event(tx, &actor, what, ("content", id), draft.version, json!({ "kind": draft.kind })).await?;
    let made = item(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::OK, draft.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentRestore)]
pub struct Restore {
    pub version_id: Uuid,
    /// The version of the draft this may take the place of, when there is one.
    pub replaces_draft: Option<i32>,
}

/// Bring back an earlier version, as a new draft. Nothing is published by this.
#[utoipa::path(post, path = "/v1/content/{id}/restore", operation_id = "restoreContent", tag = "Content", params(("id" = Uuid, Path)), request_body = Restore,
    responses((status = 200, body = ItemAnswer), (status = 409, body = Problem)))]
pub async fn restore(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<Restore>) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/content/{id}/restore")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    reach(tx, &caller, "content.write", id).await?;
    let old = crate::catalog::version(tx, body.version_id).await?;
    if old.item_id != id {
        return Err(Error::not_found("version"));
    }
    let kinds = by_code(tx).await?;
    let values = fitting(&kinds, &old.kind, old.values.clone())?;
    covers(&caller, "content.write", &content::clubs(&values))?;
    let actor = caller.actor();
    let version = match body.replaces_draft {
        Some(expected) => {
            let draft = hold(tx, id, expected).await?;
            write(tx, &kinds, &draft, &values, false, &actor).await?;
            sqlx::query("UPDATE catalog.draft SET restored_from = $2 WHERE item_id = $1").bind(id).bind(old.number).execute(&mut **tx).await?;
            draft.version + 1
        }
        None => {
            let newest: Option<i32> = sqlx::query_scalar("SELECT max(number) FROM catalog.version WHERE item_id = $1").bind(id).fetch_one(&mut **tx).await?;
            if !insert(tx, id, &old.title, &values, false, newest, Some(old.number), &actor).await? {
                return Err(Error::conflict("Somebody is working on a draft of this. Look at it first, then choose whether to replace it."));
            }
            1
        }
    };
    audit(tx, &actor, "content.brought_back", ("content", id), None, None, Some(said(&old.kind, &old.title, &old.values, json!({ "number": old.number }))))
        .await?;
    let made = item(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::OK, version, &made)?;
    change.finish(&app, answer).await
}

/// Reads a day that may be empty to clear it.
pub(super) fn day(field: &str, text: &str) -> Result<Option<NaiveDate>> {
    match text.trim() {
        "" => Ok(None),
        t => t.parse().map(Some).map_err(|_| Error::invalid(field, "This is not a date like 2030-01-31.")),
    }
}
