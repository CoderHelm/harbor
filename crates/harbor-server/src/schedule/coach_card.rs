//! What members see of a coach besides the name: a photo and a few words. Only what the coach agreed to, and only while a club shows it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::instructors::{Instructor, may_change, one, seen};
use super::{By, begin, event, optional};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::developer::door::Member;
use crate::documents::{PICTURES, download};
use crate::error::{Error, Problem, Result, Sent};

/// As many letters as two sentences take.
const MOST: usize = 240;

/// Who teaches the session `s`, and what of them may be shown.
pub const COACH: &str = "LEFT JOIN LATERAL (SELECT i.name, CASE WHEN i.agreed_text = i.member_text THEN i.member_text END AS member_text, CASE WHEN i.agreed_photo_key = i.photo_key THEN i.photo_key END AS photo,
       i.state = 'active' AND i.adult IS TRUE AND i.members_agreed_at IS NOT NULL AND i.staff_user_id IS NOT NULL
         AND (SELECT l.settings ->> 'coaches' FROM members.look l WHERE l.settings IS NOT NULL AND (l.club_id = s.club_id OR l.club_id IS NULL) ORDER BY l.club_id NULLS LAST LIMIT 1) = 'true' AS shown
     FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id
     WHERE st.session_id = s.id AND st.removed_at IS NULL AND st.role <> 'assistant' ORDER BY st.created_at, st.id LIMIT 1) teacher ON true";

/// What members may see of a coach, and who said so.
#[derive(Serialize, FromRow, ToSchema)]
pub struct CoachCard {
    pub instructor_id: Uuid,
    /// The name as members read it.
    #[schema(example = "Ana B.")]
    pub name: String,
    /// What the coach says about themself to members, at most 240 letters.
    #[schema(example = "I teach swimming, from the first strokes to the open water.")]
    pub text: Option<String>,
    pub has_photo: bool,
    /// Whether somebody on the staff said that they are 18 or older. Empty while nobody did, and then members see the name only.
    pub adult: Option<bool>,
    /// When the coach agreed to what stands here now. Empty without a yes, and as soon as somebody changes the photo or the words.
    pub agreed_at: Option<DateTime<Utc>>,
    /// The yes covers the photo.
    pub with_photo: bool,
    /// The coach has a sign-in, without which nobody can agree.
    pub signs_in: bool,
    /// This is the one who signed in.
    #[sqlx(skip)]
    pub yours: bool,
    /// At least one of their clubs shows its members who the coach is.
    pub club_shows: bool,
    pub version: i32,
}

async fn card(db: &mut PgConnection, caller: &Caller, who: &Instructor) -> Result<CoachCard> {
    let mut card: CoachCard = sqlx::query_as(
        "SELECT i.id AS instructor_id, i.name, i.member_text AS text, i.photo_key IS NOT NULL AS has_photo, i.adult, i.members_agreed_at AS agreed_at, i.agreed_photo_key IS NOT NULL AS with_photo,
           i.staff_user_id IS NOT NULL AS signs_in, i.version,
           EXISTS (SELECT 1 FROM bookings.instructor_club k WHERE k.instructor_id = i.id AND k.live
             AND (SELECT l.settings ->> 'coaches' FROM members.look l WHERE l.settings IS NOT NULL AND (l.club_id = k.club_id OR l.club_id IS NULL) ORDER BY l.club_id NULLS LAST LIMIT 1) = 'true') AS club_shows
         FROM bookings.instructor i WHERE i.id = $1",
    )
    .bind(who.id)
    .fetch_one(db)
    .await?;
    card.name = crate::developer::classes::coach(&card.name).unwrap_or(card.name);
    card.yours = is_theirs(caller, who);
    Ok(card)
}

/// Their own record, opened with a sign-in of their own. A key is nobody.
pub fn is_theirs(caller: &Caller, who: &Instructor) -> bool {
    caller.person().is_ok_and(|id| who.staff_user_id == Some(id)) && who.state == "active"
}

/// What members see of a coach.
#[utoipa::path(get, path = "/v1/instructors/{id}/members", operation_id = "readCoachCard", tag = "Instructors", params(("id" = Uuid, Path)),
    responses((status = 200, body = CoachCard), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<CoachCard>> {
    caller.need_any(&["schedule.own", "schedule.read"])?;
    let mut db = app.pool.acquire().await?;
    let who = one(&mut db, id).await?;
    if !is_theirs(&caller, &who) {
        seen(&who, &caller.clubs("schedule.read").map_err(|_| Error::not_found("instructor"))?)?;
    }
    Ok(Json(card(&mut db, &caller, &who).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SaveCoachCard {
    /// At most 240 letters. Empty for none. Another text ends the yes of the coach, unless it comes with a new one.
    #[schema(example = "I teach swimming, from the first strokes to the open water.")]
    pub text: Option<String>,
    /// Whether members may see this. Only the coach can say yes, with a sign-in of their own. Whoever may change the words can also say no.
    pub agrees: Option<bool>,
    /// The yes covers the photo as well.
    #[serde(default)]
    pub with_photo: bool,
    /// Only for somebody else on the staff: whether the coach is 18 or older.
    pub adult: Option<bool>,
    /// The version you read, so that nobody agrees to a photo or to words they have not seen.
    pub version: i32,
}

#[derive(FromRow, PartialEq)]
struct Kept {
    member_text: Option<String>,
    adult: Option<bool>,
    photo_key: Option<String>,
    agreed: bool,
    agreed_photo_key: Option<String>,
}
impl Kept {
    fn said(&self) -> Value {
        json!({ "text": self.member_text, "adult": self.adult, "agreed": self.agreed, "with_photo": self.agreed_photo_key.is_some() })
    }
}

/// Change what members see of a coach. The words can be changed by the coach or by somebody who looks after the schedule. Only the coach can agree that members see them, and only with a sign-in of their own.
#[utoipa::path(put, path = "/v1/instructors/{id}/members", operation_id = "saveCoachCard", tag = "Instructors", params(("id" = Uuid, Path)), request_body = SaveCoachCard,
    responses((status = 200, body = CoachCard), (status = 403, body = Problem), (status = 404, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SaveCoachCard>) -> Result<Answer> {
    caller.need_any(&["schedule.own", "schedule.write"])?;
    let Json(body) = body?;
    let text = optional(&body.text).map(str::to_string);
    if text.as_ref().is_some_and(|t| t.chars().count() > MOST) {
        return Err(Error::invalid("text", format!("Use at most {MOST} letters.")));
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/instructors/{id}/members"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let was: Option<Kept> = sqlx::query_as(
        "SELECT member_text, adult, photo_key, members_agreed_at IS NOT NULL AS agreed, agreed_photo_key FROM bookings.instructor WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let was = was.ok_or_else(|| Error::not_found("instructor"))?;
    let who = one(tx, id).await?;
    let yours = is_theirs(&caller, &who);
    if !yours {
        caller.need_any(&["schedule.write"]).map_err(|_| Error::not_found("instructor"))?;
        may_change(&caller, &who, "instructor")?;
    }
    if body.agrees == Some(true) && !yours {
        return Err(Error::forbidden("Only the coach can agree to this, signed in as themself."));
    }
    if body.adult.is_some() && (yours || caller.is_key()) {
        return Err(Error::forbidden("Somebody else on the staff has to say how old a coach is."));
    }
    if who.version != body.version {
        return Err(Error::stale());
    }
    let adult = body.adult.or(was.adult);
    let agrees = match body.agrees {
        Some(yes) => yes,
        // Without a word about it the yes stands for as long as what it was given for does.
        None => was.agreed && text == was.member_text && adult == Some(true),
    };
    let photo = match body.agrees {
        Some(_) => was.photo_key.clone().filter(|_| agrees && body.with_photo),
        None => was.agreed_photo_key.clone().filter(|_| agrees),
    };
    if body.agrees == Some(true) {
        if adult != Some(true) {
            return Err(Error::conflict("Somebody who runs the schedule has to say first that you are 18 or older. Until then members see your name only."));
        }
        if text.is_none() && photo.is_none() {
            return Err(Error::invalid("text", "Write a few words, or show your photo."));
        }
    }
    let now = Kept { member_text: text.clone(), adult, photo_key: was.photo_key.clone(), agreed: agrees, agreed_photo_key: photo.clone() };
    if now != was || body.agrees == Some(true) {
        sqlx::query(
            "UPDATE bookings.instructor SET member_text = $2, adult = $3, agreed_text = CASE WHEN $4 THEN $2 END, agreed_photo_key = $5,
               members_agreed_at = CASE WHEN $6 THEN now() WHEN $4 THEN members_agreed_at END, version = version + 1, updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(&text)
        .bind(adult)
        .bind(agrees)
        .bind(&photo)
        .bind(body.agrees == Some(true))
        .execute(&mut **tx)
        .await?;
        let action = match (was.agreed, agrees) {
            (_, true) if body.agrees == Some(true) => "instructor.members_agreed",
            (true, false) => "instructor.members_ended",
            _ => "instructor.members_changed",
        };
        audit(tx, &actor, action, ("instructor", id), None, Some(was.said()), Some(now.said())).await?;
        event(tx, &actor, "instructor.updated", ("instructor", id), who.version + 1, json!({ "changed": ["members"] })).await?;
    }
    let after = card(tx, &caller, &one(tx, id).await?).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// The photo of a coach who agreed that members see it, at a club that shows it. The id is the one a class names, and another photo has another one.
#[utoipa::path(get, path = "/v1/me/coach-photos/{id}", operation_id = "readMyCoachPhoto", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/*", body = Vec<u8>), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn photo(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Response> {
    me.asks("bookings")?;
    let key: Option<String> = sqlx::query_scalar(
        "SELECT i.photo_key FROM bookings.instructor i
         WHERE i.photo_key = 'photos/' || $1::text AND i.agreed_photo_key = i.photo_key AND i.members_agreed_at IS NOT NULL AND i.adult AND i.state = 'active' AND i.staff_user_id IS NOT NULL
           AND EXISTS (SELECT 1 FROM bookings.instructor_club k WHERE k.instructor_id = i.id AND k.live AND ($2::uuid[] IS NULL OR k.club_id = ANY($2))
             AND (SELECT l.settings ->> 'coaches' FROM members.look l WHERE l.settings IS NOT NULL AND (l.club_id = k.club_id OR l.club_id IS NULL) ORDER BY l.club_id NULLS LAST LIMIT 1) = 'true')",
    )
    .bind(id)
    .bind(&me.site.clubs)
    .fetch_optional(&app.pool)
    .await?;
    let bytes = match key {
        Some(key) => app.files.get(&key).await?,
        None => None,
    };
    let bytes = bytes.ok_or_else(|| Error::not_found("photo"))?;
    // A coach who takes the yes back is not in a cache any longer.
    Ok(([(header::CACHE_CONTROL, "private, no-store")], download("photo", PICTURES, bytes)?).into_response())
}
