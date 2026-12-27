//! Who has to sign what, and how many have. A rule is saved first and counts once a person publishes it; until then what
//! was published goes on. The numbers are kept, see `documents.count_again`, because counting a million members takes minutes.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, QueryBuilder, Transaction};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::fixed;
use crate::documents::{Version, read_template};
use crate::error::{Error, Problem, Result, Sent};
use crate::lists::{self, Ask, Choice, ChoiceList, Field, Holds, List, ListMarks, ListPlace, ListTotal, Seek};
use crate::texts;

/// How long somebody who looks at the numbers waits for the last changes to be counted.
const LOOK: Duration = Duration::from_millis(120);

// ------------------------------------------------------------------ the numbers

/// Counts the next people whose papers may have changed. False when there are none left.
async fn step(tx: &mut Transaction<'_, Postgres>, many: i64) -> Result<bool> {
    let changed: Vec<Uuid> = sqlx::query_scalar(
        "WITH next AS (DELETE FROM documents.signing_due WHERE id IN (SELECT id FROM documents.signing_due ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED) RETURNING person_id)
         SELECT DISTINCT person_id FROM next",
    )
    .bind(many)
    .fetch_all(&mut **tx)
    .await?;
    let whose = if changed.is_empty() {
        sqlx::query_scalar("SELECT id FROM documents.signing WHERE again_on <= platform.today(NULL) ORDER BY again_on, id LIMIT $1 FOR UPDATE SKIP LOCKED")
            .bind(many)
            .fetch_all(&mut **tx)
            .await?
    } else {
        changed
    };
    if !whose.is_empty() {
        sqlx::query("SELECT documents.count_again($1, NULL)").bind(whose).execute(&mut **tx).await?;
        return Ok(true);
    }
    let rule: Option<(i32, NaiveDate, Option<Uuid>)> = sqlx::query_as(
        "SELECT code, due_on, done_to FROM documents.rule_due WHERE due_on <= platform.today(NULL) ORDER BY due_on, code LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some((code, due_on, done_to)) = rule else { return Ok(false) };
    let members: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM documents.signing WHERE ($1::uuid IS NULL OR id > $1) AND clubs <> '{}' AND EXISTS (SELECT 1 FROM documents.rule WHERE code = $2) ORDER BY id LIMIT $3",
    )
    .bind(done_to)
    .bind(code)
    .bind(many)
    .fetch_all(&mut **tx)
    .await?;
    if let Some(last) = members.last().copied() {
        sqlx::query("SELECT documents.count_again($1, ARRAY[$2])").bind(&members).bind(code).execute(&mut **tx).await?;
        sqlx::query("UPDATE documents.rule_due SET done_to = $3 WHERE code = $1 AND due_on = $2").bind(code).bind(due_on).bind(last).execute(&mut **tx).await?;
    } else {
        sqlx::query("DELETE FROM documents.rule_due WHERE code = $1 AND due_on = $2").bind(code).bind(due_on).execute(&mut **tx).await?;
    }
    Ok(true)
}

/// Joins what was added to the numbers, and forgets those of wordings that no longer count.
async fn tidy(db: &PgPool) -> Result<()> {
    sqlx::query("DELETE FROM documents.rule_tally t WHERE NOT EXISTS (SELECT 1 FROM documents.rule WHERE code = t.code)").execute(db).await?;
    sqlx::query(
        "WITH gone AS (DELETE FROM documents.rule_tally WHERE code IN (SELECT code FROM documents.rule_tally GROUP BY code HAVING count(*) > count(DISTINCT clubs) + 100) RETURNING *)
         INSERT INTO documents.rule_tally SELECT code, clubs, sum(must), sum(missing), sum(unsure) FROM gone GROUP BY code, clubs
         HAVING sum(must) <> 0 OR sum(missing) <> 0 OR sum(unsure) <> 0",
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Counts everything that waits. False when time ran out first.
pub async fn run(app: &App, deadline: Option<Instant>) -> Result<bool> {
    for n in 1.. {
        let mut tx = app.pool.begin().await?;
        // One at a time is enough, and two would only take rows from each other.
        let alone: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext('documents.signing'))").fetch_one(&mut *tx).await?;
        if !alone {
            return Ok(true);
        }
        let more = step(&mut tx, 1000).await?;
        tx.commit().await?;
        if !more || n % 50 == 0 {
            tidy(&app.pool).await?;
        }
        if !more {
            break;
        }
        if deadline.is_some_and(|d| Instant::now() + Duration::from_secs(20) > d) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Counts what changed a moment ago before somebody looks. What takes longer goes on by itself, and the answer says so.
async fn settle(app: &App) -> Result<()> {
    let began = Instant::now();
    while began.elapsed() < LOOK {
        let mut tx = app.pool.begin().await?;
        let more = step(&mut tx, 200).await?;
        tx.commit().await?;
        if !more {
            return Ok(());
        }
    }
    app.start(Job::Signatures).await
}

// ------------------------------------------------------------------ one rule

/// What a rule says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuleSaid {
    pub document_id: Uuid,
    /// `member`, with a guardian for a child, `payer`, or `guardian`: only children, and a guardian signs for them.
    pub signer: String,
    /// `joining`, `booking`, or `entry`: whoever has not signed is stopped at the door.
    pub when: String,
    /// After so many months it has to be signed again. Null never.
    pub expires_months: Option<i32>,
    /// Empty is everyone.
    #[serde(default)]
    pub plan_ids: Vec<Uuid>,
    /// Empty is every club.
    #[serde(default)]
    pub club_ids: Vec<Uuid>,
    /// Only for those who book this activity.
    #[serde(default)]
    pub activity: Option<String>,
    #[serde(default)]
    pub age_from: Option<i32>,
    #[serde(default)]
    pub age_to: Option<i32>,
    /// A newer text has to be signed again.
    #[serde(default)]
    pub each_version: bool,
}

/// What should change. Whatever is left out stays as it is.
#[derive(Default, Deserialize, ToSchema)]
#[allow(dead_code)]
pub struct RuleChange {
    pub document_id: Option<Uuid>,
    pub signer: Option<String>,
    pub when: Option<String>,
    pub expires_months: Option<i32>,
    pub plan_ids: Option<Vec<Uuid>>,
    pub club_ids: Option<Vec<Uuid>>,
    pub activity: Option<String>,
    pub age_from: Option<i32>,
    pub age_to: Option<i32>,
    pub each_version: Option<bool>,
}

/// People, each counted once, of the clubs the caller may see.
#[derive(Clone, Copy, Default, Serialize, Deserialize, FromRow, ToSchema)]
pub struct SignatureCount {
    pub must_sign: i64,
    pub signed: i64,
    /// Nobody can say whether they have to sign before their birth date is known. They are in neither of the other numbers.
    pub age_unknown: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RuleWaits {
    pub by: String,
    pub at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct SignatureRule {
    pub id: Uuid,
    /// The name of the document.
    pub document: String,
    /// `document` or `form`.
    pub kind: String,
    #[serde(flatten)]
    pub said: RuleSaid,
    /// The clubs in words. Null for every club.
    #[serde(rename = "where")]
    pub place: Option<String>,
    /// `draft` was never published, `changed` has changes that are not published yet, `live` has none.
    pub state: String,
    /// By what is in force. A draft says how many it would be.
    #[serde(flatten)]
    pub now: SignatureCount,
    /// How many once the changes are published. Null when there are none.
    pub after: Option<SignatureCount>,
    /// The numbers are still being counted.
    pub counting: bool,
    /// Somebody who may not publish it asked for that.
    pub waits: Option<RuleWaits>,
    pub changed_at: DateTime<Utc>,
    pub changed_by: String,
    /// Send this back as `If-Match` to change it.
    pub version: i32,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    document: String,
    template_kind: String,
    state: String,
    code: i32,
    template_id: Uuid,
    club_ids: Vec<Uuid>,
    counted_at: Vec<Uuid>,
    plan_ids: Vec<Uuid>,
    activity: Option<String>,
    age_from: Option<i32>,
    age_to: Option<i32>,
    signer: String,
    renew_months: Option<i32>,
    each_version: bool,
    asked: String,
    version: i32,
    changed_at: DateTime<Utc>,
    changed_by: Stored<Value>,
    writers: Option<Stored<Value>>,
    waits: Option<Stored<RuleWaits>>,
    place: Option<String>,
    must_sign: i64,
    missing: i64,
    unsure: i64,
    then_must: i64,
    then_missing: i64,
    then_unsure: i64,
    counting: bool,
}

/// `$1` is the clubs the caller may see.
const ROW: &str = "SELECT r.id, t.name AS document, t.kind AS template_kind, r.state, r.code, r.draft_code, r.template_id, r.club_ids, r.counted_at, r.plan_ids, r.activity, r.age_from, r.age_to,
    r.signer, r.renew_months, r.each_version, r.asked, r.version, r.changed_at, r.changed_by, r.writers, r.waits,
    CASE WHEN cardinality(r.club_ids) = 0 THEN NULL WHEN cardinality(r.club_ids) = c.seen AND c.seen <= 2 THEN c.names
      ELSE cardinality(r.club_ids) || CASE cardinality(r.club_ids) WHEN 1 THEN ' club' ELSE ' clubs' END END AS place,
    n.must AS must_sign, n.missing, n.unsure, a.must AS then_must, a.missing AS then_missing, a.unsure AS then_unsure,
    EXISTS (SELECT 1 FROM documents.signing_due) OR EXISTS (SELECT 1 FROM documents.rule_due WHERE code IN (r.code, r.draft_code) AND due_on <= platform.today(NULL)) AS counting
  FROM documents.signature_rule r JOIN documents.template t ON t.id = r.template_id
  CROSS JOIN LATERAL (SELECT count(*) AS seen, string_agg(name, ' and ' ORDER BY name) AS names FROM platform.club WHERE id = ANY(r.club_ids) AND ($1::uuid[] IS NULL OR id = ANY($1))) c
  CROSS JOIN LATERAL (SELECT coalesce(sum(must), 0)::bigint AS must, coalesce(sum(missing), 0)::bigint AS missing, coalesce(sum(unsure), 0)::bigint AS unsure
    FROM documents.rule_tally WHERE code = r.code AND ($1::uuid[] IS NULL OR clubs && $1)) n
  CROSS JOIN LATERAL (SELECT coalesce(sum(must), 0)::bigint AS must, coalesce(sum(missing), 0)::bigint AS missing, coalesce(sum(unsure), 0)::bigint AS unsure
    FROM documents.rule_tally WHERE code = r.draft_code AND ($1::uuid[] IS NULL OR clubs && $1)) a";

impl Row {
    fn said(&self) -> RuleSaid {
        RuleSaid {
            document_id: self.template_id,
            signer: if self.signer == "self" { "member".into() } else { self.signer.clone() },
            when: self.asked.clone(),
            expires_months: self.renew_months,
            plan_ids: self.plan_ids.clone(),
            club_ids: self.club_ids.clone(),
            activity: self.activity.clone(),
            age_from: self.age_from,
            age_to: self.age_to,
            each_version: self.each_version,
        }
    }

    fn told(self) -> SignatureRule {
        SignatureRule {
            said: self.said(),
            now: SignatureCount { must_sign: self.must_sign, signed: self.must_sign - self.missing, age_unknown: self.unsure },
            after: (self.state == "changed").then_some(SignatureCount {
                must_sign: self.then_must,
                signed: self.then_must - self.then_missing,
                age_unknown: self.then_unsure,
            }),
            id: self.id,
            document: self.document,
            kind: if self.template_kind == "form" { "form" } else { "document" }.into(),
            place: self.place,
            state: self.state,
            counting: self.counting,
            waits: self.waits.map(|w| w.0),
            changed_at: self.changed_at,
            changed_by: name_of(&self.changed_by),
            version: self.version,
        }
    }
}

fn name_of(actor: &Value) -> String {
    actor["name"].as_str().unwrap_or("Harbor").to_string()
}

fn overlaps(theirs: &[Uuid], mine: Option<&Vec<Uuid>>) -> bool {
    theirs.is_empty() || mine.is_none_or(|m| theirs.iter().any(|c| m.contains(c)))
}

/// A rule the caller may see. One of other clubs only is answered like one that is not there.
async fn known(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<Row> {
    let mine = caller.clubs("documents.read").or_else(|_| caller.clubs("documents.write")).or_else(|_| caller.clubs("content.publish"))?;
    let row: Option<Row> = sqlx::query_as(fixed(format!("{ROW} WHERE r.id = $2"))).bind(&mine).bind(id).fetch_optional(db).await?;
    row.filter(|r| overlaps(&r.club_ids, mine.as_ref()) || overlaps(&r.counted_at, mine.as_ref())).ok_or_else(|| Error::not_found("signature rule"))
}

/// Whether the caller may do it at every club a rule is about.
fn may(caller: &Caller, permission: &str, clubs: &[Uuid]) -> Result<()> {
    if clubs.is_empty() {
        return caller.need(permission);
    }
    clubs.iter().try_for_each(|c| caller.need_at(permission, *c))
}

/// Puts what was sent in order, and refuses what cannot be.
async fn checked(db: &mut PgConnection, mut said: RuleSaid) -> Result<RuleSaid> {
    if !["member", "payer", "guardian"].contains(&said.signer.as_str()) {
        return Err(Error::invalid("signer", "Use member, payer or guardian."));
    }
    if !["joining", "booking", "entry"].contains(&said.when.as_str()) {
        return Err(Error::invalid("when", "Use joining, booking or entry."));
    }
    if said.expires_months.is_some_and(|m| !(1..=600).contains(&m)) {
        return Err(Error::invalid("expires_months", "Use 1 to 600 months, or leave it empty for never."));
    }
    said.activity = said.activity.map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    if said.activity.is_some() && said.when != "booking" {
        return Err(Error::invalid("when", "A document for one activity is signed before booking it."));
    }
    if [said.age_from, said.age_to].iter().flatten().any(|a| !(0..=150).contains(a)) {
        return Err(Error::invalid("age_from", "Use an age from 0 to 150."));
    }
    if matches!((said.age_from, said.age_to), (Some(a), Some(b)) if b < a) {
        return Err(Error::invalid("age_to", "The first age has to be lower than the second."));
    }
    if said.signer == "guardian" && said.age_from.is_some_and(|a| a > 17) {
        return Err(Error::invalid("signer", "Guardians sign for children only."));
    }
    let (clubs, plans): (BTreeSet<Uuid>, BTreeSet<Uuid>) = (said.club_ids.into_iter().collect(), said.plan_ids.into_iter().collect());
    (said.club_ids, said.plan_ids) = (clubs.into_iter().collect(), plans.into_iter().collect());
    let (clubs, plans): (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM platform.club WHERE id = ANY($1)), (SELECT count(*) FROM catalog.plan WHERE id = ANY($2))")
            .bind(&said.club_ids)
            .bind(&said.plan_ids)
            .fetch_one(&mut *db)
            .await?;
    if clubs != said.club_ids.len() as i64 {
        return Err(Error::invalid("club_ids", "There is no such club."));
    }
    if plans != said.plan_ids.len() as i64 {
        return Err(Error::invalid("plan_ids", "There is no such plan."));
    }
    let kind: Option<String> =
        sqlx::query_scalar("SELECT kind FROM documents.template WHERE id = $1 AND retired_at IS NULL").bind(said.document_id).fetch_optional(db).await?;
    match kind.as_deref() {
        Some("waiver" | "contract" | "form") => Ok(said),
        Some(_) => Err(Error::invalid("document_id", "This is not something people sign.")),
        None => Err(Error::invalid("document_id", "Choose a document.")),
    }
}

/// Whether two wordings ask the same people for the same paper, so what was counted for one holds for the other.
fn counts_alike(a: &RuleSaid, b: &RuleSaid) -> bool {
    let bare = |s: &RuleSaid| RuleSaid { signer: if s.signer == "guardian" { "guardian" } else { "member" }.into(), when: String::new(), ..s.clone() };
    a.activity.is_some() == b.activity.is_some() && bare(a) == bare(b)
}

async fn keep_draft(tx: &mut PgConnection, id: Uuid, said: &RuleSaid, version: i32, actor: &Value, recount: bool) -> Result<()> {
    sqlx::query(
        "INSERT INTO documents.requirement_draft AS d (requirement_id, template_id, club_ids, plan_ids, activity, age_from, age_to, signer, renew_months, each_version, asked, writers, version, saved_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, jsonb_build_array($12::jsonb), $13, $14)
         ON CONFLICT (requirement_id) DO UPDATE SET (template_id, club_ids, plan_ids, activity, age_from, age_to, signer, renew_months, each_version, asked, version, saved_by)
             = (excluded.template_id, excluded.club_ids, excluded.plan_ids, excluded.activity, excluded.age_from, excluded.age_to, excluded.signer, excluded.renew_months, excluded.each_version, excluded.asked, excluded.version, excluded.saved_by),
           saved_at = now(), waits = NULL, writers = CASE WHEN d.writers @> excluded.writers THEN d.writers ELSE d.writers || excluded.writers END,
           code = CASE WHEN $15 THEN nextval('documents.rule_code') ELSE d.code END",
    )
    .bind(id)
    .bind(said.document_id)
    .bind(&said.club_ids)
    .bind(&said.plan_ids)
    .bind(&said.activity)
    .bind(said.age_from)
    .bind(said.age_to)
    .bind(if said.signer == "member" { "self" } else { &said.signer })
    .bind(said.expires_months)
    .bind(said.each_version)
    .bind(&said.when)
    .bind(texts::writer(actor))
    .bind(version)
    .bind(actor)
    .bind(recount)
    .execute(tx)
    .await?;
    Ok(())
}

/// The answer to a change, once it is saved: the new wording is counted for whoever looks.
async fn answered(app: &App, caller: &Caller, change: crate::change::Change, status: StatusCode, id: Uuid) -> Result<Answer> {
    let mut change = change;
    let rule = known(&mut change.tx, caller, id).await?.told();
    let answer = change.finish(app, Answer::new(status, rule.version, &rule)?).await?;
    app.start(Job::Signatures).await?;
    Ok(answer)
}

/// Write a new rule. Nobody is asked for anything until it is published.
#[utoipa::path(post, path = "/v1/signature-rules", operation_id = "addSignatureRule", tag = "Documents", request_body = RuleSaid,
    responses((status = 201, body = SignatureRule), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<RuleSaid>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    let Json(body) = body?;
    may(&caller, "documents.write", &body.club_ids)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/signature-rules");
    let tx = &mut change.tx;
    let said = checked(tx, body).await?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    keep_draft(tx, id, &said, 1, &actor, false).await?;
    audit(tx, &actor, "requirement.saved", ("requirement", id), None, None, Some(serde_json::to_value(&said)?)).await?;
    answered(&app, &caller, change, StatusCode::CREATED, id).await
}

/// Change a rule. What was published goes on until the change is published too.
#[utoipa::path(patch, path = "/v1/signature-rules/{id}", operation_id = "changeSignatureRule", tag = "Documents", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RuleChange,
    responses((status = 200, body = SignatureRule), (status = 404, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Value>) -> Result<Answer> {
    caller.need_any(&["documents.write"])?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PATCH /v1/signature-rules/{id} {expected}"));
    let tx = &mut change.tx;
    let had = held(tx, &caller, id, expected).await?;
    may(&caller, "documents.write", &had.club_ids)?;
    may(&caller, "documents.write", &had.counted_at)?;
    let was = had.said();
    let mut next = serde_json::to_value(&was)?;
    match (next.as_object_mut(), body) {
        (Some(next), Value::Object(sent)) => next.extend(sent),
        _ => return Err(Error::invalid("body", "Send the fields to change.")),
    }
    let next: RuleSaid = serde_json::from_value(next).map_err(|e| Error::invalid("body", format!("This cannot be read: {e}.")))?;
    may(&caller, "documents.write", &next.club_ids)?;
    let next = checked(tx, next).await?;
    if next != was {
        let actor = caller.actor();
        let live: Option<Stored<RuleSaid>> = sqlx::query_scalar(
            "SELECT c.said FROM documents.requirement_change c JOIN documents.requirement r ON r.id = c.requirement_id AND r.ended_at IS NULL
             WHERE r.id = $1 ORDER BY c.number DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
        if live.is_some_and(|l| l.0 == next) {
            // Changed back to what is in force, so there is nothing left to publish.
            sqlx::query("DELETE FROM documents.requirement_draft WHERE requirement_id = $1").bind(id).execute(&mut **tx).await?;
            sqlx::query("UPDATE documents.requirement SET version = $2 WHERE id = $1").bind(id).bind(had.version + 1).execute(&mut **tx).await?;
        } else {
            keep_draft(tx, id, &next, had.version + 1, &actor, !counts_alike(&was, &next)).await?;
        }
        audit(tx, &actor, "requirement.saved", ("requirement", id), None, Some(serde_json::to_value(&was)?), Some(serde_json::to_value(&next)?)).await?;
    }
    answered(&app, &caller, change, StatusCode::OK, id).await
}

/// The rule that was read, held until the change is saved.
async fn held(tx: &mut PgConnection, caller: &Caller, id: Uuid, expected: i32) -> Result<Row> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 65))").bind(id).execute(&mut *tx).await?;
    let had = known(tx, caller, id).await?;
    if had.version != expected { Err(Error::stale()) } else { Ok(had) }
}

/// Publish what was saved. Somebody who may write rules and not publish them asks for it instead, and the rule says who
/// did. What was signed stays signed.
#[utoipa::path(post, path = "/v1/signature-rules/{id}/publish", operation_id = "publishSignatureRule", tag = "Documents", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = SignatureRule), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn publish(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["documents.write", "content.publish"])?;
    let me = caller.person()?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/signature-rules/{id}/publish {expected}"));
    let tx = &mut change.tx;
    let had = held(tx, &caller, id, expected).await?;
    let Some(writers) = &had.writers else { return Err(Error::conflict("There is nothing to publish.")) };
    let (said, actor) = (had.said(), caller.actor());
    // Somebody may have closed a plan or a paper since it was saved.
    checked(tx, said.clone()).await?;
    if !read_template(tx, said.document_id, true).await?.versions.iter().any(Version::counts) {
        return Err(Error::conflict("Publish the document first."));
    }
    let everywhere = |permission: &str| may(&caller, permission, &had.club_ids).and_then(|()| may(&caller, permission, &had.counted_at));
    if everywhere("content.publish").is_err() {
        everywhere("documents.write")?;
        sqlx::query("UPDATE documents.requirement_draft SET waits = $2 WHERE requirement_id = $1")
            .bind(id)
            .bind(json!({ "by": actor["name"], "at": Utc::now() }))
            .execute(&mut **tx)
            .await?;
        audit(tx, &actor, "requirement.approval_asked", ("requirement", id), None, None, Some(serde_json::to_value(&said)?)).await?;
        return answered(&app, &caller, change, StatusCode::OK, id).await;
    }
    if texts::rule(tx).await?.second_person && writers.as_array().is_some_and(|w| w.contains(&json!(me))) {
        return Err(Error::conflict("A second person has to approve this. You wrote part of it, so somebody else has to publish it."));
    }
    let before: Option<Value> = sqlx::query_scalar("SELECT said FROM documents.requirement_change WHERE requirement_id = $1 ORDER BY number DESC LIMIT 1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    sqlx::query(
        "INSERT INTO documents.requirement AS r (id, code, template_id, club_ids, plan_ids, activity, age_from, age_to, signer, renew_months, each_version, asked, version, changed_by)
         SELECT requirement_id, code, template_id, club_ids, plan_ids, activity, age_from, age_to, signer, renew_months, each_version, asked, version + 1, $2 FROM documents.requirement_draft WHERE requirement_id = $1
         ON CONFLICT (id) DO UPDATE SET (code, template_id, club_ids, plan_ids, activity, age_from, age_to, signer, renew_months, each_version, asked, version, changed_by, changed_at)
           = (excluded.code, excluded.template_id, excluded.club_ids, excluded.plan_ids, excluded.activity, excluded.age_from, excluded.age_to, excluded.signer, excluded.renew_months, excluded.each_version, excluded.asked, excluded.version, excluded.changed_by, now())",
    )
    .bind(id)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    let number: i32 = sqlx::query_scalar(
        "INSERT INTO documents.requirement_change (requirement_id, number, said, by, approved_by)
         SELECT $1, coalesce((SELECT max(number) FROM documents.requirement_change WHERE requirement_id = $1), 0) + 1, $2, saved_by, CASE WHEN saved_by ->> 'id' IS DISTINCT FROM $3 ->> 'id' THEN $3 END
         FROM documents.requirement_draft WHERE requirement_id = $1 RETURNING number",
    )
    .bind(id)
    .bind(serde_json::to_value(&said)?)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM documents.requirement_draft WHERE requirement_id = $1").bind(id).execute(&mut **tx).await?;
    let done = if before.is_some() { "requirement.changed" } else { "requirement.added" };
    audit(tx, &actor, done, ("requirement", id), None, before, Some(serde_json::to_value(&said)?)).await?;
    event(tx, &actor, done, ("requirement", id), number, json!({ "number": number })).await?;
    answered(&app, &caller, change, StatusCode::OK, id).await
}

/// Writes the first line of the history of a rule that was in force from the start.
pub(crate) async fn first(tx: &mut PgConnection, id: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO documents.requirement_change (requirement_id, number, said, by)
         SELECT id, 1, jsonb_build_object('document_id', template_id, 'club_ids', club_ids, 'plan_ids', plan_ids, 'activity', activity, 'age_from', age_from, 'age_to', age_to,
           'signer', CASE signer WHEN 'self' THEN 'member' ELSE signer END, 'expires_months', renew_months, 'each_version', each_version, 'when', asked), changed_by FROM documents.requirement WHERE id = $1",
    )
    .bind(id)
    .execute(tx)
    .await?;
    Ok(())
}

/// Ends a rule, or drops one that was never published. Answers what it said.
pub(crate) async fn end(tx: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<Value> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 65))").bind(id).execute(&mut *tx).await?;
    let had = known(tx, caller, id).await.map_err(|_| Error::not_found("requirement"))?;
    may(caller, "documents.write", &had.club_ids)?;
    may(caller, "documents.write", &had.counted_at)?;
    sqlx::query("DELETE FROM documents.requirement_draft WHERE requirement_id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("UPDATE documents.requirement SET ended_at = now(), version = version + 1 WHERE id = $1").bind(id).execute(&mut *tx).await?;
    Ok(serde_json::to_value(had.said())?)
}

// ------------------------------------------------------------------ the list

const RULES: List = List {
    name: "signature-rules",
    from: "documents.signature_rule r JOIN documents.template t ON t.id = r.template_id
      CROSS JOIN LATERAL (SELECT coalesce(sum(must), 0)::bigint AS must, coalesce(sum(must - missing), 0)::bigint AS signed
        FROM documents.rule_tally n WHERE n.code = r.code AND (({at})::uuid[] IS NULL OR n.clubs && ({at})::uuid[])) n",
    mine: "cardinality(r.club_ids) = 0 OR cardinality(r.counted_at) = 0 OR (r.club_ids || r.counted_at) && {}",
    at: "cardinality(r.club_ids) = 0 OR r.club_ids && {}",
    many: None,
    search: "lower(t.name) LIKE {} OR EXISTS (SELECT 1 FROM platform.club c WHERE c.id = ANY(r.club_ids) AND lower(c.name) LIKE {})",
    short: "",
    fields: &[
        Field::new("document", Holds::Text).sort(&["lower(t.name)"]),
        Field::new("club_id", Holds::Id).is("cardinality(r.club_ids) = 0 OR r.club_ids && {}"),
        Field::new("plan_id", Holds::Id).is("cardinality(r.plan_ids) = 0 OR r.plan_ids && {}"),
        Field::new("state", Holds::OneOf(&["draft", "live", "changed"])).is("r.state = ANY({})").sort(&["r.state"]),
        Field::new("when", Holds::OneOf(&["joining", "booking", "entry"])).is("r.asked = ANY({})"),
        Field::new("signer", Holds::OneOf(&["member", "payer", "guardian"])).is("CASE r.signer WHEN 'self' THEN 'member' ELSE r.signer END = ANY({})"),
        Field::new("kind", Holds::OneOf(&["document", "form"])).is("CASE t.kind WHEN 'form' THEN 'form' ELSE 'document' END = ANY({})"),
        Field::new("must_sign", Holds::Number).is("n.must").sort(&["n.must"]),
        Field::new("signed", Holds::Number).is("n.signed").sort(&["n.signed"]),
        Field::new("changed_at", Holds::Moment).is("r.changed_at").sort(&["r.changed_at"]),
    ],
    usual: "document",
    sums: &[],
};

#[derive(Serialize, ToSchema)]
pub struct SignatureRulePage {
    pub rows: Vec<SignatureRule>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A page of the signature rules, with how many people have to sign and have.
#[utoipa::path(get, path = "/v1/signature-rules/page", operation_id = "pageSignatureRules", tag = "Documents", params(Ask),
    responses((status = 200, body = SignatureRulePage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<SignatureRulePage>> {
    let mine = caller.clubs("documents.read")?;
    settle(&app).await?;
    let mut db = app.pool.acquire().await?;
    let clubs = lists::scope(&mut db, ask.scope.as_deref(), mine.as_deref()).await?.or_else(|| mine.clone());
    let asked = RULES.read(&mut db, &ask, mine).await?;
    drop(db);
    let (ids, place) = asked.page(&app.pool).await?;
    let rows: Vec<Row> = sqlx::query_as(fixed(format!("{ROW} JOIN unnest($2::uuid[]) WITH ORDINALITY o (id, n) ON o.id = r.id ORDER BY o.n")))
        .bind(clubs)
        .bind(ids)
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(SignatureRulePage { rows: rows.into_iter().map(Row::told).collect(), place }))
}

/// Places spread over the signature rules, for moving through them quickly.
#[utoipa::path(get, path = "/v1/signature-rules/marks", operation_id = "markSignatureRules", tag = "Documents", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let mine = caller.clubs("documents.read")?;
    let asked = RULES.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

/// One signature rule.
#[utoipa::path(get, path = "/v1/signature-rules/{id}", operation_id = "readSignatureRule", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 200, body = SignatureRule), (status = 404, body = Problem)))]
pub async fn one(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<SignatureRule>> {
    caller.need_any(&["documents.read"])?;
    settle(&app).await?;
    Ok(Json(known(&mut *app.pool.acquire().await?, &caller, id).await?.told()))
}

// ------------------------------------------------------------------ the history

#[derive(Serialize, ToSchema)]
pub struct RuleDifference {
    pub name: String,
    pub before: String,
    pub after: String,
}

#[derive(Serialize, ToSchema)]
pub struct RuleVersion {
    pub version: i32,
    pub at: DateTime<Utc>,
    /// Who wrote it.
    pub by: String,
    /// Who published it, when that was somebody else.
    pub approved_by: Option<String>,
    /// Empty for the first.
    pub changes: Vec<RuleDifference>,
}

/// Every published wording of a rule, the newest first.
#[utoipa::path(get, path = "/v1/signature-rules/{id}/history", operation_id = "readSignatureRuleHistory", tag = "Documents", params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<RuleVersion>), (status = 404, body = Problem)))]
pub async fn history(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<RuleVersion>>> {
    let mine = caller.clubs("documents.read")?;
    let mut db = app.pool.acquire().await?;
    known(&mut db, &caller, id).await?;
    #[derive(FromRow)]
    struct Past {
        number: i32,
        said: Stored<RuleSaid>,
        by: Stored<Value>,
        approved_by: Option<Stored<Value>>,
        created_at: DateTime<Utc>,
    }
    let all: Vec<Past> =
        sqlx::query_as("SELECT number, said, by, approved_by, created_at FROM documents.requirement_change WHERE requirement_id = $1 ORDER BY number")
            .bind(id)
            .fetch_all(&mut *db)
            .await?;
    let ids = |of: fn(&RuleSaid) -> &[Uuid]| all.iter().flat_map(|p| of(&p.said).to_vec()).collect::<Vec<_>>();
    let names: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, name FROM documents.template WHERE id = ANY($1) UNION ALL SELECT id, name FROM catalog.plan WHERE id = ANY($2)
         UNION ALL SELECT id, name FROM platform.club WHERE id = ANY($3) AND ($4::uuid[] IS NULL OR id = ANY($4))",
    )
    .bind(all.iter().map(|p| p.said.document_id).collect::<Vec<_>>())
    .bind(ids(|s| &s.plan_ids))
    .bind(ids(|s| &s.club_ids))
    .bind(mine)
    .fetch_all(&mut *db)
    .await?;
    let names: HashMap<Uuid, String> = names.into_iter().collect();
    let mut out = Vec::new();
    for (n, past) in all.iter().enumerate() {
        let changes = match n.checked_sub(1).and_then(|n| all.get(n)) {
            Some(before) => {
                let pairs = in_words(&before.said, &names).into_iter().zip(in_words(&past.said, &names));
                pairs.filter(|(b, a)| b.1 != a.1).map(|((name, before), (_, after))| RuleDifference { name: name.into(), before, after }).collect()
            }
            None => Vec::new(),
        };
        out.push(RuleVersion {
            version: past.number,
            at: past.created_at,
            by: name_of(&past.by),
            approved_by: past.approved_by.as_ref().map(|a| name_of(a)),
            changes,
        });
    }
    out.reverse();
    Ok(Json(out))
}

/// Each field with what it says, as the page shows it.
fn in_words(s: &RuleSaid, names: &HashMap<Uuid, String>) -> Vec<(&'static str, String)> {
    let some = |ids: &[Uuid], all: &str, one: &str| {
        let mut known: Vec<&str> = ids.iter().filter_map(|id| names.get(id)).map(String::as_str).collect();
        known.sort_unstable();
        let other = ids.len() - known.len();
        match (ids.len(), other) {
            (0, _) => all.to_string(),
            (_, 0) => known.join(", "),
            (_, n) if known.is_empty() => format!("{n} {one}{}", if n == 1 { "" } else { "s" }),
            (_, n) => format!("{} and {n} more", known.join(", ")),
        }
    };
    let signer = match s.signer.as_str() {
        "payer" => "Whoever pays",
        "guardian" => "Guardians of children",
        _ => "Each person, or their guardian",
    };
    let when = match s.when.as_str() {
        "booking" => "Before the first booking",
        "entry" => "Before the first visit",
        _ => "Before joining",
    };
    let expires = match s.expires_months {
        None => "Never".to_string(),
        Some(12) => "1 year".to_string(),
        Some(n) if n % 12 == 0 => format!("{} years", n / 12),
        Some(1) => "1 month".to_string(),
        Some(n) => format!("{n} months"),
    };
    let ages = match (s.age_from, s.age_to) {
        (None, None) => "Any age".to_string(),
        (Some(a), None) => format!("{a} or older"),
        (None, Some(b)) => format!("{b} or younger"),
        (Some(a), Some(b)) => format!("{a} to {b}"),
    };
    vec![
        ("Document", names.get(&s.document_id).cloned().unwrap_or_default()),
        ("Who must sign it", signer.into()),
        ("When it must be signed", when.into()),
        ("Applies to people", some(&s.plan_ids, "Everyone", "plan")),
        ("Applies to clubs", some(&s.club_ids, "All clubs", "club")),
        ("Expires after", expires),
        ("Ages", ages),
        ("Activity", s.activity.clone().unwrap_or_else(|| "Any".into())),
        ("When the text changes", if s.each_version { "Signed again" } else { "Not signed again" }.into()),
    ]
}

// ------------------------------------------------------------------ the people

#[derive(Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RulePeopleAsk {
    /// `missing` have not signed, `must_sign` are all who have to, and `age_unknown` need a birth date first. `missing` when it is left out.
    pub who: Option<String>,
    /// `club:<id>`. Every club you may see when it is left out.
    pub scope: Option<String>,
    /// Words of the name. Each has to begin the first or the last name.
    pub search: Option<String>,
    /// The rows below this place, from `next`.
    pub after: Option<String>,
    /// 50 when it is left out, and 200 at most.
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RulePerson {
    pub id: Uuid,
    pub name: String,
    pub birth_date: Option<NaiveDate>,
    pub email: Option<String>,
    /// One of their clubs that the rule is about.
    pub club: Option<String>,
    #[serde(skip)]
    last_name: String,
    #[serde(skip)]
    first_name: String,
}

#[derive(Serialize, ToSchema)]
pub struct RulePeople {
    pub document: String,
    pub rows: Vec<RulePerson>,
    /// Send this as `after` for the rows below. Null at the end.
    pub next: Option<String>,
    /// How many there are. Only on the first page, and not for a search.
    pub total: Option<ListTotal>,
}

/// The people behind the numbers of a rule, by last name. They are exactly as many as the rule says.
#[utoipa::path(get, path = "/v1/signature-rules/{id}/people", operation_id = "listSignatureRulePeople", tag = "Documents", params(("id" = Uuid, Path), RulePeopleAsk),
    responses((status = 200, body = RulePeople), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn people(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<RulePeopleAsk>) -> Result<Json<RulePeople>> {
    let mine = caller.clubs("documents.read")?;
    let column = match q.who.as_deref() {
        None | Some("missing") => "missing",
        Some("must_sign") => "must",
        Some("age_unknown") => "unsure",
        Some(_) => return Err(Error::invalid("who", "Use missing, must_sign or age_unknown.")),
    };
    settle(&app).await?;
    let mut db = app.pool.acquire().await?;
    let clubs = lists::scope(&mut db, q.scope.as_deref(), mine.as_deref()).await?.or(mine);
    let rule = known(&mut db, &caller, id).await?;
    let at: Option<Vec<Uuid>> = match (rule.counted_at.is_empty(), &clubs) {
        (true, clubs) => clubs.clone(),
        (false, None) => Some(rule.counted_at.clone()),
        (false, Some(clubs)) => Some(rule.counted_at.iter().filter(|c| clubs.contains(c)).copied().collect()),
    };
    let line: Option<(String, String, Uuid)> = match &q.after {
        Some(text) => {
            let read = BASE64_URL_SAFE_NO_PAD.decode(text).ok().and_then(|b| serde_json::from_slice(&b).ok());
            Some(read.ok_or_else(|| Error::invalid("after", "This is not a place in this list."))?)
        }
        None => None,
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    // A name begins with what was typed, so the pattern has no wildcard in front.
    let words: Vec<String> = q
        .search
        .as_deref()
        .unwrap_or_default()
        .replace('\0', "")
        .to_lowercase()
        .split_whitespace()
        .take(6)
        .map(|w| crate::people::like(w)[1..].to_string())
        .collect();
    let first = line.is_none();
    let mut q = QueryBuilder::<Postgres>::new("WITH hit AS ");
    // In the order of the names, somebody in the middle of the alphabet is only met after half a million others.
    q.push(if words.is_empty() { "NOT MATERIALIZED" } else { "MATERIALIZED" });
    q.push(" (SELECT id, last_name, first_name, clubs FROM documents.signing WHERE ");
    q.push(column).push(" @> ARRAY[").push_bind(rule.code).push("]");
    if let Some(at) = &at {
        q.push(" AND clubs && ").push_bind(at.clone());
    }
    if let Some((last, first, id)) = line {
        q.push(" AND (last_name, first_name, id) > (").push_bind(last).push(", ").push_bind(first).push(", ").push_bind(id).push(")");
    }
    // Each word by itself, so that an index can find it.
    for word in &words {
        q.push(" AND (last_name LIKE ").push_bind(word.clone()).push(" OR first_name LIKE ").push_bind(word.clone()).push(")");
    }
    q.push("), s AS (SELECT * FROM hit ORDER BY last_name, first_name, id LIMIT ").push_bind(limit + 1);
    q.push(
        ") SELECT p.id, p.first_name || ' ' || p.last_name AS name, p.birth_date, s.last_name, s.first_name,
             (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS email,
             (SELECT name FROM platform.club WHERE id = ANY(s.clubs)",
    );
    if let Some(at) = &at {
        q.push(" AND id = ANY(").push_bind(at.clone()).push(")");
    }
    q.push(" ORDER BY name LIMIT 1) AS club FROM s JOIN people.person p ON p.id = s.id ORDER BY s.last_name, s.first_name, s.id");
    let mut rows: Vec<RulePerson> = q.build_query_as().fetch_all(&mut *db).await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = match rows.last().filter(|_| more) {
        Some(r) => Some(BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&(&r.last_name, &r.first_name, r.id))?)),
        None => None,
    };
    let total = if first && words.is_empty() {
        let count: i64 = sqlx::query_scalar(fixed(format!(
            "SELECT coalesce(sum({column}), 0)::bigint FROM documents.rule_tally WHERE code = $1 AND ($2::uuid[] IS NULL OR clubs && $2)"
        )))
        .bind(rule.code)
        .bind(clubs)
        .fetch_one(&mut *db)
        .await?;
        Some(ListTotal { count, exact: !rule.counting })
    } else {
        None
    };
    Ok(Json(RulePeople { document: rule.document, rows, next, total }))
}

/// Find a document or form that people sign.
#[utoipa::path(get, path = "/v1/find/texts", operation_id = "findTexts", tag = "Documents", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find_texts(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    caller.need_any(&["documents.read"])?;
    let rows: Vec<Choice> = sqlx::query_as(
        "SELECT t.id, t.name, NULL::text AS number, CASE t.kind WHEN 'form' THEN 'Form' ELSE coalesce('Version ' || v.number, 'Not published') END AS detail, NULL::text AS state,
           CASE WHEN v.number IS NULL THEN 'It has to be published before a rule can be.' END AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason
         FROM documents.template t LEFT JOIN documents.template_version v ON v.id = documents.live_version(t.id, platform.today(NULL))
         WHERE t.kind IN ('waiver', 'contract', 'form') AND CASE WHEN $1::uuid[] IS NULL THEN t.retired_at IS NULL ELSE t.id = ANY($1) END AND lower(t.name) LIKE ALL ($2::text[])
         ORDER BY lower(t.name), t.id LIMIT $3",
    )
    .bind(q.ids()?)
    .bind(q.words())
    .bind(q.limit() + 1)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ChoiceList::new(rows, q.limit())))
}
