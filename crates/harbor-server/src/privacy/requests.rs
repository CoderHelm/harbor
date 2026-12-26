//! What people ask about their own data: written down with the day it came in and the day the answer is due.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{ids, limits};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::{fixed, today};
use crate::developer::door::Member;
use crate::developer::me;
use crate::error::{Error, Problem, Result};
use crate::keeping::words;
use crate::privacy::kept_back::findable;

const KINDS: &[&str] = &["copy", "correct", "erase", "restrict", "object", "consent", "complaint"];
const WAYS: &[&str] = &["email", "letter", "phone", "desk"];

#[derive(Serialize, FromRow, ToSchema)]
pub struct PrivacyRequest {
    pub id: Uuid,
    /// Empty when it is about somebody who is not in Harbor.
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// The guardian who asked for a child.
    pub asked_by: Option<String>,
    /// Who wrote, when they are not in Harbor.
    pub asker: Option<String>,
    /// `copy`, `correct`, `erase`, `restrict`, `object`, `consent` or `complaint`.
    pub kind: String,
    pub what: String,
    /// `email`, `letter`, `phone`, `desk` or `own_page`.
    pub came_by: String,
    pub came_in: NaiveDate,
    /// Empty while the club waits for proof of who they are.
    pub due_on: Option<NaiveDate>,
    pub late: bool,
    pub proof_asked_on: Option<NaiveDate>,
    pub proven_on: Option<NaiveDate>,
    pub proven_how: Option<String>,
    pub longer_why: Option<String>,
    pub longer_told_on: Option<NaiveDate>,
    pub handled_by_id: Option<Uuid>,
    pub handled_by: Option<String>,
    /// `open`, `done` or `refused`.
    pub state: String,
    pub answer: Option<String>,
    pub answered_on: Option<NaiveDate>,
    pub written_by: Option<String>,
    /// Another system still runs this person, so part of it has to be done there. The time does not stop for that.
    pub runs_there: bool,
    pub version: i32,
    pub created_at: DateTime<Utc>,
}

const ROWS: &str = "SELECT x.*, coalesce(x.state = 'open' AND x.due_on < platform.today(NULL), false) AS late FROM (
  SELECT r.id, r.person_id, p.first_name || ' ' || p.last_name AS person, g.first_name || ' ' || g.last_name AS asked_by, r.asker, r.kind, r.what, r.came_by, r.came_in,
    CASE WHEN r.proof_asked_on IS NOT NULL AND r.proven_on IS NULL THEN NULL
      ELSE privacy.due_on(r.kind, r.came_in, coalesce(r.proven_on - r.proof_asked_on, 0), r.longer_told_on IS NOT NULL) END AS due_on,
    r.proof_asked_on, r.proven_on, r.proven_how, r.longer_why, r.longer_told_on, r.handled_by AS handled_by_id, u.name AS handled_by, r.state, r.answer, r.answered_on,
    r.made_by->>'name' AS written_by, coalesce(r.state = 'open' AND platform.person_runner(r.person_id, 'people') = 'there', false) AS runs_there, r.version, r.created_at
  FROM privacy.request r LEFT JOIN people.person p ON p.id = r.person_id LEFT JOIN people.person g ON g.id = r.asked_by_id LEFT JOIN platform.staff_user u ON u.id = r.handled_by) x";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<PrivacyRequest> {
    let row = sqlx::query_as(fixed(format!("{ROWS} WHERE x.id = $1"))).bind(id).fetch_optional(db).await?;
    row.ok_or_else(|| Error::not_found("request"))
}

pub async fn of(db: &mut PgConnection, people: &[Uuid]) -> Result<Vec<PrivacyRequest>> {
    Ok(sqlx::query_as(fixed(format!("{ROWS} WHERE x.person_id = ANY($1) ORDER BY x.came_in DESC, x.id DESC"))).bind(people).fetch_all(db).await?)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RequestFind {
    /// `open` or `closed`. Leave out for `open`.
    pub state: Option<String>,
    /// Part of the name of the person, or of whoever wrote.
    pub search: Option<String>,
    /// One kind only.
    pub kind: Option<String>,
    /// How many to pass over. A page has 100.
    pub skip: Option<u32>,
}

/// Requests about personal data, 100 at a time. The one that is due first comes first.
#[utoipa::path(get, path = "/v1/privacy-requests", operation_id = "listPrivacyRequests", tag = "Privacy", params(RequestFind), responses((status = 200, body = Vec<PrivacyRequest>)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<RequestFind>) -> Result<Json<Vec<PrivacyRequest>>> {
    caller.need("settings.manage")?;
    let closed = match q.state.as_deref() {
        None | Some("open") => false,
        Some("closed") => true,
        Some(_) => return Err(Error::invalid("state", "Use open or closed.")),
    };
    let order = if closed { "x.answered_on DESC, x.id DESC" } else { "x.due_on NULLS LAST, x.id" };
    let findable = findable("x.person_id");
    let search = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
    let sql = format!(
        "{ROWS} WHERE (x.state <> 'open') = $1 AND ($2::text IS NULL OR {findable}strpos(lower(concat_ws(' ', x.person, x.asked_by, x.asker)), $2) > 0)
           AND ($3::text IS NULL OR x.kind = $3) ORDER BY {order} LIMIT 100 OFFSET $4"
    );
    let rows = sqlx::query_as(fixed(sql)).bind(closed).bind(search).bind(q.kind).bind(i64::from(q.skip.unwrap_or(0))).fetch_all(&app.pool).await?;
    Ok(Json(rows))
}

#[utoipa::path(get, path = "/v1/privacy-requests/{id}", operation_id = "readPrivacyRequest", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 200, body = PrivacyRequest), (status = 404, body = Problem)))]
/// One request.
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PrivacyRequest>> {
    caller.need("settings.manage")?;
    Ok(Json(one(&mut *app.pool.acquire().await?, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPrivacyRequest {
    /// Leave out when the club does not know them, and write who it was in `asker`.
    pub person_id: Option<Uuid>,
    pub asker: Option<String>,
    /// `copy`, `correct`, `erase`, `restrict`, `object`, `consent` or `complaint`.
    pub kind: String,
    /// What they ask for, in their words.
    pub what: String,
    /// `email`, `letter`, `phone` or `desk`.
    pub came_by: String,
    /// The day it reached the club, not the day somebody read it.
    pub came_in: NaiveDate,
    /// They want no more news or offers. That holds at once.
    #[serde(default)]
    pub no_news: bool,
}

struct New<'a> {
    person: Option<Uuid>,
    asked_by: Option<Uuid>,
    asker: Option<&'a str>,
    kind: &'a str,
    what: &'a str,
    came_by: &'a str,
    came_in: NaiveDate,
}

async fn write(tx: &mut PgConnection, actor: &Value, new: New<'_>) -> Result<PrivacyRequest> {
    if !KINDS.contains(&new.kind) {
        return Err(Error::invalid("kind", "Say what they ask for."));
    }
    let what = words("what", new.what, "Write what they ask for.")?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO privacy.request (id, person_id, asked_by_id, asker, kind, what, came_by, came_in, made_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(new.person)
    .bind(new.asked_by)
    .bind(new.asker)
    .bind(new.kind)
    .bind(what)
    .bind(new.came_by)
    .bind(new.came_in)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    // What they wrote stays on the request, and out of the log.
    audit(
        tx,
        actor,
        "privacy_request.added",
        ("privacy_request", id),
        new.person,
        None,
        Some(json!({ "kind": new.kind, "came_by": new.came_by, "came_in": new.came_in })),
    )
    .await?;
    event(tx, actor, "privacy_request.added", ("privacy_request", id), 1, json!({ "person_id": new.person, "kind": new.kind })).await?;
    one(tx, id).await
}

/// Write down a request that came by email, by letter, by phone or at the desk.
#[utoipa::path(post, path = "/v1/privacy-requests", operation_id = "addPrivacyRequest", tag = "Privacy", request_body = NewPrivacyRequest,
    responses((status = 201, body = PrivacyRequest), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewPrivacyRequest>) -> Result<Answer> {
    caller.need_any(&["people.write"])?;
    if !WAYS.contains(&body.came_by.as_str()) {
        return Err(Error::invalid("came_by", "Say how it reached you."));
    }
    let asker = body.asker.as_deref().map(str::trim).filter(|a| !a.is_empty());
    if body.person_id.is_none() && asker.is_none() {
        return Err(Error::invalid("asker", "Find them, or write who they are."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/privacy-requests");
    let tx = &mut change.tx;
    if body.came_in > today(tx, None).await? {
        return Err(Error::invalid("came_in", "This day is still to come."));
    }
    let person = match body.person_id {
        Some(id) => Some(crate::people::seen(tx, &caller, "people.write", id).await?),
        None => None,
    };
    let actor = caller.actor();
    let new = New {
        person,
        asked_by: None,
        asker: asker.filter(|_| person.is_none()),
        kind: &body.kind,
        what: &body.what,
        came_by: &body.came_by,
        came_in: body.came_in,
    };
    let made = write(tx, &actor, new).await?;
    if let (true, Some(person)) = (body.no_news, person) {
        limits::no_news(tx, &actor, person, "They asked for it").await?;
    }
    change.finish(&app, Answer::new(StatusCode::CREATED, made.version, &made)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RequestChange {
    /// The day the club asked for proof of who they are. The due day waits from then on.
    pub proof_asked_on: Option<NaiveDate>,
    /// The day the proof came.
    pub proven_on: Option<NaiveDate>,
    /// Such as "Showed an identity card at the desk". Keep no copy of it.
    pub proven_how: Option<String>,
    pub handled_by_id: Option<Uuid>,
    /// It belongs to this person. Can be set once, when nobody was named.
    pub person_id: Option<Uuid>,
}

async fn open(tx: &mut PgConnection, id: Uuid, expected: i32) -> Result<PrivacyRequest> {
    sqlx::query("SELECT 1 FROM privacy.request WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    let was = one(tx, id).await?;
    if was.version != expected {
        return Err(Error::stale());
    }
    if was.state != "open" {
        return Err(Error::conflict("This request is answered already."));
    }
    Ok(was)
}

/// Note who they are, how that was checked, and who looks after the request.
#[utoipa::path(put, path = "/v1/privacy-requests/{id}", operation_id = "changePrivacyRequest", tag = "Privacy", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RequestChange,
    responses((status = 200, body = PrivacyRequest), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<RequestChange>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let expected = expected_version(&headers)?;
    let how = body.proven_how.as_deref().map(str::trim).filter(|h| !h.is_empty());
    if body.proven_on.is_some() && how.is_none() {
        return Err(Error::invalid("proven_how", "Say how you know who they are."));
    }
    if body.proven_on.is_some() && body.proof_asked_on.is_some() && body.proven_on < body.proof_asked_on {
        return Err(Error::invalid("proven_on", "This is before the day you asked."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/privacy-requests/{id} {expected}"));
    let tx = &mut change.tx;
    let was = open(tx, id, expected).await?;
    let now = today(tx, None).await?;
    if [body.proof_asked_on, body.proven_on].into_iter().flatten().any(|d| d > now || d < was.came_in) {
        return Err(Error::invalid("proof_asked_on", "Choose a day between the day it came in and today."));
    }
    if was.person_id.is_some() && body.person_id.is_some() && was.person_id != body.person_id {
        return Err(Error::conflict("This request is about another person."));
    }
    let person = match (was.person_id, body.person_id) {
        (None, Some(person)) => Some(crate::people::seen(tx, &caller, "people.write", person).await?),
        (was, _) => was,
    };
    if let Some(staff) = body.handled_by_id {
        let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.staff_user WHERE id = $1 AND disabled_at IS NULL)")
            .bind(staff)
            .fetch_one(&mut **tx)
            .await?;
        if !there {
            return Err(Error::invalid("handled_by_id", "Choose a member of staff."));
        }
    }
    sqlx::query(
        "UPDATE privacy.request SET proof_asked_on = $2, proven_on = $3, proven_how = $4, handled_by = $5, person_id = $6, asker = CASE WHEN $6 IS NULL THEN asker END, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(body.proof_asked_on)
    .bind(body.proven_on)
    .bind(how)
    .bind(body.handled_by_id)
    .bind(person)
    .execute(&mut **tx)
    .await?;
    let now = one(tx, id).await?;
    let line = json!({ "proof_asked_on": now.proof_asked_on, "proven_on": now.proven_on, "handled_by": now.handled_by, "due_on": now.due_on });
    let actor = caller.actor();
    audit(tx, &actor, "privacy_request.changed", ("privacy_request", id), now.person_id, None, Some(line)).await?;
    event(tx, &actor, "privacy_request.changed", ("privacy_request", id), now.version, json!({ "person_id": now.person_id })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Longer {
    /// Why it takes longer. Only because it is hard, or because they sent many requests.
    pub why: String,
    /// The day you told them, with the reason.
    pub told_on: NaiveDate,
}

/// Take two months more. The person has to be told, with the reason, within the first month.
#[utoipa::path(post, path = "/v1/privacy-requests/{id}/longer", operation_id = "extendPrivacyRequest", tag = "Privacy", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = Longer,
    responses((status = 200, body = PrivacyRequest), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn longer(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<Longer>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let expected = expected_version(&headers)?;
    let why = words("why", &body.why, "Say why it takes longer.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/privacy-requests/{id}/longer {expected}"));
    let tx = &mut change.tx;
    let was = open(tx, id, expected).await?;
    if was.kind == "complaint" {
        return Err(Error::conflict("A complaint has to be confirmed within 30 days. That cannot be made longer."));
    }
    if was.longer_told_on.is_some() {
        return Err(Error::conflict("This request has its two months more already."));
    }
    let Some(due) = was.due_on else { return Err(Error::conflict("Wait for the proof of who they are first.")) };
    if body.told_on > today(tx, None).await? || body.told_on < was.came_in {
        return Err(Error::invalid("told_on", "Choose the day you told them."));
    }
    if body.told_on > due {
        return Err(Error::conflict("They had to be told before the first month was over."));
    }
    sqlx::query("UPDATE privacy.request SET longer_why = $2, longer_told_on = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(why)
        .bind(body.told_on)
        .execute(&mut **tx)
        .await?;
    let now = one(tx, id).await?;
    let actor = caller.actor();
    audit(
        tx,
        &actor,
        "privacy_request.extended",
        ("privacy_request", id),
        now.person_id,
        None,
        Some(json!({ "told_on": now.longer_told_on, "due_on": now.due_on })),
    )
    .await?;
    event(tx, &actor, "privacy_request.changed", ("privacy_request", id), now.version, json!({ "person_id": now.person_id })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RequestAnswer {
    /// `done` or `refused`.
    pub state: String,
    /// What you told them. When you refuse: the reason, and that they can complain to the authority or go to court.
    pub answer: String,
    pub answered_on: NaiveDate,
}

/// Close a request with the answer the person got.
#[utoipa::path(post, path = "/v1/privacy-requests/{id}/answer", operation_id = "answerPrivacyRequest", tag = "Privacy", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RequestAnswer,
    responses((status = 200, body = PrivacyRequest), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<RequestAnswer>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let expected = expected_version(&headers)?;
    if !["done", "refused"].contains(&body.state.as_str()) {
        return Err(Error::invalid("state", "Say whether it is done or refused."));
    }
    let said = words("answer", &body.answer, "Write what you told them.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/privacy-requests/{id}/answer {expected}"));
    let tx = &mut change.tx;
    let was = open(tx, id, expected).await?;
    if body.answered_on > today(tx, None).await? || body.answered_on < was.came_in {
        return Err(Error::invalid("answered_on", "Choose the day they got the answer."));
    }
    let actor = caller.actor();
    sqlx::query(
        "UPDATE privacy.request SET state = $2, answer = $3, answered_on = $4, closed_by = $5, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&body.state)
    .bind(said)
    .bind(body.answered_on)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    let now = one(tx, id).await?;
    audit(
        tx,
        &actor,
        "privacy_request.answered",
        ("privacy_request", id),
        now.person_id,
        None,
        Some(json!({ "state": now.state, "answered_on": now.answered_on })),
    )
    .await?;
    event(tx, &actor, "privacy_request.answered", ("privacy_request", id), now.version, json!({ "person_id": now.person_id, "state": now.state })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

// --------------------------------------------------------------- by the member

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MyPrivacyAsk {
    /// A child whose guardian you are. Leave out for yourself.
    pub person_id: Option<Uuid>,
    /// `copy`, `correct`, `erase`, `restrict`, `object`, `consent` or `complaint`.
    pub kind: String,
    #[schema(example = "Please send me everything you hold about me")]
    pub what: String,
    /// No more news or offers. That holds at once.
    #[serde(default)]
    pub no_news: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MyPrivacyRequest {
    pub id: Uuid,
    pub person_id: Uuid,
    pub kind: String,
    pub what: String,
    pub came_in: NaiveDate,
    /// The latest day the club answers. Null while it waits for proof of who you are.
    pub due_on: Option<NaiveDate>,
    /// `open`, `done` or `refused`.
    pub state: String,
    pub answer: Option<String>,
    pub answered_on: Option<NaiveDate>,
}

fn mine(r: PrivacyRequest) -> Option<MyPrivacyRequest> {
    let PrivacyRequest { id, person_id, kind, what, came_in, due_on, state, answer, answered_on, .. } = r;
    Some(MyPrivacyRequest { id, person_id: person_id?, kind, what, came_in, due_on, state, answer, answered_on })
}

/// The member themselves, or a child whose guardian they are and where staff noted how they know.
async fn asks_for(db: &mut PgConnection, me: &Member, person: Option<Uuid>) -> Result<Uuid> {
    match person.filter(|p| *p != me.id) {
        None => {
            let too_young: bool = sqlx::query_scalar(
                "SELECT coalesce(p.birth_date > platform.today(NULL) - make_interval(years => (SELECT child_age FROM privacy.setting)), false) FROM people.person p WHERE p.id = $1",
            )
            .bind(me.id)
            .fetch_one(db)
            .await?;
            if too_young { Err(Error::forbidden("Ask a parent or guardian to do this for you.")) } else { Ok(me.id) }
        }
        Some(child) => {
            // The same answer whether there is such a person or not.
            me::may(&mut *db, me, child, "sign_for").await?;
            let proven: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM people.relationship r JOIN documents.right_proof x ON x.relationship_id = r.id WHERE r.from_person_id = $1 AND r.to_person_id = $2 AND 'sign_for' = ANY(r.rights))",
            )
            .bind(me.id)
            .bind(child)
            .fetch_one(db)
            .await?;
            if proven { Ok(child) } else { Err(Error::conflict("Ask the club first to note that you may act for this child.")) }
        }
    }
}

/// Your own requests about your data, and those for a child.
#[utoipa::path(get, path = "/v1/me/privacy-requests", operation_id = "listMyPrivacyRequests", tag = "Me", responses((status = 200, body = [MyPrivacyRequest]), (status = 401, body = Problem)))]
pub async fn my_list(State(app): State<App>, me: Member) -> Result<Json<Vec<MyPrivacyRequest>>> {
    me.asks("profile")?;
    let mut db = app.pool.acquire().await?;
    let mut people = ids(&mut db, me.id).await?;
    people.extend(me::acts_for(&mut db, &me, "sign_for").await?);
    Ok(Json(of(&mut db, &people).await?.into_iter().filter_map(mine).collect()))
}

/// Ask for a copy of your data, a correction, that it is erased or not used, or take something back that you agreed to.
#[utoipa::path(post, path = "/v1/me/privacy-requests", operation_id = "askAboutMyData", tag = "Me", request_body = MyPrivacyAsk,
    responses((status = 201, body = MyPrivacyRequest), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn my_ask(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<MyPrivacyAsk>) -> Result<Answer> {
    me.asks("profile")?;
    let mut change = me::begun!(app, me, headers, &body, "POST /v1/me/privacy-requests");
    let tx = &mut change.tx;
    let person = asks_for(tx, &me, body.person_id).await?;
    let came_in = today(tx, None).await?;
    // Whoever signed in has shown who they are.
    let actor = me.actor();
    let new = New {
        person: Some(person),
        asked_by: (person != me.id).then_some(me.id),
        asker: None,
        kind: &body.kind,
        what: &body.what,
        came_by: "own_page",
        came_in,
    };
    let again: i64 = sqlx::query_scalar("SELECT count(*) FROM privacy.request WHERE person_id = $1 AND kind = $2 AND state = 'open' AND came_by = 'own_page'")
        .bind(person)
        .bind(&body.kind)
        .fetch_one(&mut **tx)
        .await?;
    if again >= 3 {
        return Err(Error::conflict("The club has this request already and will answer it."));
    }
    let made = write(tx, &actor, new).await?;
    if body.no_news {
        limits::no_news(tx, &actor, person, "They asked for it on their own page").await?;
    }
    let made = mine(made).ok_or_else(|| Error::not_found("request"))?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}
