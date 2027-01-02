//! Companies that help pay for their people: what was agreed, and who is on their list.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::changes;
use crate::people;

#[derive(Serialize, FromRow, ToSchema)]
pub struct CompanyRow {
    pub id: Uuid,
    pub version: i32,
    pub name: String,
    /// `company`, `school`, `club`, `public` for a public body, or `other`.
    pub sort: String,
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
    /// People on its list now.
    pub employees: i64,
    /// Of those, the ones who are in Harbor.
    pub members: i64,
    /// Memberships it helps to pay today.
    pub shares: i64,
    /// Agreements that hold today or are still to begin.
    pub agreements: i64,
}

/// Who sees what a company pays for its people: whoever changes memberships, and whoever sees the billing.
pub(crate) const SEEN_BY: &[&str] = &["memberships.write", "billing.read"];

/// `$1` holds the clubs whose people and memberships are counted. A company itself has no club: what it agreed holds until
/// the last day is over at every club, while what it pays for a membership goes by the day at that club.
const ROWS: &str = "WITH day AS MATERIALIZED (SELECT id, platform.today(id) AS today FROM platform.club)
  SELECT c.id, c.version, c.name, c.sort, c.contact_name, c.contact_email,
    (SELECT count(*) FROM people.company_employee WHERE company_id = c.id AND left_on IS NULL AND people.at_clubs(person_id, $1)) AS employees,
    (SELECT count(*) FROM people.company_employee WHERE company_id = c.id AND left_on IS NULL AND person_id IS NOT NULL AND people.at_clubs(person_id, $1)) AS members,
    (SELECT count(*) FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id JOIN day ON day.id = m.club_id WHERE s.company_id = c.id AND m.state <> 'ended' AND ($1::uuid[] IS NULL OR m.club_id = ANY($1))
       AND s.starts_on <= day.today AND (s.ends_on IS NULL OR s.ends_on >= day.today)) AS shares,
    (SELECT count(*) FROM people.company_agreement WHERE company_id = c.id AND (ends_on IS NULL OR ends_on >= (SELECT platform.today(NULL)))) AS agreements
  FROM people.company c";

#[derive(Serialize, FromRow, ToSchema)]
pub struct Agreement {
    pub id: Uuid,
    pub version: i32,
    pub name: String,
    pub who_qualifies: String,
    pub plan_id: Option<Uuid>,
    /// None is any plan.
    pub plan: Option<String>,
    /// The part it pays, in hundredths of a percent.
    pub basis_points: i32,
    /// How many memberships of family it helps to pay for each employee.
    pub family_allowed: i32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    /// Memberships under it today.
    pub used_by: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Employee {
    pub id: Uuid,
    pub version: i32,
    /// None when they are not in Harbor yet.
    pub person_id: Option<Uuid>,
    pub name: String,
    pub email: Option<String>,
    pub number: Option<String>,
    pub added_on: NaiveDate,
    /// The plan the company helps to pay for them.
    pub plan: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Company {
    #[serde(flatten)]
    pub about: CompanyRow,
    pub agreements_list: Vec<Agreement>,
    pub people: Vec<Employee>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FindCompany {
    pub search: Option<String>,
    /// Only companies this person, or someone in their household, works for.
    pub person_id: Option<Uuid>,
}

#[utoipa::path(get, path = "/v1/companies", operation_id = "listCompanies", tag = "Companies", params(FindCompany), responses((status = 200, body = [CompanyRow])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<FindCompany>) -> Result<Json<Vec<CompanyRow>>> {
    let clubs = overlap(caller.clubs("people.read")?, caller.clubs_of(SEEN_BY)?);
    let mut db = app.pool.acquire().await?;
    let person = match q.person_id {
        Some(id) => Some(people::known_at(&mut db, id, &clubs).await?),
        None => None,
    };
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let sql = format!(
        "{ROWS} WHERE ($2::text IS NULL OR strpos(lower(c.name), $2) > 0) AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM people.company_employee e WHERE e.company_id = c.id AND e.left_on IS NULL
           AND (e.person_id = $3 OR e.person_id IN (SELECT them.person_id FROM people.household_member me JOIN people.household_member them ON them.household_id = me.household_id AND them.left_on IS NULL
             WHERE me.person_id = $3 AND me.left_on IS NULL)))) ORDER BY lower(c.name) LIMIT 500"
    );
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(clubs).bind(search).bind(person).fetch_all(&mut *db).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OfferedAgreement {
    pub id: Uuid,
    pub name: String,
    pub company_id: Uuid,
    pub company: String,
    /// None is any plan.
    pub plan_id: Option<Uuid>,
    /// The part it pays, in hundredths of a percent.
    pub basis_points: i32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
}

/// The agreements one person may use, through their own work or that of somebody in their household. Without the ones that are over.
#[utoipa::path(get, path = "/v1/people/{id}/company-agreements", operation_id = "listCompanyAgreements", tag = "Companies", params(("id" = Uuid, Path)),
    responses((status = 200, body = [OfferedAgreement]), (status = 404, body = Problem)))]
pub async fn offered(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<OfferedAgreement>>> {
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    let all = sqlx::query_as(
        "SELECT a.id, a.name, c.id AS company_id, c.name AS company, a.plan_id, a.basis_points, a.starts_on, a.ends_on
         FROM people.company_agreement a JOIN people.company c ON c.id = a.company_id
         WHERE (a.ends_on IS NULL OR a.ends_on >= (SELECT min(platform.today(id)) FROM platform.club)) AND EXISTS (SELECT 1 FROM people.company_employee e WHERE e.company_id = c.id AND e.left_on IS NULL
           AND (e.person_id = $1 OR e.person_id IN (SELECT them.person_id FROM people.household_member me JOIN people.household_member them ON them.household_id = me.household_id AND them.left_on IS NULL
             WHERE me.person_id = $1 AND me.left_on IS NULL)))
         ORDER BY lower(c.name), a.starts_on DESC, a.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(all))
}

async fn show(db: &mut PgConnection, id: Uuid, clubs: &Option<Vec<Uuid>>) -> Result<Company> {
    let about: CompanyRow = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE c.id = $2")))
        .bind(clubs)
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("company"))?;
    let agreements_list = sqlx::query_as(
        "WITH day AS MATERIALIZED (SELECT id, platform.today(id) AS today FROM platform.club)
         SELECT a.id, a.version, a.name, a.who_qualifies, a.plan_id, p.name AS plan, a.basis_points, a.family_allowed, a.starts_on, a.ends_on,
           (SELECT count(*) FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id JOIN day ON day.id = m.club_id WHERE s.agreement_id = a.id AND m.state <> 'ended' AND ($2::uuid[] IS NULL OR m.club_id = ANY($2))
             AND s.starts_on <= day.today AND (s.ends_on IS NULL OR s.ends_on >= day.today)) AS used_by
         FROM people.company_agreement a LEFT JOIN catalog.plan p ON p.id = a.plan_id WHERE a.company_id = $1 ORDER BY a.ends_on DESC NULLS FIRST, a.starts_on DESC, a.id",
    )
    .bind(id)
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    let people = sqlx::query_as(
        "WITH day AS MATERIALIZED (SELECT id, platform.today(id) AS today FROM platform.club)
         SELECT e.id, e.version, e.person_id, coalesce(p.first_name || ' ' || p.last_name, e.name) AS name, e.email, e.number, e.added_on, m.plan
         FROM people.company_employee e LEFT JOIN people.person p ON p.id = e.person_id
         LEFT JOIN LATERAL (SELECT pl.name AS plan FROM memberships.membership_person mp JOIN memberships.membership ms ON ms.id = mp.membership_id AND ms.state <> 'ended' AND ($2::uuid[] IS NULL OR ms.club_id = ANY($2)) JOIN day ON day.id = ms.club_id
           JOIN memberships.membership_share s ON s.membership_id = ms.id AND s.company_id = e.company_id AND (s.ends_on IS NULL OR s.ends_on >= day.today)
           JOIN catalog.plan pl ON pl.id = ms.plan_id WHERE mp.person_id = e.person_id LIMIT 1) m ON true
         WHERE e.company_id = $1 AND e.left_on IS NULL AND people.at_clubs(e.person_id, $2) ORDER BY lower(coalesce(p.last_name, e.name)), e.id LIMIT 5000",
    )
    .bind(id)
    .bind(clubs)
    .fetch_all(db)
    .await?;
    Ok(Company { about, agreements_list, people })
}

#[utoipa::path(get, path = "/v1/companies/{id}", operation_id = "readCompany", tag = "Companies", params(("id" = Uuid, Path)),
    responses((status = 200, body = Company), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Company>> {
    let clubs = overlap(caller.clubs("people.read")?, caller.clubs_of(SEEN_BY)?);
    let mut db = app.pool.acquire().await?;
    Ok(Json(show(&mut db, id, &clubs).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewCompany {
    pub name: String,
    /// `company`, `school`, `club`, `public` for a public body, or `other`. A new one is a company when it is left out, and a change leaves it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
}

struct Checked {
    name: String,
    contact_name: Option<String>,
    contact_email: Option<String>,
}

fn words(field: &str, text: &str, what: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(Error::invalid(field, format!("{what}, in up to 200 characters.")));
    }
    Ok(text.into())
}

fn optional(text: &Option<String>) -> Option<String> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(Into::into)
}

fn checked(c: &NewCompany) -> Result<Checked> {
    if c.sort.as_deref().is_some_and(|s| !["company", "school", "club", "public", "other"].contains(&s)) {
        return Err(Error::invalid("sort", "Choose company, school, club, public body or other."));
    }
    let contact_email = optional(&c.contact_email)
        .map(|e| harbor_core::check::email(&e).ok_or_else(|| Error::invalid("contact_email", "This is not an email address.")))
        .transpose()?;
    Ok(Checked { name: words("name", &c.name, "Give the company a name")?, contact_name: optional(&c.contact_name), contact_email })
}

fn taken(e: sqlx::Error) -> Error {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some("company_name") => Error::invalid("name", "There is a company with this name already."),
        _ => e.into(),
    }
}

async fn told(db: &mut PgConnection, actor: &Value, action: &str, company: Uuid, person: Option<Uuid>, title: &str, says: String) -> Result<()> {
    audit(db, actor, action, ("company", company), person, None, Some(json!({ "title": title, "says": says }))).await
}

async fn changed(db: &mut PgConnection, actor: &Value, id: Uuid, data: Value) -> Result<i32> {
    let (version,): (i32,) = sqlx::query_as("UPDATE people.company SET version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
        .bind(id)
        .fetch_one(&mut *db)
        .await?;
    event(db, actor, "company.changed", ("company", id), version, data).await?;
    Ok(version)
}

/// Add a company. Only a person can.
#[utoipa::path(post, path = "/v1/companies", operation_id = "addCompany", tag = "Companies", request_body = NewCompany, responses((status = 201, body = Company), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewCompany>) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")?;
    let Json(body) = body?;
    let c = checked(&body)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/companies").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO people.company (id, name, contact_name, contact_email, sort) VALUES ($1, $2, $3, $4, coalesce($5, 'company'))")
        .bind(id)
        .bind(&c.name)
        .bind(c.contact_name)
        .bind(c.contact_email)
        .bind(&body.sort)
        .execute(&mut **tx)
        .await
        .map_err(taken)?;
    told(tx, &actor, "company.added", id, None, "Company added", c.name).await?;
    event(tx, &actor, "company.added", ("company", id), 1, json!({})).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &show(tx, id, &None).await?)?;
    change.finish(&app, answer).await
}

async fn locked(db: &mut PgConnection, id: Uuid, expected: Option<i32>) -> Result<()> {
    let row: Option<(i32,)> = sqlx::query_as("SELECT version FROM people.company WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(db).await?;
    match (row, expected) {
        (None, _) => Err(Error::not_found("company")),
        (Some((v,)), Some(e)) if v != e => Err(Error::stale()),
        _ => Ok(()),
    }
}

/// Change a company's name or who to talk to there. Only a person can.
#[utoipa::path(patch, path = "/v1/companies/{id}", operation_id = "changeCompany", tag = "Companies", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = NewCompany,
    responses((status = 200, body = Company), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewCompany>) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")?;
    let Json(body) = body?;
    let c = checked(&body)?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/companies/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    locked(tx, id, Some(expected)).await?;
    sqlx::query("UPDATE people.company SET name = $2, contact_name = $3, contact_email = $4, sort = coalesce($5, sort) WHERE id = $1")
        .bind(id)
        .bind(&c.name)
        .bind(c.contact_name)
        .bind(c.contact_email)
        .bind(&body.sort)
        .execute(&mut **tx)
        .await
        .map_err(taken)?;
    let actor = caller.actor();
    told(tx, &actor, "company.changed", id, None, "Company changed", c.name).await?;
    let version = changed(tx, &actor, id, json!({})).await?;
    let answer = Answer::new(StatusCode::OK, version, &show(tx, id, &None).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewAgreement {
    pub name: String,
    pub who_qualifies: String,
    pub plan_id: Option<Uuid>,
    pub basis_points: i32,
    #[serde(default)]
    pub family_allowed: i32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
}

/// Write down what a company agreed to pay, and for whom. Takes a person who just signed in.
#[utoipa::path(post, path = "/v1/companies/{id}/agreements", operation_id = "addAgreement", tag = "Companies", params(("id" = Uuid, Path)), request_body = NewAgreement,
    responses((status = 201, body = Company), (status = 422, body = Problem)))]
pub async fn agree(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewAgreement>) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let (name, who) = (words("name", &body.name, "Give the agreement a name")?, words("who_qualifies", &body.who_qualifies, "Say who qualifies")?);
    if !(1..=10_000).contains(&body.basis_points) {
        return Err(Error::invalid("basis_points", "The part the company pays is above 0% and up to 100%."));
    }
    if !(0..=20).contains(&body.family_allowed) {
        return Err(Error::invalid("family_allowed", "Choose from 0 to 20."));
    }
    if body.ends_on.is_some_and(|e| e < body.starts_on) {
        return Err(Error::invalid("ends_on", "The last day is before the first."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/companies/{id}/agreements")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    locked(tx, id, None).await?;
    if let Some(plan) = body.plan_id {
        let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM catalog.plan WHERE id = $1").bind(plan).fetch_optional(&mut **tx).await?;
        known.ok_or_else(|| Error::invalid("plan_id", "There is no such plan."))?;
    }
    let (agreement, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query(
        "INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, plan_id, basis_points, family_allowed, starts_on, ends_on) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(agreement)
    .bind(id)
    .bind(&name)
    .bind(who)
    .bind(body.plan_id)
    .bind(body.basis_points)
    .bind(body.family_allowed)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .execute(&mut **tx)
    .await?;
    told(tx, &actor, "company.agreed", id, None, "Agreement added", name).await?;
    let version = changed(tx, &actor, id, json!({ "agreement_id": agreement })).await?;
    let answer = Answer::new(StatusCode::CREATED, version, &show(tx, id, &None).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AgreementChange {
    pub who_qualifies: String,
    pub family_allowed: i32,
    pub ends_on: Option<NaiveDate>,
}

/// Change who qualifies or when an agreement ends. The part the company pays stays as it was agreed:
/// for another one, end this and add a new one. Memberships under it lose the company's part on the
/// day after a new, sooner last day. A later last day, or more memberships of family, takes a sign in from the last ten minutes. Only a person can.
#[utoipa::path(patch, path = "/v1/company-agreements/{id}", operation_id = "changeAgreement", tag = "Companies", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AgreementChange,
    responses((status = 200, body = Company), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_agreement(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AgreementChange>) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")?;
    let Json(body) = body?;
    let who = words("who_qualifies", &body.who_qualifies, "Say who qualifies")?;
    if !(0..=20).contains(&body.family_allowed) {
        return Err(Error::invalid("family_allowed", "Choose from 0 to 20."));
    }
    let today = crate::db::today(&mut *app.pool.acquire().await?, None).await?;
    if body.ends_on.is_some_and(|e| e < today) {
        return Err(Error::invalid("ends_on", "Choose today or a later day."));
    }
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/company-agreements/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let row: Option<(Uuid, i32, String, NaiveDate, String, i32, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT a.company_id, a.version, a.name, a.starts_on, c.name, a.family_allowed, a.ends_on FROM people.company_agreement a JOIN people.company c ON c.id = a.company_id WHERE a.id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (company, version, name, starts, company_name, family, ends) = row.ok_or_else(|| Error::not_found("agreement"))?;
    if version != expected {
        return Err(Error::stale());
    }
    if body.ends_on.is_some_and(|e| e < starts) {
        return Err(Error::invalid("ends_on", "The last day is before the first."));
    }
    let longer = ends.is_some_and(|was| body.ends_on.is_none_or(|e| e > was));
    if longer || body.family_allowed > family {
        caller.proved_person()?;
    }
    let actor = caller.actor();
    sqlx::query(
        "UPDATE people.company_agreement SET who_qualifies = $2, family_allowed = $3, ends_on = $4, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(who)
    .bind(body.family_allowed)
    .bind(body.ends_on)
    .execute(&mut **tx)
    .await?;
    if let Some(end) = body.ends_on {
        let past: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT DISTINCT membership_id FROM memberships.membership_share WHERE agreement_id = $1 AND (ends_on IS NULL OR ends_on > $2) ORDER BY 1",
        )
        .bind(id)
        .bind(end)
        .fetch_all(&mut **tx)
        .await?;
        for (membership,) in past {
            changes::end_share(tx, &actor, membership, end + Duration::days(1), &format!("The agreement with {company_name} ends")).await?;
        }
    }
    let until = body.ends_on.map_or("with no end date".to_string(), |d| format!("until {d}"));
    told(tx, &actor, "company.agreement_changed", company, None, "Agreement changed", format!("{name}, {until}.")).await?;
    let version = changed(tx, &actor, company, json!({ "agreement_id": id })).await?;
    let answer = Answer::new(StatusCode::OK, version, &show(tx, company, &None).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewEmployee {
    /// Someone who is in Harbor already.
    pub person_id: Option<Uuid>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub number: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmployeeList {
    pub people: Vec<NewEmployee>,
}

#[derive(Serialize, ToSchema)]
pub struct ListAdded {
    pub company: Company,
    pub added: usize,
    /// Of those, how many were found in Harbor by their email.
    pub matched: usize,
    /// On the list already, so left as they were.
    pub already: usize,
}

/// Put people on a company's list. Those with an email Harbor knows are matched to their record. Only a person can.
#[utoipa::path(post, path = "/v1/companies/{id}/people", operation_id = "addEmployees", tag = "Companies", params(("id" = Uuid, Path)), request_body = EmployeeList,
    responses((status = 200, body = ListAdded), (status = 422, body = Problem)))]
pub async fn add_people(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<EmployeeList>) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")?;
    let Json(body) = body?;
    if body.people.is_empty() || body.people.len() > 5_000 {
        return Err(Error::invalid("people", "Add from 1 to 5,000 people at a time."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/companies/{id}/people")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    locked(tx, id, None).await?;
    let actor = caller.actor();
    let (mut added, mut matched, mut already) = (0, 0, 0);
    for (n, p) in body.people.iter().enumerate() {
        let line = n + 1;
        let email = optional(&p.email)
            .map(|e| harbor_core::check::email(&e).ok_or_else(|| Error::invalid("people", format!("Line {line}: {e} is not an email address."))))
            .transpose()?;
        let person = match (p.person_id, &email) {
            (Some(person), _) => Some(people::now(tx, person).await?),
            (None, Some(email)) => {
                // Only when one person has it. A shared inbox says nothing about who this is.
                let found: Vec<(Uuid,)> = sqlx::query_as(
                    "SELECT DISTINCT c.person_id FROM people.person_contact c JOIN people.person p ON p.id = c.person_id AND p.merged_into IS NULL AND p.status = 'active'
                     WHERE c.kind = 'email' AND lower(c.value) = lower($1) AND c.ended_at IS NULL LIMIT 2",
                )
                .bind(email)
                .fetch_all(&mut **tx)
                .await?;
                if let [(one,)] = found.as_slice() { Some(*one) } else { None }
            }
            _ => None,
        };
        let name = match (optional(&p.name), person) {
            (Some(name), _) => name,
            (None, Some(person)) => {
                let (name,): (String,) =
                    sqlx::query_as("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(&mut **tx).await?;
                name
            }
            (None, None) => email.clone().ok_or_else(|| Error::invalid("people", format!("Line {line} has no name and no email.")))?,
        };
        let there: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM people.company_employee WHERE company_id = $1 AND left_on IS NULL AND (person_id = $2 OR lower(email) = lower($3) OR (number = $4 AND $4 IS NOT NULL)) LIMIT 1",
        )
        .bind(id)
        .bind(person)
        .bind(&email)
        .bind(optional(&p.number))
        .fetch_optional(&mut **tx)
        .await?;
        if there.is_some() {
            already += 1;
            continue;
        }
        sqlx::query("INSERT INTO people.company_employee (id, company_id, person_id, name, email, number) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(person)
            .bind(name.chars().take(200).collect::<String>())
            .bind(&email)
            .bind(optional(&p.number))
            .execute(&mut **tx)
            .await?;
        added += 1;
        if let Some(person) = person {
            matched += 1;
            let (company,): (String,) = sqlx::query_as("SELECT name FROM people.company WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
            told(tx, &actor, "company.person_added", id, Some(person), "On a company's list", format!("Works for {company}.")).await?;
        }
    }
    let version = changed(tx, &actor, id, json!({ "people_added": added })).await?;
    told(tx, &actor, "company.list_added", id, None, "People added to the list", format!("{added} added, {already} there already.")).await?;
    let answer = Answer::new(StatusCode::OK, version, &ListAdded { company: show(tx, id, &None).await?, added, matched, already })?;
    change.finish(&app, answer).await
}

/// Take someone off a company's list. The company stops paying its part tomorrow, for them and for
/// family who only qualified through them. Only a person can.
#[utoipa::path(post, path = "/v1/company-people/{id}/leave", operation_id = "removeEmployee", tag = "Companies", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Company), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn remove_person(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    caller.need("people.write")?;
    caller.need("memberships.write")?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &json!({}), &format!("POST /v1/company-people/{id}/leave {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let row: Option<(Uuid, Option<Uuid>, i32, bool, String)> = sqlx::query_as(
        "SELECT e.company_id, e.person_id, e.version, e.left_on IS NOT NULL, c.name FROM people.company_employee e JOIN people.company c ON c.id = e.company_id WHERE e.id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (company, person, version, left, name) = row.ok_or_else(|| Error::not_found("person on a list"))?;
    if left {
        return Err(Error::conflict("They were taken off the list already."));
    }
    if version != expected {
        return Err(Error::stale());
    }
    let actor = caller.actor();
    sqlx::query(
        "UPDATE people.company_employee SET left_on = greatest(platform.today(NULL), added_on), version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    if let Some(person) = person {
        let shares: Vec<(Uuid, Uuid, Uuid, Uuid, NaiveDate)> = sqlx::query_as(
            "SELECT s.membership_id, s.agreement_id, h.person_id, m.plan_id, platform.today(m.club_id) FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id AND m.state <> 'ended'
             JOIN memberships.membership_person h ON h.membership_id = m.id AND h.role = 'holder' AND (h.ends_on IS NULL OR h.ends_on >= platform.today(m.club_id))
             WHERE s.company_id = $1 AND (s.ends_on IS NULL OR s.ends_on > platform.today(m.club_id)) AND (h.person_id = $2 OR h.person_id IN (
               SELECT them.person_id FROM people.household_member me JOIN people.household_member them ON them.household_id = me.household_id AND them.left_on IS NULL
               WHERE me.person_id = $2 AND me.left_on IS NULL)) ORDER BY 1",
        )
        .bind(company)
        .bind(person)
        .fetch_all(&mut **tx)
        .await?;
        for (membership, agreement, holder, plan, today) in shares {
            // Someone else on the list may still let them qualify.
            match changes::agreement(tx, agreement, holder, plan, today).await {
                Ok(_) => {}
                Err(Error::Told(_)) => {
                    changes::end_share(tx, &actor, membership, today + Duration::days(1), &format!("No longer on the list of {name}")).await?
                }
                Err(e) => return Err(e),
            }
        }
    }
    told(tx, &actor, "company.person_removed", company, person, "Off a company's list", format!("No longer with {name}.")).await?;
    let version = changed(tx, &actor, company, json!({ "employee_id": id })).await?;
    let answer = Answer::new(StatusCode::OK, version, &show(tx, company, &None).await?)?;
    change.finish(&app, answer).await
}
