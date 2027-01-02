//! What a scan says on a screen that stands apart from the desk: one word, and no more than the people in front of it may know.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{Club, rule};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, begin_change};
use crate::check_in_screens::{self, CheckInScreens, NoPhoto};
use crate::content::image;
use crate::desk::{Scan, ScanAnswer, ask_first, finish, scanned};
use crate::documents;
use crate::error::{Error, Problem, Result, Sent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AtScreen {
    Yes,
    /// They have to see the front desk. Why is said there and never here.
    No,
    /// The card could not be read, or the code has expired. Scan it again.
    Again,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ScreenScan {
    pub club_id: Uuid,
    /// The desk that helps when someone is not checked in here.
    pub point_id: Option<Uuid>,
    /// What the scanner typed, or the camera read.
    pub text: String,
    /// The same was read here a moment ago and nobody was found, so it is the whole number.
    #[serde(default)]
    pub again: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ScreenAnswer {
    pub answer: AtScreen,
    /// What was written in the entry log.
    pub entry_id: Option<Uuid>,
    /// Empty when they are not checked in.
    pub first_name: Option<String>,
    /// What the photo is read with for two minutes. Empty when it is not shown there, as with anybody who may be under 18.
    pub photo: Option<Uuid>,
    /// They are checked in, and the front desk asks them for a photo. Never said of whoever does not want one.
    pub photo_missing: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ScreenRule {
    /// How many letters and digits a card of this club has, when the club said so. A scanner that pauses is waited for.
    pub card_lengths: Vec<i32>,
    /// What the club chose to show and to say. The front desk goes by it too.
    pub screens: CheckInScreens,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ScreenOf {
    pub club_id: Uuid,
}

/// What a screen has to know before the first scan.
#[utoipa::path(get, path = "/v1/desk/screen", operation_id = "readScreen", tag = "Front desk", params(ScreenOf), responses((status = 200, body = ScreenRule)))]
pub async fn setup(State(app): State<App>, caller: Caller, Query(q): Query<ScreenOf>) -> Result<Json<ScreenRule>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    Ok(Json(ScreenRule { card_lengths: rule(&mut db, club.id).await?.card_lengths, screens: check_in_screens::of(&mut db, club.id).await? }))
}

/// The logo a scan screen of this club shows while it waits.
#[utoipa::path(get, path = "/v1/desk/screen/logo", operation_id = "readScreenLogo", tag = "Front desk", params(ScreenOf),
    responses((status = 200, content_type = "image/jpeg", body = Vec<u8>), (status = 404, body = Problem)))]
pub async fn logo(State(app): State<App>, caller: Caller, Query(q): Query<ScreenOf>) -> Result<Response> {
    caller.need_at("desk.use", q.club_id)?;
    let logo = check_in_screens::of(&mut *app.pool.acquire().await?, q.club_id).await?.logo;
    image::picture(&app, logo.ok_or_else(|| Error::not_found("logo"))?, 800, "private, max-age=300").await
}

/// From this age a screen in a hall shows a photo.
const ADULT: u32 = 18;

/// Anyone who walks past reads this screen, whoever is signed in there. So a check-in has a first name and a photo, and every
/// other answer is the same: without a name, and without a reason. A club can show less than that, and never more.
fn short(of: ScanAnswer, screens: &CheckInScreens) -> ScreenAnswer {
    let entry = of.entry.as_ref();
    let answer = match entry.map(|e| (e.let_in, e.reason.as_str())) {
        Some((true, _)) => AtScreen::Yes,
        Some((false, "not_read" | "code_old")) => AtScreen::Again,
        _ => AtScreen::No,
    };
    let came = of.card.as_ref().filter(|_| answer == AtScreen::Yes);
    let photo = came.filter(|c| screens.photo && c.photo.is_some() && c.age.is_some_and(|a| a >= ADULT));
    ScreenAnswer {
        answer,
        entry_id: entry.map(|e| e.id),
        first_name: came.filter(|_| screens.first_name).map(|c| c.goes_by.clone().unwrap_or_else(|| c.first_name.clone())),
        photo: photo.and(entry).map(|e| e.id),
        photo_missing: came.is_some_and(|c| screens.no_photo != NoPhoto::Off && c.photo.is_none() && !c.photo_declined),
    }
}

/// Read a code or a card for a screen that stands apart from the desk. The visit is written down as at the desk, and whoever is
/// not checked in is on the list there, with the reason. The barcode of an item is not a card here. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/screen/scan", operation_id = "scanAtScreen", tag = "Front desk", request_body = ScreenScan,
    responses((status = 200, body = ScreenAnswer), (status = 422, body = Problem)))]
pub async fn scan(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<ScreenScan>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    if body.text.trim().is_empty() || body.text.len() > 400 {
        return Err(Error::invalid("text", "Scan again."));
    }
    let read = Scan { club_id: body.club_id, point_id: body.point_id, text: body.text.clone(), again: body.again, by_hand: false };
    let asked = ask_first(&app, &read).await?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/screen/scan");
    let mut actor = caller.actor();
    actor["screen"] = json!(true);
    let screens = check_in_screens::of(&mut change.tx, body.club_id).await?;
    let (answer, visit) = scanned(&mut change.tx, &actor, &read, asked, false).await?;
    finish(&app, change, Answer::unversioned(StatusCode::OK, &short(answer, &screens))?, visit).await
}

/// The photo of an adult who has just checked in at this club, by the entry their answer named.
async fn just_came_in(app: &App, club: Uuid, entry: Uuid) -> Result<Response> {
    if !check_in_screens::of(&mut *app.pool.acquire().await?, club).await?.photo {
        return Err(Error::not_found("photo"));
    }
    let key: Option<String> = sqlx::query_scalar(
        "SELECT ph.object_key FROM access.entry e JOIN people.person p ON p.id = e.person_id JOIN people.person_photo ph ON ph.person_id = p.id JOIN platform.club c ON c.id = e.club_id
         WHERE e.id = $1 AND e.club_id = $2 AND e.let_in AND e.happened_at > now() - interval '2 minutes'
           AND p.birth_date <= platform.local(now(), c.zone_moments, c.zone_offsets)::date - make_interval(years => $3)
           AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)",
    )
    .bind(entry)
    .bind(club)
    .bind(ADULT as i32)
    .fetch_optional(&app.pool)
    .await?;
    let bytes = app.files.get(&key.ok_or_else(|| Error::not_found("photo"))?).await?.ok_or_else(|| Error::not_found("photo"))?;
    Ok(([(header::CACHE_CONTROL, "no-store")], documents::download("photo", documents::PICTURES, bytes)?).into_response())
}

/// The photo that belongs to an answer. It can be read for two minutes.
#[utoipa::path(get, path = "/v1/desk/screen/photos/{id}", operation_id = "readScreenPhoto", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/jpeg", body = Vec<u8>), (status = 404, body = Problem)))]
pub async fn photo(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_any(&["desk.use"])?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM access.entry WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    let club = club.ok_or_else(|| Error::not_found("photo"))?;
    caller.need_of("desk.use", club, "photo")?;
    just_came_in(&app, club, id).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LetInSince {
    /// They have been checked in since, and it was not undone.
    pub let_in: bool,
    /// Whom the screen may greet now. Left out when the club shows no names there.
    pub first_name: Option<String>,
}

async fn let_in_since(db: &mut PgConnection, entry: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM access.entry was JOIN access.entry e ON (e.person_id = was.person_id OR e.guest_pass_id = was.guest_pass_id) AND e.club_id = was.club_id
           WHERE was.id = $1 AND e.let_in AND (e.happened_at, e.id) > (was.happened_at, was.id)
             AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id))",
    )
    .bind(entry)
    .fetch_one(db)
    .await?)
}

/// Whether someone who was not checked in has been checked in at the desk since, so that the screen can welcome them while they still stand there.
#[utoipa::path(get, path = "/v1/desk/screen/entries/{id}", operation_id = "readScreenEntry", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, body = LetInSince), (status = 404, body = Problem)))]
pub async fn since(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<LetInSince>> {
    caller.need_any(&["desk.use"])?;
    let mut db = app.pool.acquire().await?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM access.entry WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let club = club.ok_or_else(|| Error::not_found("entry"))?;
    caller.need_of("desk.use", club, "entry")?;
    let let_in = let_in_since(&mut db, id).await?;
    let first_name = if let_in && check_in_screens::of(&mut db, club).await?.first_name {
        let name = "SELECT coalesce(p.preferred_name, p.first_name, split_part(g.name, ' ', 1)) FROM access.entry e LEFT JOIN people.person p ON p.id = e.person_id LEFT JOIN access.guest_pass g ON g.id = e.guest_pass_id WHERE e.id = $1";
        sqlx::query_scalar(name).bind(id).fetch_optional(&mut *db).await?
    } else {
        None
    };
    Ok(Json(LetInSince { let_in, first_name }))
}
