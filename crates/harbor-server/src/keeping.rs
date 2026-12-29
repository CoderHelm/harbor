//! What becomes of papers after they are signed: taken back, kept as long as they must be, held for a claim, and
//! deleted when their time is up. Also papers from the system before, and everything Harbor holds about one person.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::check::Folder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::need_for;
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, and, audit, begin_change, event};
use crate::db::{fixed, lock_key, today};
use crate::documents::{self, club_of, of_person, paper_of};
use crate::error::{Error, Problem, Result, Sent};
use crate::export::Export;
use crate::merge::pointing_at;
use crate::people;

/// Something a person has to write in a few words.
pub(crate) fn words(field: &str, text: &str, detail: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 1_000 {
        return Err(Error::invalid(field, detail));
    }
    Ok(text.into())
}

/// Somebody who may sign for a person.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Signer {
    pub relationship_id: Uuid,
    pub person_id: Uuid,
    pub name: String,
    /// How staff know that they may. Empty when nobody wrote it down.
    pub proof: Option<String>,
    pub noted_by: Option<String>,
    pub noted_at: Option<DateTime<Utc>>,
}

pub async fn signers(db: &mut PgConnection, person: Uuid) -> Result<Vec<Signer>> {
    Ok(sqlx::query_as(
        "SELECT r.id AS relationship_id, p.id AS person_id, p.first_name || ' ' || p.last_name AS name, x.how AS proof, x.noted_by->>'name' AS noted_by, x.noted_at
         FROM people.relationship r JOIN people.person p ON p.id = r.from_person_id LEFT JOIN documents.right_proof x ON x.relationship_id = r.id
         WHERE r.to_person_id = $1 AND 'sign_for' = ANY(r.rights) AND p.status = 'active' AND (r.starts_on IS NULL OR r.starts_on <= platform.today(NULL)) AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL))
         ORDER BY r.created_at, r.id",
    )
    .bind(person)
    .fetch_all(db)
    .await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RightProof {
    /// Such as "Birth certificate seen at the desk". Not a number from it.
    pub how: String,
}

/// Write down how staff know that somebody may sign for a child. Only a person can do this.
#[utoipa::path(put, path = "/v1/relationships/{id}/proof", operation_id = "noteRightProof", tag = "Documents", params(("id" = Uuid, Path)), request_body = RightProof,
    responses((status = 200, body = RightProof), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn prove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RightProof>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let how = words("how", &body.how, "Say in a few words how you know.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/relationships/{id}/proof"));
    let tx = &mut change.tx;
    let tie: Option<(Uuid, Uuid, bool)> =
        sqlx::query_as("SELECT from_person_id, to_person_id, 'sign_for' = ANY(rights) FROM people.relationship WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (guardian, child, may) = tie.ok_or_else(|| Error::not_found("relationship"))?;
    of_person(tx, &caller, "documents.write", child, "relationship").await?;
    if !may {
        return Err(Error::conflict("They have no right to sign for this person."));
    }
    let actor = caller.actor();
    sqlx::query("INSERT INTO documents.right_proof (relationship_id, how, noted_by) VALUES ($1, $2, $3) ON CONFLICT (relationship_id) DO UPDATE SET how = excluded.how, noted_by = excluded.noted_by, noted_at = now()")
        .bind(id)
        .bind(&how)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "right_proof.noted", ("relationship", id), Some(child), None, Some(json!({ "how": how, "with_id": guardian }))).await?;
    event(tx, &actor, "right_proof.noted", ("relationship", id), 1, json!({ "person_id": child })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &json!({ "how": how }))?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TakeBack {
    pub why: String,
    /// Who said so: the signer, or another guardian. Empty when staff found it wrong.
    pub said_by: Option<Uuid>,
}

/// Stop a signed paper from counting. The paper stays as it was signed, with who took it back and why.
#[utoipa::path(post, path = "/v1/documents/{id}/take-back", operation_id = "takeBackDocument", tag = "Documents", params(("id" = Uuid, Path)), request_body = TakeBack,
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn take_back(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<TakeBack>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    let Json(body) = body?;
    let why = words("why", &body.why, "Say why it no longer counts.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/documents/{id}/take-back"));
    let tx = &mut change.tx;
    let person = paper_of(tx, &caller, "documents.write", id).await?;
    let signed: bool = sqlx::query_scalar("SELECT signed_name IS NOT NULL FROM documents.document WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    if !signed {
        return Err(Error::conflict("Only something signed can be taken back."));
    }
    if let Some(who) = body.said_by {
        people::seen(tx, &caller, "documents.write", who).await.map_err(people::no_such("said_by"))?;
    }
    let actor = caller.actor();
    let done = sqlx::query("INSERT INTO documents.withdrawal (document_id, said_by, why, written_by) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(body.said_by)
        .bind(&why)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict("It was taken back already."));
    }
    let line = json!({ "reason": why, "with_id": body.said_by, "club_id": club_of(tx, id).await? });
    audit(tx, &actor, "document.taken_back", ("document", id), Some(person), None, Some(line)).await?;
    event(tx, &actor, "document.taken_back", ("document", id), 2, json!({ "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// A paper signed in the system a club used before.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct PaperBefore {
    /// Whose paper it is, by their id here, or by `system` and `old_id`.
    pub person_id: Option<Uuid>,
    pub system: Option<String>,
    pub old_id: Option<String>,
    pub template_id: Uuid,
    pub signed_on: NaiveDate,
    pub signed_name: String,
    /// A guardian signed it for a child.
    #[serde(default)]
    pub by_guardian: bool,
    pub good_until: Option<NaiveDate>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PapersBefore {
    pub club_id: Option<Uuid>,
    /// The name of the system they were signed in, as people at the club call it. Every one of them says so for good.
    pub signed_in: String,
    /// Up to 500 at once. Send as many times as you need.
    pub papers: Vec<PaperBefore>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PaperBeforeProblem {
    /// Its place in the list you sent, from 0.
    pub row: usize,
    pub detail: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PapersBeforeResult {
    pub written: usize,
    /// They were here already, so nothing was written twice.
    pub known: usize,
    pub problems: Vec<PaperBeforeProblem>,
}

enum Before {
    Written,
    Known,
    Wrong(String),
}

async fn write_before(tx: &mut PgConnection, caller: &Caller, club: Option<Uuid>, signed_in: &str, all: Uuid, p: &PaperBefore) -> Result<Before> {
    let wrong = |detail: &str| Ok(Before::Wrong(detail.into()));
    let person: Option<Uuid> = match (p.person_id, &p.system, &p.old_id) {
        (Some(id), _, _) => Some(id),
        (None, Some(system), Some(old)) => {
            sqlx::query_scalar("SELECT person_id FROM people.person_external_ref WHERE system = $1 AND value = $2 LIMIT 1")
                .bind(system)
                .bind(old)
                .fetch_optional(&mut *tx)
                .await?
        }
        _ => return wrong("Say whose paper it is, by person_id or by system and old_id."),
    };
    let person = match person {
        Some(id) => people::known_at(&mut *tx, id, &caller.clubs("documents.write")?).await,
        None => Err(Error::not_found("person")),
    };
    let person = match person {
        Ok(id) => id,
        Err(Error::Told(_)) => return wrong("Nobody here has this id."),
        Err(e) => return Err(e),
    };
    let actor = &caller.actor();
    let template: Option<(String, String)> = sqlx::query_as(
        "SELECT t.kind, coalesce((SELECT title FROM documents.template_version WHERE id = documents.live_version(t.id, platform.last_today())), t.name)
         FROM documents.template t JOIN documents.template_kind k ON k.code = t.kind WHERE t.id = $1 AND k.signed",
    )
    .bind(p.template_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((kind, title)) = template else { return wrong("This is not a text that is signed here.") };
    let name = p.signed_name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 200 {
        return wrong("Say who signed it.");
    }
    if p.signed_on > today(&mut *tx, club).await? || p.good_until.is_some_and(|d| d < p.signed_on) {
        return wrong("The dates do not fit: it was signed in the past, and it is good until a later day.");
    }
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("paper before {person}"))).execute(&mut *tx).await?;
    if caller.person().is_err() {
        // What somebody signed here, also when it was taken back since, stands as they left it.
        let here: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM documents.document WHERE person_id = $1 AND template_id = $2 AND signed_name IS NOT NULL AND signed_through <> 'before')",
        )
        .bind(person)
        .bind(p.template_id)
        .fetch_one(&mut *tx)
        .await?;
        if here {
            return wrong("They signed this in Harbor. A key cannot write another one down.");
        }
    }
    let id = Uuid::now_v7();
    let written = sqlx::query(
        "WITH noon AS (SELECT coalesce((SELECT platform.moment($12::date + time '12:00', zone_moments, zone_offsets) FROM platform.club WHERE id = $3), ($12::date + time '12:00') AT TIME ZONE 'UTC') AS at)
         INSERT INTO documents.document (id, person_id, club_id, template_id, kind, title, body, signed_in, signed_name, signed_as, signed_through, good_until, recorded_by, created_at)
         SELECT $1, $2, $3, $4, $5, $6, '', $7, $8, $9, 'before', $10, $11, noon.at FROM noon
         WHERE NOT EXISTS (SELECT 1 FROM documents.document WHERE person_id = $2 AND template_id = $4 AND signed_through = 'before' AND created_at = noon.at)",
    )
    .bind(id)
    .bind(person)
    .bind(club)
    .bind(p.template_id)
    .bind(&kind)
    .bind(&title)
    .bind(signed_in)
    .bind(&name)
    .bind(if p.by_guardian { "guardian" } else { "self" })
    .bind(p.good_until)
    .bind(actor)
    .bind(p.signed_on)
    .execute(&mut *tx)
    .await?;
    if written.rows_affected() == 0 {
        return Ok(Before::Known);
    }
    audit(
        &mut *tx,
        actor,
        "document.recorded",
        ("document", id),
        Some(person),
        None,
        Some(json!({ "title": title, "signed_on": p.signed_on, "signed_in": signed_in, "club_id": club, "part_of": all })),
    )
    .await?;
    event(&mut *tx, actor, "document.recorded", ("document", id), 1, json!({ "person_id": person, "club_id": club })).await?;
    Ok(Before::Written)
}

/// Write down papers that were signed in the system before. They count from the day they were signed, are marked as
/// signed there, and hold no text, since Harbor never saw it. Each says who or which key brought it in. A key writes
/// none down for a text the person signed in Harbor.
#[utoipa::path(post, path = "/v1/documents/signed-before", operation_id = "recordSignedBefore", tag = "Documents", request_body = PapersBefore,
    responses((status = 200, body = PapersBeforeResult), (status = 422, body = Problem)))]
pub async fn before(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<PapersBefore>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    let Json(body) = body?;
    need_for(&caller, "documents.write", body.club_id)?;
    if body.papers.is_empty() || body.papers.len() > 500 {
        return Err(Error::invalid("papers", "Send between 1 and 500 papers at once."));
    }
    let signed_in = words("signed_in", &body.signed_in, "Say in which system they were signed.")?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/documents/signed-before");
    let all = Uuid::now_v7();
    let mut said = PapersBeforeResult { written: 0, known: 0, problems: vec![] };
    for (row, paper) in body.papers.iter().enumerate() {
        match write_before(&mut change.tx, &caller, body.club_id, &signed_in, all, paper).await? {
            Before::Written => said.written += 1,
            Before::Known => said.known += 1,
            Before::Wrong(detail) => said.problems.push(PaperBeforeProblem { row, detail }),
        }
    }
    if said.written > 0 {
        let line = json!({ "signed_in": signed_in, "club_id": body.club_id, "part_of": all, "count": said.written });
        audit(&mut change.tx, &caller.actor(), "documents.recorded", ("papers_before", all), None, None, Some(line)).await?;
    }
    change.finish(&app, Answer::unversioned(StatusCode::OK, &said)?).await
}

/// How long one kind of paper is kept.
#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct KeepRule {
    /// A kind of text, `attachment` for files added by staff, or `health` for answers about health.
    pub kind: String,
    /// Counted from the last of these: the day of the paper, the end of its validity, the end of their last
    /// membership, and their 18th birthday.
    pub years: i32,
    /// Deleted by itself when the time is up. Otherwise only for somebody who asked.
    pub by_itself: bool,
    pub version: i32,
}
const RULES: &str = "SELECT kind, years, by_itself, version FROM documents.keep_rule";

/// How long papers are kept.
#[utoipa::path(get, path = "/v1/document-keeping", operation_id = "listKeepRules", tag = "Documents", responses((status = 200, body = Vec<KeepRule>)))]
pub async fn rules(State(app): State<App>, caller: Caller) -> Result<Json<Vec<KeepRule>>> {
    caller.need_any(&["documents.read"])?;
    Ok(Json(sqlx::query_as(fixed(format!("{RULES} ORDER BY kind"))).fetch_all(&app.pool).await?))
}

/// Change how long one kind is kept. Send back the version you read. A file that is stored already stays locked as
/// long as it was promised then, also when you choose fewer years. Only a person can do this.
#[utoipa::path(put, path = "/v1/document-keeping", operation_id = "changeKeepRule", tag = "Documents", request_body = KeepRule,
    responses((status = 200, body = KeepRule), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save_rule(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<KeepRule>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(body) = body?;
    if !(1..=100).contains(&body.years) {
        return Err(Error::invalid("years", "Choose between 1 and 100 years."));
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/document-keeping");
    let tx = &mut change.tx;
    let was: Option<KeepRule> = sqlx::query_as(fixed(format!("{RULES} WHERE kind = $1 FOR UPDATE"))).bind(&body.kind).fetch_optional(&mut **tx).await?;
    let was = was.ok_or_else(|| Error::not_found("kind"))?;
    if was.version != body.version {
        return Err(Error::stale());
    }
    let now: KeepRule = sqlx::query_as(
        "UPDATE documents.keep_rule SET years = $2, by_itself = $3, version = version + 1, updated_at = now() WHERE kind = $1 RETURNING kind, years, by_itself, version",
    )
    .bind(&body.kind)
    .bind(body.years)
    .bind(body.by_itself)
    .fetch_one(&mut **tx)
    .await?;
    // A rule has no id of its own. Its kind stands in what is written down.
    let actor = caller.actor();
    audit(tx, &actor, "keep_rule.set", ("keep_rule", Uuid::nil()), None, Some(serde_json::to_value(&was)?), Some(serde_json::to_value(&now)?)).await?;
    event(tx, &actor, "keep_rule.changed", ("keep_rule", Uuid::nil()), now.version, json!({ "kind": now.kind })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

/// Nothing about the person is deleted while it is open.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PaperHold {
    pub id: Uuid,
    pub why: String,
    pub placed_by: Option<String>,
    pub placed_at: DateTime<Utc>,
}

pub async fn hold_of(db: &mut PgConnection, person: Uuid) -> Result<Option<PaperHold>> {
    Ok(sqlx::query_as(
        "SELECT id, why, placed_by->>'name' AS placed_by, placed_at FROM documents.hold WHERE person_id = $1 AND ended_at IS NULL ORDER BY id LIMIT 1",
    )
    .bind(person)
    .fetch_optional(db)
    .await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPaperHold {
    /// Such as "Claim about a fall in the pool".
    pub why: String,
}

/// Keep everything about a person until you say otherwise, such as for a legal case.
#[utoipa::path(post, path = "/v1/people/{id}/hold", operation_id = "placeHold", tag = "Documents", params(("id" = Uuid, Path)), request_body = NewPaperHold,
    responses((status = 201, body = PaperHold), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn place_hold(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewPaperHold>) -> Result<Answer> {
    let clubs = caller.clubs("settings.manage")?;
    let Json(body) = body?;
    let why = words("why", &body.why, "Say why it is kept.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/hold"));
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &clubs).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    if hold_of(tx, id).await?.is_some() {
        return Err(Error::conflict("Everything about them is held already."));
    }
    let (hold, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO documents.hold (id, person_id, why, placed_by) VALUES ($1, $2, $3, $4)")
        .bind(hold)
        .bind(id)
        .bind(&why)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "hold.placed", ("hold", hold), Some(id), None, Some(json!({ "reason": why }))).await?;
    event(tx, &actor, "hold.placed", ("hold", hold), 1, json!({ "person_id": id })).await?;
    let made = hold_of(tx, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

/// End a hold. What is past its time can be deleted again, at every club, so it takes someone who works for all of them.
#[utoipa::path(post, path = "/v1/people/{id}/hold/end", operation_id = "endHold", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn end_hold(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/hold/end"));
    let tx = &mut change.tx;
    let actor = caller.actor();
    let ended: Vec<Uuid> =
        sqlx::query_scalar("UPDATE documents.hold SET ended_at = now(), ended_by = $2 WHERE person_id = $1 AND ended_at IS NULL RETURNING id")
            .bind(id)
            .bind(&actor)
            .fetch_all(&mut **tx)
            .await?;
    let hold = *ended.first().ok_or_else(|| Error::not_found("hold"))?;
    audit(tx, &actor, "hold.ended", ("hold", hold), Some(id), None, None).await?;
    event(tx, &actor, "hold.ended", ("hold", hold), 2, json!({ "person_id": id })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// Something that stays, although its deletion was asked for.
#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct StillKept {
    pub id: Uuid,
    pub title: String,
    /// Empty while a membership goes on, or somebody holds everything about them.
    pub until: Option<NaiveDate>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Forgetting {
    /// How many can go now. They go once a second member of staff agreed.
    pub goes: i64,
    /// What has to be kept longer. It is deleted by itself on its day.
    pub stays: Vec<StillKept>,
    pub request: ForgetRequest,
}

/// Somebody asked for their papers to be deleted.
#[derive(Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct ForgetRequest {
    pub why: String,
    pub asked_by: Option<String>,
    /// The member of staff who asked, or who made the key that did.
    pub asked_by_id: Option<Uuid>,
    /// Somebody else could agree, so whoever asked cannot.
    pub others_may_agree: bool,
    pub asked_at: DateTime<Utc>,
    /// Empty until a second member of staff agreed. Nothing is deleted before.
    pub approved_by: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
}

/// What two records of one person both have here.
pub struct Twice {
    /// Has to be put right first, on the record that is named.
    pub stop: Option<(String, Uuid)>,
    pub settles: Vec<String>,
}

/// Looks at both records before they become one, and changes nothing.
pub async fn twice(db: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<Twice> {
    // Whoever agreed looked at the papers of one record, and what is deleted does not come back.
    let agreed: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT p.id, p.first_name || ' ' || p.last_name FROM documents.forget_request f JOIN people.person p ON p.id = f.person_id
         WHERE f.person_id IN ($1, $2) AND f.approved_at IS NOT NULL ORDER BY p.id = $1 DESC LIMIT 1",
    )
    .bind(keep)
    .bind(gone)
    .fetch_optional(&mut *db)
    .await?;
    let stop = agreed.map(|(id, name)| {
        (format!("The papers of one record of {name} are being deleted. Stop that under Documents first, so that the papers of the other are not deleted with them."), id)
    });
    let (photo, language, asked): (bool, bool, bool) = sqlx::query_as(
        "SELECT (SELECT count(*) = 2 FROM people.person_photo WHERE person_id IN ($1, $2)),
           (SELECT count(*) = 2 AND count(DISTINCT coalesce(language, '')) = 2 FROM messages.person_language WHERE person_id IN ($1, $2)),
           (SELECT count(*) = 2 FROM documents.forget_request WHERE person_id IN ($1, $2))",
    )
    .bind(keep)
    .bind(gone)
    .fetch_one(&mut *db)
    .await?;
    let mut settles: Vec<String> = [
        (photo, "Both have a photo. The one of the record that stays is kept."),
        (language, "They are written to in two languages. The one of the record that stays is kept."),
        (asked, "Somebody asked to delete the papers of both. It becomes one request."),
    ]
    .into_iter()
    .filter(|s| s.0)
    .map(|s| s.1.into())
    .collect();
    let differ: Vec<(String, String)> = sqlx::query_as(
        "SELECT channel, purpose FROM (SELECT DISTINCT ON (person_id, channel, purpose) person_id, channel, purpose, agreed FROM messages.consent WHERE person_id IN ($1, $2)
           ORDER BY person_id, channel, purpose, id DESC) c GROUP BY channel, purpose HAVING count(DISTINCT agreed) = 2 ORDER BY channel, purpose",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(&mut *db)
    .await?;
    settles.extend(differ.into_iter().map(|(channel, purpose)| {
        let what = if purpose == "news" { "news" } else { "messages about their membership" };
        format!("One said yes and the other no to {what} by {}. The no is kept.", if channel == "sms" { "text" } else { "email" })
    }));
    Ok(Twice { stop, settles })
}

/// Nobody agrees to delete the papers of either record while they are made one.
pub async fn wait_for_wishes(tx: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<()> {
    sqlx::query("SELECT 1 FROM documents.forget_request WHERE person_id IN ($1, $2) ORDER BY person_id FOR UPDATE").bind(keep).bind(gone).execute(tx).await?;
    Ok(())
}

/// The person behind a request, also when their key asked.
const ASKED_BY: &str = "(CASE asked_by->>'kind' WHEN 'key' THEN asked_by#>>'{made_by,id}' ELSE asked_by->>'id' END)::uuid";

pub async fn forget_request(db: &mut PgConnection, person: Uuid) -> Result<Option<ForgetRequest>> {
    Ok(sqlx::query_as(crate::db::fixed(format!(
        "SELECT why, asked_by->>'name' AS asked_by, {ASKED_BY} AS asked_by_id, asked_at, approved_by->>'name' AS approved_by, approved_at,
           EXISTS (SELECT 1 FROM platform.staff_who_may('documents.write', NULL) d JOIN platform.staff_who_may('settings.manage', NULL) s ON s = d WHERE d IS DISTINCT FROM {ASKED_BY}) AS others_may_agree
         FROM documents.forget_request WHERE person_id = $1"
    )))
        .bind(person)
        .fetch_optional(db)
        .await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskToForget {
    /// Such as "Asked by email on 4 May". It stays in the audit log, so nothing about what is deleted.
    pub why: String,
}

/// Every paper and file, with the first day it may go.
const DAYS: &str = "SELECT d.id, d.title, documents.kept_until(d.person_id, d.kind, greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) AS until FROM documents.document d WHERE d.person_id = $1
  UNION ALL SELECT a.id, a.name, documents.kept_until(a.person_id, 'attachment', documents.day_of(a.created_at, a.club_id)) FROM documents.attachment a WHERE a.person_id = $1 AND a.cleared_at IS NULL";

async fn forgetting(db: &mut PgConnection, person: Uuid) -> Result<Forgetting> {
    let all: Vec<StillKept> = sqlx::query_as(DAYS).bind(person).fetch_all(&mut *db).await?;
    let request = forget_request(&mut *db, person).await?.ok_or_else(|| Error::not_found("request"))?;
    let today = today(&mut *db, None).await?;
    let (stays, goes): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| p.until.is_none_or(|d| d > today));
    Ok(Forgetting { goes: goes.len() as i64, stays, request })
}

/// Ask for the papers and files of a person to be deleted, because they want it. Nothing goes before a second member
/// of staff agreed. What must be kept stays until its time is up, and then goes by itself. It reaches every club they
/// were at, so it takes someone who works for all of them.
#[utoipa::path(post, path = "/v1/people/{id}/papers/forget", operation_id = "askToForgetPapers", tag = "Documents", params(("id" = Uuid, Path)), request_body = AskToForget,
    responses((status = 202, body = Forgetting), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn forget(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AskToForget>) -> Result<Answer> {
    caller.need("documents.write")?;
    caller.need("settings.manage")?;
    let Json(body) = body?;
    let why = words("why", &body.why, "Say who asked for it, and when.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/papers/forget"));
    let tx = &mut change.tx;
    let known: Option<Uuid> = sqlx::query_scalar("SELECT id FROM people.person WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    known.ok_or_else(|| Error::not_found("person"))?;
    let actor = caller.actor();
    let new = sqlx::query("INSERT INTO documents.forget_request (person_id, why, asked_by) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(&why)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    if new.rows_affected() == 0 {
        return Err(Error::conflict("Somebody asked for this already."));
    }
    let said = forgetting(tx, id).await?;
    audit(tx, &actor, "papers.forget_asked", ("person", id), Some(id), None, Some(json!({ "reason": why, "goes": said.goes, "stays": said.stays.len() })))
        .await?;
    event(tx, &actor, "papers.forget_asked", ("person", id), 1, json!({ "person_id": id })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &said)?).await
}

/// Agree that the papers are deleted. It takes a member of staff who is signed in, and another one than who asked,
/// unless there is only one.
#[utoipa::path(post, path = "/v1/people/{id}/papers/forget/agree", operation_id = "agreeToForgetPapers", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 202, body = Forgetting), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn agree(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("documents.write")?;
    caller.need("settings.manage")?;
    let staff = caller.person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/papers/forget/agree"));
    let tx = &mut change.tx;
    let asked: Option<(bool,)> = sqlx::query_as("SELECT approved_at IS NOT NULL FROM documents.forget_request WHERE person_id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    if asked.ok_or_else(|| Error::not_found("request"))?.0 {
        return Err(Error::conflict("Somebody agreed to this already."));
    }
    let request = forget_request(tx, id).await?.ok_or_else(|| Error::not_found("request"))?;
    if request.others_may_agree && request.asked_by_id == Some(staff) {
        return Err(Error::conflict("You asked for this yourself. Somebody else has to agree."));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE documents.forget_request SET approved_by = $2, approved_at = now() WHERE person_id = $1")
        .bind(id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let said = forgetting(tx, id).await?;
    let line = json!({ "reason": said.request.why, "count": said.goes, "stays": said.stays.len(), "part_of": part_of(tx, id).await? });
    audit(tx, &actor, "papers.forget_agreed", ("person", id), Some(id), None, Some(line)).await?;
    event(tx, &actor, "papers.forget_agreed", ("person", id), 2, json!({ "person_id": id })).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &said)?).await?;
    app.start(Job::Keep).await?;
    Ok(answer)
}

/// Take the wish back. What is deleted already does not come back.
#[utoipa::path(post, path = "/v1/people/{id}/papers/forget/stop", operation_id = "stopForgettingPapers", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn stop(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("documents.write")?;
    caller.need("settings.manage")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/papers/forget/stop"));
    let tx = &mut change.tx;
    let had = sqlx::query("DELETE FROM documents.forget_request WHERE person_id = $1").bind(id).execute(&mut **tx).await?;
    if had.rows_affected() == 0 {
        return Err(Error::not_found("request"));
    }
    let actor = caller.actor();
    audit(tx, &actor, "papers.forget_stopped", ("person", id), Some(id), None, None).await?;
    event(tx, &actor, "papers.forget_stopped", ("person", id), 3, json!({ "person_id": id })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// What every line about the papers of one request has in common.
async fn part_of(db: &mut PgConnection, person: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT part_of FROM documents.forget_request WHERE person_id = $1").bind(person).fetch_optional(db).await?)
}

/// Why something may go and who said so, for the line that stays in the audit log when it is gone.
async fn because(db: &mut PgConnection, person: Uuid, kind: &str) -> Result<Value> {
    let request = forget_request(&mut *db, person).await?.filter(|r| r.approved_at.is_some());
    let years: i32 = sqlx::query_scalar("SELECT years FROM documents.keep_rule WHERE kind = $1").bind(kind).fetch_one(&mut *db).await?;
    Ok(match request {
        Some(r) => json!({ "reason": r.why, "asked_by": r.asked_by, "agreed_by": r.approved_by, "years_kept": years, "part_of": part_of(db, person).await? }),
        None => json!({ "reason": "Its time was up", "years_kept": years }),
    })
}

/// Deletes what is past its time, where a rule or the person asked for it. The database and the storage each refuse
/// anything before its day, so a mistake here deletes nothing early. The day has to have come at every club.
pub async fn sweep(app: &App) -> Result<()> {
    let actor = json!({ "kind": "clock", "name": "Harbor" });
    let due: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT d.id, d.person_id FROM documents.document d JOIN documents.keep_rule k ON k.kind = d.kind
         WHERE (k.by_itself OR EXISTS (SELECT 1 FROM documents.forget_request f WHERE f.person_id = d.person_id AND f.approved_at IS NOT NULL))
           AND documents.kept_until(d.person_id, d.kind, greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) <= platform.today(NULL)
           AND (NOT EXISTS (SELECT 1 FROM documents.answer a WHERE a.document_id = d.id AND a.health)
             OR documents.kept_until(d.person_id, 'health', greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) <= platform.today(NULL))
         ORDER BY d.created_at LIMIT 500",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, person) in due {
        let mut tx = app.pool.begin().await?;
        // A hold takes the same lock, so it is either there already or comes after this paper is gone.
        sqlx::query("SELECT id FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut *tx).await?;
        let still: Option<(Option<String>, String, Value)> = sqlx::query_as(
            "SELECT d.object_key, d.kind, jsonb_build_object('kind', d.kind, 'title', d.title, 'dated', documents.day_of(d.created_at, d.club_id), 'file_sha256', d.file_sha256, 'signed_in', d.signed_in)
             FROM documents.document d WHERE d.id = $1 AND d.person_id = $2 AND documents.kept_until(d.person_id, d.kind, greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) <= platform.today(NULL)",
        )
        .bind(id)
        .bind(person)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((key, kind, what)) = still else { continue };
        let because = and(because(&mut tx, person, &kind).await?, json!({ "club_id": club_of(&mut tx, id).await? }))?;
        sqlx::query("DELETE FROM documents.answer WHERE document_id = $1").bind(id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM documents.document WHERE id = $1").bind(id).execute(&mut *tx).await?;
        audit(&mut tx, &actor, "document.cleared", ("document", id), Some(person), Some(what), Some(because)).await?;
        event(&mut tx, &actor, "document.cleared", ("document", id), 3, json!({ "person_id": person })).await?;
        // The file last. When the storage still holds it, the paper stays whole and is tried again.
        if let Some(key) = &key
            && let Err(e) = app.files.let_go(key).await
        {
            tracing::warn!(document = %id, error = %format!("{e:#}"), "the storage keeps this file longer");
            continue;
        }
        tx.commit().await?;
    }
    // Answers about health may go sooner than the paper they stand beside.
    let answers: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT d.id, d.person_id FROM documents.answer a JOIN documents.document d ON d.id = a.document_id WHERE a.health
           AND ((SELECT by_itself FROM documents.keep_rule WHERE kind = 'health') OR EXISTS (SELECT 1 FROM documents.forget_request f WHERE f.person_id = d.person_id AND f.approved_at IS NOT NULL))
           AND documents.kept_until(d.person_id, 'health', greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) <= platform.today(NULL) LIMIT 500",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, person) in answers {
        let mut tx = app.pool.begin().await?;
        sqlx::query("SELECT id FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut *tx).await?;
        let gone = sqlx::query(
            "DELETE FROM documents.answer a USING documents.document d WHERE d.id = a.document_id AND a.health AND d.id = $1
               AND documents.kept_until(d.person_id, 'health', greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) <= platform.today(NULL)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if gone.rows_affected() > 0 {
            let because = and(because(&mut tx, person, "health").await?, json!({ "club_id": club_of(&mut tx, id).await? }))?;
            audit(&mut tx, &actor, "health_answers.cleared", ("document", id), Some(person), None, Some(because)).await?;
            event(&mut tx, &actor, "health_answers.cleared", ("document", id), 3, json!({ "person_id": person })).await?;
        }
        tx.commit().await?;
    }
    // A file staff took off is there for a month, in case it was a mistake.
    let files: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT a.id, a.person_id FROM documents.attachment a WHERE a.cleared_at IS NULL AND NOT documents.held(a.person_id)
           AND (a.removed_at < now() - interval '30 days' OR (documents.kept_until(a.person_id, 'attachment', documents.day_of(a.created_at, a.club_id)) <= platform.today(NULL)
             AND ((SELECT by_itself FROM documents.keep_rule WHERE kind = 'attachment')
               OR EXISTS (SELECT 1 FROM documents.forget_request f WHERE f.person_id = a.person_id AND f.approved_at IS NOT NULL))))
         ORDER BY a.id LIMIT 500",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, person) in files {
        let mut tx = app.pool.begin().await?;
        sqlx::query("SELECT id FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut *tx).await?;
        let file: Option<(String, Value, Option<Value>)> = sqlx::query_as(
            "SELECT object_key, jsonb_build_object('kind', content_type, 'dated', documents.day_of(created_at, club_id), 'file_sha256', file_sha256),
               CASE WHEN removed_at IS NOT NULL THEN jsonb_build_object('reason', removed_why, 'taken_off_by', removed_by->>'name', 'taken_off_on', documents.day_of(removed_at, club_id)) END
             FROM documents.attachment WHERE id = $1 AND NOT documents.held(person_id)",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((key, what, taken_off)) = file else { continue };
        let because = match taken_off {
            Some(why) => why,
            None => because(&mut tx, person, "attachment").await?,
        };
        sqlx::query("UPDATE documents.attachment SET cleared_at = now(), removed_at = coalesce(removed_at, now()), name = 'Deleted file' WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        audit(&mut tx, &actor, "attachment.cleared", ("attachment", id), Some(person), Some(what), Some(because)).await?;
        event(&mut tx, &actor, "attachment.cleared", ("attachment", id), 3, json!({ "person_id": person })).await?;
        app.files.remove(&key).await?;
        tx.commit().await?;
    }
    sqlx::query(
        "DELETE FROM documents.forget_request f WHERE approved_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM documents.document WHERE person_id = f.person_id)
           AND NOT EXISTS (SELECT 1 FROM documents.attachment WHERE person_id = f.person_id AND cleared_at IS NULL)",
    )
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Write out everything Harbor holds about one person, with their signed papers and files. It is ready some seconds
/// later, at the export it answers with. Only for somebody who signed in within the last ten minutes, and never for a key.
#[utoipa::path(post, path = "/v1/people/{id}/export", operation_id = "exportPerson", tag = "Moving data", params(("id" = Uuid, Path)),
    responses((status = 202, body = Export), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn export(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("export.read")?;
    caller.need("health.read")?;
    caller.proved_person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/export"));
    let tx = &mut change.tx;
    let known: Option<Uuid> = sqlx::query_scalar("SELECT id FROM people.person WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    known.ok_or_else(|| Error::not_found("person"))?;
    if let Some(place) = &app.place {
        place.allow_export(tx).await?;
    }
    let (export, actor) = (Uuid::now_v7(), caller.actor());
    let created_at: DateTime<Utc> = sqlx::query_scalar("INSERT INTO platform.export (id, state, started_by) VALUES ($1, 'writing', $2) RETURNING created_at")
        .bind(export)
        .bind(&actor)
        .fetch_one(&mut **tx)
        .await?;
    // The day it is due counts from the first time it was asked for, also when that one never came.
    let asked_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO platform.export_person (export_id, person_id, asked_at) VALUES ($1, $2,
           (SELECT CASE WHEN e.state <> 'done' THEN coalesce(p.asked_at, e.created_at) END FROM platform.export e JOIN platform.export_person p ON p.export_id = e.id
            WHERE p.person_id = $2 ORDER BY e.created_at DESC LIMIT 1)) RETURNING asked_at",
    )
    .bind(export)
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    audit(tx, &actor, "person.exported", ("person", id), Some(id), None, None).await?;
    let answer = Answer::new(
        StatusCode::ACCEPTED,
        1,
        &Export { id: export, state: "writing".into(), rows: None, size: None, url: None, reason: None, created_at, asked_at: asked_at.unwrap_or(created_at) },
    )?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Export(export)).await?;
    Ok(answer)
}

/// Takes out what only Harbor itself needs, such as the hash of a link.
fn without_secrets(mut row: Value) -> Value {
    if let Some(o) = row.as_object_mut() {
        o.retain(|k, _| {
            !(k.ends_with("_hash") || k.ends_with("token") || k.contains("secret") || k == "object_key" || k == "token_ref" || k == "stop_code" || k == "html")
        });
    }
    row
}

/// Every row of every table that names the person, or their memberships, accounts, papers and sales. The tables come
/// from the database's own catalog, so one that is added later is in it too.
pub async fn everything(app: &App, person: Uuid) -> anyhow::Result<(Folder, i64)> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let mut out: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
    let mut roots = vec![("people.person", vec![person])];
    for (table, of) in [
        ("billing.account", "SELECT id FROM billing.account WHERE person_id = $1"),
        ("memberships.membership", "SELECT DISTINCT membership_id FROM memberships.membership_person WHERE person_id = $1"),
        ("documents.document", "SELECT id FROM documents.document WHERE person_id = $1"),
        ("desk.sale", "SELECT id FROM desk.sale WHERE person_id = $1"),
    ] {
        roots.push((table, sqlx::query_scalar(of).bind(person).fetch_all(&mut *tx).await?));
    }
    for (root, ids) in roots {
        let mut places = pointing_at(&mut tx, root).await?;
        places.push((root.to_string(), "id".into()));
        for (table, column) in places {
            // Both names come from the database's own catalog.
            let rows: Vec<Value> =
                sqlx::query_scalar(fixed(format!("SELECT to_jsonb(t) FROM {table} t WHERE {column} = ANY($1)"))).bind(&ids).fetch_all(&mut *tx).await?;
            let there = out.entry(table).or_default();
            for row in rows.into_iter().map(without_secrets) {
                if !there.contains(&row) {
                    there.push(row);
                }
            }
        }
    }
    let log: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(a) FROM platform.audit_log a WHERE person_id = $1 ORDER BY occurred_at, id")
        .bind(person)
        .fetch_all(&mut *tx)
        .await?;
    out.insert("platform.audit_log".into(), log);
    let files: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, 'papers/' || id || '.pdf', object_key FROM documents.document WHERE person_id = $1 AND object_key IS NOT NULL
         UNION ALL SELECT id, 'files/' || id || CASE content_type WHEN 'application/pdf' THEN '.pdf' WHEN 'image/png' THEN '.png' ELSE '.jpg' END, object_key
           FROM documents.attachment WHERE person_id = $1 AND cleared_at IS NULL",
    )
    .bind(person)
    .fetch_all(&mut *tx)
    .await?;
    drop(tx);
    let mut folder = Folder::new();
    let mut total = 0;
    for (table, rows) in out.into_iter().filter(|(_, rows)| !rows.is_empty()) {
        total += rows.len() as i64;
        folder.insert(format!("{table}.json"), serde_json::to_vec_pretty(&rows)?);
    }
    for (id, name, key) in files {
        match documents::stored(app, id, &key).await? {
            Some(bytes) => drop(folder.insert(name, bytes)),
            None => tracing::error!(file = %id, "a file of an export is missing"),
        }
    }
    Ok((folder, total))
}
