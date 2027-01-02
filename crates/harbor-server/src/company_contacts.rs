//! Who speaks for a company: who books, who signs, who gets the bills and who is there on the day.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::change::{self, Answer, Begin, audit, event};
use crate::companies::SEEN_BY;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

/// What a contact can do for a company, with the word for it.
const ROLES: [(&str, &str); 4] = [("books", "books"), ("signs", "signs"), ("bills", "gets the bills"), ("on_site", "is there on the day")];

#[derive(Serialize, FromRow, ToSchema)]
pub struct CompanyContact {
    pub id: Uuid,
    pub version: i32,
    pub person_id: Uuid,
    pub name: String,
    /// Where messages go. Null when no email address is on file.
    pub email: Option<String>,
    /// Any of `books`, `signs`, `bills` and `on_site`. Bills go to one contact of a company at most.
    pub roles: Vec<String>,
}

async fn all(db: &mut PgConnection, company: Uuid, clubs: &Option<Vec<Uuid>>) -> Result<Vec<CompanyContact>> {
    Ok(sqlx::query_as(
        "SELECT k.id, k.version, k.person_id, p.first_name || ' ' || p.last_name AS name, k.roles,
           (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS email
         FROM people.company_contact k JOIN people.person p ON p.id = k.person_id
         WHERE k.company_id = $1 AND k.ended_at IS NULL AND people.at_clubs(k.person_id, $2) ORDER BY 'books' = ANY (k.roles) DESC, lower(p.last_name), lower(p.first_name), k.id",
    )
    .bind(company)
    .bind(clubs)
    .fetch_all(db)
    .await?)
}

async fn company(db: &mut PgConnection, id: Uuid) -> Result<String> {
    sqlx::query_scalar("SELECT name FROM people.company WHERE id = $1").bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("company"))
}

/// The contacts of a company, first those who book.
#[utoipa::path(get, path = "/v1/companies/{id}/contacts", operation_id = "listCompanyContacts", tag = "Companies", params(("id" = Uuid, Path)),
    responses((status = 200, body = [CompanyContact]), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<CompanyContact>>> {
    let clubs = overlap(caller.clubs("people.read")?, caller.clubs_of(SEEN_BY)?);
    let mut db = app.pool.acquire().await?;
    company(&mut db, id).await?;
    Ok(Json(all(&mut db, id, &clubs).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewCompanyContact {
    /// An adult who is in Harbor.
    pub person_id: Uuid,
    pub roles: Vec<String>,
    /// Say that the person is an adult, where Harbor does not know.
    #[serde(default)]
    pub adult: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CompanyContactRoles {
    pub roles: Vec<String>,
}

/// Each role once, in the order they are listed.
fn roles(asked: &[String]) -> Result<Vec<&'static str>> {
    if asked.is_empty() || asked.iter().any(|r| !ROLES.iter().any(|(role, _)| role == r)) {
        return Err(Error::invalid("roles", "Choose at least one thing this contact does."));
    }
    Ok(ROLES.iter().map(|(role, _)| *role).filter(|role| asked.iter().any(|r| r == role)).collect())
}

fn in_words(roles: &[&str]) -> String {
    ROLES.iter().filter(|(role, _)| roles.contains(role)).map(|(_, word)| *word).collect::<Vec<_>>().join(", ")
}

fn once(e: sqlx::Error) -> Error {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some("contact_once") => Error::invalid("person_id", "This person is a contact already."),
        Some("contact_bills") => Error::invalid("roles", "Another contact gets the bills. Change that one first."),
        _ => e.into(),
    }
}

fn may(caller: &Caller) -> Result<()> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")
}

async fn note(db: &mut PgConnection, actor: &Value, what: &str, company: Uuid, person: Uuid, title: &str, says: String) -> Result<()> {
    audit(db, actor, what, ("company", company), Some(person), None, Some(json!({ "title": title, "says": says }))).await?;
    let (version,): (i32,) = sqlx::query_as("UPDATE people.company SET version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
        .bind(company)
        .fetch_one(&mut *db)
        .await?;
    event(db, actor, "company.changed", ("company", company), version, json!({ "person_id": person })).await
}

/// Add a contact to a company. Only a person can.
#[utoipa::path(post, path = "/v1/companies/{id}/contacts", operation_id = "addCompanyContact", tag = "Companies", params(("id" = Uuid, Path)), request_body = NewCompanyContact,
    responses((status = 201, body = [CompanyContact]), (status = 404, body = Problem), (status = 409, description = "It is not known whether the person is an adult", body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewCompanyContact>) -> Result<Answer> {
    may(&caller)?;
    let Json(body) = body?;
    let roles = roles(&body.roles)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/companies/{id}/contacts")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let name = company(tx, id).await?;
    let person = people::seen(tx, &caller, "people.write", body.person_id).await.map_err(people::no_such("person_id"))?;
    let (who, adult, known): (String, bool, bool) = sqlx::query_as(
        "SELECT first_name || ' ' || last_name, people.is_adult(p), birth_date IS NOT NULL OR adult_said IS NOT NULL OR NOT people.is_adult(p) FROM people.person p WHERE id = $1",
    )
    .bind(person)
    .fetch_one(&mut **tx)
    .await?;
    if known && !adult {
        return Err(Error::invalid("person_id", format!("{who} is a child. Only an adult can be a contact.")));
    }
    if !known && !body.adult {
        return Err(Error::because(409, "adult_unknown", format!("Is {who} an adult? Only an adult can be a contact.")));
    }
    sqlx::query("INSERT INTO people.company_contact (id, company_id, person_id, roles) VALUES ($1, $2, $3, $4)")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(person)
        .bind(&roles)
        .execute(&mut **tx)
        .await
        .map_err(once)?;
    let adult = if known { "" } else { " Staff said that they are an adult." };
    note(tx, &caller.actor(), "company.contact_added", id, person, "Contact added", format!("{who} for {name}: {}.{adult}", in_words(&roles))).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &all(tx, id, &None).await?)?;
    change.finish(&app, answer).await
}

struct Its {
    company: Uuid,
    name: String,
    person: Uuid,
    who: String,
    version: i32,
}

async fn held(tx: &mut PgConnection, id: Uuid, expected: i32) -> Result<Its> {
    let row: Option<(Uuid, String, Uuid, String, i32, bool)> = sqlx::query_as(
        "SELECT k.company_id, c.name, k.person_id, p.first_name || ' ' || p.last_name, k.version, k.ended_at IS NOT NULL
         FROM people.company_contact k JOIN people.company c ON c.id = k.company_id JOIN people.person p ON p.id = k.person_id WHERE k.id = $1 FOR UPDATE OF k",
    )
    .bind(id)
    .fetch_optional(tx)
    .await?;
    let (company, name, person, who, version, ended) = row.ok_or_else(|| Error::not_found("contact"))?;
    if ended {
        return Err(Error::conflict(format!("{who} is no longer a contact.")));
    }
    if version != expected {
        return Err(Error::stale());
    }
    Ok(Its { company, name, person, who, version })
}

/// Change what a contact does for a company. Needs `If-Match`. Only a person can.
#[utoipa::path(patch, path = "/v1/company-contacts/{id}", operation_id = "changeCompanyContact", tag = "Companies", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = CompanyContactRoles,
    responses((status = 200, body = [CompanyContact]), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CompanyContactRoles>) -> Result<Answer> {
    may(&caller)?;
    let Json(body) = body?;
    let roles = roles(&body.roles)?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/company-contacts/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let its = held(tx, id, expected).await?;
    sqlx::query("UPDATE people.company_contact SET roles = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&roles)
        .execute(&mut **tx)
        .await
        .map_err(once)?;
    let says = format!("{} for {}: {}.", its.who, its.name, in_words(&roles));
    note(tx, &caller.actor(), "company.contact_changed", its.company, its.person, "Contact changed", says).await?;
    let answer = Answer::new(StatusCode::OK, its.version + 1, &all(tx, its.company, &None).await?)?;
    change.finish(&app, answer).await
}

/// Take a contact off a company. Needs `If-Match`. Their rentals stay, and need another contact to hear of changes. Only a person can.
#[utoipa::path(post, path = "/v1/company-contacts/{id}/end", operation_id = "endCompanyContact", tag = "Companies", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = [CompanyContact]), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    may(&caller)?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &json!({}), &format!("POST /v1/company-contacts/{id}/end {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let its = held(tx, id, expected).await?;
    sqlx::query("UPDATE people.company_contact SET ended_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    note(tx, &caller.actor(), "company.contact_ended", its.company, its.person, "Contact removed", format!("{} for {}.", its.who, its.name)).await?;
    let answer = Answer::new(StatusCode::OK, its.version + 1, &all(tx, its.company, &None).await?)?;
    change.finish(&app, answer).await
}
