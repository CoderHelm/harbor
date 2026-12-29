//! When a paper's text goes out: once a second person has read it where the club wants that, and on a day where one is
//! chosen. A day begins at each club by its own clock.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::documents::{Template, Version, long, read_template};
use crate::error::{Error, Problem, Result, Sent};

/// How far a draft is with a second person.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PaperReview {
    /// The ids of those who wrote in it. They cannot approve it.
    #[sqlx(json)]
    pub writers: Vec<Value>,
    pub asked_by: Option<String>,
    pub asked_at: Option<DateTime<Utc>>,
    pub asked_note: Option<String>,
    /// The last answer. Empty when there was none.
    pub approved: Option<bool>,
    pub answered_by: Option<String>,
    pub answered_at: Option<DateTime<Utc>>,
    /// What should change, in the words of whoever sent it back.
    pub answer_note: Option<String>,
    /// The answer was given to exactly this text.
    pub same_text: bool,
}

pub(crate) async fn review_of(db: &mut PgConnection, template: Uuid) -> Result<Option<PaperReview>> {
    Ok(sqlx::query_as(
        "SELECT v.writers, v.asked->>'name' AS asked_by, (v.asked->>'at')::timestamptz AS asked_at, v.asked->>'note' AS asked_note,
           a.approved, a.by->>'name' AS answered_by, a.created_at AS answered_at, a.note AS answer_note,
           coalesce(a.title = v.title AND a.body = v.body AND a.questions = v.questions, false) AS same_text
         FROM documents.template_version v LEFT JOIN LATERAL (SELECT * FROM documents.text_approval WHERE version_id = v.id ORDER BY created_at DESC, id DESC LIMIT 1) a ON true
         WHERE v.template_id = $1 AND v.published_at IS NULL",
    )
    .bind(template)
    .fetch_optional(db)
    .await?)
}

/// Who writes, as the draft remembers it. A key counts as the person who made it.
pub(crate) fn writer(actor: &Value) -> Value {
    match auth::behind(actor) {
        Value::Null => actor["id"].clone(),
        id => id.clone(),
    }
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PaperApproval {
    /// Nobody publishes a paper that a second person has not approved.
    pub second_person: bool,
    /// The version you read.
    pub version: i32,
}

pub(crate) async fn rule(db: &mut PgConnection) -> Result<PaperApproval> {
    Ok(sqlx::query_as("SELECT second_person, version FROM documents.text_rule").fetch_one(db).await?)
}

/// Whether a second person has to approve a paper before it is published.
#[utoipa::path(get, path = "/v1/document-approval", operation_id = "readPaperApproval", tag = "Documents", responses((status = 200, body = PaperApproval)))]
pub async fn approval(State(app): State<App>, caller: Caller) -> Result<Json<PaperApproval>> {
    caller.need_any(&["documents.read"])?;
    Ok(Json(rule(&mut *app.pool.acquire().await?).await?))
}

/// Ask for a second person before every paper, or stop asking. To stop takes somebody who signed in a moment ago.
#[utoipa::path(put, path = "/v1/document-approval", operation_id = "changePaperApproval", tag = "Documents", request_body = PaperApproval,
    responses((status = 200, body = PaperApproval), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn save_approval(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<PaperApproval>) -> Result<Answer> {
    caller.need("documents.write")?;
    caller.need("settings.manage")?;
    let Json(body) = body?;
    if !body.second_person {
        caller.proved_person()?;
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/document-approval");
    let tx = &mut change.tx;
    if body.second_person {
        let may: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.staff_who_may('documents.write', NULL)").fetch_one(&mut **tx).await?;
        if may < 2 {
            return Err(Error::conflict("Nobody else can edit documents at every club, so nobody could approve this. Give someone that access first."));
        }
    }
    let before = rule(tx).await?;
    let saved = sqlx::query("UPDATE documents.text_rule SET second_person = $1, version = version + 1, updated_at = now() WHERE version = $2")
        .bind(body.second_person)
        .bind(body.version)
        .execute(&mut **tx)
        .await?;
    if saved.rows_affected() == 0 {
        return Err(Error::stale());
    }
    let (now, actor, subject) = (rule(tx).await?, caller.actor(), ("paper_approval", Uuid::nil()));
    if now.second_person != before.second_person {
        let done = if now.second_person { "paper_approval.switched_on" } else { "paper_approval.switched_off" };
        audit(tx, &actor, done, subject, None, None, None).await?;
        event(tx, &actor, "paper_approval.changed", subject, now.version, json!({ "second_person": now.second_person })).await?;
    }
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

/// The draft that was read, held until the change is saved.
async fn held(tx: &mut PgConnection, id: Uuid, expected: i32) -> Result<(Template, Uuid, i32)> {
    let now = read_template(&mut *tx, id, true).await?;
    let draft = now.versions.first().filter(|v| v.published_at.is_none()).ok_or_else(|| Error::conflict("There is no draft."))?;
    if draft.version != expected {
        return Err(Error::stale());
    }
    let (version, number) = (draft.id, draft.number);
    Ok((now, version, number))
}

fn note(text: &Option<String>) -> Result<Option<String>> {
    let text = text.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if text.is_some_and(|t| t.chars().count() > 2_000) {
        return Err(Error::invalid("note", "This is longer than 2,000 characters."));
    }
    Ok(text.map(Into::into))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskForApproval {
    /// What the second person should know.
    pub note: Option<String>,
}

/// Ask a second person to read the draft.
#[utoipa::path(post, path = "/v1/document-templates/{id}/ask", operation_id = "askPaperApproval", tag = "Documents", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AskForApproval,
    responses((status = 200, body = Template), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn ask(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AskForApproval>) -> Result<Answer> {
    caller.need("documents.write")?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let note = note(&body.note)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/document-templates/{id}/ask {expected}"));
    let tx = &mut change.tx;
    let (was, version, number) = held(tx, id, expected).await?;
    let actor = caller.actor();
    sqlx::query("UPDATE documents.template_version SET asked = $2 WHERE id = $1")
        .bind(version)
        .bind(json!({ "id": writer(&actor), "name": actor["name"], "at": Utc::now(), "note": note }))
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "template.approval_asked", ("template", id), None, None, Some(json!({ "name": was.name, "number": number, "reason": note }))).await?;
    event(tx, &actor, "template.approval_asked", ("template", id), number, json!({ "version_id": version })).await?;
    let now = read_template(tx, id, false).await?;
    change.finish(&app, Answer::new(StatusCode::OK, expected, &now)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ApprovalAnswer {
    pub approved: bool,
    /// What should change. Needed to send it back.
    pub note: Option<String>,
}

/// Approve the draft you read, or send it back. The answer is for exactly that text, and nobody approves their own words.
#[utoipa::path(post, path = "/v1/document-templates/{id}/answer", operation_id = "answerPaperApproval", tag = "Documents", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ApprovalAnswer,
    responses((status = 200, body = Template), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ApprovalAnswer>) -> Result<Answer> {
    caller.need("documents.write")?;
    let me = caller.person()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let note = note(&body.note)?;
    if !body.approved && note.is_none() {
        return Err(Error::invalid("note", "Describe what should change."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/document-templates/{id}/answer {expected}"));
    let tx = &mut change.tx;
    let (was, version, number) = held(tx, id, expected).await?;
    if was.review.is_some_and(|r| r.writers.contains(&json!(me))) {
        return Err(Error::forbidden("You wrote part of this, so someone else has to approve it."));
    }
    let actor = caller.actor();
    sqlx::query("INSERT INTO documents.text_approval (id, version_id, approved, title, body, questions, note, by) SELECT $1, id, $3, title, body, questions, $4, $5 FROM documents.template_version WHERE id = $2")
        .bind(Uuid::now_v7())
        .bind(version)
        .bind(body.approved)
        .bind(&note)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let done = if body.approved { "template.approved" } else { "template.sent_back" };
    audit(tx, &actor, done, ("template", id), None, None, Some(json!({ "name": was.name, "number": number, "reason": note }))).await?;
    event(tx, &actor, done, ("template", id), number, json!({ "version_id": version })).await?;
    let now = read_template(tx, id, false).await?;
    change.finish(&app, Answer::new(StatusCode::OK, expected, &now)?).await
}

/// Refuses a day that has come somewhere, and one that would pass over a text that still waits for its own.
pub(crate) async fn day_fits(db: &mut PgConnection, day: Option<NaiveDate>, waits: &[(i32, NaiveDate)]) -> Result<()> {
    if let Some(day) = day {
        let (come, far): (bool, bool) = sqlx::query_as("SELECT $1 <= platform.last_today(), $1 > platform.last_today() + 730").bind(day).fetch_one(db).await?;
        if come {
            return Err(Error::invalid("starts_on", "Choose a day that is still to come, or publish it now."));
        }
        if far {
            return Err(Error::invalid("starts_on", "Choose a day within two years."));
        }
    }
    match waits.iter().find(|(_, begins)| day.is_none_or(|d| d < *begins)) {
        Some((number, begins)) => {
            Err(Error::conflict(format!("Version {number} begins on {}. Call it off first, or let this one begin that day or later.", long(*begins))))
        }
        None => Ok(()),
    }
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
pub struct PublishPaper {
    /// The first day it counts, by the clock of each club. Empty is now.
    pub starts_on: Option<NaiveDate>,
}

/// Publish the draft, now or from a later day. From then on it is fixed, and everybody new signs this text.
#[utoipa::path(post, path = "/v1/document-templates/{id}/publish", operation_id = "publishTemplate", tag = "Documents",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = Option<PublishPaper>,
    responses((status = 200, body = Template), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn publish(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Option<Json<PublishPaper>>) -> Result<Answer> {
    caller.need("documents.write")?;
    let expected = expected_version(&headers)?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/document-templates/{id}/publish {expected}"));
    let tx = &mut change.tx;
    let (before, draft, number) = held(tx, id, expected).await?;
    let waits: Vec<(i32, NaiveDate)> = before.versions.iter().filter(|v| v.state == "waits").filter_map(|v| Some((v.number, v.starts_on?))).collect();
    day_fits(tx, body.starts_on, &waits).await?;
    if rule(tx).await?.second_person && !before.review.as_ref().is_some_and(|r| r.same_text && r.approved == Some(true)) {
        return Err(Error::conflict("A second person has to approve this text first."));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE documents.template_version SET published_at = now(), published_by = $2, starts_on = $3 WHERE id = $1")
        .bind(draft)
        .bind(&actor)
        .bind(body.starts_on)
        .execute(&mut **tx)
        .await?;
    let after = read_template(tx, id, false).await?;
    let line = json!({ "name": after.name, "number": number, "starts_on": body.starts_on });
    audit(tx, &actor, "template.published", ("template", id), None, None, Some(line)).await?;
    event(tx, &actor, "template.published", ("template", id), number, json!({ "version_id": draft, "starts_on": body.starts_on })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, expected, &after)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CallOffPaper {
    pub number: i32,
}

/// Call off a published version before its day. What is in effect stays.
#[utoipa::path(post, path = "/v1/document-templates/{id}/call-off", operation_id = "callOffPaper", tag = "Documents", params(("id" = Uuid, Path)), request_body = CallOffPaper,
    responses((status = 200, body = Template), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn call_off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CallOffPaper>) -> Result<Answer> {
    caller.need("documents.write")?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/document-templates/{id}/call-off"));
    let tx = &mut change.tx;
    let before = read_template(tx, id, true).await?;
    let version = before.versions.iter().find(|v| v.number == body.number && v.published_at.is_some()).ok_or_else(|| Error::not_found("version"))?;
    match version.state.as_str() {
        "waits" => {}
        "called_off" => return Err(Error::conflict("Someone has already cancelled this version.")),
        _ => return Err(Error::conflict("Its day has come, so people may have signed it. Publish another text instead.")),
    }
    if !before.versions.iter().any(|v| v.counts() && v.number != version.number) {
        let used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM documents.requirement WHERE template_id = $1 AND ended_at IS NULL) OR EXISTS (SELECT 1 FROM documents.letter_rule WHERE template_id = $1 AND ended_at IS NULL)",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        if used {
            return Err(Error::conflict("It is the only text there is, and something asks for it. End that first."));
        }
    }
    let actor = caller.actor();
    sqlx::query("INSERT INTO documents.text_called_off (version_id, by) VALUES ($1, $2)").bind(version.id).bind(&actor).execute(&mut **tx).await?;
    let line = json!({ "name": before.name, "number": version.number, "starts_on": version.starts_on });
    audit(tx, &actor, "template.called_off", ("template", id), None, None, Some(line)).await?;
    event(tx, &actor, "template.called_off", ("template", id), version.number, json!({ "version_id": version.id })).await?;
    let after = read_template(tx, id, false).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &after)?).await
}

impl Version {
    /// It is in effect, was, or will be.
    pub(crate) fn counts(&self) -> bool {
        matches!(self.state.as_str(), "live" | "earlier" | "waits")
    }
}
