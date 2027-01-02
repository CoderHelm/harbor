//! The people who teach: who they are, what they may teach, when they can be booked, and what they are paid.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::coach_card::is_theirs;
use super::sessions::{SESSION, Session};
use super::{By, begin, day, event, filled, lock_instructors, optional, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit};
use crate::db::fixed;
use crate::documents::{PICTURES, download, kind_of};
use crate::error::{Error, Problem, Result, Sent};
use crate::messages::coaches::CoachNews;

const MAX_PHOTO: usize = 1_000_000;

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug)]
pub struct Holds {
    pub id: Uuid,
    pub qualification_id: Uuid,
    pub name: String,
    pub level: i32,
    /// Empty when it counts at every club.
    pub club_id: Option<Uuid>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct Hours {
    pub club_id: Uuid,
    /// Monday is 1 and Sunday is 7.
    pub weekday: i32,
    /// On the club's clock, such as `09:00`.
    pub from: String,
    pub to: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Instructor {
    pub id: Uuid,
    pub name: String,
    pub bio: Option<String>,
    pub has_photo: bool,
    pub staff_user_id: Option<Uuid>,
    /// `active` or `left`.
    pub state: String,
    pub club_ids: Vec<Uuid>,
    #[schema(value_type = Vec<Holds>)]
    pub qualifications: sqlx::types::Json<Vec<Holds>>,
    #[schema(value_type = Vec<Hours>)]
    pub hours: sqlx::types::Json<Vec<Hours>>,
    /// Published and planned sessions in the next seven days.
    pub next_week: i64,
    pub version: i32,
}

const INSTRUCTOR: &str = "SELECT i.id, i.name, i.bio, i.photo_key IS NOT NULL AS has_photo, i.staff_user_id, i.state, i.version,
     ARRAY(SELECT club_id FROM bookings.instructor_club WHERE instructor_id = i.id AND live ORDER BY club_id) AS club_ids,
     coalesce((SELECT jsonb_agg(jsonb_build_object('id', q.id, 'qualification_id', k.id, 'name', k.name, 'level', q.level, 'club_id', q.club_id, 'issued_on', q.issued_on,
         'expires_on', q.expires_on) ORDER BY k.name, q.expires_on) FROM bookings.instructor_qualification q JOIN bookings.qualification_kind k ON k.id = q.qualification_id
       WHERE q.instructor_id = i.id AND q.ended_at IS NULL), '[]') AS qualifications,
     coalesce((SELECT jsonb_agg(jsonb_build_object('club_id', h.club_id, 'weekday', h.weekday, 'from', to_char(h.from_time, 'HH24:MI'), 'to', to_char(h.to_time, 'HH24:MI'))
       ORDER BY h.weekday, h.from_time) FROM bookings.instructor_hours h WHERE h.instructor_id = i.id AND h.ended_at IS NULL), '[]') AS hours,
     (SELECT count(*) FROM bookings.instructor_use u JOIN bookings.session_staff st ON st.id = u.source_id
      WHERE u.instructor_id = i.id AND u.live AND u.during && tstzrange(now(), now() + interval '7 days')) AS next_week
   FROM bookings.instructor i";

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<Instructor> {
    sqlx::query_as(fixed(format!("{INSTRUCTOR} WHERE i.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("instructor"))
}

/// Someone who works at none of these clubs is not known here.
pub fn seen(who: &Instructor, clubs: &Option<Vec<Uuid>>) -> Result<()> {
    if clubs.as_ref().is_none_or(|c| who.club_ids.iter().any(|x| c.contains(x))) { Ok(()) } else { Err(Error::not_found("instructor")) }
}

/// What an instructor may teach, when and for how much counts at every club they work at,
/// so it takes someone who looks after the schedule of each. `what` was asked for, and is not there for
/// someone who has none of these clubs.
pub fn may_change(caller: &Caller, who: &Instructor, what: &str) -> Result<()> {
    if who.club_ids.is_empty() {
        return caller.need("schedule.write");
    }
    let mine = caller.clubs("schedule.write")?;
    seen(who, &mine).map_err(|_| Error::not_found(what))?;
    who.club_ids.iter().try_for_each(|c| caller.need_at("schedule.write", *c))
}

/// Whether this is the caller's own record, and they may say themselves that they are away.
pub fn is_own(caller: &Caller, who: &Instructor) -> bool {
    who.staff_user_id == Some(caller.id()) && who.state == "active" && caller.need_any(&["schedule.away"]).is_ok()
}

/// Being away is said by themselves, or by someone who looks after the schedule of one of their clubs. Nobody has to have every
/// club for it, because it changes no class.
pub fn may_be_away(caller: &Caller, who: &Instructor, what: &str) -> Result<()> {
    if is_own(caller, who) {
        return Ok(());
    }
    if who.club_ids.is_empty() {
        return caller.need("schedule.write");
    }
    // Without the permission anywhere, a stranger's record is as good as not there.
    let mine = caller.clubs("schedule.write").map_err(|refused| if caller.need_any(&["schedule.away"]).is_ok() { Error::not_found(what) } else { refused })?;
    seen(who, &mine).map_err(|_| Error::not_found(what))
}

/// A key may write a reason down and never reads one, since what is about health takes a permission of its own.
fn reads_why(caller: &Caller, who: &Instructor) -> bool {
    !caller.is_key() && may_be_away(caller, who, "instructor").is_ok()
}

fn only_at(sessions: Vec<Session>, clubs: &Option<Vec<Uuid>>) -> Vec<Session> {
    sessions.into_iter().filter(|s| clubs.as_ref().is_none_or(|c| c.contains(&s.club_id))).collect()
}

/// Why this person may not teach this on that date, in words. Nothing when they may.
pub async fn not_qualified(db: &mut PgConnection, who: Uuid, activity: Uuid, club: Uuid, date: NaiveDate) -> Result<Option<String>> {
    let row: Option<(String, String)> = sqlx::query_as("SELECT name, state FROM bookings.instructor WHERE id = $1").bind(who).fetch_optional(&mut *db).await?;
    let (name, state) = row.ok_or_else(|| Error::invalid("staff", "There is no such instructor."))?;
    if state == "left" {
        return Ok(Some(format!("{name} no longer teaches here.")));
    }
    let needs: Option<(Uuid, String, i32)> = sqlx::query_as(
        "SELECT k.id, k.name, a.qualification_level FROM bookings.activity a JOIN bookings.qualification_kind k ON k.id = a.qualification_id WHERE a.id = $1",
    )
    .bind(activity)
    .fetch_optional(&mut *db)
    .await?;
    let Some((kind, what, level)) = needs else { return Ok(None) };
    // The one that lasts longest decides, among those that count here and reach the level.
    let best: Option<(Option<NaiveDate>,)> = sqlx::query_as(
        "SELECT expires_on FROM bookings.instructor_qualification WHERE instructor_id = $1 AND qualification_id = $2 AND level >= $3 AND ended_at IS NULL
           AND (club_id IS NULL OR club_id = $4) ORDER BY expires_on DESC NULLS FIRST LIMIT 1",
    )
    .bind(who)
    .bind(kind)
    .bind(level)
    .bind(club)
    .fetch_optional(db)
    .await?;
    let at_level = if level > 1 { format!(" at level {level}") } else { String::new() };
    Ok(match best {
        None => Some(format!("{name} does not hold {what}{at_level}.")),
        Some((Some(until),)) if until < date => Some(format!("{what}{at_level} for {name} runs out on {}.", day(until))),
        Some(_) => None,
    })
}

/// Announces each qualification that runs out within 30 days, once.
pub async fn warn_of_expiry(app: &App) -> Result<()> {
    let actor = By::from(json!({ "kind": "system", "name": "Harbor" }));
    let mut tx = app.pool.begin().await?;
    let soon: Vec<(Uuid, Uuid, NaiveDate)> = sqlx::query_as(
        "UPDATE bookings.instructor_qualification SET warned_at = now() WHERE warned_at IS NULL AND ended_at IS NULL AND expires_on <= current_date + 30
         RETURNING id, instructor_id, expires_on",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (id, who, until) in soon {
        event(&mut tx, &actor, "instructor.qualification_expiring", ("instructor", who), 1, json!({ "qualification_id": id, "expires_on": until })).await?;
    }
    Ok(tx.commit().await?)
}

/// Everyone who teaches.
#[utoipa::path(get, path = "/v1/instructors", operation_id = "listInstructors", tag = "Instructors", responses((status = 200, body = [Instructor])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Instructor>>> {
    let clubs = caller.clubs("schedule.read")?;
    let sql = format!(
        "{INSTRUCTOR} WHERE $1::uuid[] IS NULL OR EXISTS (SELECT 1 FROM bookings.instructor_club WHERE instructor_id = i.id AND live AND club_id = ANY($1))
         ORDER BY i.state, lower(i.name), i.id"
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(clubs).fetch_all(&app.pool).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Away {
    pub id: Uuid,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// Shown to the instructor and to those who may change the schedule. Empty for everybody else, and for a key.
    pub reason: Option<String>,
}

/// Times away that are not over yet. The reason is about somebody's health more often than not, so few read it.
async fn away_of(db: &mut PgConnection, who: Uuid, reasons: bool) -> Result<Vec<Away>> {
    Ok(sqlx::query_as(
        "SELECT id, starts_at, ends_at, CASE WHEN $2 THEN reason END AS reason FROM bookings.instructor_away
         WHERE instructor_id = $1 AND ended_at IS NULL AND ends_at > now() ORDER BY starts_at, id",
    )
    .bind(who)
    .bind(reasons)
    .fetch_all(db)
    .await?)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Rate {
    pub id: Uuid,
    pub activity_id: Option<Uuid>,
    pub activity: Option<String>,
    /// `session` or `hour`.
    pub basis: String,
    pub amount_minor: i64,
    pub currency: String,
    pub starts_on: NaiveDate,
}

/// One instructor with what comes next.
#[derive(Serialize, ToSchema)]
pub struct InstructorDetail {
    #[serde(flatten)]
    pub instructor: Instructor,
    pub away: Vec<Away>,
    /// Pay is only shown to those who may change the schedule.
    pub rates: Option<Vec<Rate>>,
    pub sessions: Vec<Session>,
}

/// An instructor's profile, pay and next sessions.
#[utoipa::path(get, path = "/v1/instructors/{id}", operation_id = "readInstructor", tag = "Instructors", params(("id" = Uuid, Path)),
    responses((status = 200, body = InstructorDetail), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let clubs = caller.clubs("schedule.read")?;
    let mut db = app.pool.acquire().await?;
    let instructor = one(&mut db, id).await?;
    seen(&instructor, &clubs)?;
    let away = away_of(&mut db, id, reads_why(&caller, &instructor)).await?;
    let rates = if may_change(&caller, &instructor, "instructor").is_ok() {
        let sql = "SELECT r.id, r.activity_id, a.name AS activity, r.basis, r.amount_minor, r.currency::text AS currency, r.starts_on FROM bookings.pay_rate r
           LEFT JOIN bookings.activity a ON a.id = r.activity_id WHERE r.instructor_id = $1 ORDER BY r.starts_on DESC, a.name NULLS FIRST";
        Some(sqlx::query_as(sql).bind(id).fetch_all(&mut *db).await?)
    } else {
        None
    };
    let sessions = only_at(sessions_of(&mut db, id, Utc::now(), Utc::now() + chrono::Duration::days(14)).await?, &clubs);
    let version = instructor.version;
    Ok(([(header::ETAG, change::etag(version)?)], Json(InstructorDetail { instructor, away, rates, sessions })).into_response())
}

pub async fn sessions_of(db: &mut PgConnection, who: Uuid, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Session>> {
    let sql = format!(
        "{SESSION} WHERE s.state <> 'cancelled' AND s.ends_at > $2 AND s.starts_at < $3
           AND EXISTS (SELECT 1 FROM bookings.session_staff WHERE session_id = s.id AND instructor_id = $1 AND removed_at IS NULL) ORDER BY s.starts_at, s.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(who).bind(from).bind(to).fetch_all(db).await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct InstructorForm {
    pub name: String,
    pub bio: Option<String>,
    pub club_ids: Vec<Uuid>,
    /// Their staff sign-in, so they see their own day.
    pub staff_email: Option<String>,
    #[serde(default)]
    pub left: bool,
}

/// Add an instructor.
#[utoipa::path(post, path = "/v1/instructors", operation_id = "addInstructor", tag = "Instructors", request_body = InstructorForm,
    responses((status = 201, body = Instructor), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<InstructorForm>) -> Result<Answer> {
    save(app, caller, None, headers, body).await
}

/// Change an instructor's profile. Needs `If-Match`.
#[utoipa::path(put, path = "/v1/instructors/{id}", operation_id = "changeInstructor", tag = "Instructors", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = InstructorForm,
    responses((status = 200, body = Instructor), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<InstructorForm>) -> Result<Answer> {
    save(app, caller, Some(id), headers, body).await
}

async fn save(app: App, caller: Caller, id: Option<Uuid>, headers: HeaderMap, body: Sent<InstructorForm>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let name = filled("name", &body.name)?;
    if body.club_ids.is_empty() {
        return Err(Error::invalid("club_ids", "Choose at least one club."));
    }
    for club in &body.club_ids {
        caller.need_at("schedule.write", *club)?;
    }
    let expected = id.map(|_| change::expected_version(&headers)).transpose()?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("instructors {id:?} {expected:?}"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let before = match id {
        Some(id) => {
            sqlx::query("SELECT 1 FROM bookings.instructor WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
            let was = one(tx, id).await?;
            may_change(&caller, &was, "instructor")?;
            Some(was)
        }
        None => None,
    };
    if before.as_ref().map(|b| b.version) != expected {
        return Err(Error::stale());
    }
    let staff = match (optional(&body.staff_email), &before) {
        (Some(email), _) => {
            let row: Option<(Uuid,)> =
                sqlx::query_as("SELECT id FROM platform.staff_user WHERE lower(email) = lower($1)").bind(email).fetch_optional(&mut **tx).await?;
            Some(row.ok_or_else(|| Error::invalid("staff_email", "Nobody on the staff signs in with this email."))?.0)
        }
        (None, Some(b)) if body.staff_email.is_none() => b.staff_user_id,
        _ => None,
    };
    if body.left && before.as_ref().is_some_and(|b| b.state == "active") {
        let ahead = sessions_of(tx, id.unwrap_or_default(), Utc::now(), Utc::now() + chrono::Duration::days(3650)).await?;
        if let Some(first) = ahead.first() {
            return Err(Error::conflict(format!(
                "They still teach {} sessions, the next on {}. Give those to someone else first.",
                ahead.len(),
                day(first.on_date)
            )));
        }
    }
    let id = id.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.instructor (id, name, bio, staff_user_id, state) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, bio = excluded.bio, staff_user_id = excluded.staff_user_id, state = excluded.state,
           version = instructor.version + 1, updated_at = now(),
           -- a yes belongs to the one who gave it, and to the time they teach here
           members_agreed_at = CASE WHEN instructor.staff_user_id IS NOT DISTINCT FROM excluded.staff_user_id AND excluded.state = 'active' THEN instructor.members_agreed_at END,
           agreed_photo_key = CASE WHEN instructor.staff_user_id IS NOT DISTINCT FROM excluded.staff_user_id AND excluded.state = 'active' THEN instructor.agreed_photo_key END,
           agreed_text = CASE WHEN instructor.staff_user_id IS NOT DISTINCT FROM excluded.staff_user_id AND excluded.state = 'active' THEN instructor.agreed_text END",
    )
    .bind(id)
    .bind(name)
    .bind(optional(&body.bio))
    .bind(staff)
    .bind(if body.left { "left" } else { "active" })
    .execute(&mut **tx)
    .await
    .map_err(|e| match e.as_database_error().and_then(|d| d.constraint()) {
        Some("instructor_staff_user_id_key") => Error::invalid("staff_email", "Another instructor already uses this sign-in."),
        _ => e.into(),
    })?;
    sqlx::query("UPDATE bookings.instructor_club SET live = false WHERE instructor_id = $1").bind(id).execute(&mut **tx).await?;
    for club in &body.club_ids {
        site(tx, *club).await?;
        sqlx::query(
            "INSERT INTO bookings.instructor_club (instructor_id, club_id) VALUES ($1, $2) ON CONFLICT (instructor_id, club_id) DO UPDATE SET live = true",
        )
        .bind(id)
        .bind(club)
        .execute(&mut **tx)
        .await?;
    }
    let after = one(tx, id).await?;
    let new = before.is_none();
    let about = |i: &Instructor| json!({ "name": i.name, "bio": i.bio, "state": i.state, "club_ids": i.club_ids });
    let kind = if new { "added" } else { "changed" };
    audit(tx, &actor, &format!("instructor.{kind}"), ("instructor", id), None, before.as_ref().map(about), Some(about(&after))).await?;
    event(tx, &actor, if new { "instructor.created" } else { "instructor.updated" }, ("instructor", id), after.version, json!({})).await?;
    let answer = Answer::new(if new { StatusCode::CREATED } else { StatusCode::OK }, after.version, &after)?;
    change.finish(&app, answer).await
}

/// An instructor's photo.
#[utoipa::path(get, path = "/v1/instructors/{id}/photo", operation_id = "readInstructorPhoto", tag = "Instructors", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/*", body = Vec<u8>), (status = 404, body = Problem)))]
pub async fn photo(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_any(&["schedule.read", "schedule.own"])?;
    let who = one(&mut *app.pool.acquire().await?, id).await?;
    if !is_theirs(&caller, &who) {
        seen(&who, &caller.clubs("schedule.read").map_err(|_| Error::not_found("instructor"))?)?;
    }
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT photo_key FROM bookings.instructor WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    let key = row.and_then(|r| r.0).ok_or_else(|| Error::not_found("photo"))?;
    let bytes = app.files.get(&key).await?.ok_or_else(|| Error::not_found("photo"))?;
    Ok(([(header::CACHE_CONTROL, "private, max-age=300")], download("photo", PICTURES, bytes)?).into_response())
}

/// Set an instructor's photo: a JPEG, PNG or WebP of at most one megabyte. Harbor writes the picture again and keeps
/// only what it shows, not where or when it was taken. Instructors can set their own. Members don't see it until the instructor agrees to it.
#[utoipa::path(put, path = "/v1/instructors/{id}/photo", operation_id = "setInstructorPhoto", tag = "Instructors", params(("id" = Uuid, Path)),
    request_body(content = Vec<u8>, content_type = "image/*"), responses((status = 204), (status = 422, body = Problem)))]
pub async fn set_photo(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, bytes: Bytes) -> Result<StatusCode> {
    caller.need_any(&["schedule.write", "schedule.own"])?;
    if bytes.len() > MAX_PHOTO || kind_of(&bytes, PICTURES).is_none() {
        return Err(Error::invalid("photo", "Choose a JPEG, PNG or WebP picture of at most one megabyte."));
    }
    let who = one(&mut *app.pool.acquire().await?, id).await?;
    if !is_theirs(&caller, &who) {
        caller.need_any(&["schedule.write"]).map_err(|_| Error::not_found("instructor"))?;
        may_change(&caller, &who, "instructor")?;
    }
    let (photo, _) = crate::content::portrait(bytes).await?;
    let key = format!("photos/{}", Uuid::now_v7());
    // Stored before it is named, so a record never points at a picture that is not there.
    app.files.put(&key, photo).await?;
    let mut tx = app.pool.begin().await?;
    let old: Option<(Option<String>, i32)> =
        sqlx::query_as("SELECT photo_key, version FROM bookings.instructor WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
    let (old, version) = old.ok_or_else(|| Error::not_found("instructor"))?;
    sqlx::query("UPDATE bookings.instructor SET photo_key = $2, members_agreed_at = NULL, agreed_photo_key = NULL, agreed_text = NULL, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&key)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &By::from(caller.actor()), "instructor.photo_set", ("instructor", id), None, None, None).await?;
    event(&mut tx, &By::from(caller.actor()), "instructor.updated", ("instructor", id), version + 1, json!({ "changed": ["photo"] })).await?;
    tx.commit().await?;
    app.publish().await;
    if let Some(old) = old {
        app.files.remove(&old).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewHolds {
    pub qualification_id: Uuid,
    pub level: Option<i32>,
    pub club_id: Option<Uuid>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
}

/// Something changed about an instructor: raises the version, writes it down and answers with the whole record.
async fn note(tx: &mut PgConnection, actor: &By, id: Uuid, action: &str, about: Value) -> Result<Answer> {
    sqlx::query("UPDATE bookings.instructor SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut *tx).await?;
    let after = one(tx, id).await?;
    audit(tx, actor, action, ("instructor", id), None, None, Some(about)).await?;
    event(tx, actor, "instructor.updated", ("instructor", id), after.version, json!({ "changed": [action.trim_start_matches("instructor.")] })).await?;
    Answer::new(StatusCode::OK, after.version, &after)
}

/// Record a qualification someone holds. A newer one of the same kind takes the place of the old one.
#[utoipa::path(post, path = "/v1/instructors/{id}/qualifications", operation_id = "addInstructorQualification", tag = "Instructors", params(("id" = Uuid, Path)), request_body = NewHolds,
    responses((status = 200, body = Instructor), (status = 422, body = Problem)))]
pub async fn add_qualification(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewHolds>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let level = body.level.unwrap_or(1);
    within("level", level, 1, 9)?;
    if body.issued_on.zip(body.expires_on).is_some_and(|(a, b)| b < a) {
        return Err(Error::invalid("expires_on", "This is before it was issued."));
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/instructors/{id}/qualifications"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let who = one(tx, id).await?;
    may_change(&caller, &who, "instructor")?;
    let kind: Option<(String,)> =
        sqlx::query_as("SELECT name FROM bookings.qualification_kind WHERE id = $1").bind(body.qualification_id).fetch_optional(&mut **tx).await?;
    let (kind,) = kind.ok_or_else(|| Error::invalid("qualification_id", "Choose one from the list."))?;
    sqlx::query("UPDATE bookings.instructor_qualification SET ended_at = now() WHERE instructor_id = $1 AND qualification_id = $2 AND club_id IS NOT DISTINCT FROM $3 AND ended_at IS NULL")
        .bind(id)
        .bind(body.qualification_id)
        .bind(body.club_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO bookings.instructor_qualification (id, instructor_id, qualification_id, level, club_id, issued_on, expires_on) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(body.qualification_id)
        .bind(level)
        .bind(body.club_id)
        .bind(body.issued_on)
        .bind(body.expires_on)
        .execute(&mut **tx)
        .await?;
    let about = json!({ "name": who.name, "qualification": kind, "level": level, "expires_on": body.expires_on });
    let answer = note(tx, &actor, id, "instructor.qualification_added", about).await?;
    change.finish(&app, answer).await
}

/// Take a qualification away.
#[utoipa::path(post, path = "/v1/instructor-qualifications/{id}/end", operation_id = "endInstructorQualification", tag = "Instructors", params(("id" = Uuid, Path)),
    responses((status = 200, body = Instructor), (status = 404, body = Problem)))]
pub async fn end_qualification(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let mut change = begin!(&app, &caller, &headers, &id, "POST /v1/instructor-qualifications/{id}/end");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "UPDATE bookings.instructor_qualification q SET ended_at = now() FROM bookings.qualification_kind k, bookings.instructor i
         WHERE q.id = $1 AND q.ended_at IS NULL AND k.id = q.qualification_id AND i.id = q.instructor_id RETURNING i.id, i.name, k.name",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (who, name, kind) = row.ok_or_else(|| Error::not_found("qualification"))?;
    may_change(&caller, &one(tx, who).await?, "qualification")?;
    let answer = note(tx, &actor, who, "instructor.qualification_ended", json!({ "name": name, "qualification": kind })).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AllHours {
    pub hours: Vec<Hours>,
}

/// Set the hours people may book an instructor's time. This replaces the hours they had.
#[utoipa::path(put, path = "/v1/instructors/{id}/hours", operation_id = "setInstructorHours", tag = "Instructors", params(("id" = Uuid, Path)), request_body = AllHours,
    responses((status = 200, body = Instructor), (status = 422, body = Problem)))]
pub async fn set_hours(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AllHours>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/instructors/{id}/hours"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let who = one(tx, id).await?;
    may_change(&caller, &who, "instructor")?;
    sqlx::query("UPDATE bookings.instructor_hours SET ended_at = now() WHERE instructor_id = $1 AND ended_at IS NULL").bind(id).execute(&mut **tx).await?;
    for h in &body.hours {
        within("weekday", h.weekday, 1, 7)?;
        let (from, to) = (time::read_clock("from", &h.from)?, time::read_clock("to", &h.to)?);
        if to <= from {
            return Err(Error::invalid("to", "The end is not after the start."));
        }
        if !who.club_ids.contains(&h.club_id) {
            return Err(Error::invalid("club_id", format!("{} does not work at that club.", who.name)));
        }
        sqlx::query("INSERT INTO bookings.instructor_hours (id, instructor_id, club_id, weekday, from_time, to_time) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(h.club_id)
            .bind(h.weekday)
            .bind(from)
            .bind(to)
            .execute(&mut **tx)
            .await?;
    }
    let answer = note(tx, &actor, id, "instructor.hours_set", json!({ "name": who.name })).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewAway {
    /// Whole days, on the calendar of the instructor's first club.
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    /// When it begins on the first day, such as `12:00`. The whole day when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_time: Option<String>,
    /// When it ends on the last day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_time: Option<String>,
    pub reason: Option<String>,
}

/// From when to when somebody is away, by the clock of their first club.
pub async fn away_span(
    db: &mut PgConnection,
    who: &Instructor,
    (first, last): (NaiveDate, NaiveDate),
    (from_time, to_time): (Option<&str>, Option<&str>),
) -> Result<(super::Site, DateTime<Utc>, DateTime<Utc>)> {
    if last < first {
        return Err(Error::invalid("last_day", "This is before the first day."));
    }
    let club = *who.club_ids.first().ok_or_else(|| Error::conflict("They work at no club."))?;
    let home = site(db, club).await?;
    let (mut from, mut to) = time::span(home.zone, first, last);
    if let Some(clock) = from_time.filter(|t| !t.trim().is_empty()) {
        from = time::moment(home.zone, first.and_time(time::read_clock("from_time", clock)?));
    }
    if let Some(clock) = to_time.filter(|t| !t.trim().is_empty()) {
        to = time::moment(home.zone, last.and_time(time::read_clock("to_time", clock)?));
    }
    if to <= from {
        return Err(Error::invalid("to_time", "The end is not after the start."));
    }
    Ok((home, from, to))
}

/// An instructor, the time away that was saved, and what it leaves to do.
#[derive(Serialize, ToSchema)]
pub struct MarkedAway {
    #[serde(flatten)]
    pub instructor: Instructor,
    pub away: Away,
    /// Sessions from now on within that time that have nobody to teach them.
    pub uncovered: i64,
}

/// Mark an instructor as away. Their sessions stay as they are and count as uncovered until someone else takes them.
#[utoipa::path(post, path = "/v1/instructors/{id}/away", operation_id = "addInstructorAway", tag = "Instructors", params(("id" = Uuid, Path)), request_body = NewAway,
    responses((status = 200, body = MarkedAway), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn add_away(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewAway>) -> Result<Answer> {
    caller.need_any(&["schedule.write", "schedule.away"])?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/instructors/{id}/away"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    lock_instructors(tx, &[id]).await?;
    let who = one(tx, id).await?;
    may_be_away(&caller, &who, "instructor")?;
    let (_, from, to) = away_span(tx, &who, (body.first_day, body.last_day), (body.from_time.as_deref(), body.to_time.as_deref())).await?;
    let away: Away = sqlx::query_as(
        "INSERT INTO bookings.instructor_away (id, instructor_id, starts_at, ends_at, reason) VALUES ($1, $2, $3, $4, $5) RETURNING id, starts_at, ends_at, reason",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(from)
    .bind(to)
    .bind(optional(&body.reason))
    .fetch_one(&mut **tx)
    .await?;
    let now = Utc::now();
    let uncovered = sessions_of(tx, id, from.max(now), to).await?.iter().filter(|s| s.uncovered && s.starts_at > now).count() as i64;
    // Why somebody is away stays out of the activity log, which more people read.
    let about = json!({
        "name": who.name, "first_day": body.first_day, "last_day": body.last_day, "from_time": body.from_time, "to_time": body.to_time, "uncovered": uncovered,
    });
    note(tx, &actor, id, "instructor.away_added", about).await?;
    let instructor = one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, instructor.version, &MarkedAway { instructor, away, uncovered })?;
    change.finish(&app, answer).await
}

/// Take back a time away. One that has begun ends now, and what they missed until then stays missed.
/// One that is over is taken back whole, as a mistake, and only by someone who may change the schedule.
#[utoipa::path(post, path = "/v1/instructor-away/{id}/end", operation_id = "endInstructorAway", tag = "Instructors", params(("id" = Uuid, Path)),
    responses((status = 200, body = Instructor), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn end_away(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["schedule.write", "schedule.away"])?;
    let mut change = begin!(&app, &caller, &headers, &id, "POST /v1/instructor-away/{id}/end");
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let row: Option<(Uuid, DateTime<Utc>, DateTime<Utc>)> =
        sqlx::query_as("SELECT instructor_id, starts_at, ends_at FROM bookings.instructor_away WHERE id = $1 AND ended_at IS NULL FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (who, starts, ends) = row.ok_or_else(|| Error::not_found("time away"))?;
    let was = one(tx, who).await?;
    may_be_away(&caller, &was, "time away")?;
    let now = Utc::now();
    let over = ends <= now;
    if over && caller.need_any(&["schedule.write"]).is_err() {
        return Err(Error::conflict("This time away is over. Ask a manager if it was a mistake."));
    }
    let sql = if starts < now && !over {
        "UPDATE bookings.instructor_away SET ends_at = $2 WHERE id = $1"
    } else {
        "UPDATE bookings.instructor_away SET ended_at = $2 WHERE id = $1"
    };
    sqlx::query(sql).bind(id).bind(now).execute(&mut **tx).await?;
    let answer = note(tx, &actor, who, "instructor.away_ended", json!({ "name": was.name, "with_id": id })).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRate {
    /// For one activity, or for everything they teach when it is left out.
    pub activity_id: Option<Uuid>,
    /// `session` or `hour`.
    pub basis: String,
    pub amount_minor: i64,
    pub currency: String,
    pub starts_on: NaiveDate,
}

/// Set what an instructor is paid from a day on. Sessions not taught yet take it over. Taught ones keep the rate they had.
#[utoipa::path(post, path = "/v1/instructors/{id}/rates", operation_id = "addPayRate", tag = "Instructors", params(("id" = Uuid, Path)), request_body = NewRate,
    responses((status = 200, body = Instructor), (status = 422, body = Problem)))]
pub async fn add_rate(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewRate>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    if !["session", "hour"].contains(&body.basis.as_str()) {
        return Err(Error::invalid("basis", "Pay by session or by hour."));
    }
    if body.amount_minor < 0 {
        return Err(Error::invalid("amount_minor", "This is less than nothing."));
    }
    if body.currency.len() != 3 || !body.currency.chars().all(|c| c.is_ascii_uppercase()) {
        return Err(Error::invalid("currency", "This is not a currency code like USD."));
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/instructors/{id}/rates"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let who = one(tx, id).await?;
    may_change(&caller, &who, "instructor")?;
    sqlx::query(
        "INSERT INTO bookings.pay_rate (id, instructor_id, activity_id, basis, amount_minor, currency, starts_on) VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (instructor_id, activity_id, starts_on) DO UPDATE SET basis = excluded.basis, amount_minor = excluded.amount_minor, currency = excluded.currency",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(body.activity_id)
    .bind(&body.basis)
    .bind(body.amount_minor)
    .bind(&body.currency)
    .bind(body.starts_on)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE bookings.session_staff st SET (pay_basis, pay_minor, pay_currency) = (SELECT basis, amount_minor, currency FROM bookings.pay_rate
             WHERE instructor_id = $1 AND (activity_id IS NULL OR activity_id = s.activity_id) AND starts_on <= s.on_date ORDER BY activity_id IS NULL, starts_on DESC LIMIT 1)
         FROM bookings.session s WHERE s.id = st.session_id AND st.instructor_id = $1 AND st.removed_at IS NULL AND s.starts_at > now() AND s.on_date >= $2",
    )
    .bind(id)
    .bind(body.starts_on)
    .execute(&mut **tx)
    .await?;
    // Amounts stay out of the audit log, which more people read than may see pay.
    let answer = note(tx, &actor, id, "instructor.rate_set", json!({ "name": who.name, "starts_on": body.starts_on })).await?;
    change.finish(&app, answer).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Period {
    pub club_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Taught {
    pub instructor_id: Uuid,
    pub instructor: String,
    pub session_id: Uuid,
    pub name: String,
    pub role: String,
    pub starts_local: String,
    pub minutes: i32,
    pub came: i64,
    pub basis: Option<String>,
    pub rate_minor: Option<i64>,
    /// Empty when no rate was set on the day.
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
}

/// How long a session `s` is, as `m`. The reports use it too, so hours are the same everywhere.
pub(crate) const MINUTES: &str = "CROSS JOIN LATERAL (SELECT (extract(epoch FROM s.ends_at - s.starts_at) / 60)::int AS minutes) m";
/// What a coach `st` gets for it, at the rate of its day.
pub(crate) const PAY: &str = "CASE st.pay_basis WHEN 'session' THEN st.pay_minor WHEN 'hour' THEN round(st.pay_minor * m.minutes / 60.0)::bigint END";

async fn taught(db: &mut PgConnection, q: &Period) -> Result<Vec<Taught>> {
    if q.to < q.from || (q.to - q.from).num_days() > 366 {
        return Err(Error::invalid("to", "Ask for at most a year at a time."));
    }
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT i.id AS instructor_id, i.name AS instructor, s.id AS session_id, coalesce(s.title, o.name, a.name) AS name, st.role,
           to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, m.minutes, (SELECT count(*) FROM bookings.booking WHERE session_id = s.id AND state = 'attended') AS came,
           st.pay_basis AS basis, st.pay_minor AS rate_minor, {PAY} AS amount_minor,
           st.pay_currency::text AS currency
         FROM bookings.session_staff st JOIN bookings.session s ON s.id = st.session_id JOIN bookings.instructor i ON i.id = st.instructor_id JOIN bookings.activity a ON a.id = s.activity_id
         JOIN platform.club c ON c.id = s.club_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
         {MINUTES}
         WHERE s.club_id = $1 AND s.on_date BETWEEN $2 AND $3 AND s.state = 'published' AND s.ends_at <= now() AND st.removed_at IS NULL AND NOT bookings.is_away(i.id, s.starts_at, s.ends_at)
         ORDER BY lower(i.name), i.id, s.starts_at, s.id"
    )))
    .bind(q.club_id)
    .bind(q.from)
    .bind(q.to)
    .fetch_all(db)
    .await?)
}

/// Sessions taught in a period with their hours and pay.
#[utoipa::path(get, path = "/v1/payroll", operation_id = "readPayroll", tag = "Instructors", params(Period), responses((status = 200, body = [Taught]), (status = 422, body = Problem)))]
pub async fn payroll(State(app): State<App>, caller: Caller, Query(q): Query<Period>) -> Result<Json<Vec<Taught>>> {
    caller.need_at("schedule.write", q.club_id)?;
    Ok(Json(taught(&mut *app.pool.acquire().await?, &q).await?))
}

/// The same as a file for payroll, one line for each session taught.
/// Only for a person who signed in within the last ten minutes.
#[utoipa::path(get, path = "/v1/payroll.csv", operation_id = "readPayrollFile", tag = "Instructors", params(Period),
    responses((status = 200, content_type = "text/csv", body = String), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn payroll_file(State(app): State<App>, caller: Caller, Query(q): Query<Period>) -> Result<Response> {
    caller.need_at("schedule.write", q.club_id)?;
    caller.proved_person()?;
    let rows = taught(&mut *app.pool.acquire().await?, &q).await?;
    let count = rows.len();
    let mut out = csv::Writer::from_writer(Vec::new());
    let broken = |e: csv::Error| Error::Broken(e.into());
    out.write_record([
        "instructor_id",
        "instructor",
        "date",
        "start",
        "session",
        "role",
        "minutes",
        "hours",
        "attended",
        "paid_by",
        "rate",
        "amount",
        "currency",
    ])
    .map_err(broken)?;
    // A value starting like a formula would run when the file is opened in a spreadsheet.
    let plain = |v: &str| if v.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{v}") } else { v.to_string() };
    for r in rows {
        let currency = r.currency.unwrap_or_default();
        let money = |n: Option<i64>| n.map(|n| harbor_core::money::format(n, &currency)).unwrap_or_default();
        let (date, start) = r.starts_local.split_once('T').unwrap_or((&r.starts_local, ""));
        out.write_record([
            r.instructor_id.to_string(),
            plain(&r.instructor),
            date.into(),
            start.into(),
            plain(&r.name),
            r.role,
            r.minutes.to_string(),
            format!("{:.2}", f64::from(r.minutes) / 60.0),
            r.came.to_string(),
            r.basis.unwrap_or_default(),
            money(r.rate_minor),
            money(r.amount_minor),
            currency.clone(),
        ])
        .map_err(broken)?;
    }
    let bytes = out.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    change::fetched(&app, &caller, "payroll.fetched", q.club_id, json!({ "from": q.from, "to": q.to, "count": count })).await?;
    let name = format!("attachment; filename=\"payroll-{}-to-{}.csv\"", q.from, q.to);
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, name)], bytes).into_response())
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DayFind {
    /// Today, when it is left out.
    pub date: Option<NaiveDate>,
    /// Somebody else's day. Their own when it is left out.
    pub instructor_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct MyDay {
    /// Empty when the person signed in is not an instructor.
    pub instructor: Option<Instructor>,
    pub date: NaiveDate,
    pub sessions: Vec<Session>,
    /// Days in the week around it with something on.
    pub busy_days: Vec<NaiveDate>,
    /// Cover they could take, soonest first.
    pub covers: Vec<super::cover::Cover>,
    /// When they are away, from now on.
    pub away: Vec<Away>,
    /// What was told to you about classes that went from one coach to another and are still to come. Empty on somebody else's day.
    pub news: Vec<CoachNews>,
}

/// An instructor's own day.
#[utoipa::path(get, path = "/v1/my-day", operation_id = "readMyDay", tag = "Instructors", params(DayFind), responses((status = 200, body = MyDay)))]
pub async fn my_day(State(app): State<App>, caller: Caller, Query(q): Query<DayFind>) -> Result<Json<MyDay>> {
    caller.need_any(&["schedule.own", "schedule.read"])?;
    let mut db = app.pool.acquire().await?;
    let own: Option<Uuid> = sqlx::query_scalar("SELECT id FROM bookings.instructor WHERE staff_user_id = $1 AND state = 'active'")
        .bind(caller.id())
        .fetch_optional(&mut *db)
        .await?;
    let who = q.instructor_id.or(own);
    // Somebody else's day is a part of the schedule of their clubs.
    let clubs = if who == own { None } else { caller.clubs("schedule.read")? };
    let instructor = match who {
        Some(who) => Some(one(&mut db, who).await?),
        None => None,
    };
    if let Some(i) = &instructor {
        seen(i, &clubs)?;
    }
    // Without a club there is no clock to go by, and nothing to teach.
    let (Some(who), Some(club)) = (who, instructor.as_ref().and_then(|i| i.club_ids.first().copied())) else {
        let date = match q.date {
            Some(date) => date,
            None => crate::db::today(&mut db, None).await?,
        };
        return Ok(Json(MyDay { instructor, date, sessions: Vec::new(), busy_days: Vec::new(), covers: Vec::new(), away: Vec::new(), news: Vec::new() }));
    };
    let zone = site(&mut db, club).await?.zone;
    let date = q.date.unwrap_or_else(|| time::today(zone));
    let monday = date - chrono::Days::new(time::weekday(date) as u64 - 1);
    let (from, to) = time::span(zone, monday, monday + chrono::Days::new(6));
    let week = only_at(sessions_of(&mut db, who, from, to).await?, &clubs);
    let mut busy_days: Vec<NaiveDate> = week.iter().map(|s| s.on_date).collect();
    busy_days.dedup();
    let sessions = week.into_iter().filter(|s| s.on_date == date).collect();
    let mut covers = super::cover::open_for(&mut db, who).await?;
    covers.retain(|c| clubs.as_ref().is_none_or(|at| at.contains(&c.club_id)));
    let away = match &instructor {
        Some(i) => away_of(&mut db, who, reads_why(&caller, i)).await?,
        None => Vec::new(),
    };
    let news = if Some(who) == own { crate::messages::coaches::news(&mut db, caller.id()).await? } else { Vec::new() };
    Ok(Json(MyDay { instructor, date, sessions, busy_days, covers, away, news }))
}

/// A session given to someone without a current qualification, and why.
#[derive(Serialize, FromRow, ToSchema)]
pub struct QualificationException {
    pub session_id: Uuid,
    pub name: String,
    pub club: String,
    pub starts_local: String,
    pub instructor_id: Uuid,
    pub instructor: String,
    pub reason: String,
}

/// Everyone teaching without a current qualification from today on, with the reason given.
#[utoipa::path(get, path = "/v1/instructors/exceptions", operation_id = "listInstructorExceptions", tag = "Instructors", responses((status = 200, body = [QualificationException])))]
pub async fn exceptions(State(app): State<App>, caller: Caller) -> Result<Json<Vec<QualificationException>>> {
    let clubs = caller.clubs("schedule.read")?;
    let rows = sqlx::query_as(
        "SELECT s.id AS session_id, coalesce(s.title, a.name) AS name, c.name AS club, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local,
           i.id AS instructor_id, i.name AS instructor, st.reason
         FROM bookings.session_staff st JOIN bookings.session s ON s.id = st.session_id JOIN bookings.instructor i ON i.id = st.instructor_id
         JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id
         WHERE st.reason IS NOT NULL AND st.removed_at IS NULL AND s.state <> 'cancelled' AND s.ends_at > now() AND ($1::uuid[] IS NULL OR s.club_id = ANY($1))
         ORDER BY s.starts_at, s.id LIMIT 200",
    )
    .bind(clubs)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(rows))
}
