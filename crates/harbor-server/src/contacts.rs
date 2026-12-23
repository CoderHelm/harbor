//! How to reach a member: phones, addresses, the way they prefer, and whom to call in an emergency. Emails have rules of
//! their own in [`crate::emails`], since a member signs in with one.
//!
//! A phone is only what somebody wrote down. Nobody has shown that it is theirs, so it never signs anybody in, never gives an
//! account back, and never gets a link that opens or pays something. `tests/contacts.rs` holds every place that reads one.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::check;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, Change, audit, event};
use crate::developer::limits::{self, count};
use crate::developer::me::{HomeAddress, tidy};
use crate::error::{Error, Problem, Result};
use crate::people::{self, Profile};

const WAYS: &[&str] = &["email", "phone", "text"];
/// More than this for one member helps nobody who has to call.
const MOST: usize = 2;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PhoneFields {
    /// Null takes the one before away and puts none in its place. One they have already becomes their main one.
    #[schema(example = "+12125550134")]
    pub phone: Option<String>,
    /// Such as `mobile` or `work`.
    #[schema(max_length = 100)]
    pub label: Option<String>,
    /// The id of the contact it takes the place of. Leave out for their main phone.
    pub instead_of: Option<Uuid>,
    /// Puts it beside the ones they have, in place of none.
    #[serde(default)]
    pub add: bool,
    /// Where you are when you work at several clubs. It stays in the history.
    pub club_id: Option<Uuid>,
    /// Why, if there is something to say. It stays in the history with your name.
    #[schema(example = "New number", max_length = 200)]
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AddressFields {
    /// Null takes the one before away and puts none in its place. It changes this person's address and nobody else's in
    /// their household.
    pub address: Option<HomeAddress>,
    /// Such as `home`.
    #[schema(max_length = 100)]
    pub label: Option<String>,
    /// The id of the contact it takes the place of. Leave out for their main address.
    pub instead_of: Option<Uuid>,
    /// Puts it beside the ones they have, in place of none.
    #[serde(default)]
    pub add: bool,
    /// Where you are when you work at several clubs. It stays in the history.
    pub club_id: Option<Uuid>,
    /// Why, if there is something to say. It stays in the history with your name.
    #[schema(max_length = 200)]
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ContactBack {
    /// Where you are when you work at several clubs. It stays in the history.
    pub club_id: Option<Uuid>,
    #[schema(example = "The new number was wrong", max_length = 200)]
    pub reason: Option<String>,
}

/// What is written: a phone or an address.
#[derive(Clone, PartialEq)]
enum What {
    Phone(String),
    Address(HomeAddress),
}

impl What {
    fn is(&self, row: &Row) -> bool {
        match self {
            What::Phone(p) => row.value.as_ref() == Some(p),
            What::Address(a) => *a == row.address,
        }
    }
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    value: Option<String>,
    label: Option<String>,
    #[sqlx(flatten)]
    address: HomeAddress,
    is_primary: bool,
}

const ROW: &str =
    "SELECT id, kind, value, label, line1, line2, city, region, postal_code, country::text AS country, is_primary, ended_at FROM people.person_contact";

struct Wish<'a> {
    kind: &'a str,
    what: Option<What>,
    label: Option<String>,
    instead_of: Option<Uuid>,
    add: bool,
    club_id: Option<Uuid>,
    reason: Option<String>,
}

fn short(field: &str, text: &Option<String>, most: usize) -> Result<Option<String>> {
    let Some(text) = text.as_deref().map(str::trim).filter(|t| !t.is_empty()) else { return Ok(None) };
    if text.chars().count() > most {
        return Err(Error::invalid(field, format!("Use up to {most} characters.")));
    }
    if check::holds_card_number(text) {
        return Err(Error::invalid(field, "This seems to hold a card number. Never write one here."));
    }
    Ok(Some(text.to_string()))
}

fn phone(field: &str, text: &str) -> Result<String> {
    check::phone(text.trim()).ok_or_else(|| Error::invalid(field, "This is not a phone number."))
}

/// The address of somebody who has none yet.
pub(crate) async fn first_address(db: &mut PgConnection, person: Uuid, a: &HomeAddress) -> Result<()> {
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, line1, line2, city, region, postal_code, country, is_primary) VALUES ($1, $2, 'address', $3, $4, $5, $6, $7, $8, true)")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(&a.line1)
        .bind(&a.line2)
        .bind(&a.city)
        .bind(&a.region)
        .bind(&a.postal_code)
        .bind(&a.country)
        .execute(db)
        .await?;
    Ok(())
}

/// What was done to a contact, in words for a history.
pub(crate) fn in_words(line: &Value) -> String {
    let what = match line["kind"].as_str() {
        Some("phone") => "Phone",
        Some("address") => "Address",
        Some("contact_by") => "How they like to be reached",
        Some("emergency") => "Emergency contact",
        _ => "Email",
    };
    let did = match line["did"].as_str() {
        Some("added") => "added",
        Some("taken_away") => "taken away",
        Some("main") => "made the main one",
        _ => "changed",
    };
    format!("{what} {did}")
}

/// The club a change is written down for: the one that was named, or the only one of the caller's that knows this person.
async fn at(db: &mut PgConnection, person: Uuid, mine: &Option<Vec<Uuid>>, named: Option<Uuid>) -> Result<Option<Uuid>> {
    let clubs = match (named, mine) {
        (Some(club), Some(mine)) if !mine.contains(&club) => Vec::new(),
        (Some(club), _) => vec![club],
        (None, Some(mine)) => mine.clone(),
        (None, None) => return Ok(None),
    };
    let known: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club WHERE id = ANY($2) AND people.at_clubs($1, ARRAY[id])")
        .bind(person)
        .bind(&clubs)
        .fetch_all(db)
        .await?;
    match (named, known.as_slice()) {
        (Some(_), []) => Err(Error::invalid("club_id", "Choose one of your clubs that knows this person.")),
        (_, [one]) => Ok(Some(*one)),
        _ => Ok(None),
    }
}

/// Counts the changes of one caller. Nobody is stopped, but whoever makes more than usual is in Activity, where those who
/// look after every club see it.
async fn counted(app: &App, caller: &Caller) -> Result<()> {
    if limits::add(&app.pool, &limits::CONTACTS, &caller.id().to_string()).await? == limits::CONTACTS.most + 1 {
        let who = if caller.person().is_ok() { "staff_user" } else { "api_key" };
        let says = format!("More than {} changes to phones, addresses and other contacts within an hour.", limits::CONTACTS.most);
        let after = json!({ "title": "Many contacts changed", "says": says });
        audit(&mut *app.pool.acquire().await?, &caller.actor(), "contacts.many_changed", (who, caller.id()), None, None, Some(after)).await?;
    }
    Ok(())
}

/// Whom it is about, held until the end, for a caller who looks after them at one club at least.
async fn hold(tx: &mut PgConnection, id: Uuid, mine: &Option<Vec<Uuid>>, expected: i32) -> Result<Profile> {
    let id = people::known_at(tx, id, mine).await?;
    let person = people::profile(tx, id, true).await?;
    if person.version != expected {
        return Err(Error::stale());
    }
    Ok(person)
}

/// Writes down that something changed and never what it was: that stays with the contact, and goes with the person.
async fn done(app: &App, mut change: Change, caller: &Caller, id: Uuid, changed: &str, after: Value) -> Result<Answer> {
    let tx = &mut change.tx;
    sqlx::query("UPDATE people.person SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let (person, actor) = (people::profile(tx, id, false).await?, caller.actor());
    audit(tx, &actor, "person.contact_changed", ("person", id), Some(id), None, Some(after)).await?;
    event(tx, &actor, "person.updated", ("person", id), person.version, json!({ "changed": [changed] })).await?;
    change.finish(app, Answer::new(StatusCode::OK, person.version, &person)?).await
}

async fn write(app: &App, mut change: Change, caller: &Caller, person: Profile, mine: &Option<Vec<Uuid>>, wish: Wish<'_>) -> Result<Answer> {
    let (tx, id) = (&mut change.tx, person.id);
    let club = at(tx, id, mine, wish.club_id).await?;
    let sql = format!("{ROW} WHERE person_id = $1 AND kind = $2 AND ended_at IS NULL ORDER BY is_primary DESC, id FOR UPDATE");
    let all: Vec<Row> = sqlx::query_as(crate::db::fixed(sql)).bind(id).bind(wish.kind).fetch_all(&mut **tx).await?;
    let old = match (wish.instead_of, wish.add) {
        (Some(contact), _) => Some(all.iter().find(|c| c.id == contact).ok_or_else(|| Error::invalid("instead_of", "They do not have this any more."))?),
        (None, true) => None,
        (None, false) => all.first(),
    };
    let there = wish.what.as_ref().and_then(|what| all.iter().find(|c| what.is(c)));
    let mut did = "changed";
    let mut now: Option<Uuid> = None;
    let mut over = old.map(|o| (o.id, o.is_primary));
    match (&wish.what, there, old) {
        (None, _, None) => return Err(Error::invalid(wish.kind, "There is nothing to take away.")),
        (None, _, Some(_)) => did = "taken_away",
        (Some(_), Some(same), _) => {
            // One that was named goes, and any other stays beside the one that is the main one now.
            over = over.filter(|o| wish.instead_of == Some(o.0) && o.0 != same.id);
            let first = !same.is_primary && !wish.add && old.is_none_or(|o| o.is_primary);
            let says = wish.label.is_some() && wish.label != same.label;
            if !first && !says && over.is_none() {
                return change.finish(app, Answer::new(StatusCode::OK, person.version, &person)?).await;
            }
            if first {
                did = "main";
                sqlx::query("UPDATE people.person_contact SET is_primary = false, version = version + 1, updated_at = now() WHERE person_id = $1 AND kind = $2 AND is_primary AND ended_at IS NULL")
                    .bind(id)
                    .bind(wish.kind)
                    .execute(&mut **tx)
                    .await?;
            }
            sqlx::query("UPDATE people.person_contact SET is_primary = is_primary OR $2, label = coalesce($3, label), version = version + 1, updated_at = now() WHERE id = $1")
                .bind(same.id)
                .bind(first)
                .bind(&wish.label)
                .execute(&mut **tx)
                .await?;
            now = Some(same.id);
        }
        (Some(_), None, None) => did = "added",
        (Some(_), None, Some(_)) => {}
    }
    if let Some((old, _)) = over {
        sqlx::query("UPDATE people.person_contact SET ended_at = now(), is_primary = false, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(old)
            .execute(&mut **tx)
            .await?;
    }
    if let (Some(what), None) = (&wish.what, there) {
        let new = Uuid::now_v7();
        let (value, a) = match what {
            What::Phone(p) => (Some(p), HomeAddress::default()),
            What::Address(a) => (None, a.clone()),
        };
        // The word for the one before says what this one is as well, unless somebody says something else.
        let label = wish.label.clone().or_else(|| old.and_then(|o| o.label.clone()));
        sqlx::query(
            "INSERT INTO people.person_contact (id, person_id, kind, value, label, line1, line2, city, region, postal_code, country, is_primary)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(new)
        .bind(id)
        .bind(wish.kind)
        .bind(value)
        .bind(label)
        .bind(a.line1)
        .bind(a.line2)
        .bind(a.city)
        .bind(a.region)
        .bind(a.postal_code)
        .bind(a.country)
        .bind(over.map_or(all.is_empty(), |o| o.1))
        .execute(&mut **tx)
        .await?;
        now = Some(new);
    }
    let after = json!({ "kind": wish.kind, "did": did, "contact_id": now, "instead_of": over.map(|o| o.0), "club_id": club, "reason": wish.reason });
    done(app, change, caller, id, wish.kind, after).await
}

/// Change a member's phone, add one or take one away. Whoever looks after members at one of their clubs can do this. The one
/// before stays in their contacts as over, and can be put back. Nobody can sign in with a phone.
#[utoipa::path(put, path = "/v1/people/{id}/phone", operation_id = "changePhone", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = PhoneFields,
    responses((status = 200, body = Profile), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_phone(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<PhoneFields>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    let new = body.phone.as_deref().filter(|p| !p.trim().is_empty()).map(|p| phone("phone", p)).transpose()?;
    let wish = Wish {
        kind: "phone",
        what: new.map(What::Phone),
        label: short("label", &body.label, 100)?,
        instead_of: body.instead_of,
        add: body.add,
        club_id: body.club_id,
        reason: short("reason", &body.reason, 200)?,
    };
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/phone {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let person = hold(&mut change.tx, id, &mine, expected).await?;
    let answer = write(&app, change, &caller, person, &mine, wish).await?;
    counted(&app, &caller).await?;
    Ok(answer)
}

/// Change a member's address, add one or take one away. Whoever looks after members at one of their clubs can do this. The
/// one before stays in their contacts as over, and can be put back.
#[utoipa::path(put, path = "/v1/people/{id}/address", operation_id = "changeAddress", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AddressFields,
    responses((status = 200, body = Profile), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_address(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AddressFields>,
) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    let wish = Wish {
        kind: "address",
        what: body.address.as_ref().map(tidy).transpose()?.map(What::Address),
        label: short("label", &body.label, 100)?,
        instead_of: body.instead_of,
        add: body.add,
        club_id: body.club_id,
        reason: short("reason", &body.reason, 200)?,
    };
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/address {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let person = hold(&mut change.tx, id, &mine, expected).await?;
    let answer = write(&app, change, &caller, person, &mine, wish).await?;
    counted(&app, &caller).await?;
    Ok(answer)
}

/// The lines about a contact, whichever of two records that became one it was written for.
const TOLD: &str = "platform.audit_log l WHERE l.person_id IN (SELECT id FROM people.person WHERE id = $1 OR merged_into = $1)
    AND l.action IN ('person.contact_changed', 'person.email_changed')";

/// Put a phone or an address back that is over. It takes the place of the one that came instead of it, when that one still
/// counts. An email is put back with `changeEmail`, since it opens an account.
#[utoipa::path(post, path = "/v1/people/{id}/contacts/{contact}/put-back", operation_id = "putContactBack", tag = "People",
    params(("id" = Uuid, Path), ("contact" = Uuid, Path), ("If-Match" = String, Header)), request_body = ContactBack,
    responses((status = 200, body = Profile), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn put_back(
    State(app): State<App>,
    caller: Caller,
    Path((id, contact)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ContactBack>,
) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    let reason = short("reason", &body.reason, 200)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/people/{id}/contacts/{contact}/put-back {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let person = hold(tx, id, &mine, expected).await?;
    let sql = format!("{ROW} WHERE id = $1 AND person_id = $2 AND ended_at IS NOT NULL");
    let row: Option<Row> = sqlx::query_as(crate::db::fixed(sql)).bind(contact).bind(person.id).fetch_optional(&mut **tx).await?;
    let row = row.ok_or_else(|| Error::not_found("contact"))?;
    let kind: String = sqlx::query_scalar("SELECT kind FROM people.person_contact WHERE id = $1").bind(contact).fetch_one(&mut **tx).await?;
    let (kind, what) = match (kind.as_str(), row.value) {
        ("phone", Some(p)) => ("phone", What::Phone(p)),
        ("address", _) => ("address", What::Address(row.address)),
        _ => return Err(Error::conflict("An email is changed under Change email, because they sign in with it.")),
    };
    let sql = format!(
        "SELECT c.id FROM people.person_contact c WHERE c.person_id = $1 AND c.ended_at IS NULL
           AND c.id::text = (SELECT l.after ->> 'contact_id' FROM {TOLD} AND l.after ->> 'instead_of' = $2::text ORDER BY l.occurred_at DESC LIMIT 1)"
    );
    let instead: Option<Uuid> = sqlx::query_scalar(crate::db::fixed(sql)).bind(person.id).bind(contact).fetch_optional(&mut **tx).await?;
    let wish = Wish { kind, what: Some(what), label: row.label, instead_of: instead, add: instead.is_none(), club_id: body.club_id, reason };
    let answer = write(&app, change, &caller, person, &mine, wish).await?;
    counted(&app, &caller).await?;
    Ok(answer)
}

/// A contact of a member, now or before, and who wrote it down.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ContactKept {
    pub id: Uuid,
    /// `email`, `phone` or `address`.
    pub kind: String,
    pub value: Option<String>,
    pub label: Option<String>,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub address: HomeAddress,
    pub is_primary: bool,
    pub since: DateTime<Utc>,
    /// Who put it in. Null when it came with the person, a file or a merge.
    pub set_by: Option<String>,
    /// A program did it with an API key.
    pub set_by_key: bool,
    pub set_at: Option<String>,
    /// Empty while it counts.
    pub ended_at: Option<DateTime<Utc>>,
    pub ended_by: Option<String>,
    pub ended_by_key: bool,
    /// The club of whoever ended it, where that is known.
    pub ended_at_club: Option<String>,
    pub reason: Option<String>,
}

/// Every phone, address and email of a member, also those that are over, with who changed them, when and at which club.
/// Every club that knows the member sees the same.
#[utoipa::path(get, path = "/v1/people/{id}/contacts", operation_id = "listContacts", tag = "People", params(("id" = Uuid, Path)),
    responses((status = 200, body = [ContactKept]), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<ContactKept>>> {
    let mine = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &mine).await?;
    let sql = format!(
        "WITH told AS (SELECT l.id, l.occurred_at, l.actor, l.after, (SELECT name FROM platform.club WHERE id = (l.after ->> 'club_id')::uuid) AS club FROM {TOLD})
         SELECT c.id, c.kind, c.value, c.label, c.line1, c.line2, c.city, c.region, c.postal_code, c.country::text AS country, c.is_primary, c.created_at AS since,
           s.actor ->> 'name' AS set_by, coalesce(s.actor ->> 'kind' = 'key', false) AS set_by_key, s.club AS set_at,
           c.ended_at, e.actor ->> 'name' AS ended_by, coalesce(e.actor ->> 'kind' = 'key', false) AS ended_by_key, e.club AS ended_at_club,
           coalesce(e.after, s.after) ->> 'reason' AS reason
         FROM people.person_contact c
         LEFT JOIN LATERAL (SELECT * FROM told WHERE after ->> 'contact_id' = c.id::text ORDER BY occurred_at, id LIMIT 1) s ON true
         LEFT JOIN LATERAL (SELECT * FROM told WHERE c.ended_at IS NOT NULL AND after ->> 'instead_of' = c.id::text ORDER BY occurred_at DESC, id DESC LIMIT 1) e ON true
         WHERE c.person_id = $1 ORDER BY c.ended_at DESC NULLS FIRST, array_position(ARRAY['email', 'phone', 'address'], c.kind), c.is_primary DESC, c.id"
    );
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_all(&mut *db).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ContactWay {
    /// `email`, `phone` or `text`. Null when they did not say. It tells staff how to reach them. Harbor itself writes emails.
    #[schema(example = "phone")]
    pub contact_by: Option<String>,
    pub club_id: Option<Uuid>,
}

/// Write down how a member likes to be reached.
#[utoipa::path(put, path = "/v1/people/{id}/contact-way", operation_id = "changeContactWay", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ContactWay,
    responses((status = 200, body = Profile), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_way(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<ContactWay>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    let expected = change::expected_version(&headers)?;
    if body.contact_by.as_deref().is_some_and(|w| !WAYS.contains(&w)) {
        return Err(Error::invalid("contact_by", "Choose email, phone or text."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/contact-way {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let person = hold(tx, id, &mine, expected).await?;
    if person.contact_by == body.contact_by {
        return change.finish(&app, Answer::new(StatusCode::OK, person.version, &person)?).await;
    }
    let club = at(tx, person.id, &mine, body.club_id).await?;
    sqlx::query("UPDATE people.person SET contact_by = $2 WHERE id = $1").bind(person.id).bind(&body.contact_by).execute(&mut **tx).await?;
    let answer = done(&app, change, &caller, person.id, "contact_by", json!({ "kind": "contact_by", "did": "changed", "club_id": club })).await?;
    counted(&app, &caller).await?;
    Ok(answer)
}

#[derive(Clone, PartialEq, Serialize, Deserialize, FromRow, ToSchema)]
pub struct EmergencyContact {
    #[schema(example = "Mira Moss", max_length = 200)]
    pub name: String,
    /// What they are to the member.
    #[schema(example = "Mother", max_length = 100)]
    pub relation: Option<String>,
    #[schema(example = "+12125550135")]
    pub phone: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmergencyContacts {
    /// All of them, in the order in which to call. Two at most. An empty list takes them away.
    pub contacts: Vec<EmergencyContact>,
    pub club_id: Option<Uuid>,
}

/// Whom to call when something happens to this person, first the one to call first.
pub(crate) async fn emergency(db: &mut PgConnection, person: Uuid) -> Result<Vec<EmergencyContact>> {
    Ok(sqlx::query_as("SELECT name, relation, phone FROM people.emergency_contact WHERE person_id = $1 ORDER BY id").bind(person).fetch_all(db).await?)
}

/// Write down whom to call when something happens to a member. They are somebody else, so ask for no more than a call needs.
/// Harbor never writes to them. The ones that were there before are deleted. A person does this, never a key.
#[utoipa::path(put, path = "/v1/people/{id}/emergency-contacts", operation_id = "changeEmergencyContacts", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = EmergencyContacts,
    responses((status = 200, body = Profile), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_emergency(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<EmergencyContacts>,
) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    caller.person()?;
    let expected = change::expected_version(&headers)?;
    if body.contacts.len() > MOST {
        return Err(Error::invalid("contacts", format!("Write down {MOST} at most.")));
    }
    let mut new = Vec::new();
    for c in &body.contacts {
        let name = short("name", &Some(c.name.clone()), 200)?.ok_or_else(|| Error::invalid("name", "Write their name."))?;
        new.push(EmergencyContact { name, relation: short("relation", &c.relation, 100)?, phone: phone("phone", &c.phone)? });
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/emergency-contacts {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let person = hold(tx, id, &mine, expected).await?;
    if emergency(tx, person.id).await? == new {
        return change.finish(&app, Answer::new(StatusCode::OK, person.version, &person)?).await;
    }
    let club = at(tx, person.id, &mine, body.club_id).await?;
    sqlx::query("DELETE FROM people.emergency_contact WHERE person_id = $1").bind(person.id).execute(&mut **tx).await?;
    for c in &new {
        sqlx::query("INSERT INTO people.emergency_contact (id, person_id, name, relation, phone) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(person.id)
            .bind(&c.name)
            .bind(&c.relation)
            .bind(&c.phone)
            .execute(&mut **tx)
            .await?;
    }
    let did = if new.is_empty() { "taken_away" } else { "changed" };
    let answer = done(&app, change, &caller, person.id, "emergency_contacts", json!({ "kind": "emergency", "did": did, "club_id": club })).await?;
    counted(&app, &caller).await?;
    Ok(answer)
}

// ------------------------------------------------------------------ already here?

#[derive(Deserialize, ToSchema)]
pub struct AlikeAsk {
    #[schema(example = "June")]
    pub first_name: Option<String>,
    #[schema(example = "Harrow")]
    pub last_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    #[schema(example = "june.harrow@example.com")]
    pub email: Option<String>,
    pub phone: Option<String>,
}

/// Somebody who may be the one that is about to be added.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Alike {
    pub id: Uuid,
    pub name: String,
    pub birth_year: Option<i32>,
    /// Null when it is a club you do not look after.
    pub home_club: Option<String>,
    /// The plan they are on at one of your clubs.
    pub plan: Option<String>,
    /// What is the same: `email`, `phone` or `name`, which is the name together with the birth date.
    pub matched_by: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct AlikePage {
    /// Three at most, the likeliest first.
    pub people: Vec<Alike>,
}

/// Look whether somebody is here already before you add them. It takes the exact email, the phone, or the last name with the
/// birth date and a first name like it. A last name alone finds nobody. It knows only the members of your own clubs, so an
/// empty list does not say that Harbor has never seen them.
#[utoipa::path(post, path = "/v1/people/alike", operation_id = "findAlike", tag = "People", request_body = AlikeAsk,
    responses((status = 200, body = AlikePage), (status = 429, body = Problem)))]
pub async fn alike(State(app): State<App>, caller: Caller, Json(q): Json<AlikeAsk>) -> Result<Json<AlikePage>> {
    let mine = caller.clubs("people.write")?;
    let clean = |t: &Option<String>| t.as_deref().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty());
    let email = clean(&q.email).and_then(|e| check::email(&e));
    // Written with the country in one place and without it in the other, it is still the same phone.
    let digits: Option<String> = clean(&q.phone).and_then(|p| check::phone(&p)).map(|p| p.trim_start_matches('+').to_string());
    let ends = digits.map(|d| if d.len() < 9 { d } else { format!("%{}", &d[d.len() - 9..]) });
    let named = clean(&q.first_name).zip(clean(&q.last_name)).zip(q.birth_date);
    if email.is_none() && ends.is_none() && named.is_none() {
        return Ok(Json(AlikePage { people: Vec::new() }));
    }
    count(&app.pool, None, &limits::ALIKE, &caller.id().to_string()).await?;
    let ((first, last), born) = named.map_or(((None, None), None), |((f, l), b)| ((Some(f), Some(l)), Some(b)));
    // A phone that is marked for emergencies is somebody else's.
    let people = sqlx::query_as(
        "WITH found AS (
           SELECT person_id AS id, 'email' AS by FROM people.person_contact WHERE kind = 'email' AND ended_at IS NULL AND lower(value) = $1
           UNION SELECT person_id, 'phone' FROM people.person_contact WHERE kind = 'phone' AND ended_at IS NULL AND value LIKE $2 AND coalesce(label, '') NOT ILIKE '%emergency%'
           UNION SELECT id, 'name' FROM people.person WHERE lower(last_name) = $4 AND birth_date = $5
             AND (similarity(lower(first_name), $3) > 0.3 OR lower(preferred_name) = $3))
         SELECT p.id, p.first_name || ' ' || p.last_name AS name, extract(year FROM p.birth_date)::int AS birth_year,
           (SELECT c.name FROM platform.club c WHERE c.id = p.home_club_id AND ($6::uuid[] IS NULL OR c.id = ANY($6))) AS home_club,
           (SELECT pl.name FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
             WHERE mp.person_id = p.id AND m.state IN ('active', 'frozen') AND ($6::uuid[] IS NULL OR m.club_id = ANY($6)) ORDER BY m.state, m.starts_on DESC LIMIT 1) AS plan,
           array_agg(f.by ORDER BY f.by) AS matched_by
         FROM found f JOIN people.person p ON p.id = f.id
         WHERE p.merged_into IS NULL AND people.at_clubs(p.id, $6) GROUP BY p.id
         ORDER BY count(*) DESC, bool_or(f.by = 'name') DESC, p.id LIMIT 3",
    )
    .bind(email)
    .bind(ends)
    .bind(first)
    .bind(last)
    .bind(born)
    .bind(mine)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(AlikePage { people }))
}
