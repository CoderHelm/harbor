//! A member's own things. Every answer here is written out field by field, so that nothing staff
//! keep about a person can slip into one.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::Member;
use super::oauth::{self, SignedIn};
use super::parts::{Asker, Copied, MemberBooking, MyRequest, NewBookingAsk, Outcome, Page, Paper, Pass, PassAsk, PaymentPurpose, Read, Receipt, Shared, When};
use super::public::{Dated, club_today};
use crate::app::App;
use crate::change::{self, Answer, Begin, audit, event, expected_version};
use crate::error::{Error, Problem, Result};

/// Begins a change made by a member, or gives back the answer a repeat already got.
macro_rules! begun {
    ($app:expr, $me:expr, $headers:expr, $body:expr, $route:expr) => {
        match change::begin_for(&$app, $me.key(), &$headers, $body, $route).await? {
            Begin::New(change) => change,
            Begin::Repeat(answer) => return Ok(answer),
        }
    };
}
pub(super) use begun;

/// The answer to a change: what it came to, or 202 and the request while nobody knows.
pub(super) async fn answer<T: Serialize>(db: &mut PgConnection, parts: &Shared, me: &Member, good: StatusCode, came: Outcome<T>) -> Result<Answer> {
    match came {
        Outcome::Done(made) => Ok(Answer { status: good, version: None, body: serde_json::to_value(&made)? }),
        Outcome::Checking(id) => {
            let open = parts.request(db, me.id, id).await?.ok_or_else(|| anyhow::anyhow!("an open request was not kept"))?;
            Ok(Answer { status: StatusCode::ACCEPTED, version: None, body: serde_json::to_value(&open)? })
        }
    }
}

// ------------------------------------------------------------ who may act for whom

/// The children this member may act for today: the member is an adult, the other is not, and a relationship
/// in force holds the right. `$1` is the member and `$2` the right. The one place the rule is written.
const CHILDREN: &str = "SELECT c.id FROM people.person c WHERE c.status = 'active' AND c.id <> $1 AND NOT people.is_adult(c)
    AND EXISTS (SELECT 1 FROM people.person m WHERE m.id = $1 AND m.status = 'active' AND people.is_adult(m))
    AND EXISTS (SELECT 1 FROM people.relationship r WHERE r.from_person_id = $1 AND r.to_person_id = c.id AND $2 = ANY(r.rights)
      AND (r.starts_on IS NULL OR r.starts_on <= current_date) AND (r.ends_on IS NULL OR r.ends_on >= current_date))";

/// The member, and every child they hold this right for.
pub async fn acts_for(db: &mut PgConnection, me: &Member, right: &str) -> Result<Vec<Uuid>> {
    let mut all = vec![me.id];
    all.extend(sqlx::query_scalar::<_, Uuid>(crate::db::fixed(format!("{CHILDREN} ORDER BY c.birth_date, c.id"))).bind(me.id).bind(right).fetch_all(db).await?);
    Ok(all)
}

/// Whether the member may do this for that person. Everybody else is "not found", whether they exist or not.
pub async fn may(db: &mut PgConnection, me: &Member, person: Uuid, right: &str) -> Result<()> {
    if person == me.id || acts_for(db, me, right).await?.contains(&person) { Ok(()) } else { Err(Error::not_found("person")) }
}

// ------------------------------------------------------------------ profile

#[derive(Serialize, ToSchema)]
pub struct Me {
    pub id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub preferred_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    /// The main one the club has. Change it at the club.
    pub email: Option<String>,
    pub phone: Option<String>,
    pub address: Option<HomeAddress>,
    /// Send it back in `If-Match` with a change.
    pub version: i32,
    /// What this sign-in was given.
    pub scopes: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, FromRow, ToSchema)]
pub struct HomeAddress {
    #[schema(example = "12 Quay Road")]
    pub line1: Option<String>,
    pub line2: Option<String>,
    #[schema(example = "Tidewater")]
    pub city: Option<String>,
    pub region: Option<String>,
    pub postal_code: Option<String>,
    /// Two letters.
    #[schema(example = "US")]
    pub country: Option<String>,
}

type Row = (String, String, Option<String>, Option<NaiveDate>, i32);

async fn profile(db: &mut PgConnection, me: &Member) -> Result<Me> {
    let (first_name, last_name, preferred_name, birth_date, version): Row =
        sqlx::query_as("SELECT first_name, last_name, preferred_name, birth_date, version FROM people.person WHERE id = $1")
            .bind(me.id)
            .fetch_one(&mut *db)
            .await?;
    let value = "SELECT value FROM people.person_contact WHERE person_id = $1 AND kind = $2 AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1";
    let email = sqlx::query_scalar(value).bind(me.id).bind("email").fetch_optional(&mut *db).await?;
    let phone = sqlx::query_scalar(value).bind(me.id).bind("phone").fetch_optional(&mut *db).await?;
    let address = sqlx::query_as(
        "SELECT line1, line2, city, region, postal_code, country::text AS country FROM people.person_contact
         WHERE person_id = $1 AND kind = 'address' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1",
    )
    .bind(me.id)
    .fetch_optional(db)
    .await?;
    Ok(Me { id: me.id, first_name, last_name, preferred_name, birth_date, email, phone, address, version, scopes: me.scopes.clone() })
}

/// The member who is signed in.
#[utoipa::path(get, path = "/v1/me", operation_id = "readMe", tag = "Me", responses((status = 200, body = Me), (status = 401, body = Problem)))]
pub async fn read(State(app): State<App>, me: Member) -> Result<Response> {
    me.asks("profile")?;
    let found = profile(&mut *app.pool.acquire().await?, &me).await?;
    Ok(([(header::ETAG, change::etag(found.version)?)], Json(found)).into_response())
}

/// Only what you send is changed. Send an empty text to clear a name or a phone.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct MeChange {
    pub preferred_name: Option<String>,
    #[schema(example = "+1 212 555 0142")]
    pub phone: Option<String>,
    pub address: Option<HomeAddress>,
}

/// Change what a member may change by themselves. The name, birth date and email are changed at the club.
#[utoipa::path(patch, path = "/v1/me", operation_id = "changeMe", tag = "Me", params(("If-Match" = String, Header)), request_body = MeChange,
    responses((status = 200, body = Me), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<MeChange>) -> Result<Answer> {
    me.asks("profile")?;
    let expected = expected_version(&headers)?;
    let clean = |v: &Option<String>| v.as_deref().map(str::trim).map(String::from);
    let (preferred, phone) = (clean(&body.preferred_name), clean(&body.phone));
    if preferred.as_ref().is_some_and(|p| p.chars().count() > 200) {
        return Err(Error::invalid("preferred_name", "This is longer than 200 characters."));
    }
    let phone = match phone.as_deref() {
        None | Some("") => phone,
        Some(p) => Some(harbor_core::check::phone(p).ok_or_else(|| Error::invalid("phone", "This is not a phone number."))?),
    };
    let address = body.address.as_ref().map(tidy).transpose()?;
    let mut change = begun!(app, me, headers, &body, &format!("PATCH /v1/me {expected}"));
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(me.id).execute(&mut **tx).await?;
    let before = profile(tx, &me).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    let mut changed = Vec::new();
    if let Some(name) = preferred.map(|p| Some(p).filter(|p| !p.is_empty())).filter(|p| *p != before.preferred_name) {
        sqlx::query("UPDATE people.person SET preferred_name = $2 WHERE id = $1").bind(me.id).bind(name).execute(&mut **tx).await?;
        changed.push("preferred_name");
    }
    if let Some(phone) = phone.filter(|p| Some(p.as_str()) != before.phone.as_deref().or(Some(""))) {
        replace(tx, me.id, "phone").await?;
        if !phone.is_empty() {
            sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'phone', $3, true)")
                .bind(Uuid::now_v7())
                .bind(me.id)
                .bind(phone)
                .execute(&mut **tx)
                .await?;
        }
        changed.push("phone");
    }
    if let Some(a) = address.filter(|a| Some(a) != before.address.as_ref()) {
        replace(tx, me.id, "address").await?;
        sqlx::query(
            "INSERT INTO people.person_contact (id, person_id, kind, line1, line2, city, region, postal_code, country, is_primary) VALUES ($1, $2, 'address', $3, $4, $5, $6, $7, $8, true)",
        )
        .bind(Uuid::now_v7())
        .bind(me.id)
        .bind(a.line1)
        .bind(a.line2)
        .bind(a.city)
        .bind(a.region)
        .bind(a.postal_code)
        .bind(a.country)
        .execute(&mut **tx)
        .await?;
        changed.push("address");
    }
    if changed.is_empty() {
        return change.finish(&app, Answer::new(StatusCode::OK, before.version, &before)?).await;
    }
    sqlx::query("UPDATE people.person SET version = version + 1, updated_at = now() WHERE id = $1").bind(me.id).execute(&mut **tx).await?;
    let (after, actor) = (profile(tx, &me).await?, me.actor());
    let only = |m: &Me| -> Result<Value> {
        let all = serde_json::to_value(m)?;
        Ok(changed.iter().map(|k| (k.to_string(), all[*k].clone())).collect::<serde_json::Map<_, _>>().into())
    };
    audit(tx, &actor, "person.updated", ("person", me.id), Some(me.id), Some(only(&before)?), Some(only(&after)?)).await?;
    event(tx, &actor, "person.updated", ("person", me.id), after.version, json!({ "changed": changed })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// Ends the main contact of this kind. The old one is kept, as everywhere.
async fn replace(tx: &mut PgConnection, person: Uuid, kind: &str) -> Result<()> {
    sqlx::query(
        "UPDATE people.person_contact SET ended_at = now(), is_primary = false, version = version + 1, updated_at = now()
         WHERE id = (SELECT id FROM people.person_contact WHERE person_id = $1 AND kind = $2 AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1)",
    )
    .bind(person)
    .bind(kind)
    .execute(tx)
    .await?;
    Ok(())
}

fn tidy(a: &HomeAddress) -> Result<HomeAddress> {
    let clean = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let a = HomeAddress {
        line1: clean(&a.line1),
        line2: clean(&a.line2),
        city: clean(&a.city),
        region: clean(&a.region),
        postal_code: clean(&a.postal_code),
        country: clean(&a.country).map(|c| c.to_uppercase()),
    };
    if a.line1.is_none() || a.city.is_none() {
        return Err(Error::invalid("address", "Write the street and the town."));
    }
    if [&a.line1, &a.line2, &a.city, &a.region, &a.postal_code].into_iter().flatten().any(|v| v.chars().count() > 200) {
        return Err(Error::invalid("address", "One of the lines is longer than 200 characters."));
    }
    if a.country.as_ref().is_some_and(|c| c.len() != 2 || !c.chars().all(|c| c.is_ascii_uppercase())) {
        return Err(Error::invalid("address", "Write the country as two letters."));
    }
    Ok(a)
}

// ---------------------------------------------------------------- household

/// A child the member may act for.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Child {
    pub id: Uuid,
    pub first_name: String,
    pub last_name: String,
    /// Null when the club does not have it.
    pub birth_date: Option<NaiveDate>,
    /// What the member may do for them: any of `view`, `book_for`, `sign_for`, `pay_for`.
    pub rights: Vec<String>,
}

/// The children the member is responsible for. Adults look after themselves, so a partner is not here.
#[utoipa::path(get, path = "/v1/me/household", operation_id = "readMyHousehold", tag = "Me", responses((status = 200, body = [Child]), (status = 401, body = Problem)))]
pub async fn household(State(app): State<App>, me: Member) -> Result<Json<Vec<Child>>> {
    me.asks("profile")?;
    let mut db = app.pool.acquire().await?;
    let mut all: Vec<(Uuid, String)> = Vec::new();
    for right in ["view", "book_for", "sign_for", "pay_for"] {
        all.extend(acts_for(&mut db, &me, right).await?.into_iter().filter(|p| *p != me.id).map(|p| (p, right.to_string())));
    }
    let ids: Vec<Uuid> = all.iter().map(|a| a.0).collect();
    let rows: Vec<(Uuid, String, String, Option<NaiveDate>)> =
        sqlx::query_as("SELECT id, first_name, last_name, birth_date FROM people.person WHERE id = ANY($1) ORDER BY birth_date, id")
            .bind(&ids)
            .fetch_all(&mut *db)
            .await?;
    let rights = |id: Uuid| all.iter().filter(|a| a.0 == id).map(|a| a.1.clone()).collect();
    Ok(Json(rows.into_iter().map(|(id, first_name, last_name, birth_date)| Child { id, first_name, last_name, birth_date, rights: rights(id) }).collect()))
}

// ----------------------------------------------------------------- sign-ins

/// Where the member is signed in.
#[utoipa::path(get, path = "/v1/me/sessions", operation_id = "listMySessions", tag = "Me", responses((status = 200, body = [SignedIn]), (status = 401, body = Problem)))]
pub async fn sessions(State(app): State<App>, me: Member) -> Result<Json<Vec<SignedIn>>> {
    Ok(Json(
        sqlx::query_as(
            "SELECT s.id, a.name AS app, s.device, s.created_at AS signed_in_at, s.last_used_at, s.id = $2 AS this_one FROM members.session s JOIN members.app a ON a.id = s.app_id
             WHERE s.person_id = $1 AND s.ended_at IS NULL AND s.expires_at > now() AND s.code_used_at IS NOT NULL ORDER BY s.last_used_at DESC NULLS LAST, s.id",
        )
        .bind(me.id)
        .bind(me.session)
        .fetch_all(&app.pool)
        .await?,
    ))
}

/// Sign out somewhere else, or here.
#[utoipa::path(delete, path = "/v1/me/sessions/{id}", operation_id = "endMySession", tag = "Me", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn end_session(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    let mine: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.session WHERE id = $1 AND person_id = $2 AND ended_at IS NULL)")
        .bind(id)
        .bind(me.id)
        .fetch_one(&mut *tx)
        .await?;
    if !mine {
        return Err(Error::not_found("sign-in"));
    }
    oauth::end(&mut tx, id, "by_member").await?;
    audit(&mut tx, &me.actor(), "member.signed_out", ("member_session", id), Some(me.id), None, None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ----------------------------------------------------------------- bookings

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BookingFind {
    /// One child, or the member. Leave out for everybody the member may see.
    pub person_id: Option<Uuid>,
    /// `upcoming` or `past`. Leave out for `upcoming`.
    #[param(inline)]
    pub when: Option<When>,
    /// 1 to 100. Leave out for 25.
    pub limit: Option<i64>,
    /// The `next` of the page before.
    pub after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct BookingPage {
    pub bookings: Vec<MemberBooking>,
    /// Send it as `after` for more. Null at the end.
    pub next: Option<Uuid>,
}

fn size(limit: Option<i64>) -> usize {
    limit.unwrap_or(25).clamp(1, 100) as usize
}

/// Bookings of the member and of the children they may see.
#[utoipa::path(get, path = "/v1/me/bookings", operation_id = "listMyBookings", tag = "Me", params(BookingFind), responses((status = 200, body = BookingPage), (status = 404, body = Problem)))]
pub async fn bookings(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Query(q): Query<BookingFind>) -> Result<Dated<BookingPage>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let people = match q.person_id {
        Some(person) => {
            may(&mut db, &me, person, "view").await?;
            vec![person]
        }
        None => acts_for(&mut db, &me, "view").await?,
    };
    let size = size(q.limit);
    let Read { data: mut bookings, as_of } = parts.bookings(&mut db, &people, q.when.unwrap_or(When::Upcoming), q.after, size as i64 + 1).await?;
    let next = (bookings.len() > size).then(|| bookings[size - 1].id);
    bookings.truncate(size);
    Ok(Dated(Read { data: BookingPage { bookings, next }, as_of }))
}

/// Book a class, for the member or for a child they may book for.
#[utoipa::path(post, path = "/v1/me/bookings", operation_id = "bookClass", tag = "Me", request_body = NewBookingAsk,
    responses((status = 201, body = MemberBooking), (status = 202, body = MyRequest), (status = 404, body = Problem), (status = 409, description = "Full, or booked already", body = Problem), (status = 422, body = Problem)))]
pub async fn book(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    headers: HeaderMap,
    Json(body): Json<NewBookingAsk>,
) -> Result<Answer> {
    me.asks("bookings")?;
    let person = body.person_id.unwrap_or(me.id);
    // Asked before the change begins too, since a repeat is answered with what was kept.
    may(&mut *app.pool.acquire().await?, &me, person, "book_for").await?;
    let mut change = begun!(app, me, headers, &body, "POST /v1/me/bookings");
    let tx = &mut change.tx;
    may(tx, &me, person, "book_for").await?;
    let club = parts.class_club(tx, body.class_id).await?.ok_or_else(|| Error::not_found("class"))?;
    me.site.shows(club)?;
    let actor = me.actor();
    let made = parts.book(tx, Asker { person: me.id, actor: &actor }, person, body.class_id, body.or_wait).await?;
    let said = answer(tx, &parts, &me, StatusCode::CREATED, made).await?;
    change.finish(&app, said).await
}

/// Whether the member may change this booking. When not, there is no such booking.
async fn may_change(db: &mut PgConnection, parts: &Shared, me: &Member, booking: Uuid) -> Result<()> {
    let none = || Error::not_found("booking");
    let person = parts.booking_of(db, booking).await?.ok_or_else(none)?;
    may(db, me, person, "book_for").await.map_err(|e| if matches!(&e, Error::Told(p) if p.status == 404) { none() } else { e })
}

/// Cancel a booking, or leave the waitlist. The booking says beforehand what a late one costs.
#[utoipa::path(delete, path = "/v1/me/bookings/{id}", operation_id = "cancelMyBooking", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = MemberBooking), (status = 202, body = MyRequest), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn cancel_booking(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Answer> {
    me.asks("bookings")?;
    may_change(&mut *app.pool.acquire().await?, &parts, &me, id).await?;
    let mut change = begun!(app, me, headers, &id, "DELETE /v1/me/bookings");
    let tx = &mut change.tx;
    may_change(tx, &parts, &me, id).await?;
    let actor = me.actor();
    let after = parts.cancel_booking(tx, Asker { person: me.id, actor: &actor }, id).await?;
    let said = answer(tx, &parts, &me, StatusCode::OK, after).await?;
    change.finish(&app, said).await
}

// ----------------------------------------------------------------- requests

/// The changes the member asked for that nobody has decided yet. Show them, so that nobody asks twice.
#[utoipa::path(get, path = "/v1/me/requests", operation_id = "listMyRequests", tag = "Me", responses((status = 200, body = [MyRequest]), (status = 401, body = Problem)))]
pub async fn requests(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member) -> Result<Json<Vec<MyRequest>>> {
    let mut all = parts.requests(&mut *app.pool.acquire().await?, me.id).await?;
    all.retain(|r| me.asks(r.what.scope()).is_ok());
    Ok(Json(all))
}

/// How one change stands that was answered with 202. Ask again until it is `done` or `refused`.
#[utoipa::path(get, path = "/v1/me/requests/{id}", operation_id = "readMyRequest", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = MyRequest), (status = 404, body = Problem)))]
pub async fn request(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Path(id): Path<Uuid>) -> Result<Json<MyRequest>> {
    let found = parts.request(&mut *app.pool.acquire().await?, me.id, id).await?.ok_or_else(|| Error::not_found("request"))?;
    me.asks(found.what.scope())?;
    Ok(Json(found))
}

// -------------------------------------------------------------- entry codes

/// Give this phone the member's pass, or renew it. The phone then makes entry codes by itself, for the member and
/// the children they may act for, also without a network. One phone at a time: `pass_elsewhere` until `move` is true.
#[utoipa::path(put, path = "/v1/me/pass", operation_id = "keepMyPass", tag = "Me", request_body = PassAsk,
    responses((status = 200, body = Pass), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn pass(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Json(body): Json<PassAsk>) -> Result<Json<Pass>> {
    me.asks("entry")?;
    if body.phone_key.as_deref().is_some_and(|k| !is_phone_key(k)) {
        return Err(Error::invalid("phone_key", "Send the 65 bytes of a P-256 public key as base64url without padding."));
    }
    if body.device.as_ref().is_some_and(|d| d.chars().count() > 100) {
        return Err(Error::invalid("device", "This is longer than 100 characters."));
    }
    let mut tx = app.pool.begin().await?;
    let people = acts_for(&mut tx, &me, "book_for").await?;
    let actor = me.actor();
    let made = parts.pass(&mut tx, Asker { person: me.id, actor: &actor }, me.session, &people, &body).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(made))
}

/// 65 bytes that begin with 4. Whether the point is on the curve shows when a code is checked with it.
fn is_phone_key(key: &str) -> bool {
    key.len() == 87 && key.starts_with('B') && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// End the pass of this phone. Signing out does it too.
#[utoipa::path(delete, path = "/v1/me/pass", operation_id = "endMyPass", tag = "Me", responses((status = 204), (status = 401, body = Problem)))]
pub async fn end_pass(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member) -> Result<StatusCode> {
    me.asks("entry")?;
    let mut tx = app.pool.begin().await?;
    let actor = me.actor();
    parts.end_pass(&mut tx, Asker { person: me.id, actor: &actor }, me.session).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- documents

/// Documents that still have to be signed, for the member and the children they may sign for.
#[utoipa::path(get, path = "/v1/me/documents", operation_id = "listMyDocuments", tag = "Me", responses((status = 200, body = [Paper]), (status = 401, body = Problem)))]
pub async fn documents(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member) -> Result<Dated<Vec<Paper>>> {
    me.asks("documents")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "sign_for").await?;
    Ok(Dated(parts.papers(&mut db, me.id, &people).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SignAsk {
    /// Whose documents. Leave out for the member's own.
    pub person_id: Option<Uuid>,
}

/// A link to Harbor's own page for signing. It works once and is only for this member.
#[utoipa::path(post, path = "/v1/me/sign-links", operation_id = "makeMySignLink", tag = "Me", request_body = SignAsk, responses((status = 201, body = Page), (status = 404, body = Problem)))]
pub async fn sign_link(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Json(body): Json<SignAsk>) -> Result<(StatusCode, Json<Page>)> {
    me.asks("documents")?;
    // The answer opens the documents, so it is not kept for a repeat. A second link does no harm.
    let mut tx = app.pool.begin().await?;
    let person = body.person_id.unwrap_or(me.id);
    may(&mut tx, &me, person, "sign_for").await?;
    let actor = me.actor();
    let page = parts.sign_link(&mut tx, Asker { person: me.id, actor: &actor }, person).await?;
    tx.commit().await?;
    app.publish().await;
    Ok((StatusCode::CREATED, Json(page)))
}

// -------------------------------------------------------------------- money

/// What the member owes at one club.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Balance {
    pub club_id: Uuid,
    pub club: String,
    /// Below zero when the club owes the member.
    pub owes_minor: i64,
    pub currency: String,
    /// The card or bank account on file, as the provider names it.
    #[schema(example = "Visa ending 4242")]
    pub pays_with: Option<String>,
    pub pays_with_expires_on: Option<NaiveDate>,
}

/// What the member owes, at each club where they pay. Only their own accounts.
#[utoipa::path(get, path = "/v1/me/balance", operation_id = "readMyBalance", tag = "Me", responses((status = 200, body = [Balance]), (status = 401, body = Problem)))]
pub async fn balance(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member) -> Result<Dated<Vec<Balance>>> {
    me.asks("billing")?;
    let mut db = app.pool.acquire().await?;
    let as_of = parts.as_of(&mut db, Copied::Balance, &[me.id]).await?;
    let data = sqlx::query_as(
        "SELECT a.club_id, c.name AS club, a.currency::text AS currency,
           coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable'), 0)::bigint AS owes_minor,
           pm.label AS pays_with, pm.expires_on AS pays_with_expires_on
         FROM billing.account a JOIN platform.club c ON c.id = a.club_id
         LEFT JOIN LATERAL (SELECT coalesce(label, initcap(kind)) AS label, expires_on FROM billing.payment_method WHERE account_id = a.id AND is_default LIMIT 1) pm ON true
         WHERE a.person_id = $1 ORDER BY c.name, a.id",
    )
    .bind(me.id)
    .fetch_all(&mut *db)
    .await?;
    Ok(Dated(Read { data, as_of }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReceiptFind {
    /// 1 to 100. Leave out for 25.
    pub limit: Option<i64>,
    /// The `next` of the page before.
    pub after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct ReceiptPage {
    pub receipts: Vec<Receipt>,
    /// Send it as `after` for more. Null at the end.
    pub next: Option<Uuid>,
}

/// The member's own bills and receipts, newest first.
#[utoipa::path(get, path = "/v1/me/receipts", operation_id = "listMyReceipts", tag = "Me", params(ReceiptFind), responses((status = 200, body = ReceiptPage), (status = 401, body = Problem)))]
pub async fn receipts(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Query(q): Query<ReceiptFind>) -> Result<Dated<ReceiptPage>> {
    me.asks("billing")?;
    let size = size(q.limit);
    let Read { data: mut receipts, as_of } = parts.receipts(&mut *app.pool.acquire().await?, me.id, q.after, size as i64 + 1).await?;
    let next = (receipts.len() > size).then(|| receipts[size - 1].id);
    receipts.truncate(size);
    Ok(Dated(Read { data: ReceiptPage { receipts, next }, as_of }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PaymentAsk {
    pub club_id: Uuid,
    pub purpose: PaymentPurpose,
    /// Where to come back to: a page of one of the app's allowed origins, or one of its redirect addresses.
    #[schema(example = "https://www.example.com/account")]
    pub return_url: String,
}

/// A page of the payment provider's own, to pay or to store a card. Send the member there. Card details never reach the app or Harbor.
#[utoipa::path(post, path = "/v1/me/payment-pages", operation_id = "makeMyPaymentPage", tag = "Me", request_body = PaymentAsk,
    responses((status = 201, body = Page), (status = 202, body = MyRequest), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn payment_page(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    headers: HeaderMap,
    Json(body): Json<PaymentAsk>,
) -> Result<Answer> {
    me.asks("billing")?;
    back_to(&me, &body.return_url)?;
    let mut change = begun!(app, me, headers, &body, "POST /v1/me/payment-pages");
    let tx = &mut change.tx;
    club_today(tx, &me.site, body.club_id).await?;
    let actor = me.actor();
    let page = parts.payment_page(tx, Asker { person: me.id, actor: &actor }, body.club_id, body.purpose, &body.return_url).await?;
    let said = answer(tx, &parts, &me, StatusCode::CREATED, page).await?;
    change.finish(&app, said).await
}

/// Refuses to send a member anywhere the app does not own.
pub(super) fn back_to(me: &Member, address: &str) -> Result<()> {
    if me.site.may_return_to(address) { Ok(()) } else { Err(Error::invalid("return_url", "Use a page of one of the app's allowed origins.")) }
}
