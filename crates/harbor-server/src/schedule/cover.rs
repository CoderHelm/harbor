//! Cover: an instructor who cannot teach a session asks, those qualified and free are offered it, and the first to accept has it.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::sessions::{self, Assign, Session, SessionChange};
use super::uncovered::Part;
use super::{By, begin, event, instructors, lock_instructors, lock_schedule, optional, site};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: Uuid,
    pub name: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Cover {
    pub id: Uuid,
    pub session_id: Uuid,
    pub name: String,
    pub club_id: Uuid,
    pub club: String,
    pub space: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub starts_local: String,
    pub on_date: NaiveDate,
    pub minutes: i32,
    pub booked: i32,
    /// Who cannot teach it. Empty when nobody was on the class yet.
    pub asked_by_id: Option<Uuid>,
    pub asked_by: Option<String>,
    pub note: Option<String>,
    /// Whoever asked chose to tell the coaches. When they did, whoever could not teach it hears who takes it.
    pub told: bool,
    /// `open`, `taken` or `withdrawn`.
    pub state: String,
    pub taken_by: Option<String>,
    pub taken_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Who is qualified and free, among those who were asked when they were asked by name. Only for open requests.
    #[schema(value_type = Vec<Candidate>)]
    pub candidates: sqlx::types::Json<Vec<Candidate>>,
}

/// The same tests as instructors::not_qualified, put as one question about everyone at the club.
const COVER: &str = "SELECT r.id, r.session_id, coalesce(s.title, o.name, a.name) AS name, s.club_id, c.name AS club, sp.name AS space, s.starts_at,
     to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, s.on_date, (extract(epoch FROM s.ends_at - s.starts_at) / 60)::int AS minutes,
     s.taken AS booked, asker.id AS asked_by_id, asker.name AS asked_by, r.note, r.told, r.state, taker.name AS taken_by, r.taken_at, r.created_at,
     CASE WHEN r.state = 'open' THEN coalesce((SELECT jsonb_agg(jsonb_build_object('id', i.id, 'name', i.name) ORDER BY i.name) FROM bookings.instructor i
       WHERE i.state = 'active' AND bookings.was_asked(r.id, s.club_id, i.id)
         AND NOT EXISTS (SELECT 1 FROM bookings.instructor_use u WHERE u.live AND u.instructor_id = i.id AND u.during && tstzrange(s.starts_at, s.ends_at))
         AND (a.qualification_id IS NULL OR EXISTS (SELECT 1 FROM bookings.instructor_qualification q WHERE q.instructor_id = i.id AND q.qualification_id = a.qualification_id
           AND q.level >= a.qualification_level AND q.ended_at IS NULL AND (q.club_id IS NULL OR q.club_id = s.club_id) AND (q.expires_on IS NULL OR q.expires_on >= s.on_date)))), '[]')
       ELSE '[]' END AS candidates
   FROM bookings.cover_request r JOIN bookings.session s ON s.id = r.session_id JOIN bookings.activity a ON a.id = s.activity_id
   JOIN platform.club c ON c.id = s.club_id LEFT JOIN bookings.session_staff st ON st.id = r.staff_id LEFT JOIN bookings.instructor asker ON asker.id = st.instructor_id
   LEFT JOIN bookings.instructor taker ON taker.id = r.taken_by_id LEFT JOIN bookings.space sp ON sp.id = s.space_id LEFT JOIN bookings.offering o ON o.id = s.offering_id";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Cover> {
    sqlx::query_as(fixed(format!("{COVER} WHERE r.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("request"))
}

/// Open requests this instructor is qualified and free for.
pub async fn open_for(db: &mut PgConnection, who: Uuid) -> Result<Vec<Cover>> {
    let sql = format!("{COVER} WHERE r.state = 'open' AND s.starts_at > now() AND bookings.was_asked(r.id, s.club_id, $1) ORDER BY s.starts_at, r.id");
    let all: Vec<Cover> = sqlx::query_as(fixed(sql)).bind(who).fetch_all(db).await?;
    Ok(all.into_iter().filter(|c| c.candidates.iter().any(|x| x.id == who)).collect())
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CoverFind {
    pub club_id: Option<Uuid>,
}

/// The cover board: open requests by date, then what was settled in the last two weeks.
#[utoipa::path(get, path = "/v1/cover", operation_id = "listCover", tag = "Instructors", params(CoverFind), responses((status = 200, body = [Cover])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<CoverFind>) -> Result<Json<Vec<Cover>>> {
    let clubs = caller.clubs("schedule.read")?;
    let sql = format!(
        "{COVER} WHERE ($1::uuid IS NULL OR s.club_id = $1) AND ($2::uuid[] IS NULL OR s.club_id = ANY($2))
           AND ((r.state = 'open' AND s.starts_at > now()) OR (r.state = 'taken' AND r.taken_at > now() - interval '14 days'))
         ORDER BY r.state <> 'open', CASE WHEN r.state = 'open' THEN s.starts_at END, r.taken_at DESC, r.id LIMIT 200"
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(q.club_id).bind(clubs).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskCover {
    /// Who cannot teach it.
    pub instructor_id: Uuid,
    pub note: Option<String>,
    /// Tell the coaches it is offered to. Nobody is told when it is left out.
    #[serde(default)]
    pub tell_coaches: bool,
}

/// Asks others to take a held session over from `who`, or to take one that nobody was on. Without names it is offered to
/// everybody at the club who is qualified and free. The session gets a new version, so whoever looked at it before hears of it.
pub async fn ask_for(
    tx: &mut PgConnection,
    actor: &By,
    s: &Session,
    who: Option<Uuid>,
    by_name: &[Uuid],
    note: Option<String>,
    part_of: Option<Part>,
) -> Result<Cover> {
    let staff: Option<Uuid> = sqlx::query_scalar("SELECT id FROM bookings.session_staff WHERE session_id = $1 AND instructor_id = $2 AND removed_at IS NULL")
        .bind(s.id)
        .bind(who)
        .fetch_optional(&mut *tx)
        .await?;
    if who.is_some() && staff.is_none() {
        return Err(Error::conflict("They do not teach this session."));
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bookings.cover_request WHERE session_id = $1 AND staff_id IS NOT DISTINCT FROM $2 AND state = 'open')",
    )
    .bind(s.id)
    .bind(staff)
    .fetch_one(&mut *tx)
    .await?;
    if open {
        return Err(Error::conflict("Cover was already asked for."));
    }
    let made = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.cover_request (id, session_id, staff_id, note, told) VALUES ($1, $2, $3, $4, $5)")
        .bind(made)
        .bind(s.id)
        .bind(staff)
        .bind(note)
        .bind(actor.tells)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO bookings.cover_asked (request_id, instructor_id) SELECT DISTINCT $1::uuid, w FROM unnest($2::uuid[]) w")
        .bind(made)
        .bind(by_name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE bookings.session SET version = version + 1, updated_at = now() WHERE id = $1").bind(s.id).execute(&mut *tx).await?;
    let cover = one(tx, made).await?;
    let mut about = json!({ "name": s.name, "starts_local": s.starts_local, "instructor": cover.asked_by });
    // Everyone it is offered to, by id, so a message can go to each of them.
    let offered: Vec<Uuid> = cover.candidates.iter().map(|c| c.id).collect();
    let mut data = json!({ "club_id": s.club_id, "session_id": s.id, "offered_to": offered });
    if let Some(part) = part_of {
        about["part_of"] = json!(part.request);
        data["part_of"] = json!(part.set);
    }
    audit(tx, actor, "cover.asked", ("session", s.id), None, None, Some(about)).await?;
    event(tx, actor, "cover.asked", ("cover_request", made), 1, data).await?;
    Ok(cover)
}

/// Ask for someone to take a session over.
#[utoipa::path(post, path = "/v1/schedule/sessions/{id}/cover", operation_id = "askCover", tag = "Instructors", params(("id" = Uuid, Path)), request_body = AskCover,
    responses((status = 201, body = Cover), (status = 409, body = Problem)))]
pub async fn ask(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AskCover>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/schedule/sessions/{id}/cover"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    caller.need_of("schedule.write", sessions::one(tx, id).await?.club_id, "session")?;
    let s = sessions::held(tx, &actor, id).await?;
    if s.state == "cancelled" || s.starts_at <= Utc::now() {
        return Err(Error::conflict("This session is over or was cancelled."));
    }
    let actor = By::telling(caller.actor(), body.tell_coaches);
    let cover = ask_for(tx, &actor, &s, Some(body.instructor_id), &[], optional(&body.note), None).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &cover)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TakeCover {
    pub instructor_id: Uuid,
}

/// The request, held so that only one person can settle it.
async fn held(tx: &mut PgConnection, id: Uuid) -> Result<Cover> {
    sqlx::query("SELECT 1 FROM bookings.cover_request WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    let c = one(tx, id).await?;
    match (c.state.as_str(), &c.taken_by) {
        ("taken", Some(who)) => Err(Error::conflict(format!("{who} has already taken it."))),
        ("withdrawn", _) => Err(Error::conflict("Cover is not needed any more.")),
        _ => Ok(c),
    }
}

/// Take a session over. The first to accept has it.
#[utoipa::path(post, path = "/v1/cover/{id}/take", operation_id = "takeCover", tag = "Instructors", params(("id" = Uuid, Path)), request_body = TakeCover,
    responses((status = 200, body = Cover), (status = 409, body = Problem)))]
pub async fn take(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<TakeCover>) -> Result<Answer> {
    caller.need_any(&["schedule.own", "schedule.read", "schedule.write"])?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/cover/{id}/take"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    // Someone may take it for themselves. Giving it to somebody else is a change to the schedule.
    let club = one(tx, id).await?.club_id;
    let (own,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM bookings.instructor i WHERE i.id = $1 AND i.staff_user_id = $2 AND i.state = 'active' AND bookings.was_asked($4, $3, i.id))",
    )
    .bind(body.instructor_id)
    .bind(caller.id())
    .bind(club)
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    if !own || caller.need_any(&["schedule.own"]).or_else(|_| caller.need_at("schedule.read", club)).is_err() {
        caller.need_of("schedule.write", club, "request")?;
    }
    lock_schedule(tx, club).await?;
    lock_instructors(tx, &[body.instructor_id]).await?;
    let c = held(tx, id).await?;
    let s = sessions::held(tx, &actor, c.session_id).await?;
    if s.starts_at <= Utc::now() {
        return Err(Error::conflict("This session has already started."));
    }
    if let Some(why) = instructors::not_qualified(tx, body.instructor_id, s.activity_id, club, s.on_date).await? {
        return Err(Error::conflict(why));
    }
    // Settled first, so that changing the staff does not count as withdrawing it.
    sqlx::query("UPDATE bookings.cover_request SET state = 'taken', taken_by_id = $2, taken_at = now() WHERE id = $1")
        .bind(id)
        .bind(body.instructor_id)
        .execute(&mut **tx)
        .await?;
    let mut staff: Vec<Assign> = s
        .staff
        .iter()
        .filter(|t| Some(t.instructor_id) != c.asked_by_id && t.instructor_id != body.instructor_id)
        .map(|t| Assign { instructor_id: t.instructor_id, role: Some(t.role.clone()), reason: t.reason.clone() })
        .collect();
    staff.insert(0, Assign { instructor_id: body.instructor_id, role: Some(if c.asked_by_id.is_some() { "cover" } else { "lead" }.into()), reason: None });
    let site = site(tx, club).await?;
    let now = sessions::alter(tx, &actor, &site, &s, &SessionChange { staff: Some(staff), ..Default::default() }, true).await?;
    let after = one(tx, id).await?;
    let about: Value = json!({ "name": s.name, "starts_local": s.starts_local, "instructor": after.taken_by, "instead_of": c.asked_by });
    audit(tx, &actor, "cover.taken", ("session", s.id), None, None, Some(about)).await?;
    let coaches = By::telling(caller.actor(), c.told);
    event(tx, &coaches, "cover.taken", ("cover_request", id), 2, json!({ "club_id": club, "session_id": s.id, "instructor_id": body.instructor_id })).await?;
    let took_it: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.instructor WHERE id = $1 AND staff_user_id = $2)")
        .bind(body.instructor_id)
        .bind(caller.id())
        .fetch_one(&mut **tx)
        .await?;
    let instead: Vec<Uuid> = c.asked_by_id.into_iter().collect();
    let data = json!({ "club_id": club, "session_id": s.id, "instructor_id": body.instructor_id, "instead_of": instead, "took_it": took_it });
    event(tx, &coaches, "session.covered", ("session", s.id), now.version, data).await?;
    let answer = Answer::new(StatusCode::OK, 2, &after)?;
    change.finish(&app, answer).await
}

/// Cover is not needed after all.
#[utoipa::path(post, path = "/v1/cover/{id}/withdraw", operation_id = "withdrawCover", tag = "Instructors", params(("id" = Uuid, Path)),
    responses((status = 200, body = Cover), (status = 409, body = Problem)))]
pub async fn withdraw(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let mut change = begin!(&app, &caller, &headers, &id, "POST /v1/cover/{id}/withdraw");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    caller.need_of("schedule.write", one(tx, id).await?.club_id, "request")?;
    let c = held(tx, id).await?;
    sqlx::query("UPDATE bookings.cover_request SET state = 'withdrawn' WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let after = one(tx, id).await?;
    audit(tx, &actor, "cover.withdrawn", ("session", c.session_id), None, None, Some(json!({ "name": c.name, "starts_local": c.starts_local }))).await?;
    event(tx, &actor, "cover.withdrawn", ("cover_request", id), 2, json!({ "club_id": c.club_id, "session_id": c.session_id })).await?;
    let answer = Answer::new(StatusCode::OK, 2, &after)?;
    change.finish(&app, answer).await
}
