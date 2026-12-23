//! What a person agreed to beside messages, in which words, and who said it for a child (Articles 7, 8 and 9).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ids;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result};
use crate::keeping::words;

const ABOUT: &[&str] = &["news", "health", "photo"];

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct ConsentWording {
    pub id: Uuid,
    /// `news`, `health` or `photo`.
    pub about: String,
    pub number: i32,
    pub words: String,
    pub made_by: Option<String>,
    pub made_at: DateTime<Utc>,
    /// The newest one, which people agree to now.
    pub now: bool,
}
const WORDINGS: &str = "SELECT w.id, w.about, w.number, w.words, w.made_by->>'name' AS made_by, w.made_at, w.number = (SELECT max(number) FROM privacy.wording WHERE about = w.about) AS now FROM privacy.wording w";

/// The words people agree to now.
pub async fn current(db: &mut PgConnection, about: &str) -> Result<Option<(Uuid, String)>> {
    Ok(sqlx::query_as("SELECT id, words FROM privacy.wording WHERE about = $1 ORDER BY number DESC LIMIT 1").bind(about).fetch_optional(db).await?)
}

/// The words people agree to, with every version before.
#[utoipa::path(get, path = "/v1/privacy/wordings", operation_id = "listWordings", tag = "Privacy", responses((status = 200, body = [ConsentWording])))]
pub async fn wordings(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ConsentWording>>> {
    caller.need_any(&["people.write"])?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{WORDINGS} ORDER BY w.about, w.number DESC"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewConsentWording {
    pub about: String,
    /// Plain words: what the club does, what for, and that it can be taken back.
    pub words: String,
}

/// Change the words from now on. Whoever agreed before keeps the words they agreed to.
#[utoipa::path(post, path = "/v1/privacy/wordings", operation_id = "addWording", tag = "Privacy", request_body = NewConsentWording,
    responses((status = 201, body = ConsentWording), (status = 422, body = Problem)))]
pub async fn add_wording(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewConsentWording>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    if !ABOUT.contains(&body.about.as_str()) {
        return Err(Error::invalid("about", "Choose news, health or photo."));
    }
    let text = words("words", &body.words, "Write what they agree to, in up to 1,000 characters.")?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/privacy/wordings");
    let tx = &mut change.tx;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key("the words people agree to")).execute(&mut **tx).await?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO privacy.wording (id, about, number, words, made_by) SELECT $1, $2, coalesce(max(number), 0) + 1, $3, $4 FROM privacy.wording WHERE about = $2")
        .bind(id)
        .bind(&body.about)
        .bind(&text)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let made: ConsentWording = sqlx::query_as(crate::db::fixed(format!("{WORDINGS} WHERE w.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    audit(tx, &actor, "wording.added", ("wording", id), None, None, Some(json!({ "about": made.about, "number": made.number, "words": made.words }))).await?;
    event(tx, &actor, "wording.added", ("wording", id), made.number, json!({ "about": made.about })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Agreed {
    pub id: Uuid,
    /// `health` or `photo`.
    pub about: String,
    pub agreed: bool,
    pub words: Option<String>,
    pub how: String,
    /// The parent or guardian who said it.
    pub given_by: Option<String>,
    pub noted_by: Option<String>,
    pub noted_at: DateTime<Utc>,
}

/// What a person agreed to beside messages. The newest line for each counts.
#[utoipa::path(get, path = "/v1/people/{id}/agreed", operation_id = "listAgreed", tag = "Privacy", params(("id" = Uuid, Path)), responses((status = 200, body = [Agreed]), (status = 404, body = Problem)))]
pub async fn agreed(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Agreed>>> {
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = crate::people::known_at(&mut db, id, &clubs).await?;
    let people = ids(&mut db, id).await?;
    Ok(Json(
        sqlx::query_as(
            "SELECT c.id, c.about, c.agreed, w.words, c.how, g.first_name || ' ' || g.last_name AS given_by, c.actor->>'name' AS noted_by, c.created_at AS noted_at
             FROM privacy.consent c LEFT JOIN privacy.wording w ON w.id = c.wording_id LEFT JOIN people.person g ON g.id = c.given_by_id WHERE c.person_id = ANY($1) ORDER BY c.id DESC",
        )
        .bind(people)
        .fetch_all(&mut *db)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewAgreed {
    /// `health` or `photo`.
    pub about: String,
    pub agreed: bool,
    /// How they said so, such as "Said at the desk".
    pub how: String,
    /// The parent or guardian, for a child below the age the club set.
    pub given_by_id: Option<Uuid>,
}

pub struct Said<'a> {
    pub person: Uuid,
    pub about: &'a str,
    pub agreed: bool,
    pub how: &'a str,
    pub given_by: Option<Uuid>,
}

/// Writes down a yes or a no with the words of today. A no about health deletes the answers there are.
pub async fn note(tx: &mut PgConnection, actor: &Value, said: Said<'_>) -> Result<Uuid> {
    let wording = current(tx, said.about).await?;
    if said.agreed && wording.is_none() {
        return Err(Error::conflict("Write the words they agree to first, under Settings, Privacy."));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO privacy.consent (id, person_id, about, agreed, wording_id, how, given_by_id, actor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(id)
        .bind(said.person)
        .bind(said.about)
        .bind(said.agreed)
        .bind(wording.map(|w| w.0))
        .bind(said.how)
        .bind(said.given_by)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    let gone: i64 = if said.about == "health" && !said.agreed {
        sqlx::query_scalar("SELECT privacy.forget_health($1)").bind(said.person).fetch_one(&mut *tx).await?
    } else {
        0
    };
    let action = if said.agreed { "consent.given" } else { "consent.refused" };
    audit(tx, actor, action, ("consent", id), Some(said.person), None, Some(json!({ "about": said.about, "answers_deleted": gone }))).await?;
    event(tx, actor, "person.consent_noted", ("person", said.person), 1, json!({ "consent_id": id })).await?;
    Ok(id)
}

/// Write down that somebody agrees, or takes it back. Taking back consent for health answers deletes the answers.
#[utoipa::path(post, path = "/v1/people/{id}/agreed", operation_id = "noteAgreed", tag = "Privacy", params(("id" = Uuid, Path)), request_body = NewAgreed,
    responses((status = 201, body = Agreed), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewAgreed>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    if !["health", "photo"].contains(&body.about.as_str()) {
        return Err(Error::invalid("about", "Choose health or photo."));
    }
    let how = words("how", &body.how, "Say how they told you.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/agreed"));
    let tx = &mut change.tx;
    let id = crate::people::known_at(tx, id, &clubs).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    if body.agreed {
        // The age differs by country, so the club sets it. Without a birth date staff say whether it is a child.
        let child: bool = sqlx::query_scalar(
            "SELECT coalesce(p.birth_date > platform.today(NULL) - make_interval(years => (SELECT child_age FROM privacy.setting)), NOT people.is_adult(p)) FROM people.person p WHERE p.id = $1",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        match body.given_by_id {
            None if child => return Err(Error::invalid("given_by_id", "Choose the parent or guardian who agreed.")),
            Some(by) if !crate::keeping::signers(tx, id).await?.iter().any(|s| s.person_id == by) => {
                return Err(Error::invalid("given_by_id", "This person has no right to sign for them."));
            }
            _ => {}
        }
    }
    let actor = caller.actor();
    let made = note(tx, &actor, Said { person: id, about: &body.about, agreed: body.agreed, how: &how, given_by: body.given_by_id }).await?;
    let made: Agreed = sqlx::query_as(
        "SELECT c.id, c.about, c.agreed, w.words, c.how, g.first_name || ' ' || g.last_name AS given_by, c.actor->>'name' AS noted_by, c.created_at AS noted_at
         FROM privacy.consent c LEFT JOIN privacy.wording w ON w.id = c.wording_id LEFT JOIN people.person g ON g.id = c.given_by_id WHERE c.id = $1",
    )
    .bind(made)
    .fetch_one(&mut **tx)
    .await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}
