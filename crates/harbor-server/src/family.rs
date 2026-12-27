//! Who lives together, and who may do what for whom. Sharing a home gives no rights: those are
//! ties between two people, each with its own list of rights.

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
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::{emails, people};

pub const RIGHTS: &[(&str, &str)] =
    &[("book_for", "book for"), ("pay_for", "pay for"), ("view", "see the details of"), ("sign_for", "sign for"), ("pick_up", "pick up")];
const ROLES: &[&str] = &["primary", "partner", "child", "other"];

#[derive(Serialize, FromRow, ToSchema)]
pub struct HomePerson {
    /// This place in the household, to change or end.
    pub id: Uuid,
    pub version: i32,
    pub person_id: Uuid,
    pub name: String,
    pub birth_date: Option<NaiveDate>,
    /// `primary`, `partner`, `child` or `other`.
    pub role: String,
    pub joined_on: Option<NaiveDate>,
    pub plan: Option<String>,
    pub membership_state: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Home {
    pub id: Uuid,
    pub version: i32,
    pub name: String,
    pub primary_person_id: Uuid,
    pub people: Vec<HomePerson>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PersonTie {
    pub id: Uuid,
    pub version: i32,
    pub kind: String,
    /// How it reads from this person, such as "Guardian of".
    pub reads: String,
    pub person_id: Uuid,
    pub name: String,
    pub rights: Vec<String>,
    /// Whether this person holds the rights, or the other one does.
    pub holds: bool,
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    /// Nobody at the club gave these rights, as far as Harbor can tell. The holder cannot use them as a member until somebody
    /// confirms them with `confirmEmails`.
    pub unconfirmed: bool,
    /// What staff can do with it here. `change` is everything. At a club that another system runs it is `end` for one that
    /// was given in Harbor, and `nothing` for one that came from the files of that system. It is `settle` when Harbor changed
    /// such a one too, so that its line among the changes made in Harbor has to be settled before the files count again.
    pub here: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct TieKind {
    pub code: String,
    pub name: String,
    pub inverse_name: String,
    pub default_rights: Vec<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MergedRecord {
    pub id: Uuid,
    pub name: String,
    pub at: DateTime<Utc>,
    pub by: String,
    pub reason: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Employment {
    pub company_id: Uuid,
    pub company: String,
    pub number: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Family {
    pub homes: Vec<Home>,
    pub ties: Vec<PersonTie>,
    pub kinds: Vec<TieKind>,
    pub blocks: Vec<crate::blocks::Block>,
    /// Other records that were made one with this.
    pub merged: Vec<MergedRecord>,
    pub companies: Vec<Employment>,
}

async fn home(db: &mut PgConnection, id: Uuid) -> Result<Home> {
    let (version, name, primary_person_id): (i32, String, Uuid) = sqlx::query_as("SELECT version, name, primary_person_id FROM people.household WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("household"))?;
    let people = sqlx::query_as(
        "SELECT h.id, h.version, p.id AS person_id, p.first_name || ' ' || p.last_name AS name, p.birth_date, h.role, h.joined_on, m.plan, m.state AS membership_state
         FROM people.household_member h JOIN people.person p ON p.id = h.person_id
         LEFT JOIN LATERAL (SELECT pl.name AS plan, ms.state FROM memberships.membership_person mp JOIN memberships.membership ms ON ms.id = mp.membership_id
           JOIN catalog.plan pl ON pl.id = ms.plan_id WHERE mp.person_id = p.id AND ms.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(ms.club_id))
           ORDER BY array_position(ARRAY['active', 'frozen', 'pending'], ms.state), ms.starts_on DESC LIMIT 1) m ON true
         WHERE h.household_id = $1 AND h.left_on IS NULL ORDER BY array_position(ARRAY['primary', 'partner', 'child', 'other'], h.role), p.birth_date, p.id",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    Ok(Home { id, version, name, primary_person_id, people })
}

/// A person's homes, ties, blocks and companies.
#[utoipa::path(get, path = "/v1/people/{id}/family", operation_id = "readFamily", tag = "People", params(("id" = Uuid, Path)),
    responses((status = 200, body = Family), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Family>> {
    let clubs = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &clubs).await?;
    let ids: Vec<(Uuid,)> =
        sqlx::query_as("SELECT household_id FROM people.household_member WHERE person_id = $1 AND left_on IS NULL ORDER BY joined_on DESC NULLS LAST, id")
            .bind(id)
            .fetch_all(&mut *db)
            .await?;
    let mut homes = Vec::with_capacity(ids.len());
    for (h,) in ids {
        homes.push(home(&mut db, h).await?);
    }
    let ties = sqlx::query_as(
        "SELECT r.id, r.version, r.kind, CASE WHEN r.from_person_id = $1 THEN k.name ELSE k.inverse_name END AS reads, p.id AS person_id, p.first_name || ' ' || p.last_name AS name,
           r.rights, r.from_person_id = $1 AS holds, r.starts_on, r.ends_on, NOT r.confirmed AS unconfirmed, people.tie_here(r) AS here
         FROM people.relationship r JOIN people.relationship_kind k ON k.code = r.kind
         JOIN people.person p ON p.id = CASE WHEN r.from_person_id = $1 THEN r.to_person_id ELSE r.from_person_id END
         WHERE $1 IN (r.from_person_id, r.to_person_id) AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL)) AND r.rights <> '{}' ORDER BY holds DESC, name, r.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let kinds = sqlx::query_as("SELECT code, name, inverse_name, default_rights FROM people.relationship_kind ORDER BY name").fetch_all(&mut *db).await?;
    let merged = sqlx::query_as(
        "SELECT p.id, p.first_name || ' ' || p.last_name AS name, m.made_at AS at, coalesce(m.made_by->>'name', '') AS by, m.reason
         FROM people.person p JOIN people.person_merge m ON m.gone_id = p.id WHERE p.merged_into = $1 ORDER BY m.made_at DESC",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let companies = sqlx::query_as(
        "SELECT c.id AS company_id, c.name AS company, e.number FROM people.company_employee e JOIN people.company c ON c.id = e.company_id
         WHERE e.person_id = $1 AND e.left_on IS NULL ORDER BY c.name",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let blocks = crate::blocks::of(&mut db, id).await?;
    Ok(Json(Family { homes, ties, kinds, blocks, merged, companies }))
}

async fn full_name(db: &mut PgConnection, id: Uuid) -> Result<String> {
    let row: Option<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT first_name || ' ' || last_name, merged_into FROM people.person WHERE id = $1 FOR KEY SHARE").bind(id).fetch_optional(db).await?;
    match row {
        None => Err(Error::invalid("person_id", "There is no such person.")),
        Some((name, Some(_))) => Err(Error::invalid("person_id", format!("This record of {name} was made one with another. Use that one."))),
        Some((name, None)) => Ok(name),
    }
}

/// Puts one entry on the record of each person it is about, and one event.
async fn told(db: &mut PgConnection, caller: &Caller, action: &str, home: &Home, people: &[Uuid], title: &str, says: String) -> Result<()> {
    let actor = caller.actor();
    let mut seen: Vec<Uuid> = Vec::new();
    for p in people {
        if !seen.contains(p) {
            seen.push(*p);
            audit(db, &actor, action, ("household", home.id), Some(*p), None, Some(json!({ "title": title, "says": says }))).await?;
        }
    }
    event(db, &actor, "household.changed", ("household", home.id), home.version, json!({ "people": seen })).await
}

fn role(text: &str) -> Result<&str> {
    ROLES.iter().find(|r| **r == text).copied().ok_or_else(|| Error::invalid("role", "Choose main contact, partner, child or other."))
}

fn called(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(Error::invalid("name", "Give the household a name of up to 200 characters."));
    }
    Ok(text.into())
}

/// Holds this person, everybody they live with, one of whom may take over as the main contact, and those they are tied to
/// by `ties`. People come before places and ties, as an import takes them.
async fn hold_with(db: &mut PgConnection, person: Uuid, ties: &[Uuid]) -> Result<()> {
    let all: Vec<Uuid> = sqlx::query_scalar(
        "SELECT $1::uuid UNION SELECT o.person_id FROM people.household_member me JOIN people.household_member o ON o.household_id = me.household_id AND o.left_on IS NULL
           WHERE me.person_id = $1 AND me.left_on IS NULL
         UNION SELECT unnest(ARRAY[from_person_id, to_person_id]) FROM people.relationship WHERE id = ANY($2)",
    )
    .bind(person)
    .bind(ties)
    .fetch_all(&mut *db)
    .await?;
    people::lock(db, &all).await
}

/// Ends a person's place in every household they are in now. Someone else takes over as main contact.
async fn leave_all(db: &mut PgConnection, caller: &Caller, person: Uuid, name: &str) -> Result<()> {
    let ids: Vec<(Uuid,)> = sqlx::query_as("SELECT id FROM people.household_member WHERE person_id = $1 AND left_on IS NULL ORDER BY id FOR UPDATE")
        .bind(person)
        .fetch_all(&mut *db)
        .await?;
    for (id,) in ids {
        depart(db, caller, id, name).await?;
    }
    Ok(())
}

async fn depart(db: &mut PgConnection, caller: &Caller, place: Uuid, name: &str) -> Result<Home> {
    let (household, person, role): (Uuid, Uuid, String) = sqlx::query_as(
        "UPDATE people.household_member SET left_on = greatest(platform.today(NULL), joined_on), version = version + 1, updated_at = now() WHERE id = $1 RETURNING household_id, person_id, role",
    )
    .bind(place)
    .fetch_one(&mut *db)
    .await?;
    let next: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT h.id, h.person_id FROM people.household_member h JOIN people.person p ON p.id = h.person_id WHERE h.household_id = $1 AND h.left_on IS NULL
         ORDER BY array_position(ARRAY['primary', 'partner', 'other', 'child'], h.role), p.birth_date LIMIT 1",
    )
    .bind(household)
    .fetch_optional(&mut *db)
    .await?;
    let (primary,): (Uuid,) =
        sqlx::query_as("SELECT primary_person_id FROM people.household WHERE id = $1 FOR UPDATE").bind(household).fetch_one(&mut *db).await?;
    match next {
        Some((place, next)) if role == "primary" || primary == person => {
            let was = people::counts_as(db, next).await?;
            lead(db, household, place, next).await?;
            people::turned(db, caller, next, &was).await?;
        }
        _ => {
            sqlx::query("UPDATE people.household SET version = version + 1, updated_at = now() WHERE id = $1").bind(household).execute(&mut *db).await?;
        }
    }
    let left = home(db, household).await?;
    let mut about: Vec<Uuid> = vec![person];
    about.extend(left.people.iter().map(|p| p.person_id));
    told(db, caller, "household.left", &left, &about, "Left the household", format!("{name} left {}.", left.name)).await?;
    Ok(left)
}

/// Makes one person the main contact. The one before becomes a partner.
async fn lead(db: &mut PgConnection, household: Uuid, place: Uuid, person: Uuid) -> Result<()> {
    sqlx::query("UPDATE people.household_member SET role = 'partner', version = version + 1, updated_at = now() WHERE household_id = $1 AND role = 'primary' AND left_on IS NULL AND id <> $2")
        .bind(household)
        .bind(place)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE people.household_member SET role = 'primary', version = version + 1, updated_at = now() WHERE id = $1 AND role <> 'primary'")
        .bind(place)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE people.household SET primary_person_id = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(household)
        .bind(person)
        .execute(db)
        .await?;
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewHome {
    pub name: String,
    /// The first person in it, who becomes its main contact.
    pub person_id: Uuid,
    /// Leave the household they are in now.
    #[serde(default)]
    pub leave_others: bool,
    /// Ties of this person that end with it, as when they are taken out.
    #[serde(default)]
    pub end_ties: Vec<Uuid>,
}

/// Start a household.
#[utoipa::path(post, path = "/v1/households", operation_id = "startHousehold", tag = "People", request_body = NewHome, responses((status = 201, body = Home), (status = 422, body = Problem)))]
pub async fn start(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewHome>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    let name = called(&body.name)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/households").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    people::known_at(tx, body.person_id, &clubs).await.map_err(people::no_such("person_id"))?;
    hold_with(tx, body.person_id, &body.end_ties).await?;
    let who = full_name(tx, body.person_id).await?;
    if body.leave_others {
        leave_all(tx, &caller, body.person_id, &who).await?;
    }
    end_of(tx, &caller, body.person_id, &body.end_ties, &clubs).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO people.household (id, name, primary_person_id) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(&name)
        .bind(body.person_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO people.household_member (id, household_id, person_id, role, joined_on) VALUES ($1, $2, $3, 'primary', platform.today(NULL))")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(body.person_id)
        .execute(&mut **tx)
        .await?;
    let made = home(tx, id).await?;
    told(tx, &caller, "household.started", &made, &[body.person_id], "Household started", format!("{who} started {name}.")).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct HomeChange {
    pub name: String,
}

const PLACE: &str = "place in a household";

/// A household has no club of its own. It belongs to those who look after someone in it.
async fn ours(db: &mut PgConnection, id: Uuid, clubs: &Option<Vec<Uuid>>, what: &str) -> Result<()> {
    let (is,): (bool,) = sqlx::query_as(
        "SELECT $2::uuid[] IS NULL OR EXISTS (SELECT 1 FROM people.household_member WHERE household_id = $1 AND left_on IS NULL AND people.at_clubs(person_id, $2))",
    )
    .bind(id)
    .bind(clubs)
    .fetch_one(db)
    .await?;
    if is { Ok(()) } else { Err(Error::not_found(what)) }
}

async fn locked(db: &mut PgConnection, id: Uuid, expected: i32) -> Result<()> {
    let row: Option<(i32,)> = sqlx::query_as("SELECT version FROM people.household WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(db).await?;
    match row {
        None => Err(Error::not_found("household")),
        Some((v,)) if v != expected => Err(Error::stale()),
        Some(_) => Ok(()),
    }
}

/// Rename a household.
#[utoipa::path(patch, path = "/v1/households/{id}", operation_id = "renameHousehold", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = HomeChange,
    responses((status = 200, body = Home), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn rename(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<HomeChange>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    let name = called(&body.name)?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/households/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    ours(tx, id, &clubs, "household").await?;
    locked(tx, id, expected).await?;
    let before = home(tx, id).await?;
    sqlx::query("UPDATE people.household SET name = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&name)
        .execute(&mut **tx)
        .await?;
    let made = home(tx, id).await?;
    let everyone: Vec<Uuid> = made.people.iter().map(|p| p.person_id).collect();
    told(tx, &caller, "household.renamed", &made, &everyone, "Household renamed", format!("From {} to {name}.", before.name)).await?;
    let answer = Answer::new(StatusCode::OK, made.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewHomePerson {
    pub person_id: Uuid,
    pub role: String,
    /// Move them here: they leave the household they are in now.
    #[serde(default)]
    pub leave_others: bool,
    /// Ties of this person that end with it, as when they are taken out.
    #[serde(default)]
    pub end_ties: Vec<Uuid>,
}

/// Add someone to a household, or move them into it. Adding somebody as a child who can sign in, or whom somebody holds rights over, takes a person.
#[utoipa::path(post, path = "/v1/households/{id}/people", operation_id = "addToHousehold", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = NewHomePerson,
    responses((status = 201, body = Home), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewHomePerson>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    let role = role(&body.role)?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/households/{id}/people {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    ours(tx, id, &clubs, "household").await?;
    people::known_at(tx, body.person_id, &clubs).await.map_err(people::no_such("person_id"))?;
    hold_with(tx, body.person_id, &body.end_ties).await?;
    locked(tx, id, expected).await?;
    let was = people::counts_as(tx, body.person_id).await?;
    let name = full_name(tx, body.person_id).await?;
    let there: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM people.household_member WHERE household_id = $1 AND person_id = $2 AND left_on IS NULL")
        .bind(id)
        .bind(body.person_id)
        .fetch_optional(&mut **tx)
        .await?;
    if there.is_some() {
        return Err(Error::conflict(format!("{name} is in this household already.")));
    }
    if body.leave_others {
        leave_all(tx, &caller, body.person_id, &name).await?;
    }
    end_of(tx, &caller, body.person_id, &body.end_ties, &clubs).await?;
    let place = Uuid::now_v7();
    sqlx::query("INSERT INTO people.household_member (id, household_id, person_id, role, joined_on) VALUES ($1, $2, $3, $4, platform.today(NULL))")
        .bind(place)
        .bind(id)
        .bind(body.person_id)
        .bind(if role == "primary" { "other" } else { role })
        .execute(&mut **tx)
        .await?;
    if role == "primary" {
        lead(tx, id, place, body.person_id).await?;
    } else {
        sqlx::query("UPDATE people.household SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut **tx).await?;
    }
    people::turned(tx, &caller, body.person_id, &was).await?;
    let made = home(tx, id).await?;
    let everyone: Vec<Uuid> = made.people.iter().map(|p| p.person_id).collect();
    told(tx, &caller, "household.joined", &made, &everyone, "Joined the household", format!("{name} joined {}.", made.name)).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RoleChange {
    pub role: String,
}

async fn place(db: &mut PgConnection, id: Uuid, expected: i32, clubs: &Option<Vec<Uuid>>) -> Result<(Uuid, Uuid, String)> {
    let row: Option<(Uuid, Uuid, String, i32, bool)> =
        sqlx::query_as("SELECT household_id, person_id, role, version, left_on IS NOT NULL FROM people.household_member WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    if let Some((household, ..)) = &row {
        ours(db, *household, clubs, PLACE).await?;
    }
    match row {
        None => Err(Error::not_found(PLACE)),
        Some((.., v, _)) if v != expected => Err(Error::stale()),
        Some((.., true)) => Err(Error::conflict("They have left this household already.")),
        Some((h, p, r, ..)) => Ok((h, p, r)),
    }
}

/// Change someone's role in a household. Making someone the main contact replaces the one before. Where it makes an adult
/// of somebody who counts as a child, it takes a person who signed in within the last ten minutes. Where it makes a child
/// of somebody who can sign in, or whom somebody holds rights over, it takes a person.
#[utoipa::path(patch, path = "/v1/household-people/{id}", operation_id = "changeHouseholdRole", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RoleChange,
    responses((status = 200, body = Home), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn change_role(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RoleChange>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    let new = role(&body.role)?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/household-people/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    // People before places, as an import takes them.
    let theirs: Vec<Uuid> = sqlx::query_scalar("SELECT person_id FROM people.household_member WHERE id = $1").bind(id).fetch_all(&mut **tx).await?;
    people::lock(tx, &theirs).await?;
    let (household, person, old) = place(tx, id, expected, &clubs).await?;
    let was = people::counts_as(tx, person).await?;
    let name = full_name(tx, person).await?;
    if new == "primary" {
        lead(tx, household, id, person).await?;
    } else {
        if old == "primary" {
            return Err(Error::conflict(format!("{name} is the main contact. Make someone else the main contact first.")));
        }
        sqlx::query("UPDATE people.household_member SET role = $2, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(new)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE people.household SET version = version + 1, updated_at = now() WHERE id = $1").bind(household).execute(&mut **tx).await?;
    }
    people::turned(tx, &caller, person, &was).await?;
    let made = home(tx, household).await?;
    let word = if new == "primary" { "main contact" } else { new };
    told(tx, &caller, "household.role_changed", &made, &[person], "Role in the household", format!("{name} is now {word} in {}.", made.name)).await?;
    let answer = Answer::new(StatusCode::OK, made.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, Default, ToSchema)]
pub struct Leaving {
    /// Ties of this person that end with it, such as the rights over a child they no longer live with.
    #[serde(default)]
    pub end_ties: Vec<Uuid>,
}

/// Take someone out of a household. Their memberships stay as they are, and so do their ties and rights unless you name them.
#[utoipa::path(post, path = "/v1/household-people/{id}/leave", operation_id = "leaveHousehold", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = Option<Leaving>,
    responses((status = 200, body = Home), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn leave(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Option<Json<Leaving>>) -> Result<Answer> {
    let body = body.unwrap_or_default().0;
    let clubs = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/household-people/{id}/leave {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    if let Some(who) = sqlx::query_scalar("SELECT person_id FROM people.household_member WHERE id = $1").bind(id).fetch_optional(&mut **tx).await? {
        hold_with(tx, who, &body.end_ties).await?;
    }
    let (_, person, _) = place(tx, id, expected, &clubs).await?;
    let name = full_name(tx, person).await?;
    let made = depart(tx, &caller, id, &name).await?;
    end_of(tx, &caller, person, &body.end_ties, &clubs).await?;
    let answer = Answer::new(StatusCode::OK, made.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewTie {
    /// Who gets the rights.
    pub from_person_id: Uuid,
    /// Who they are about.
    pub to_person_id: Uuid,
    pub kind: String,
    /// Leave out for what is usual for the kind.
    pub rights: Option<Vec<String>>,
    pub ends_on: Option<NaiveDate>,
    /// The emails of whoever gets the rights that you looked at and that are theirs. Needed for each one with `decided`
    /// false on their record, since whoever reads it can use these rights.
    #[serde(default)]
    pub emails: Vec<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TieChange {
    pub rights: Vec<String>,
    /// The last day they hold. Null for no end.
    pub ends_on: Option<NaiveDate>,
    /// As in `addRelationship`. Only more rights or a later end need it.
    #[serde(default)]
    pub emails: Vec<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct TieMade {
    pub id: Uuid,
    pub version: i32,
    pub from_person_id: Uuid,
    pub to_person_id: Uuid,
    pub kind: String,
    pub rights: Vec<String>,
    pub ends_on: Option<NaiveDate>,
    /// Nobody at the club has confirmed these rights yet, so the holder cannot use them.
    pub unconfirmed: bool,
}

fn rights(list: &[String]) -> Result<Vec<String>> {
    if list.iter().any(|r| !RIGHTS.iter().any(|k| k.0 == r)) {
        return Err(Error::invalid("rights", "Choose from booking, paying, seeing details, signing and picking up."));
    }
    if list.is_empty() {
        return Err(Error::invalid("rights", "Choose at least one thing they may do."));
    }
    // Always in one order, so two lists that mean the same are the same.
    Ok(RIGHTS.iter().filter(|k| list.iter().any(|r| r == k.0)).map(|k| k.0.to_string()).collect())
}

pub(crate) fn in_words(rights: &[String]) -> String {
    let words: Vec<&str> = RIGHTS.iter().filter(|k| rights.iter().any(|r| r == k.0)).map(|k| k.1).collect();
    match words.as_slice() {
        [] => "act for".into(),
        [one] => (*one).into(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

pub(crate) async fn tie(db: &mut PgConnection, id: Uuid) -> Result<TieMade> {
    sqlx::query_as("SELECT id, version, from_person_id, to_person_id, kind, rights, ends_on, NOT confirmed AND rights <> '{}' AS unconfirmed FROM people.relationship WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("tie"))
}

/// People before ties, as an import takes them.
pub(crate) async fn hold_tie(db: &mut PgConnection, id: Uuid) -> Result<TieMade> {
    let both: Vec<Uuid> =
        sqlx::query_scalar("SELECT unnest(ARRAY[from_person_id, to_person_id]) FROM people.relationship WHERE id = $1").bind(id).fetch_all(&mut *db).await?;
    people::lock(db, &both).await?;
    tie(db, id).await
}

/// Writes that a person stands behind these rights as they are. The database takes that back whenever they become more, so it
/// is written after them.
pub(crate) async fn sure(db: &mut PgConnection, ids: &[Uuid]) -> Result<()> {
    sqlx::query("UPDATE people.relationship SET confirmed = true WHERE id = ANY($1) AND NOT confirmed").bind(ids).execute(db).await?;
    Ok(())
}

/// From now on their holders can use these rights. It is no other version of the tie, so that an import does not take it for
/// a change of what the files said. `how` says how it is known, for the record of both. Says how many it were.
pub(crate) async fn confirm_ties(db: &mut PgConnection, by: &Value, ids: &[Uuid], how: &Value) -> Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let sure: Vec<(Uuid, Uuid, Uuid, Vec<String>, String, String)> = sqlx::query_as(
        "WITH sure AS (UPDATE people.relationship SET confirmed = true WHERE id = ANY($1) AND NOT confirmed RETURNING *)
         SELECT s.id, s.from_person_id, s.to_person_id, s.rights, f.first_name || ' ' || f.last_name, t.first_name || ' ' || t.last_name
         FROM sure s JOIN people.person f ON f.id = s.from_person_id JOIN people.person t ON t.id = s.to_person_id ORDER BY s.id",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let many = sure.len();
    let mut lines = Vec::new();
    for (id, from_id, to_id, rights, from, to) in sure {
        let mut after = json!({ "title": "Rights confirmed", "says": format!("{from} can {} {to}.", in_words(&rights)), "rights": rights });
        if let (Some(after), Some(how)) = (after.as_object_mut(), how.as_object()) {
            after.extend(how.clone());
        }
        lines.extend([from_id, to_id].map(|p| json!({ "id": Uuid::now_v7(), "subject_id": id, "person_id": p, "after": after })));
    }
    sqlx::query(
        "INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, after)
         SELECT id, $1, 'relationship.confirmed', 'relationship', subject_id, person_id, after FROM jsonb_to_recordset($2) r(id uuid, subject_id uuid, person_id uuid, after jsonb)",
    )
    .bind(by)
    .bind(Value::Array(lines))
    .execute(db)
    .await?;
    Ok(many)
}

/// Either of the two is enough: the tie is on both of their pages.
async fn our_tie(db: &mut PgConnection, t: &TieMade, clubs: &Option<Vec<Uuid>>) -> Result<()> {
    let (is,): (bool,) = sqlx::query_as("SELECT people.at_clubs($1, $3) OR people.at_clubs($2, $3)")
        .bind(t.from_person_id)
        .bind(t.to_person_id)
        .bind(clubs)
        .fetch_one(db)
        .await?;
    if is { Ok(()) } else { Err(Error::not_found("tie")) }
}

/// Both are known here. More rights over somebody is something only a club that knows them decides.
pub(crate) async fn both_ours(db: &mut PgConnection, t: &TieMade, clubs: &Option<Vec<Uuid>>) -> Result<()> {
    let is: bool = sqlx::query_scalar("SELECT people.at_clubs($1, $3) AND people.at_clubs($2, $3)")
        .bind(t.from_person_id)
        .bind(t.to_person_id)
        .bind(clubs)
        .fetch_one(db)
        .await?;
    if is { Ok(()) } else { Err(Error::not_found("tie")) }
}

/// Ends the ties somebody named, which all have to be this person's.
async fn end_of(tx: &mut PgConnection, caller: &Caller, person: Uuid, ties: &[Uuid], clubs: &Option<Vec<Uuid>>) -> Result<()> {
    for id in ties {
        let t = tie(tx, *id).await?;
        our_tie(tx, &t, clubs).await?;
        if ![t.from_person_id, t.to_person_id].contains(&person) {
            return Err(Error::not_found("tie"));
        }
        stop(tx, caller, &t).await?;
    }
    Ok(())
}

/// No rights from this moment, whatever the day says.
async fn stop(tx: &mut PgConnection, caller: &Caller, before: &TieMade) -> Result<TieMade> {
    let here: String = sqlx::query_scalar("SELECT people.tie_here(r) FROM people.relationship r WHERE id = $1").bind(before.id).fetch_one(&mut *tx).await?;
    match here.as_str() {
        "nothing" => return Err(Error::run_there("Your current system has this right. End it there, and it ends here with the next load.")),
        "settle" => {
            return Err(Error::run_there(
                "Your current system has this right, and it was changed in Harbor too. Under Changed in Harbor, choose Keep theirs on its line. Then load the next export, and only what your current system says is left.",
            ));
        }
        _ => {}
    }
    sqlx::query("UPDATE people.relationship SET rights = '{}', ends_on = greatest(platform.today(NULL) - 1, starts_on), version = version + 1, updated_at = now() WHERE id = $1")
        .bind(before.id)
        .execute(&mut *tx)
        .await?;
    let made = tie(tx, before.id).await?;
    let (from, to) = (full_name(tx, made.from_person_id).await?, full_name(tx, made.to_person_id).await?);
    let was = json!({ "rights": before.rights, "ends_on": before.ends_on });
    tie_told(tx, caller, "relationship.ended", &made, Some(was), "Rights ended", format!("{from} can no longer {} {to}.", in_words(&before.rights))).await?;
    Ok(made)
}

pub(crate) async fn tie_told(
    db: &mut PgConnection,
    caller: &Caller,
    action: &str,
    t: &TieMade,
    before: Option<Value>,
    title: &str,
    says: String,
) -> Result<()> {
    let actor = caller.actor();
    for p in [t.from_person_id, t.to_person_id] {
        audit(
            db,
            &actor,
            action,
            ("relationship", t.id),
            Some(p),
            before.clone(),
            Some(json!({ "title": title, "says": says, "rights": t.rights, "ends_on": t.ends_on })),
        )
        .await?;
    }
    let data = json!({ "from_person_id": t.from_person_id, "to_person_id": t.to_person_id, "kind": t.kind, "rights": t.rights, "ends_on": t.ends_on });
    event(db, &actor, "relationship.changed", ("relationship", t.id), t.version, data).await
}

/// Someone under 18 cannot sign or pay for another person.
pub(crate) async fn old_enough(db: &mut PgConnection, person: Uuid, name: &str, rights: &[String]) -> Result<()> {
    if !rights.iter().any(|r| r == "sign_for" || r == "pay_for") {
        return Ok(());
    }
    let (born,): (Option<NaiveDate>,) = sqlx::query_as("SELECT birth_date FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
    let today = crate::db::today(db, None).await?;
    if born.and_then(|b| people::age(b, today)).is_some_and(|a| a < 18) {
        return Err(Error::invalid("rights", format!("{name} is under 18, and cannot sign or pay for someone else.")));
    }
    Ok(())
}

/// Give one person rights for another. A person who signed in within the last ten minutes does this, at a club that knows both.
/// It is refused with `email_undecided` as long as nobody has decided whose an email of the one who gets them is.
#[utoipa::path(post, path = "/v1/relationships", operation_id = "addRelationship", tag = "People", request_body = NewTie,
    responses((status = 201, body = TieMade), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_tie(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewTie>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    caller.proved_person()?;
    let Json(body) = body?;
    if body.from_person_id == body.to_person_id {
        return Err(Error::invalid("to_person_id", "Choose someone else. Nobody needs rights for themselves."));
    }
    let today = crate::db::today(&mut *app.pool.acquire().await?, None).await?;
    if body.ends_on.is_some_and(|d| d < today) {
        return Err(Error::invalid("ends_on", "Choose today or a later day."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/relationships").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    // Both, so that neither record is made one with another meanwhile.
    people::lock(tx, &[body.from_person_id, body.to_person_id]).await?;
    for (field, person) in [("from_person_id", body.from_person_id), ("to_person_id", body.to_person_id)] {
        if people::known_at(tx, person, &clubs).await.map_err(people::no_such(field))? != person {
            return Err(Error::invalid(field, "Their record was made one with another. Look for them again."));
        }
    }
    let (from, to) = (full_name(tx, body.from_person_id).await?, full_name(tx, body.to_person_id).await?);
    let kind: Option<(String, Vec<String>)> =
        sqlx::query_as("SELECT name, default_rights FROM people.relationship_kind WHERE code = $1").bind(&body.kind).fetch_optional(&mut **tx).await?;
    let (kind, usual) = kind.ok_or_else(|| Error::invalid("kind", "Choose one of the kinds of tie."))?;
    let given = rights(body.rights.as_deref().unwrap_or(&usual))?;
    old_enough(tx, body.from_person_id, &from, &given).await?;
    emails::seen(tx, &caller, body.from_person_id, &clubs, &body.emails).await?;
    // Two at once for the same pair wait for each other here.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(crate::db::lock_key(&format!("tie {} {}", body.from_person_id, body.to_person_id)))
        .execute(&mut **tx)
        .await?;
    let there: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM people.relationship WHERE from_person_id = $1 AND to_person_id = $2 AND kind = $3 AND rights <> '{}' AND (ends_on IS NULL OR ends_on >= platform.today(NULL))",
    )
    .bind(body.from_person_id)
    .bind(body.to_person_id)
    .bind(&body.kind)
    .fetch_optional(&mut **tx)
    .await?;
    if there.is_some() {
        return Err(Error::conflict(format!("{from} already is \"{}\" {to}. Change the rights on that one.", kind.to_lowercase())));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights, starts_on, ends_on, confirmed) VALUES ($1, $2, $3, $4, $5, platform.today(NULL), $6, true)",
    )
    .bind(id)
    .bind(body.from_person_id)
    .bind(body.to_person_id)
    .bind(&body.kind)
    .bind(&given)
    .bind(body.ends_on)
    .execute(&mut **tx)
    .await?;
    let made = tie(tx, id).await?;
    tie_told(tx, &caller, "relationship.added", &made, None, "Rights given", format!("{kind}: {from} can {} {to}.", in_words(&given))).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

/// Change what one person may do for another, or until when. More rights or a later end needs what giving them needs. Less of either does not.
#[utoipa::path(patch, path = "/v1/relationships/{id}", operation_id = "changeRelationship", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = TieChange,
    responses((status = 200, body = TieMade), (status = 403, body = Problem), (status = 404, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_tie(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<TieChange>) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let given = rights(&body.rights)?;
    let today = crate::db::today(&mut *app.pool.acquire().await?, None).await?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/relationships/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let before = hold_tie(tx, id).await?;
    our_tie(tx, &before, &clubs).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    let over = before.ends_on.is_some_and(|d| d < today);
    let longer = before.ends_on.is_some_and(|was| body.ends_on.is_none_or(|now| now > was));
    let more = over || longer || given.iter().any(|g| !before.rights.contains(g));
    if more {
        both_ours(tx, &before, &clubs).await?;
        caller.proved_person()?;
        if before.unconfirmed {
            // Whoever gives more has seen all of them, so this confirms them, and asks for what confirming asks for.
            let both = emails::in_both(clubs.clone(), caller.clubs("people.read")?);
            emails::all_agree(tx, &caller, before.from_person_id, &both).await?;
        }
        emails::seen(tx, &caller, before.from_person_id, &clubs, &body.emails).await?;
    }
    let (from, to) = (full_name(tx, before.from_person_id).await?, full_name(tx, before.to_person_id).await?);
    old_enough(tx, before.from_person_id, &from, &given).await?;
    sqlx::query("UPDATE people.relationship SET rights = $2, ends_on = CASE WHEN $3::date IS NOT NULL THEN greatest($3, starts_on) END, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&given)
        .bind(body.ends_on)
        .execute(&mut **tx)
        .await?;
    if more {
        sure(tx, &[id]).await?;
    }
    let made = tie(tx, id).await?;
    let until = made.ends_on.map_or(String::new(), |d| format!(", until {d}"));
    let was = json!({ "rights": before.rights, "ends_on": before.ends_on });
    tie_told(tx, &caller, "relationship.changed", &made, Some(was), "Rights changed", format!("{from} can {} {to}{until}.", in_words(&given))).await?;
    let answer = Answer::new(StatusCode::OK, made.version, &made)?;
    change.finish(&app, answer).await
}

/// End a tie now. Its rights stop at once. At a club that another system runs, one that came from its files ends there and with the next load.
#[utoipa::path(post, path = "/v1/relationships/{id}/end", operation_id = "endRelationship", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = TieMade), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn end_tie(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    let clubs = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &json!({}), &format!("POST /v1/relationships/{id}/end {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let before = hold_tie(tx, id).await?;
    our_tie(tx, &before, &clubs).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    let made = stop(tx, &caller, &before).await?;
    let answer = Answer::new(StatusCode::OK, made.version, &made)?;
    change.finish(&app, answer).await
}
