//! Paper: templates, who must sign which, letters, and the files kept on a person.
//! Signing itself is in signing.rs.

use std::collections::{BTreeSet, HashMap};

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{AtClub, Club, need_for};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version, looked, refused};
use crate::error::{Error, Problem, Result, Sent};
use crate::keeping::{self, Signer};
use crate::memberships::{Priced, prices_of};
use crate::pdf;
use crate::people;
use crate::signature_rules;
use crate::texts::{self, PaperReview};
use crate::{demo, demo_desk};

/// Something a form asks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Question {
    /// Stays the same between versions, such as `can_swim`.
    pub key: String,
    pub label: String,
    /// `yes_no`, `text`, `choice`, `date` or `number`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub needed: bool,
    /// About someone's health: read only with a permission of its own, and never printed on the paper.
    #[serde(default)]
    pub health: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct TemplateRow {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    /// The number of the published version. Empty when it never was.
    pub live: Option<i32>,
    /// When that was published.
    pub live_since: Option<DateTime<Utc>>,
    /// The first day it counted, when it was published for a day.
    pub live_on: Option<NaiveDate>,
    /// The number of a published version whose day is still to come, and that day.
    pub next: Option<i32>,
    pub next_on: Option<NaiveDate>,
    /// Whether there are changes that are not published.
    pub draft: bool,
    pub signed_count: i64,
}
const TEMPLATES: &str =
    "SELECT t.id, t.name, t.kind, v.number AS live, v.published_at AS live_since, v.starts_on AS live_on, n.number AS next, n.starts_on AS next_on,
    EXISTS (SELECT 1 FROM documents.template_version WHERE template_id = t.id AND published_at IS NULL) AS draft,
    (SELECT count(*) FROM documents.document d WHERE d.template_id = t.id AND ($2::uuid[] IS NULL OR d.club_id = ANY($2))) AS signed_count
  FROM documents.template t
  LEFT JOIN documents.template_version v ON v.id = documents.live_version(t.id, platform.last_today())
  LEFT JOIN LATERAL (SELECT number, starts_on FROM documents.template_version WHERE template_id = t.id AND starts_on > platform.last_today()
    AND id NOT IN (SELECT version_id FROM documents.text_called_off) ORDER BY starts_on, number DESC LIMIT 1) n ON true";

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TemplateFilter {
    /// `waiver`, `contract`, `form` or `letter`.
    pub kind: Option<String>,
}

/// Every template in use.
#[utoipa::path(get, path = "/v1/document-templates", operation_id = "listDocumentTemplates", tag = "Documents", params(TemplateFilter), responses((status = 200, body = Vec<TemplateRow>)))]
pub async fn templates(State(app): State<App>, caller: Caller, Query(q): Query<TemplateFilter>) -> Result<Json<Vec<TemplateRow>>> {
    let clubs = caller.clubs("documents.read")?;
    Ok(Json(
        sqlx::query_as(crate::db::fixed(format!("{TEMPLATES} WHERE t.retired_at IS NULL AND ($1::text IS NULL OR t.kind = $1) ORDER BY t.kind, t.name, t.id")))
            .bind(q.kind)
            .bind(clubs)
            .fetch_all(&app.pool)
            .await?,
    ))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Version {
    pub id: Uuid,
    pub number: i32,
    pub title: String,
    pub body: String,
    #[sqlx(json)]
    pub questions: Vec<Question>,
    /// Empty for a draft. A published version never changes.
    pub published_at: Option<DateTime<Utc>>,
    pub published_by: Option<String>,
    /// The first day it counts, by the clock of each club. Empty is the moment it was published.
    pub starts_on: Option<NaiveDate>,
    /// `draft`, `waits` for its day, `live`, `earlier` or `called_off`.
    pub state: String,
    pub version: i32,
}
const VERSION: &str = "SELECT v.id, v.number, v.title, v.body, v.questions, v.published_at, v.published_by->>'name' AS published_by, v.starts_on, v.version,
    CASE WHEN v.published_at IS NULL THEN 'draft' WHEN EXISTS (SELECT 1 FROM documents.text_called_off WHERE version_id = v.id) THEN 'called_off'
      WHEN v.starts_on > platform.last_today() THEN 'waits'
      WHEN v.id IN (documents.live_version(v.template_id, platform.today(NULL)), documents.live_version(v.template_id, platform.last_today())) THEN 'live' ELSE 'earlier' END AS state
  FROM documents.template_version v";

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Template {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    /// Newest first.
    pub versions: Vec<Version>,
    /// How far the draft is with a second person. Empty without a draft.
    pub review: Option<PaperReview>,
    /// A second person has to approve it before it is published.
    pub second_person: bool,
}

pub(crate) async fn read_template(db: &mut PgConnection, id: Uuid, lock: bool) -> Result<Template> {
    let sql = format!("SELECT name, kind FROM documents.template WHERE id = $1 AND retired_at IS NULL {}", if lock { "FOR UPDATE" } else { "" });
    let head: Option<(String, String)> = sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_optional(&mut *db).await?;
    let (name, kind) = head.ok_or_else(|| Error::not_found("template"))?;
    let versions = sqlx::query_as(crate::db::fixed(format!("{VERSION} WHERE v.template_id = $1 ORDER BY v.number DESC"))).bind(id).fetch_all(&mut *db).await?;
    let review = texts::review_of(&mut *db, id).await?;
    Ok(Template { id, name, kind, versions, review, second_person: texts::rule(db).await?.second_person })
}

/// A template with every version it had.
#[utoipa::path(get, path = "/v1/document-templates/{id}", operation_id = "readDocumentTemplate", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 200, body = Template), (status = 404, body = Problem)))]
pub async fn template(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Template>> {
    caller.need_any(&["documents.read"])?;
    Ok(Json(read_template(&mut *app.pool.acquire().await?, id, false).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Text {
    /// The heading of a paper, or the subject of a message.
    pub title: String,
    /// Paragraphs with an empty line between. `# ` starts a heading, `- ` a list line, and `**two stars**` around words make them bold. `{{first_name}}` and the like are filled in.
    pub body: String,
    #[serde(default)]
    pub questions: Vec<Question>,
}

/// Every word in curly brackets a text may use.
pub const WORDS: &[&str] = &[
    "first_name",
    "full_name",
    "birth_date",
    "club",
    "today",
    "signer",
    "plan",
    "price",
    "starts_on",
    "ends_on",
    "commitment_ends_on",
    "frozen_from",
    "frozen_until",
    "balance",
];

/// The words a text uses, in the order they come.
fn words_in(text: &str) -> Vec<&str> {
    text.split("{{").skip(1).filter_map(|p| p.split_once("}}").map(|(w, _)| w.trim())).collect()
}

/// Puts the values in. A word with no value reads as "not recorded", so nobody signs a gap.
pub fn fill(text: &str, values: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut parts = text.split("{{");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        match part.split_once("}}") {
            Some((word, rest)) => {
                let value = values.get(word.trim()).map(|v| v.replace("**", "*").split_whitespace().collect::<Vec<_>>().join(" ")).filter(|v| !v.is_empty());
                out.push_str(value.as_deref().unwrap_or("not recorded"));
                out.push_str(rest);
            }
            None => {
                out.push_str("{{");
                out.push_str(part);
            }
        }
    }
    out
}

fn check(kind: &str, text: &Text) -> Result<()> {
    if text.title.trim().is_empty() || text.title.chars().count() > 300 {
        return Err(Error::invalid("title", "Give it a title."));
    }
    if text.body.trim().is_empty() || text.body.len() > 200_000 {
        return Err(Error::invalid("body", "Write the text."));
    }
    if let Some(bad) = words_in(&text.title).into_iter().chain(words_in(&text.body)).find(|w| !WORDS.contains(w)) {
        return Err(Error::invalid("body", format!("There is no {{{{{bad}}}}} to fill in. Use any of {}.", WORDS.join(", "))));
    }
    if !text.questions.is_empty() && !matches!(kind, "form" | "waiver" | "contract") {
        return Err(Error::invalid("questions", "Only something that is signed can ask questions."));
    }
    let mut seen = BTreeSet::new();
    for q in &text.questions {
        let named = !q.key.is_empty() && q.key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !named || !seen.insert(&q.key) {
            return Err(Error::invalid("questions", "Each question needs its own key of small letters, digits and _."));
        }
        if q.label.trim().is_empty() {
            return Err(Error::invalid("questions", "Write each question."));
        }
        if !["yes_no", "text", "choice", "date", "number"].contains(&q.kind.as_str()) {
            return Err(Error::invalid("questions", "A question is yes_no, text, choice, date or number."));
        }
        if q.kind == "choice" && q.choices.iter().filter(|c| !c.trim().is_empty()).count() < 2 {
            return Err(Error::invalid("questions", format!("Give \"{}\" at least two choices.", q.label)));
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewTemplate {
    pub name: String,
    /// `waiver`, `contract`, `form` or `letter`.
    pub kind: String,
    #[serde(flatten)]
    pub text: Text,
}

/// Start a template. It is a draft until it is published.
#[utoipa::path(post, path = "/v1/document-templates", operation_id = "addDocumentTemplate", tag = "Documents", request_body = NewTemplate,
    responses((status = 201, body = Template), (status = 422, body = Problem)))]
pub async fn add_template(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewTemplate>) -> Result<Answer> {
    caller.need("documents.write")?;
    let Json(body) = body?;
    if body.name.trim().is_empty() {
        return Err(Error::invalid("name", "Enter a name your staff will recognize."));
    }
    check(&body.kind, &body.text)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/document-templates");
    let tx = &mut change.tx;
    let known: Option<(String,)> =
        sqlx::query_as("SELECT code FROM documents.template_kind WHERE code = $1").bind(&body.kind).fetch_optional(&mut **tx).await?;
    known.ok_or_else(|| Error::invalid("kind", "That is not a kind of template."))?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO documents.template (id, name, kind) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(body.name.trim())
        .bind(&body.kind)
        .execute(&mut **tx)
        .await?;
    let actor = caller.actor();
    insert_draft(tx, id, 1, &body.text, &actor).await?;
    let made = read_template(tx, id, false).await?;
    audit(tx, &actor, "template.added", ("template", id), None, None, Some(json!({ "name": made.name }))).await?;
    event(tx, &actor, "template.added", ("template", id), 1, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

async fn insert_draft(tx: &mut PgConnection, template: Uuid, number: i32, text: &Text, actor: &Value) -> Result<()> {
    sqlx::query("INSERT INTO documents.template_version (id, template_id, number, title, body, questions, writers) VALUES ($1, $2, $3, $4, $5, $6, jsonb_build_array($7::jsonb))")
        .bind(Uuid::now_v7())
        .bind(template)
        .bind(number)
        .bind(text.title.trim())
        .bind(text.body.trim())
        .bind(sqlx::types::Json(&text.questions))
        .bind(texts::writer(actor))
        .execute(tx)
        .await?;
    Ok(())
}

/// Save the draft of a template. Send `If-Match` with the draft's version, or 0 for the first draft.
#[utoipa::path(put, path = "/v1/document-templates/{id}/draft", operation_id = "saveDraft", tag = "Documents", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    request_body = Text, responses((status = 200, body = Template), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_draft(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Text>) -> Result<Answer> {
    caller.need("documents.write")?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/document-templates/{id}/draft {expected}"));
    let tx = &mut change.tx;
    let now = read_template(tx, id, true).await?;
    check(&now.kind, &body)?;
    let newest = now.versions.first();
    let actor = caller.actor();
    let version = match newest.filter(|v| v.published_at.is_none()) {
        Some(draft) if draft.version == expected => {
            sqlx::query(
                // What a second person was asked to read is what they read, so other words are asked for again.
                "UPDATE documents.template_version SET title = $2, body = $3, questions = $4, version = version + 1,
                   asked = CASE WHEN title = $2 AND body = $3 AND questions = $4 THEN asked END,
                   writers = CASE WHEN writers @> jsonb_build_array($5::jsonb) THEN writers ELSE writers || jsonb_build_array($5::jsonb) END WHERE id = $1",
            )
            .bind(draft.id)
            .bind(body.title.trim())
            .bind(body.body.trim())
            .bind(sqlx::types::Json(&body.questions))
            .bind(texts::writer(&actor))
            .execute(&mut **tx)
            .await?;
            expected + 1
        }
        None if expected == 0 => {
            insert_draft(tx, id, newest.map_or(1, |v| v.number + 1), &body, &actor).await?;
            1
        }
        _ => return Err(Error::stale()),
    };
    let after = read_template(tx, id, false).await?;
    audit(tx, &actor, "template.draft_saved", ("template", id), None, None, Some(json!({ "name": after.name }))).await?;
    event(tx, &actor, "template.draft_saved", ("template", id), version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, version, &after)?).await
}

#[derive(Serialize, ToSchema)]
pub struct PublishEffect {
    /// People who signed an older text and would be asked again.
    pub sign_again: i64,
}

/// What publishing the draft would ask of people.
#[utoipa::path(get, path = "/v1/document-templates/{id}/publish", operation_id = "previewPublish", tag = "Documents", params(("id" = Uuid, Path)), responses((status = 200, body = PublishEffect)))]
pub async fn publish_effect(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PublishEffect>> {
    caller.need("documents.read")?;
    read_template(&mut *app.pool.acquire().await?, id, false).await?;
    let sign_again = sqlx::query_scalar(
        "SELECT count(DISTINCT d.person_id) FROM documents.document d JOIN documents.template_version v ON v.id = d.template_version_id
         JOIN people.person p ON p.id = d.person_id AND p.status = 'active'
         WHERE v.template_id = $1 AND EXISTS (SELECT 1 FROM documents.requirement r WHERE r.template_id = $1 AND r.ended_at IS NULL AND r.each_version)",
    )
    .bind(id)
    .fetch_one(&app.pool)
    .await?;
    Ok(Json(PublishEffect { sign_again }))
}

/// Stop using a template. What was signed stays, and nothing may still ask for it.
#[utoipa::path(post, path = "/v1/document-templates/{id}/retire", operation_id = "retireTemplate", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 409, body = Problem)))]
pub async fn retire_template(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("documents.write")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/document-templates/{id}/retire"));
    let tx = &mut change.tx;
    let had = read_template(tx, id, true).await?;
    let used: (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM documents.requirement WHERE template_id = $1 AND ended_at IS NULL)
           OR EXISTS (SELECT 1 FROM documents.letter_rule WHERE template_id = $1 AND ended_at IS NULL)
           OR EXISTS (SELECT 1 FROM bookings.activity WHERE lower(document_needed) = lower($2) AND state = 'offered')",
    )
    .bind(id)
    .bind(&had.name)
    .fetch_one(&mut **tx)
    .await?;
    if used.0 {
        return Err(Error::conflict("A signature, a letter or a class still uses it. Stop that first."));
    }
    sqlx::query("UPDATE documents.template SET retired_at = now(), version = version + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "template.retired", ("template", id), None, Some(json!({ "name": had.name })), None).await?;
    event(tx, &actor, "template.retired", ("template", id), 1_000_000, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Requirement {
    pub id: Uuid,
    pub template_id: Uuid,
    pub template: String,
    pub club_id: Option<Uuid>,
    pub club: Option<String>,
    pub plan_id: Option<Uuid>,
    pub plan: Option<String>,
    pub activity: Option<String>,
    pub age_from: Option<i32>,
    pub age_to: Option<i32>,
    /// `self`, with a guardian for a child, or `payer`.
    pub signer: String,
    pub renew_months: Option<i32>,
    pub each_version: bool,
    pub stops_entry: bool,
}
const REQUIREMENT: &str = "SELECT r.id, r.template_id, t.name AS template, c.id AS club_id, c.name AS club, pl.id AS plan_id, pl.name AS plan, r.activity, r.age_from, r.age_to, r.signer, r.renew_months, r.each_version, r.stops_entry
  FROM documents.requirement r JOIN documents.template t ON t.id = r.template_id LEFT JOIN platform.club c ON c.id = r.club_ids[1] LEFT JOIN catalog.plan pl ON pl.id = r.plan_ids[1]";

/// What must be signed, and by whom. A rule for several clubs or plans does not fit here and is left out: `/v1/signature-rules/page` has them all.
#[utoipa::path(get, path = "/v1/document-requirements", operation_id = "listRequirements", tag = "Documents", responses((status = 200, body = Vec<Requirement>)))]
pub async fn requirements(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Requirement>>> {
    let clubs = caller.clubs("documents.read")?;
    let sql = format!(
        "{REQUIREMENT} WHERE r.ended_at IS NULL AND cardinality(r.club_ids) < 2 AND cardinality(r.plan_ids) < 2
           AND ($1::uuid[] IS NULL OR cardinality(r.club_ids) = 0 OR r.club_ids && $1) ORDER BY t.name, r.id"
    );
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(clubs).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRequirement {
    pub template_id: Uuid,
    /// Every one that is set must match. With none set, everyone signs.
    pub club_id: Option<Uuid>,
    pub plan_id: Option<Uuid>,
    /// Asked for when someone books this activity.
    pub activity: Option<String>,
    pub age_from: Option<i32>,
    pub age_to: Option<i32>,
    #[serde(default = "own")]
    pub signer: String,
    pub renew_months: Option<i32>,
    #[serde(default)]
    pub each_version: bool,
    #[serde(default)]
    pub stops_entry: bool,
}
fn own() -> String {
    "self".into()
}

/// Ask for a paper to be signed, from now on. `/v1/signature-rules` saves a rule first and publishes it later.
#[utoipa::path(post, path = "/v1/document-requirements", operation_id = "addRequirement", tag = "Documents", request_body = NewRequirement,
    responses((status = 201, body = Requirement), (status = 422, body = Problem)))]
pub async fn add_requirement(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewRequirement>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    caller.person()?;
    let Json(body) = body?;
    need_for(&caller, "documents.write", body.club_id)?;
    need_for(&caller, "content.publish", body.club_id)?;
    if !["self", "payer"].contains(&body.signer.as_str()) {
        return Err(Error::invalid("signer", "Use self or payer."));
    }
    if body.age_from.is_some_and(|a| a < 0) || matches!((body.age_from, body.age_to), (Some(a), Some(b)) if b < a) {
        return Err(Error::invalid("age_to", "The first age has to be lower than the second."));
    }
    if body.renew_months.is_some_and(|m| m <= 0) {
        return Err(Error::invalid("renew_months", "Use at least one month, or leave it empty."));
    }
    let activity = body.activity.as_deref().map(str::trim).filter(|a| !a.is_empty());
    if activity.is_some() && body.stops_entry {
        return Err(Error::invalid("stops_entry", "A paper for one activity cannot stop someone at the door."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/document-requirements");
    let tx = &mut change.tx;
    if texts::rule(tx).await?.second_person {
        return Err(Error::conflict("A second person has to approve this. Save it as a signature rule, and somebody else can publish it."));
    }
    let template = read_template(tx, body.template_id, true).await?;
    if !matches!(template.kind.as_str(), "waiver" | "contract" | "form") {
        return Err(Error::invalid("template_id", "This is not something people sign."));
    }
    if !template.versions.iter().any(Version::counts) {
        return Err(Error::invalid("template_id", "Publish it first."));
    }
    let (club, plan): (bool, bool) = sqlx::query_as(
        "SELECT $1 IS NULL OR EXISTS (SELECT 1 FROM platform.club WHERE id = $1), $2 IS NULL OR EXISTS (SELECT 1 FROM catalog.plan WHERE id = $2)",
    )
    .bind(body.club_id)
    .bind(body.plan_id)
    .fetch_one(&mut **tx)
    .await?;
    if !club {
        return Err(Error::invalid("club_id", "There is no such club."));
    }
    if !plan {
        return Err(Error::invalid("plan_id", "There is no such plan."));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO documents.requirement (id, template_id, club_ids, plan_ids, activity, age_from, age_to, signer, renew_months, each_version, asked, changed_by)
         VALUES ($1, $2, array_remove(ARRAY[$3::uuid], NULL), array_remove(ARRAY[$4::uuid], NULL), $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(id)
    .bind(body.template_id)
    .bind(body.club_id)
    .bind(body.plan_id)
    .bind(activity)
    .bind(body.age_from)
    .bind(body.age_to)
    .bind(&body.signer)
    .bind(body.renew_months)
    .bind(body.each_version)
    .bind(if activity.is_some() { "booking" } else if body.stops_entry { "entry" } else { "joining" })
    .bind(caller.actor())
    .execute(&mut **tx)
    .await?;
    signature_rules::first(tx, id).await?;
    let made: Requirement = sqlx::query_as(crate::db::fixed(format!("{REQUIREMENT} WHERE r.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "requirement.added", ("requirement", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "requirement.added", ("requirement", id), 1, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

/// Stop asking for a paper. Changes to the rule that were not published go too, and what was signed stays.
#[utoipa::path(post, path = "/v1/document-requirements/{id}/end", operation_id = "endRequirement", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn end_requirement(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    caller.person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/document-requirements/{id}/end"));
    let tx = &mut change.tx;
    let said = signature_rules::end(tx, &caller, id).await?;
    let actor = caller.actor();
    audit(tx, &actor, "requirement.ended", ("requirement", id), None, Some(said), None).await?;
    event(tx, &actor, "requirement.ended", ("requirement", id), 1_000_000, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// A paper someone still has to sign.
#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct Needed {
    #[serde(skip)]
    pub person_id: Uuid,
    pub requirement_id: Uuid,
    pub template_version_id: Uuid,
    pub title: String,
    pub kind: String,
    pub signer: String,
    pub renew_months: Option<i32>,
    pub stops_entry: bool,
    /// `never`, `ran_out`, `new_text`, `taken_back`, `grown_up` when a guardian signed for somebody who is an adult now, or
    /// `age_unknown` when it takes a birth date to say whether they have to sign at all. That alone stops nobody.
    pub why: String,
    pub last_signed_on: Option<NaiveDate>,
}

/// What each of these people still has to sign at a club. An activity adds what is asked for it.
pub async fn needed(db: &mut PgConnection, club: &Club, people: &[Uuid], activity: Option<&str>, today: NaiveDate) -> Result<HashMap<Uuid, Vec<Needed>>> {
    let rows: Vec<Needed> = sqlx::query_as(
        "SELECT a.person_id, r.id AS requirement_id, v.id AS template_version_id, v.title, t.kind, r.signer, r.renew_months,
           r.stops_entry AND a.why <> 'age_unknown' AND NOT EXISTS (SELECT 1 FROM documents.club_rule c WHERE c.club_id = $2 AND c.lets_in_until >= $3) AS stops_entry,
           a.last_day AS last_signed_on, a.why
         FROM documents.asked_of($1, $3, $2, false) a JOIN documents.requirement r ON r.id = a.rule_id JOIN documents.template_version v ON v.id = a.version_id
         JOIN documents.template t ON t.id = r.template_id
         WHERE a.why IS NOT NULL AND (cardinality(r.club_ids) = 0 OR $2 = ANY(r.club_ids)) AND (r.activity IS NULL OR lower(r.activity) = lower($4))
         ORDER BY stops_entry DESC, v.title, r.id",
    )
    .bind(people)
    .bind(club.id)
    .bind(today)
    .bind(activity)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Vec<Needed>> = HashMap::new();
    for row in rows {
        let list = out.entry(row.person_id).or_default();
        // Asked for twice, by plan and by age say, it is still signed once.
        match list.iter_mut().find(|n| n.template_version_id == row.template_version_id) {
            // One rule that surely asks for it counts more than one where nobody can tell.
            Some(n) if n.why == "age_unknown" => *n = row,
            Some(_) => {}
            None => list.push(row),
        }
    }
    Ok(out)
}

/// A class somebody has a booking for, that asks for a paper.
#[derive(Clone, FromRow)]
pub(crate) struct Booked {
    person_id: Uuid,
    activity_id: Uuid,
    day: NaiveDate,
    pub name: String,
    pub starts_at: DateTime<Utc>,
    pub time_zone: String,
}

/// What these people still have to sign for the classes they booked at a club, each with the first class that asks for it.
pub(crate) async fn needed_for_classes(db: &mut PgConnection, club: &Club, people: &[Uuid], today: NaiveDate) -> Result<Vec<(Uuid, BeforeClass, Booked)>> {
    let mut classes: Vec<Booked> = sqlx::query_as(
        "SELECT DISTINCT ON (b.person_id, a.id) b.person_id, a.id AS activity_id, s.on_date AS day, coalesce(s.title, a.name) AS name, s.starts_at, c.time_zone
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity_at a ON a.id = s.activity_id AND a.club_id = s.club_id
           JOIN platform.club c ON c.id = s.club_id
         WHERE b.person_id = ANY($1) AND s.club_id = $2 AND b.state IN ('booked', 'waiting') AND s.state = 'published' AND s.starts_at > now()
           AND (a.document_needed IS NOT NULL OR EXISTS (SELECT 1 FROM documents.requirement r WHERE r.ended_at IS NULL AND r.asked = 'booking'
             AND (cardinality(r.club_ids) = 0 OR $2 = ANY(r.club_ids)) AND (r.activity IS NULL OR lower(r.activity) = lower(a.name))))
         ORDER BY b.person_id, a.id, s.starts_at",
    )
    .bind(people)
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    classes.sort_by_key(|c| c.starts_at);
    let mut out: Vec<(Uuid, BeforeClass, Booked)> = Vec::new();
    for class in classes {
        let asks = ForClass { activity_id: class.activity_id, day: class.day };
        for paper in before_class(&mut *db, club.id, class.person_id, asks, today).await?.0 {
            if !out.iter().any(|(person, p, _)| *person == class.person_id && p.template_version_id == paper.template_version_id) {
                out.push((class.person_id, paper, class.clone()));
            }
        }
    }
    Ok(out)
}

/// A class and its day, or a program and its first day.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, ToSchema)]
pub struct ForClass {
    pub activity_id: Uuid,
    pub day: NaiveDate,
}

/// A paper to sign before a class is booked.
#[derive(FromRow)]
pub(crate) struct BeforeClass {
    pub template_version_id: Uuid,
    pub title: String,
    pub signer: String,
    pub renew_months: Option<i32>,
}

/// What somebody has to sign before they book: the paper the class asks for, and what the rules ask for before a booking.
/// What they signed counts as the rules say, and has to be good on the day of the class too. The second part is a paper
/// the class asks for that there is no published text of, so that nobody can sign it.
pub(crate) async fn before_class(
    db: &mut PgConnection,
    club: Uuid,
    person: Uuid,
    class: ForClass,
    today: NaiveDate,
) -> Result<(Vec<BeforeClass>, Option<String>)> {
    let its: Option<(String, Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT a.name, a.document_needed, (SELECT t.id FROM documents.template t WHERE lower(t.name) = lower(a.document_needed) AND t.retired_at IS NULL AND t.kind <> 'letter'
             AND documents.live_version(t.id, $3) IS NOT NULL ORDER BY t.id LIMIT 1)
         FROM bookings.activity_at a WHERE a.id = $1 AND a.club_id = $2",
    )
    .bind(class.activity_id)
    .bind(club)
    .bind(today)
    .fetch_optional(&mut *db)
    .await?;
    let (name, asks, paper) = its.ok_or_else(|| Error::not_found("activity"))?;
    let unsigned = sqlx::query_as(
        "WITH missing AS (
           SELECT rule_id FROM documents.asked_of(ARRAY[$1], $3, $2, false) WHERE why <> 'age_unknown'
           UNION SELECT rule_id FROM documents.asked_of(ARRAY[$1], $4, $2, false) WHERE why = 'ran_out' AND last_day < $3),
         papers AS (
           SELECT r.template_id, r.signer, r.renew_months, 1 AS place FROM missing m JOIN documents.requirement r ON r.id = m.rule_id
             WHERE (cardinality(r.club_ids) = 0 OR $2 = ANY(r.club_ids)) AND (r.activity IS NULL OR lower(r.activity) = lower($5)) AND (r.asked = 'booking' OR r.template_id = $6)
           UNION ALL SELECT $6, 'self', NULL, 2 FROM people.person p
             WHERE p.id = $1 AND $6 IS NOT NULL AND NOT EXISTS (SELECT 1 FROM documents.last_that_counts(p.id, p.birth_date, $6)))
         SELECT DISTINCT ON (v.title, v.id) v.id AS template_version_id, v.title, p.signer, p.renew_months
         FROM papers p JOIN documents.template_version v ON v.id = documents.live_version(p.template_id, $3) ORDER BY v.title, v.id, p.place",
    )
    .bind(person)
    .bind(club)
    .bind(today)
    .bind(class.day)
    .bind(name)
    .bind(paper)
    .fetch_all(db)
    .await?;
    Ok((unsigned, asks.filter(|_| paper.is_none())))
}

/// What these people have signed and has to be signed again on `day` or before it, and not yet today.
pub(crate) async fn running_out(db: &mut PgConnection, club: &Club, people: &[Uuid], today: NaiveDate, day: NaiveDate) -> Result<HashMap<Uuid, Vec<Needed>>> {
    let now = needed(&mut *db, club, people, None, today).await?;
    let mut then = needed(db, club, people, None, day).await?;
    then.retain(|person, papers| {
        let already = now.get(person);
        papers.retain(|p| p.why == "ran_out" && !already.is_some_and(|a| a.iter().any(|n| n.requirement_id == p.requirement_id)));
        !papers.is_empty()
    });
    Ok(then)
}

#[derive(Serialize, ToSchema)]
pub struct Unsigned {
    pub person_id: Uuid,
    pub name: String,
    pub birth_date: Option<NaiveDate>,
    pub email: Option<String>,
    pub papers: Vec<Needed>,
}

#[derive(Serialize, ToSchema)]
pub struct UnsignedPage {
    pub people: Vec<Unsigned>,
    /// How many members of the club still have something to sign.
    pub count: i64,
}

/// Members of a club with something left to sign. The first 200, those it stops at the door first.
#[utoipa::path(get, path = "/v1/documents/unsigned", operation_id = "listUnsigned", tag = "Documents", params(AtClub), responses((status = 200, body = UnsignedPage)))]
pub async fn unsigned(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<UnsignedPage>> {
    caller.need_at("documents.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    let members: Vec<(Uuid, String, Option<NaiveDate>, Option<String>)> = sqlx::query_as(
        "SELECT p.id, p.first_name || ' ' || p.last_name, p.birth_date,
           (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1)
         FROM people.person p WHERE p.status = 'active' AND p.id IN (SELECT mp.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
           WHERE m.club_id = $1 AND m.state IN ('active', 'frozen', 'pending')) ORDER BY lower(p.last_name), lower(p.first_name), p.id",
    )
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    let ids: Vec<Uuid> = members.iter().map(|m| m.0).collect();
    let mut needed = needed(&mut db, &club, &ids, None, club.today()).await?;
    needed.retain(|_, papers| {
        papers.retain(|p| p.why != "age_unknown");
        !papers.is_empty()
    });
    let mut people: Vec<Unsigned> = members
        .into_iter()
        .filter_map(|(person_id, name, birth_date, email)| needed.remove(&person_id).map(|papers| Unsigned { person_id, name, birth_date, email, papers }))
        .collect();
    let count = people.len() as i64;
    people.sort_by_key(|p| !p.papers.iter().any(|n| n.stops_entry));
    people.truncate(200);
    Ok(Json(UnsignedPage { people, count }))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct DocumentRow {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    /// Empty when it is for every club.
    pub club_id: Option<Uuid>,
    pub club: Option<String>,
    /// The name as it was typed or drawn.
    pub signed_name: Option<String>,
    /// Whoever the link was made for, by the name on record.
    pub signer: Option<String>,
    /// `self`, `guardian` or `payer`.
    pub signed_as: Option<String>,
    /// `email` when Harbor sent the link, `by_hand` when staff passed it on, `desk` on a screen at the desk, `before`
    /// when it was signed in the system the club used before and only written down here.
    pub signed_through: Option<String>,
    /// Where the code went that they typed in, when the club asks for one.
    pub proven_by: Option<String>,
    /// A paper from before: the name of the system it was signed in.
    pub signed_in: Option<String>,
    /// Who wrote a paper from before down, or the name of the key that brought it in.
    pub recorded_by: Option<String>,
    /// `staff` or `key`.
    pub recorded_through: Option<String>,
    /// Taken back or found wrong: it does not count from then on.
    pub taken_back_at: Option<DateTime<Utc>>,
    pub taken_back_why: Option<String>,
    /// Who made the link.
    pub link_by: Option<String>,
    /// Where Harbor sent it.
    pub sent_to: Option<String>,
    pub witnessed_by: Option<String>,
    pub good_until: Option<NaiveDate>,
    /// Checks that the file is the one that was signed. Empty when there is no file.
    pub file_sha256: Option<String>,
    pub has_health_answers: bool,
    pub created_at: DateTime<Utc>,
}
pub(crate) const DOCUMENT: &str = "SELECT d.id, d.kind, d.title, d.club_id, c.name AS club, d.signed_name, s.first_name || ' ' || s.last_name AS signer, d.signed_as, d.signed_through, d.proven_by, d.signed_in, d.recorded_by->>'name' AS recorded_by, d.recorded_by->>'kind' AS recorded_through, w.created_at AS taken_back_at, w.why AS taken_back_why, l.made_by->>'name' AS link_by, l.sent_to, d.witnessed_by->>'name' AS witnessed_by, d.good_until, d.file_sha256,
    EXISTS (SELECT 1 FROM documents.answer a WHERE a.document_id = d.id AND a.health) AS has_health_answers, d.created_at
  FROM documents.document d LEFT JOIN platform.club c ON c.id = d.club_id LEFT JOIN documents.sign_link l ON l.id = d.sign_link_id
  LEFT JOIN documents.withdrawal w ON w.document_id = d.id LEFT JOIN people.person s ON s.id = d.signer_person_id";

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Attachment {
    pub id: Uuid,
    pub name: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub added_by: Option<String>,
    /// An identity paper or something about health. It opens only with `health.read`, and each look is written down.
    pub private: bool,
    pub created_at: DateTime<Utc>,
}
const ATTACHMENT: &str = "SELECT id, CASE WHEN private AND NOT $2 THEN 'Private file' ELSE name END AS name, content_type, size_bytes, added_by->>'name' AS added_by, private, created_at FROM documents.attachment";

#[derive(Serialize, ToSchema)]
pub struct Papers {
    pub needed: Vec<Needed>,
    /// Whether staff may copy a link and pass it on, or Harbor always sends it.
    pub links_by_hand: bool,
    pub documents: Vec<DocumentRow>,
    pub attachments: Vec<Attachment>,
    /// Who may sign for them, and how staff know.
    pub signers: Vec<Signer>,
    /// What keeps their papers from being deleted, such as a claim.
    pub hold: Option<keeping::PaperHold>,
    /// Somebody asked for their papers to be deleted.
    pub forget: Option<keeping::ForgetRequest>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PaperFilter {
    /// The club whose papers are asked for. Their home club when empty.
    pub club_id: Option<Uuid>,
    /// Also what is asked for this activity.
    pub activity: Option<String>,
}

pub async fn home_club(db: &mut PgConnection, person: Uuid) -> Result<Option<Uuid>> {
    let row: Option<(Option<Uuid>,)> = sqlx::query_as(
        "SELECT coalesce(p.home_club_id, (SELECT m.club_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
           WHERE mp.person_id = p.id ORDER BY (m.state = 'active') DESC, m.starts_on DESC LIMIT 1)) FROM people.person p WHERE p.id = $1",
    )
    .bind(person)
    .fetch_optional(db)
    .await?;
    Ok(row.ok_or_else(|| Error::not_found("person"))?.0)
}

/// The club a request about somebody is for: the one it names, or where they belong, as far as the caller looks after it.
pub(crate) async fn club_for(db: &mut PgConnection, caller: &Caller, permission: &str, named: Option<Uuid>, person: Uuid) -> Result<Option<Uuid>> {
    if let Some(club) = named {
        caller.need_at(permission, club)?;
        return Ok(Some(club));
    }
    let home = home_club(db, person).await?;
    Ok(match caller.clubs(permission)? {
        Some(own) if home.is_none_or(|h| !own.contains(&h)) => own.first().copied(),
        _ => home,
    })
}

/// Refuses something of a person whom the caller does not know, in the words of a thing that is not there.
pub(crate) async fn of_person(db: &mut PgConnection, caller: &Caller, permission: &str, person: Uuid, what: &str) -> Result<()> {
    let known = people::known_at(db, person, &caller.clubs(permission)?).await;
    known.map(drop).map_err(|e| if matches!(e, Error::Told(_)) { Error::not_found(what) } else { e })
}

/// Whose paper this is. It belongs to the club it was signed for, and one without a club to its person.
pub(crate) async fn paper_of(db: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid) -> Result<Uuid> {
    let paper: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT person_id, club_id FROM documents.document WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let (person, club) = paper.ok_or_else(|| Error::not_found("document"))?;
    match club {
        Some(club) => caller.need_of(permission, club, "document")?,
        None => of_person(db, caller, permission, person, "document").await?,
    }
    Ok(person)
}

/// Everything signed, filed and attached for a person, and what is still to sign.
#[utoipa::path(get, path = "/v1/people/{id}/papers", operation_id = "listPapers", tag = "Documents", params(("id" = Uuid, Path), PaperFilter),
    responses((status = 200, body = Papers), (status = 404, body = Problem)))]
pub async fn papers(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<PaperFilter>) -> Result<Json<Papers>> {
    let clubs = caller.clubs("documents.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    let (needed, links_by_hand) = match club_for(&mut db, &caller, "documents.read", q.club_id, id).await? {
        Some(club) => {
            let club = Club::read(&mut db, club).await?;
            let needed = needed(&mut db, &club, &[id], q.activity.as_deref(), club.today()).await?.remove(&id).unwrap_or_default();
            (needed, crate::signing::rule(&mut db, club.id).await?.links_by_hand)
        }
        None => (vec![], false),
    };
    let own = "d.person_id = $1 AND ($2::uuid[] IS NULL OR d.club_id IS NULL OR d.club_id = ANY($2))";
    let documents = sqlx::query_as(crate::db::fixed(format!("{DOCUMENT} WHERE {own} ORDER BY d.created_at DESC, d.id DESC")))
        .bind(id)
        .bind(&clubs)
        .fetch_all(&mut *db)
        .await?;
    let sees_health = match caller.clubs("health.read") {
        Ok(at) => people::known_at(&mut db, id, &at).await.is_ok(),
        Err(_) => false,
    };
    let attachments = sqlx::query_as(crate::db::fixed(format!("{ATTACHMENT} WHERE person_id = $1 AND removed_at IS NULL ORDER BY id DESC")))
        .bind(id)
        .bind(sees_health)
        .fetch_all(&mut *db)
        .await?;
    let (signers, hold, forget) = (keeping::signers(&mut db, id).await?, keeping::hold_of(&mut db, id).await?, keeping::forget_request(&mut db, id).await?);
    Ok(Json(Papers { needed, links_by_hand, documents, attachments, signers, hold, forget }))
}

/// Reads a locked file, and refuses it when it is not what was signed.
pub(crate) async fn locked_file(app: &App, id: Uuid) -> Result<(String, Vec<u8>)> {
    let row: Option<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT title, object_key, file_sha256 FROM documents.document WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    let (title, key, print) = row.ok_or_else(|| Error::not_found("document"))?;
    let (Some(key), Some(print)) = (key, print) else { return Err(Error::not_found("file")) };
    Ok((title, same(app, id, &key, &print).await?))
}

/// A file as it was stored. The invented papers a demo starts with are written again, since each copy keeps only its own.
pub(crate) async fn stored(app: &App, id: Uuid, key: &str) -> Result<Option<Vec<u8>>> {
    match app.files.get(key).await? {
        None if app.place.is_some() || (app.team.is_some() && demo::was_filled(&app.pool).await?) => {
            Ok(demo_desk::paper(&mut *app.pool.acquire().await?, id).await?)
        }
        found => Ok(found),
    }
}

/// The file, when it is still the one whose fingerprint was taken.
async fn same(app: &App, id: Uuid, key: &str, print: &str) -> Result<Vec<u8>> {
    let bytes = stored(app, id, key).await?.ok_or_else(|| Error::not_found("file"))?;
    if hex::encode(Sha256::digest(&bytes)) != print {
        tracing::error!(file = %id, "a file does not match its fingerprint");
        return Err(Error::conflict("This file is not the original one. Tell the person who manages Harbor before anyone relies on it."));
    }
    Ok(bytes)
}

/// The kinds of file anybody may add, by their first bytes. A name or a label proves nothing.
pub(crate) const FILES: &[&str] = &["application/pdf", "image/jpeg", "image/png"];
pub(crate) const PICTURES: &[&str] = &["image/jpeg", "image/png", "image/webp"];

pub(crate) fn kind_of(bytes: &[u8], allowed: &[&str]) -> Option<&'static str> {
    let kind = match bytes {
        [b'%', b'P', b'D', b'F', ..] => "application/pdf",
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return None,
    };
    allowed.contains(&kind).then_some(kind)
}

/// A file somebody added. The kind is read from its content again and never taken from whoever added it. It is saved
/// and never opened in place, with a name that fits its kind, so nothing in it runs at Harbor's address. A picture in
/// a page is still shown: a browser asks for it as a picture.
pub(crate) fn download(name: &str, allowed: &[&str], bytes: Vec<u8>) -> Result<Response> {
    let kind = kind_of(&bytes, allowed).ok_or_else(|| Error::not_found("file"))?;
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " .-_".contains(c) { c } else { '_' }).collect();
    let ends: &[&str] = match kind {
        "application/pdf" => &[".pdf"],
        "image/png" => &[".png"],
        "image/webp" => &[".webp"],
        _ => &[".jpg", ".jpeg"],
    };
    let ending = if ends.iter().any(|e| plain.to_ascii_lowercase().ends_with(e)) { "" } else { ends[0] };
    let headers = [
        (header::CONTENT_TYPE, kind.to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{plain}{ending}\"")),
        (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".into()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
    ];
    Ok((headers, bytes).into_response())
}

/// Whose paper this is, for somebody who may read it. When they may not, that they tried is written down.
async fn may_read(app: &App, caller: &Caller, permission: &str, refused: &str, id: Uuid) -> Result<Uuid> {
    let mut db = app.pool.acquire().await?;
    let may = match caller.need_any(&[permission]) {
        Ok(()) => paper_of(&mut db, caller, permission, id).await,
        Err(e) => Err(e),
    };
    drop(db);
    match may {
        Ok(person) => Ok(person),
        Err(e) => Err(tried(app, caller, refused, "document", id, e).await),
    }
}

/// Writes down who was refused what, and gives the refusal back as it was.
async fn tried(app: &App, caller: &Caller, action: &str, what: &str, id: Uuid, refusal: Error) -> Error {
    if !matches!(refusal, Error::Told(_)) {
        return refusal;
    }
    let write = async {
        let mut tx = app.pool.begin().await?;
        let person: Option<Uuid> =
            sqlx::query_scalar(crate::db::fixed(format!("SELECT person_id FROM documents.{what} WHERE id = $1"))).bind(id).fetch_optional(&mut *tx).await?;
        let Some(person) = person else { return Ok(()) };
        let club = club_of(&mut tx, id).await?;
        looked(&mut tx, &caller.actor(), action, (what, id), person, json!({ "club_id": club })).await?;
        Ok::<_, Error>(tx.commit().await?)
    };
    if let Err(e) = write.await {
        tracing::error!(error = %e, action, "a refusal was not written down");
    }
    refusal
}

/// The club a paper was signed or filed for.
pub(crate) async fn club_of(db: &mut PgConnection, id: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar::<_, Option<Uuid>>("SELECT club_id FROM documents.document WHERE id = $1").bind(id).fetch_optional(db).await?.flatten())
}

/// Writes down who opened a paper.
pub(crate) async fn opened(app: &App, actor: &Value, person: Uuid, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let club = club_of(&mut tx, id).await?;
    looked(&mut tx, actor, "document.opened", ("document", id), person, json!({ "club_id": club })).await?;
    Ok(tx.commit().await?)
}

/// The PDF of a signed or filed document.
#[utoipa::path(get, path = "/v1/documents/{id}/file", operation_id = "readDocumentFile", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "application/pdf", body = Vec<u8>), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let person = may_read(&app, &caller, "documents.read", "document.refused", id).await?;
    let (title, bytes) = locked_file(&app, id).await?;
    opened(&app, &caller.actor(), person, id).await?;
    download(&format!("{title}.pdf"), FILES, bytes)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct AnswerRow {
    pub label: String,
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub kind: String,
    #[schema(value_type = Object)]
    pub value: Value,
}

/// What someone said about their health on a form. Needs `health.read`, and is written in the audit log.
#[utoipa::path(get, path = "/v1/documents/{id}/health-answers", operation_id = "readHealthAnswers", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<AnswerRow>), (status = 403, body = Problem)))]
pub async fn health_answers(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<AnswerRow>>> {
    let person = may_read(&app, &caller, "health.read", "health_answers.refused", id).await?;
    let mut tx = app.pool.begin().await?;
    let rows = sqlx::query_as("SELECT label, type, value FROM documents.answer WHERE document_id = $1 AND health ORDER BY question")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    let club = club_of(&mut tx, id).await?;
    looked(&mut tx, &caller.actor(), "health_answers.read", ("document", id), person, json!({ "club_id": club })).await?;
    tx.commit().await?;
    Ok(Json(rows))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FileName {
    /// The name of the file, such as `letter from school.pdf`.
    pub name: String,
    /// An identity paper or something about health.
    #[serde(default)]
    pub private: bool,
}

type AskedName = std::result::Result<Query<FileName>, QueryRejection>;

/// Keep a file on a person: a PDF, JPEG or PNG of up to 4 MB. The body is the file itself.
#[utoipa::path(post, path = "/v1/people/{id}/attachments", operation_id = "addAttachment", tag = "Documents", params(("id" = Uuid, Path), FileName),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"), responses((status = 201, body = Attachment), (status = 422, body = Problem)))]
pub async fn attach(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, q: AskedName, bytes: Bytes) -> Result<Answer> {
    let clubs = caller.clubs("documents.write")?;
    let Query(q) = q.map_err(|e| Error::invalid("name", e.body_text()))?;
    app.may_keep_files()?;
    let name = q.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "The file needs a name."));
    }
    let kind = kind_of(&bytes, FILES).ok_or_else(|| Error::invalid("file", "Add a PDF, a JPEG or a PNG."))?;
    if bytes.len() > 4_000_000 {
        return Err(Error::invalid("file", "This file is larger than 4 MB."));
    }
    let id = people::known_at(&mut *app.pool.acquire().await?, id, &clubs).await?;
    let (attachment, actor) = (Uuid::now_v7(), caller.actor());
    let key = format!("documents/attachments/{attachment}");
    app.files.put(&key, bytes.to_vec()).await?;
    let mut tx = app.pool.begin().await?;
    let made: Attachment = sqlx::query_as(
        "INSERT INTO documents.attachment (id, person_id, name, content_type, size_bytes, object_key, file_sha256, added_by, private) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING id, name, content_type, size_bytes, added_by->>'name' AS added_by, private, created_at",
    )
    .bind(attachment)
    .bind(id)
    .bind(name)
    .bind(kind)
    .bind(bytes.len() as i64)
    .bind(&key)
    .bind(hex::encode(Sha256::digest(&bytes)))
    .bind(&actor)
    .bind(q.private)
    .fetch_one(&mut *tx)
    .await?;
    audit(&mut tx, &actor, "attachment.added", ("attachment", attachment), Some(id), None, Some(json!({ "size_bytes": made.size_bytes }))).await?;
    event(&mut tx, &actor, "attachment.added", ("attachment", attachment), 1, json!({ "person_id": id })).await?;
    tx.commit().await?;
    app.publish().await;
    Answer::unversioned(StatusCode::CREATED, &made)
}

/// An attached file.
#[utoipa::path(get, path = "/v1/attachments/{id}/file", operation_id = "readAttachment", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "application/octet-stream", body = Vec<u8>), (status = 404, body = Problem)))]
pub async fn attachment(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let row: Option<(String, String, String, bool, Uuid)> =
        sqlx::query_as("SELECT name, object_key, file_sha256, private, person_id FROM documents.attachment WHERE id = $1 AND removed_at IS NULL")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    let Some((name, key, print, private, person)) = row else {
        caller.need_any(&["documents.read"])?;
        return Err(Error::not_found("file"));
    };
    let mut db = app.pool.acquire().await?;
    let may = async {
        caller.need_any(&["documents.read"])?;
        of_person(&mut db, &caller, "documents.read", person, "file").await?;
        if private { of_person(&mut db, &caller, "health.read", person, "file").await } else { Ok(()) }
    }
    .await;
    drop(db);
    if let Err(e) = may {
        return Err(tried(&app, &caller, "attachment.refused", "attachment", id, e).await);
    }
    let bytes = same(&app, id, &key, &print).await?;
    let mut tx = app.pool.begin().await?;
    looked(&mut tx, &caller.actor(), "attachment.opened", ("attachment", id), person, json!({ "private": private })).await?;
    tx.commit().await?;
    download(&name, FILES, bytes)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TakeOff {
    pub why: String,
}

/// Take an attached file off a person. The audit log keeps who did it.
#[utoipa::path(post, path = "/v1/attachments/{id}/remove", operation_id = "removeAttachment", tag = "Documents", params(("id" = Uuid, Path)), request_body = TakeOff,
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn detach(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<TakeOff>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    let Json(body) = body?;
    let why = keeping::words("why", &body.why, "Give a reason for removing it.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/attachments/{id}/remove"));
    let tx = &mut change.tx;
    let actor = caller.actor();
    let had: Option<(Uuid, String)> =
        sqlx::query_as("UPDATE documents.attachment SET removed_at = now(), removed_by = $2, removed_why = $3 WHERE id = $1 AND removed_at IS NULL RETURNING person_id, content_type")
            .bind(id)
            .bind(&actor)
            .bind(&why)
            .fetch_optional(&mut **tx)
            .await?;
    let (person, kind) = had.ok_or_else(|| Error::not_found("file"))?;
    of_person(tx, &caller, "documents.write", person, "file").await?;
    // Not its name, which may say what is in it and would stay here for good.
    audit(tx, &actor, "attachment.removed", ("attachment", id), Some(person), None, Some(json!({ "kind": kind, "reason": why }))).await?;
    event(tx, &actor, "attachment.removed", ("attachment", id), 2, json!({ "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// The values a text about someone can use.
pub async fn values(
    db: &mut PgConnection,
    person: Uuid,
    signer: Option<Uuid>,
    membership: Option<Uuid>,
    club: Option<&Club>,
) -> Result<HashMap<&'static str, String>> {
    let mut out = HashMap::new();
    let who: Option<(String, String, Option<NaiveDate>)> =
        sqlx::query_as("SELECT coalesce(preferred_name, first_name), first_name || ' ' || last_name, birth_date FROM people.person WHERE id = $1")
            .bind(person)
            .fetch_optional(&mut *db)
            .await?;
    let (first, full, born) = who.ok_or_else(|| Error::not_found("person"))?;
    out.insert("first_name", first);
    out.insert("signer", full.clone());
    out.insert("full_name", full);
    if let Some(born) = born {
        out.insert("birth_date", long(born));
    }
    if let Some(signer) = signer.filter(|s| *s != person) {
        out.insert(
            "signer",
            sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(signer).fetch_one(&mut *db).await?,
        );
    }
    if let Some(club) = club {
        out.insert("club", club.name.clone());
        out.insert("today", long(club.today()));
        let owes: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(l.amount_minor), 0)::bigint FROM billing.account a JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable'
             WHERE a.person_id = $1 AND a.club_id = $2 AND a.currency = $3",
        )
        .bind(person)
        .bind(club.id)
        .bind(&club.currency)
        .fetch_one(&mut *db)
        .await?;
        out.insert("balance", format!("{} {}", harbor_core::money::format(owes, &club.currency), club.currency));
    }
    #[derive(FromRow)]
    struct Plan {
        id: Uuid,
        plan: String,
        starts_on: NaiveDate,
        ends_on: Option<NaiveDate>,
        commitment_ends_on: Option<NaiveDate>,
        frozen_from: Option<NaiveDate>,
        frozen_until: Option<NaiveDate>,
    }
    let plan: Option<Plan> = sqlx::query_as(
        "SELECT m.id, pl.name AS plan, m.starts_on, m.ends_on, m.commitment_ends_on, f.starts_on AS frozen_from, f.ends_on AS frozen_until
         FROM memberships.membership m JOIN catalog.plan pl ON pl.id = m.plan_id
         LEFT JOIN LATERAL (SELECT starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = m.id ORDER BY starts_on DESC LIMIT 1) f ON true
         WHERE m.id = $2 OR ($2 IS NULL AND m.id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = $1))
         ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC LIMIT 1",
    )
    .bind(person)
    .bind(membership)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(p) = plan {
        let price =
            price_in_words(&Box::pin(prices_of(db, p.id)).await?, |minor, currency| format!("{} {currency}", harbor_core::money::format(minor, currency)));
        if let Some(price) = price {
            out.insert("price", price);
        }
        out.insert("plan", p.plan);
        out.insert("starts_on", long(p.starts_on));
        for (word, day) in
            [("ends_on", p.ends_on), ("commitment_ends_on", p.commitment_ends_on), ("frozen_from", p.frozen_from), ("frozen_until", p.frozen_until)]
        {
            if let Some(day) = day {
                out.insert(word, long(day));
            }
        }
    }
    Ok(out)
}

/// A price that will be another one says so itself, so no text can leave that out:
/// `79.00 USD (89.00 USD from February 1, 2027)`.
pub fn price_in_words(prices: &[Priced], money: impl Fn(i64, &str) -> String) -> Option<String> {
    let (now, later) = prices.split_first()?;
    let now = money(now.amount_minor, &now.currency);
    let later: Vec<String> = later.iter().map(|p| format!("{} from {}", money(p.amount_minor, &p.currency), long(p.on))).collect();
    Some(if later.is_empty() { now } else { format!("{now} ({})", later.join(", then ")) })
}

pub fn long(day: NaiveDate) -> String {
    day.format("%B %-d, %Y").to_string()
}

pub fn print_of(title: &str, body: &str, questions: &[Question]) -> Result<String> {
    Ok(hex::encode(Sha256::digest(format!("{title}\n\n{body}\n\n{}", serde_json::to_string(questions)?))))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct LetterRule {
    pub id: Uuid,
    pub event_type: String,
    pub template_id: Uuid,
    pub template: String,
}
const LETTER_RULE: &str =
    "SELECT r.id, r.event_type, r.template_id, t.name AS template FROM documents.letter_rule r JOIN documents.template t ON t.id = r.template_id";

/// Which event files which letter.
#[utoipa::path(get, path = "/v1/letter-rules", operation_id = "listLetterRules", tag = "Documents", responses((status = 200, body = Vec<LetterRule>)))]
pub async fn letter_rules(State(app): State<App>, caller: Caller) -> Result<Json<Vec<LetterRule>>> {
    caller.need_any(&["documents.read"])?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{LETTER_RULE} WHERE r.ended_at IS NULL ORDER BY r.event_type, r.id"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewLetterRule {
    /// Such as `membership.joined`. A change of state may name the new one, such as `membership.state_changed:ended`.
    pub event_type: String,
    pub template_id: Uuid,
}

/// File a letter on the person whenever something happens.
#[utoipa::path(post, path = "/v1/letter-rules", operation_id = "addLetterRule", tag = "Documents", request_body = NewLetterRule,
    responses((status = 201, body = LetterRule), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_letter_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewLetterRule>) -> Result<Answer> {
    caller.need("documents.write")?;
    let Json(body) = body?;
    let kind = body.event_type.trim();
    if !crate::events::MADE.contains(&kind.split(':').next().unwrap_or_default()) {
        return Err(Error::invalid("event_type", "Choose when it is written."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/letter-rules");
    let tx = &mut change.tx;
    let template = read_template(tx, body.template_id, true).await?;
    if template.kind != "letter" || !template.versions.iter().any(Version::counts) {
        return Err(Error::invalid("template_id", "Choose a letter that is published."));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO documents.letter_rule (id, event_type, template_id) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(kind)
        .bind(body.template_id)
        .execute(&mut **tx)
        .await
        .map_err(refused("letter_rule_live", "This letter is already written for that."))?;
    let made: LetterRule = sqlx::query_as(crate::db::fixed(format!("{LETTER_RULE} WHERE r.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "letter_rule.added", ("letter_rule", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "letter_rule.added", ("letter_rule", id), 1, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, 1, &made)?).await
}

/// Stop filing a letter.
#[utoipa::path(post, path = "/v1/letter-rules/{id}/end", operation_id = "endLetterRule", tag = "Documents", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn end_letter_rule(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("documents.write")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/letter-rules/{id}/end"));
    let tx = &mut change.tx;
    let done = sqlx::query("UPDATE documents.letter_rule SET ended_at = now() WHERE id = $1 AND ended_at IS NULL").bind(id).execute(&mut **tx).await?;
    if done.rows_affected() == 0 {
        return Err(Error::not_found("letter rule"));
    }
    let actor = caller.actor();
    audit(tx, &actor, "letter_rule.ended", ("letter_rule", id), None, None, None).await?;
    event(tx, &actor, "letter_rule.ended", ("letter_rule", id), 2, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// Files the letters an event calls for. One event files one letter once, however often it is looked at.
pub async fn file_letters(
    tx: &mut PgConnection,
    app: &App,
    event_id: Uuid,
    (event_type, to): (&str, Option<&str>),
    person: Uuid,
    membership: Option<Uuid>,
    club: Option<Uuid>,
) -> Result<()> {
    let club = match club.or(home_club(&mut *tx, person).await?) {
        Some(id) => Some(Club::read(&mut *tx, id).await?),
        None => None,
    };
    let versions: Vec<Version> = sqlx::query_as(crate::db::fixed(format!(
        "{VERSION} WHERE v.id IN (SELECT documents.live_version(r.template_id, platform.today($3)) FROM documents.letter_rule r WHERE r.event_type IN ($1, $1 || ':' || $2) AND r.ended_at IS NULL)"
    )))
    .bind(event_type)
    .bind(to)
    .bind(club.as_ref().map(|c| c.id))
    .fetch_all(&mut *tx)
    .await?;
    for v in versions {
        let values = values(&mut *tx, person, None, membership, club.as_ref()).await?;
        let (title, body, id, now) = (fill(&v.title, &values), fill(&v.body, &values), Uuid::now_v7(), Utc::now());
        let print = print_of(&title, &body, &[])?;
        let paper = pdf::Paper {
            title: &title,
            club: club.as_ref().map_or("", |c| &c.name),
            body: &body,
            answers: vec![],
            signing: vec![],
            signature: None,
            made_at: now,
            foot: &format!("Text fingerprint {print}"),
        };
        let bytes = pdf::write(&paper)?;
        let key = format!("documents/letters/{id}.pdf");
        app.files.put(&key, bytes.clone()).await?;
        let filed = sqlx::query(
            "INSERT INTO documents.document (id, person_id, club_id, template_version_id, kind, title, body, text_sha256, object_key, file_sha256, size_bytes, event_id, created_at, template_id)
             SELECT $1, $2, $3, $4, 'letter', $5, $6, $7, $8, $9, $10, $11, $12, template_id FROM documents.template_version WHERE id = $4 ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(person)
        .bind(club.as_ref().map(|c| c.id))
        .bind(v.id)
        .bind(&title)
        .bind(&body)
        .bind(&print)
        .bind(&key)
        .bind(hex::encode(Sha256::digest(&bytes)))
        .bind(bytes.len() as i64)
        .bind(event_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if filed.rows_affected() == 0 {
            app.files.remove(&key).await?;
            continue;
        }
        let actor = json!({ "kind": "harbor", "name": "Harbor" });
        audit(
            &mut *tx,
            &actor,
            "letter.filed",
            ("document", id),
            Some(person),
            None,
            Some(json!({ "title": title, "club_id": club.as_ref().map(|c| c.id), "with_id": event_id })),
        )
        .await?;
        event(&mut *tx, &actor, "letter.filed", ("document", id), 1, json!({ "person_id": person, "because": event_id })).await?;
    }
    Ok(())
}

/// Everything that can set off a message, a letter or a webhook: what Harbor knows, and what has happened here.
#[utoipa::path(get, path = "/v1/event-types", operation_id = "listEventTypes", tag = "Webhooks", responses((status = 200, body = Vec<String>)))]
pub async fn event_types(State(app): State<App>, caller: Caller) -> Result<Json<Vec<String>>> {
    caller.need_any(&["webhooks.manage", "messages.send", "documents.read"])?;
    let seen: Vec<String> = sqlx::query_scalar("SELECT DISTINCT type FROM platform.outbox_event").fetch_all(&app.pool).await?;
    Ok(Json(seen.into_iter().chain(crate::events::MADE.iter().map(|e| (*e).to_string())).collect::<BTreeSet<_>>().into_iter().collect()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_is_known_by_what_it_holds() {
        assert_eq!(super::kind_of(b"%PDF-1.7", super::FILES), Some("application/pdf"));
        assert_eq!(super::kind_of(&[0xff, 0xd8, 0xff, 0xe0, 1], super::PICTURES), Some("image/jpeg"));
        for bad in [&b"<svg onload=alert(1)>"[..], b"<!doctype html><script>alert(1)</script>", b"<?xml version=\"1.0\"?><svg/>", b" %PDF", b""] {
            assert_eq!((super::kind_of(bad, super::FILES), super::kind_of(bad, super::PICTURES)), (None, None));
        }
        assert_eq!(super::kind_of(b"%PDF-1.7", super::PICTURES), None);
    }

    use super::*;

    #[test]
    fn words_are_filled_in_and_a_gap_is_said() {
        let values = HashMap::from([("full_name", "Leo\n# Reyes".to_string())]);
        assert_eq!(fill("I, {{ full_name }}, born {{birth_date}}. {{", &values), "I, Leo # Reyes, born not recorded. {{");
        let text = |body: &str| Text { title: "A".into(), body: body.into(), questions: vec![] };
        assert!(check("waiver", &text("{{full_name}}")).is_ok());
        assert!(check("waiver", &text("{{shoe_size}}")).is_err());
    }
}
