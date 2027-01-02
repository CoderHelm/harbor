//! A member's own things. Every answer here is written out field by field, so that nothing staff
//! keep about a person can slip into one.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::Member;
use super::oauth::{self, SignedIn};
use super::parts::{Asker, MemberBooking, NewBookingAsk, Page, Paper, PaymentPurpose, Receipt, Shared, When};
use super::public::club_today;
use crate::app::App;
use crate::change::{self, Answer, Begin, audit, event, expected_version};
use crate::connected::mine::{self, MyRequest};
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

// ------------------------------------------------------------ who may act for whom

/// The children this member may act for today: the member is an adult, the other is not, and a relationship
/// in force holds the right. `$1` is the member and `$2` the right. The one place the rule is written.
const CHILDREN: &str = "SELECT c.id FROM people.person c WHERE c.status = 'active' AND c.id <> $1 AND NOT people.is_adult(c)
    AND EXISTS (SELECT 1 FROM people.person m WHERE m.id = $1 AND m.status = 'active' AND people.is_adult(m))
    AND EXISTS (SELECT 1 FROM people.relationship r WHERE r.from_person_id = $1 AND r.to_person_id = c.id AND $2 = ANY(r.rights)
      AND (r.starts_on IS NULL OR r.starts_on <= platform.today(NULL)) AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL)))";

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
    /// No club of this member has switched to Harbor yet, so nothing can be booked, changed or paid here. They keep using what
    /// they use today.
    pub not_yet: bool,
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
    .fetch_optional(&mut *db)
    .await?;
    let not_yet = mine::not_yet(db, me.id).await?;
    Ok(Me { not_yet, id: me.id, first_name, last_name, preferred_name, birth_date, email, phone, address, version, scopes: me.scopes.clone() })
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
    oauth::sign_out(&mut tx, id, "by_member", Some(me.site.id)).await?;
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

pub(super) fn size(limit: Option<i64>) -> usize {
    limit.unwrap_or(25).clamp(1, 100) as usize
}

/// Bookings of the member and of the children they may see.
#[utoipa::path(get, path = "/v1/me/bookings", operation_id = "listMyBookings", tag = "Me", params(BookingFind), responses((status = 200, body = BookingPage), (status = 404, body = Problem)))]
pub async fn bookings(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Query(q): Query<BookingFind>) -> Result<Json<BookingPage>> {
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
    let mut bookings = parts.bookings(&mut db, &people, q.when.unwrap_or(When::Upcoming), q.after, size as i64 + 1).await?;
    let next = (bookings.len() > size).then(|| bookings[size - 1].id);
    bookings.truncate(size);
    Ok(Json(BookingPage { bookings, next }))
}

/// Book a class, for the member or for a child they may book for.
#[utoipa::path(post, path = "/v1/me/bookings", operation_id = "bookClass", tag = "Me", request_body = NewBookingAsk,
    responses((status = 201, body = MemberBooking), (status = 202, description = "The club was asked, and its answer is not here yet", body = MyRequest), (status = 404, body = Problem),
        (status = 409, description = "Full, booked already, or `sign_first` when a document has to be signed before", body = Problem), (status = 422, body = Problem)))]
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
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, "POST /v1/me/bookings").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return mine::again(&app, &parts, answer).await,
    };
    let tx = &mut change.tx;
    may(tx, &me, person, "book_for").await?;
    let club = parts.class_club(tx, body.class_id).await?.ok_or_else(|| Error::not_found("class"))?;
    me.site.shows(club)?;
    let actor = me.actor();
    let by = Asker { person: me.id, actor: &actor };
    if let Some(asked) = mine::book(tx, &by, person, body.class_id, body.or_wait).await? {
        return mine::finish(&app, &parts, change, asked).await;
    }
    let made = parts.book(tx, by, person, body.class_id, body.or_wait).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

/// Whether the member may change this booking. When not, there is no such booking.
async fn may_change(db: &mut PgConnection, parts: &Shared, me: &Member, booking: Uuid) -> Result<()> {
    let none = || Error::not_found("booking");
    let person = parts.booking_of(db, booking).await?.ok_or_else(none)?;
    may(db, me, person, "book_for").await.map_err(|e| if matches!(&e, Error::Told(p) if p.status == 404) { none() } else { e })
}

/// Cancel a booking, or leave the waitlist. The booking says beforehand what a late one costs.
#[utoipa::path(delete, path = "/v1/me/bookings/{id}", operation_id = "cancelMyBooking", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = MemberBooking), (status = 202, description = "The club was asked, and its answer is not here yet", body = MyRequest), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn cancel_booking(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Answer> {
    me.asks("bookings")?;
    may_change(&mut *app.pool.acquire().await?, &parts, &me, id).await?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &id, "DELETE /v1/me/bookings").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return mine::again(&app, &parts, answer).await,
    };
    let tx = &mut change.tx;
    may_change(tx, &parts, &me, id).await?;
    let actor = me.actor();
    let by = Asker { person: me.id, actor: &actor };
    if let Some(asked) = mine::cancel(tx, &by, id).await? {
        return mine::finish(&app, &parts, change, asked).await;
    }
    let after = parts.cancel_booking(tx, by, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &after)?).await
}

// ---------------------------------------------------------------- documents

/// Documents that still have to be signed, for the member and the children they may sign for.
#[utoipa::path(get, path = "/v1/me/documents", operation_id = "listMyDocuments", tag = "Me", responses((status = 200, body = [Paper]), (status = 401, body = Problem)))]
pub async fn documents(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member) -> Result<Json<Vec<Paper>>> {
    me.asks("documents")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "sign_for").await?;
    Ok(Json(parts.papers(&mut db, me.id, &people).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SignAsk {
    /// Whose documents. Leave out for the member's own.
    pub person_id: Option<Uuid>,
    /// A class that could not be booked because of `sign_first`. The page then shows what it asks for too.
    pub class_id: Option<Uuid>,
    /// For what another plan asks to be signed first: the membership that changes, and the plan.
    pub for_plan: Option<ForPlan>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ForPlan {
    pub membership_id: Uuid,
    pub plan_id: Uuid,
}

/// A link to Harbor's own page for signing. It works once and is only for this member.
#[utoipa::path(post, path = "/v1/me/sign-links", operation_id = "makeMySignLink", tag = "Me", request_body = SignAsk, responses((status = 201, body = Page), (status = 404, body = Problem)))]
pub async fn sign_link(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Json(body): Json<SignAsk>) -> Result<(StatusCode, Json<Page>)> {
    me.asks("documents")?;
    // The answer opens the documents, so it is not kept for a repeat. A second link does no harm.
    let mut tx = app.pool.begin().await?;
    let actor = me.actor();
    let by = Asker { person: me.id, actor: &actor };
    let page = if let Some(plan) = &body.for_plan {
        super::memberships::mine(&mut tx, &me, plan.membership_id).await?;
        parts.sign_for_plan(&mut tx, by, plan.membership_id, plan.plan_id).await?
    } else {
        let person = body.person_id.unwrap_or(me.id);
        may(&mut tx, &me, person, "sign_for").await?;
        if let Some(class) = body.class_id {
            let club = parts.class_club(&mut tx, class).await?.ok_or_else(|| Error::not_found("class"))?;
            me.site.shows(club)?;
        }
        parts.sign_link(&mut tx, by, person, body.class_id).await?
    };
    tx.commit().await?;
    app.publish().await;
    Ok((StatusCode::CREATED, Json(page)))
}

// ------------------------------------------------------------------- visits

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct VisitFind {
    /// The member, or a child they may see. Leave out for all of them.
    pub person_id: Option<Uuid>,
    /// 1 to 100. Leave out for 25.
    pub limit: Option<i64>,
    /// The `next` of the page before.
    pub after: Option<Uuid>,
}

/// Somebody was let in.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MyVisit {
    pub id: Uuid,
    pub person_id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub time_zone: String,
    pub at: DateTime<Utc>,
}

/// A club where another system recorded visits before Harbor did, or still does.
#[derive(Serialize, FromRow, ToSchema)]
pub struct KeptElsewhere {
    pub club_id: Uuid,
    pub club: String,
    /// The day the list begins at this club, as in "Visits since January 4". Null while the other system still records visits.
    pub since: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct VisitPage {
    pub visits: Vec<MyVisit>,
    /// The clubs where another system has visits that are not in this list. Say so, and do not show the list as all of them.
    pub kept_elsewhere: Vec<KeptElsewhere>,
    /// Send it as `after` for more. Null at the end.
    pub next: Option<Uuid>,
}

/// When the member and their children came in through a door or a desk of Harbor, newest first.
#[utoipa::path(get, path = "/v1/me/visits", operation_id = "listMyVisits", tag = "Me", params(VisitFind),
    responses((status = 200, body = VisitPage), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn visits(State(app): State<App>, me: Member, Query(q): Query<VisitFind>) -> Result<Json<VisitPage>> {
    me.asks("entry")?;
    let mut db = app.pool.acquire().await?;
    let people = match q.person_id {
        Some(person) => {
            may(&mut db, &me, person, "view").await?;
            vec![person]
        }
        None => acts_for(&mut db, &me, "view").await?,
    };
    let size = size(q.limit);
    let mut visits: Vec<MyVisit> = sqlx::query_as(
        "SELECT e.id, e.person_id, e.club_id, c.name AS club, c.time_zone, e.happened_at AS at
         FROM access.entry e JOIN platform.club c ON c.id = e.club_id
         WHERE e.person_id = ANY ($1) AND e.let_in AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)
           AND ($2::uuid[] IS NULL OR e.club_id = ANY ($2))
           AND ($3::uuid IS NULL OR (e.happened_at, e.id) < (SELECT a.happened_at, a.id FROM access.entry a WHERE a.id = $3 AND a.person_id = ANY ($1)))
         ORDER BY e.happened_at DESC, e.id DESC LIMIT $4",
    )
    .bind(&people)
    .bind(&me.site.clubs)
    .bind(q.after)
    .bind(size as i64 + 1)
    .fetch_all(&mut *db)
    .await?;
    let next = (visits.len() > size).then(|| visits[size - 1].id);
    visits.truncate(size);
    // Every club these people belong to, also one where Harbor has seen no visit yet.
    let kept_elsewhere = sqlx::query_as(
        "SELECT c.id AS club_id, c.name AS club,
           CASE WHEN bool_and(platform.runner(c.id, 'access', p.id) = 'here') THEN platform.local(max(coalesce(h.since, r.since)), c.zone_moments, c.zone_offsets)::date END AS since
         FROM platform.club c
         -- A club that never had another system has no such row.
         JOIN platform.run_by r ON r.club_id = c.id AND r.area = 'access'
         JOIN people.person p ON p.id = ANY ($1)
         LEFT JOIN platform.person_here h ON h.person_id = p.id AND h.club_id = c.id AND h.ended_at IS NULL
         WHERE ($2::uuid[] IS NULL OR c.id = ANY ($2))
           AND (p.home_club_id = c.id OR EXISTS (SELECT 1 FROM access.entry e WHERE e.person_id = p.id AND e.club_id = c.id)
             OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
               WHERE mp.person_id = p.id AND m.club_id = c.id))
         GROUP BY c.id ORDER BY c.name, c.id",
    )
    .bind(&people)
    .bind(&me.site.clubs)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(VisitPage { visits, kept_elsewhere, next }))
}

// -------------------------------------------------------------------- money

/// What the member owes at one club.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Balance {
    pub club_id: Uuid,
    pub club: String,
    /// The club's current system keeps the balance, so there is no number and no card here. Ask the club.
    pub kept_elsewhere: bool,
    /// Below zero when the club owes the member.
    pub owes_minor: Option<i64>,
    pub currency: String,
    /// The card or bank account on file, as the provider names it.
    #[schema(example = "Visa ending 4242")]
    pub pays_with: Option<String>,
    pub pays_with_expires_on: Option<NaiveDate>,
}

/// What the member owes, at each club where they pay. Only their own accounts.
#[utoipa::path(get, path = "/v1/me/balance", operation_id = "readMyBalance", tag = "Me", responses((status = 200, body = [Balance]), (status = 401, body = Problem)))]
pub async fn balance(State(app): State<App>, me: Member) -> Result<Json<Vec<Balance>>> {
    me.asks("billing")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT a.club_id, c.name AS club, a.currency::text AS currency, NOT h.bills AS kept_elsewhere,
               CASE WHEN h.bills THEN coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable'), 0)::bigint END AS owes_minor,
               pm.label AS pays_with, pm.expires_on AS pays_with_expires_on
             FROM billing.account a JOIN platform.club c ON c.id = a.club_id
             CROSS JOIN LATERAL (SELECT platform.billed_by_harbor(a.club_id, a.person_id) AS bills) h
             LEFT JOIN LATERAL (SELECT coalesce(label, initcap(kind)) AS label, expires_on FROM billing.payment_method WHERE account_id = a.id AND is_default AND h.bills LIMIT 1) pm ON true
             WHERE a.person_id = $1 ORDER BY c.name, a.id",
        )
        .bind(me.id)
        .fetch_all(&app.pool)
        .await?,
    ))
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
pub async fn receipts(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Query(q): Query<ReceiptFind>) -> Result<Json<ReceiptPage>> {
    me.asks("billing")?;
    let size = size(q.limit);
    let mut receipts = parts.receipts(&mut *app.pool.acquire().await?, me.id, q.after, size as i64 + 1).await?;
    let next = (receipts.len() > size).then(|| receipts[size - 1].id);
    receipts.truncate(size);
    Ok(Json(ReceiptPage { receipts, next }))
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
    responses((status = 201, body = Page), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn payment_page(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    headers: HeaderMap,
    Json(body): Json<PaymentAsk>,
) -> Result<Answer> {
    me.asks("billing")?;
    back_to(&me, &body.return_url)?;
    me.sure(&app).await?;
    let mut change = begun!(app, me, headers, &body, "POST /v1/me/payment-pages");
    let tx = &mut change.tx;
    mine::sold_here(tx, body.club_id, me.id).await?;
    club_today(tx, &me.site, body.club_id).await?;
    let actor = me.actor();
    let page = parts.payment_page(tx, Asker { person: me.id, actor: &actor }, body.club_id, body.purpose, &body.return_url).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &page)?).await
}

/// Refuses to send a member anywhere the app does not own.
pub(super) fn back_to(me: &Member, address: &str) -> Result<()> {
    if me.site.may_return_to(address) { Ok(()) } else { Err(Error::invalid("return_url", "Use a page of one of the app's allowed origins.")) }
}
