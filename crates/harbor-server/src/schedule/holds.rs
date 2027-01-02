//! Spaces kept for something that is not a session, and requests to rent one.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::minutes::{self, Asked, Stay};
use super::{By, Said, Site, begin, event, filled, lock_schedule, optional, sessions, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewHold {
    pub space_id: Uuid,
    /// `upkeep`, `rental`, `own_use`, or a kind the club added.
    pub kind: String,
    pub title: String,
    pub starts_local: String,
    pub minutes: i32,
    /// Minutes to keep it free before and after. What the space asks for when these are left out, and none for `upkeep`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turnover_minutes: Option<i32>,
}

#[derive(Serialize, ToSchema)]
pub struct RoomHold {
    pub id: Uuid,
}

/// The club of a space, for someone who may do this there. To anyone else it is not there.
async fn club_of(db: &mut PgConnection, caller: &Caller, permission: &str, space: Uuid) -> Result<Uuid> {
    let row: Option<(Uuid,)> = sqlx::query_as("SELECT club_id FROM bookings.space WHERE id = $1").bind(space).fetch_optional(db).await?;
    row.map(|r| r.0).filter(|club| caller.need_at(permission, *club).is_ok()).ok_or_else(|| Error::invalid("space_id", "There is no such space."))
}

async fn hold(tx: &mut PgConnection, by: &By, site: &Site, space: Uuid, kind: &str, title: &str, asked: Asked) -> Result<Uuid> {
    let Asked { starts, ends, setup, turnover } = asked;
    minutes::allowed(setup, turnover)?;
    let usual = minutes::of_hold(tx, space, kind).await?;
    let stay = Stay { starts, ends, setup: setup.unwrap_or(usual.0), turnover: turnover.unwrap_or(usual.1) };
    if let Some(why) = sessions::space_taken(tx, site, space, stay, Uuid::nil()).await? {
        return Err(why.refusal(by, site));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at, setup_minutes, turnover_minutes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(id)
        .bind(space)
        .bind(kind)
        .bind(title)
        .bind(starts)
        .bind(ends)
        .bind(stay.setup)
        .bind(stay.turnover)
        .execute(tx)
        .await
        .said()?;
    Ok(id)
}

/// Keep a space for upkeep, a rental or your own use.
#[utoipa::path(post, path = "/v1/schedule/holds", operation_id = "addHold", tag = "Schedule", request_body = NewHold,
    responses((status = 201, body = RoomHold), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewHold>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let title = filled("title", &body.title)?;
    within("minutes", body.minutes, 5, 60 * 24 * 60)?;
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/schedule/holds");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let club = club_of(tx, &caller, "schedule.write", body.space_id).await?;
    let known: Option<(String,)> = sqlx::query_as("SELECT code FROM bookings.hold_kind WHERE code = $1").bind(&body.kind).fetch_optional(&mut **tx).await?;
    known.ok_or_else(|| Error::invalid("kind", "There is no such kind of hold."))?;
    lock_schedule(tx, club).await?;
    let site = site(tx, club).await?;
    let starts = time::moment(site.zone, time::read("starts_local", &body.starts_local)?);
    let ends = starts + Duration::minutes(body.minutes.into());
    let asked = Asked { starts, ends, setup: body.setup_minutes, turnover: body.turnover_minutes };
    let id = hold(tx, &actor, &site, body.space_id, &body.kind, &title, asked).await?;
    audit(
        tx,
        &actor,
        "hold.added",
        ("space_hold", id),
        None,
        None,
        Some(json!({ "title": title, "starts_local": body.starts_local, "minutes": body.minutes })),
    )
    .await?;
    event(tx, &actor, "space.held", ("space", body.space_id), 1, json!({ "club_id": club, "hold_id": id })).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &RoomHold { id })?;
    change.finish(&app, answer).await
}

/// Free a space that was kept.
#[utoipa::path(post, path = "/v1/schedule/holds/{id}/remove", operation_id = "removeHold", tag = "Schedule", params(("id" = Uuid, Path)),
    responses((status = 200, body = RoomHold), (status = 404, body = Problem), (status = 409, description = "It is kept for a rental", body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let mut change = begin!(&app, &caller, &headers, &id, "POST /v1/schedule/holds/{id}/remove");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let row: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT h.space_id, s.club_id, h.title FROM bookings.space_hold h JOIN bookings.space s ON s.id = h.space_id WHERE h.id = $1 AND h.removed_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (space, club, title) = row.ok_or_else(|| Error::not_found("hold"))?;
    caller.need_of("schedule.write", club, "hold")?;
    lock_schedule(tx, club).await?;
    let rental: Option<i32> = sqlx::query_scalar("SELECT a.number FROM rentals.date d JOIN rentals.agreement a ON a.id = d.agreement_id WHERE d.hold_id = $1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(number) = rental {
        return Err(Error::conflict(format!("This time is kept for rental {number}. Cancel or move the date there.")));
    }
    sqlx::query("UPDATE bookings.space_hold SET removed_at = now(), version = version + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    audit(tx, &actor, "hold.removed", ("space_hold", id), None, Some(json!({ "title": title })), None).await?;
    event(tx, &actor, "space.freed", ("space", space), 2, json!({ "club_id": club, "hold_id": id })).await?;
    let answer = Answer::new(StatusCode::OK, 2, &RoomHold { id })?;
    change.finish(&app, answer).await
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Rental {
    pub id: Uuid,
    pub space_id: Uuid,
    pub space: String,
    pub club_id: Uuid,
    pub club: String,
    pub person_id: Uuid,
    pub person: String,
    pub purpose: String,
    pub people: Option<i32>,
    pub starts_local: String,
    pub minutes: i32,
    /// `asked`, `approved`, `declined` or `withdrawn`.
    pub state: String,
    pub answer: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Whether something already fills the space then.
    pub taken: bool,
}

const RENTAL: &str = "SELECT r.id, r.space_id, s.name AS space, s.club_id, c.name AS club, r.person_id, p.first_name || ' ' || p.last_name AS person, r.purpose, r.people,
     to_char(platform.local(r.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, (extract(epoch FROM r.ends_at - r.starts_at) / 60)::int AS minutes, r.state, r.answer,
     r.created_at, r.state = 'asked' AND EXISTS (SELECT 1 FROM bookings.space_use u WHERE u.live AND u.space_id = ANY (ARRAY(SELECT spaces.touching(r.space_id))) AND u.during &&
       tstzrange(r.starts_at - make_interval(mins => s.setup_minutes), r.ends_at + make_interval(mins => s.clearing_minutes))) AS taken
   FROM bookings.rental_request r JOIN bookings.space s ON s.id = r.space_id JOIN platform.club c ON c.id = s.club_id JOIN people.person p ON p.id = r.person_id";

async fn rental(db: &mut PgConnection, id: Uuid) -> Result<Rental> {
    sqlx::query_as(fixed(format!("{RENTAL} WHERE r.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("request"))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RentalFind {
    pub club_id: Option<Uuid>,
}

/// Requests to rent a space. The ones waiting for an answer come first.
#[utoipa::path(get, path = "/v1/rentals", operation_id = "listRentals", tag = "Schedule", params(RentalFind), responses((status = 200, body = [Rental])))]
pub async fn rentals(State(app): State<App>, caller: Caller, Query(q): Query<RentalFind>) -> Result<Json<Vec<Rental>>> {
    let clubs = caller.clubs("schedule.read")?;
    let sql = format!(
        "{RENTAL} WHERE ($1::uuid IS NULL OR s.club_id = $1) AND ($2::uuid[] IS NULL OR s.club_id = ANY($2)) AND (r.state = 'asked' OR r.updated_at > now() - interval '60 days')
         ORDER BY r.state <> 'asked', CASE WHEN r.state = 'asked' THEN r.starts_at END, r.updated_at DESC, r.id LIMIT 200"
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(q.club_id).bind(clubs).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRental {
    pub space_id: Uuid,
    pub person_id: Uuid,
    pub purpose: String,
    pub people: Option<i32>,
    pub starts_local: String,
    pub minutes: i32,
}

/// Ask to rent a space. Nothing is kept until it is approved.
#[utoipa::path(post, path = "/v1/rentals", operation_id = "askRental", tag = "Schedule", request_body = NewRental,
    responses((status = 201, body = Rental), (status = 422, body = Problem)))]
pub async fn ask_rental(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewRental>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    let purpose = filled("purpose", &body.purpose)?;
    within("minutes", body.minutes, 15, 1440)?;
    if let Some(n) = body.people {
        within("people", n, 1, 100_000)?;
    }
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/rentals");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let club = club_of(tx, &caller, "bookings.write", body.space_id).await?;
    body.person_id = people::seen(tx, &caller, "bookings.write", body.person_id).await?;
    let site = site(tx, club).await?;
    let starts = time::moment(site.zone, time::read("starts_local", &body.starts_local)?);
    if starts <= Utc::now() {
        return Err(Error::invalid("starts_local", "This time has passed."));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.rental_request (id, space_id, person_id, purpose, people, starts_at, ends_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(id)
        .bind(body.space_id)
        .bind(body.person_id)
        .bind(&purpose)
        .bind(body.people)
        .bind(starts)
        .bind(starts + Duration::minutes(body.minutes.into()))
        .execute(&mut **tx)
        .await?;
    let made = rental(tx, id).await?;
    audit(
        tx,
        &actor,
        "rental.asked",
        ("rental_request", id),
        Some(body.person_id),
        None,
        Some(json!({ "space": made.space, "starts_local": made.starts_local })),
    )
    .await?;
    event(tx, &actor, "rental.asked", ("rental_request", id), 1, json!({ "club_id": club, "person_id": body.person_id })).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RentalAnswer {
    /// `approved`, `declined` or `withdrawn`.
    pub state: String,
    /// Told to the person asking. Needed to decline.
    pub answer: Option<String>,
}

/// Approve a request, which keeps the space, or decline it with a reason.
#[utoipa::path(post, path = "/v1/rentals/{id}/answer", operation_id = "answerRental", tag = "Schedule", params(("id" = Uuid, Path)), request_body = RentalAnswer,
    responses((status = 200, body = Rental), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn answer_rental(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RentalAnswer>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let words = optional(&body.answer);
    match body.state.as_str() {
        "approved" | "withdrawn" => {}
        "declined" if words.is_none() => return Err(Error::invalid("answer", "Say why, so the person asking knows.")),
        "declined" => {}
        _ => return Err(Error::invalid("state", "Answer with approved, declined or withdrawn.")),
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/rentals/{id}/answer"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let club = rental(tx, id).await?.club_id;
    caller.need_of("schedule.write", club, "request")?;
    lock_schedule(tx, club).await?;
    let (state, starts, ends, version): (String, DateTime<Utc>, DateTime<Utc>, i32) =
        sqlx::query_as("SELECT state, starts_at, ends_at, version FROM bookings.rental_request WHERE id = $1 FOR UPDATE").bind(id).fetch_one(&mut **tx).await?;
    if state != "asked" {
        return Err(Error::conflict(format!("This request was already {state}.")));
    }
    let r = rental(tx, id).await?;
    let mut kept: Option<Uuid> = None;
    if body.state == "approved" {
        let site = site(tx, club).await?;
        kept = Some(hold(tx, &actor, &site, r.space_id, "rental", &format!("{}, {}", r.purpose, r.person), Asked::usual(starts, ends)).await?);
    }
    sqlx::query("UPDATE bookings.rental_request SET state = $2, answer = $3, hold_id = $4, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&body.state)
        .bind(&words)
        .bind(kept)
        .execute(&mut **tx)
        .await?;
    let after = rental(tx, id).await?;
    let about: Value = json!({ "space": r.space, "starts_local": r.starts_local, "state": body.state, "reason": words });
    audit(tx, &actor, "rental.answered", ("rental_request", id), Some(r.person_id), None, Some(about)).await?;
    event(
        tx,
        &actor,
        &format!("rental.{}", body.state),
        ("rental_request", id),
        version + 1,
        json!({ "club_id": club, "person_id": r.person_id, "hold_id": kept }),
    )
    .await?;
    let answer = Answer::new(StatusCode::OK, version + 1, &after)?;
    change.finish(&app, answer).await
}
