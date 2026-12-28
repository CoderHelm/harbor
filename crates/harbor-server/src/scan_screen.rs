//! What a scan says on a screen that stands apart from the desk: one word, and no more than whoever sees that screen may know.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{Club, rule};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, begin_change};
use crate::desk::{DeskCard, Scan, ScanAnswer, day_start, scanned};
use crate::developer::limits::{Limit, count};
use crate::error::{Error, Problem, Result, Sent};
use crate::machines::AtEntrance;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SeenBy {
    /// Anybody who walks past can read it, so it holds a first name and nothing else about them.
    Members,
    Staff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AtScreen {
    Yes,
    No,
    /// The code was not read whole, or is too old. It says nothing about the person.
    Again,
    /// Only the desk can say.
    Ask,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ScreenScan {
    pub club_id: Uuid,
    /// The desk that sees to whoever is refused here.
    pub point_id: Option<Uuid>,
    /// What the scanner typed, or the camera read.
    pub text: String,
    /// The same was read here a moment ago and nobody was found, so it is the whole number.
    #[serde(default)]
    pub again: bool,
    pub seen_by: SeenBy,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ScreenAnswer {
    pub answer: AtScreen,
    /// What was written in the entry log.
    pub entry_id: Option<Uuid>,
    pub first_name: Option<String>,
    /// Only for a screen that staff look at.
    pub staff: Option<ForStaff>,
}

/// What staff compare with whoever stands there.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ForStaff {
    pub person_id: Option<Uuid>,
    pub name: Option<String>,
    /// Changes when the photo does. Empty when there is none.
    pub photo: Option<i32>,
    /// The plan that lets them in, or why they are not let in.
    pub words: String,
    /// The first class of today they are booked into and that is not over.
    pub class: Option<String>,
    /// Its start as the clock of the club shows it, such as `2030-01-31T18:00`.
    pub class_starts_local: Option<String>,
    /// They came in earlier today, at this time.
    pub came_in_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct ScreenRule {
    /// How many letters and digits a card of this club has, when the club said so. A scanner that pauses is waited for.
    pub card_lengths: Vec<i32>,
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
    Ok(Json(ScreenRule { card_lengths: rule(&mut db, club.id).await?.card_lengths }))
}

/// In words for a screen in a hall. Why somebody is blocked is read at the desk.
fn why(card: &DeskCard) -> String {
    match card.decision.reason.as_str() {
        "blocked" => "Blocked from coming in.".into(),
        "unsigned" => {
            let papers: Vec<_> = card.todos.iter().filter(|t| t.code == "sign").map(|t| t.text.as_str()).collect();
            if papers.is_empty() { card.decision.words.clone() } else { papers.join(" ") }
        }
        _ => card.decision.words.clone(),
    }
}

fn short(of: ScanAnswer, club: &Club, seen_by: SeenBy) -> ScreenAnswer {
    let entry = of.entry.as_ref();
    let answer = match (entry.map(|e| (e.let_in, e.reason.as_str())), of.guest.is_some()) {
        (_, true) => AtScreen::Ask,
        (Some((true, _)), _) => AtScreen::Yes,
        (Some((false, "not_read" | "code_old")), _) => AtScreen::Again,
        _ => AtScreen::No,
    };
    let first_name = match (&of.card, &of.guest) {
        (Some(c), _) => Some(c.goes_by.clone().unwrap_or_else(|| c.first_name.clone())),
        (_, Some(g)) => g.name.split_whitespace().next().map(String::from),
        _ => None,
    };
    let staff = (seen_by == SeenBy::Staff).then(|| match (&of.card, &of.guest) {
        (Some(c), _) => {
            // When a class lets them in, the words name it already.
            let class = c.classes.iter().find(|k| k.state != "waiting" && c.decision.reason != "booked");
            ForStaff {
                person_id: Some(c.person_id),
                name: Some(format!("{} {}", c.first_name, c.last_name)),
                photo: c.photo,
                words: why(c),
                class: class.map(|k| k.name.clone()),
                class_starts_local: class.map(|k| k.starts_local.clone()),
                came_in_at: c.last_in.filter(|at| !of.again && *at >= day_start(club, club.today())),
            }
        }
        (_, guest) => ForStaff {
            person_id: None,
            name: guest.as_ref().map(|g| g.name.clone()),
            photo: None,
            words: if guest.is_some() { "Guests check in at the desk.".into() } else { of.words.clone().unwrap_or_default() },
            class: None,
            class_starts_local: None,
            came_in_at: None,
        },
    });
    ScreenAnswer { answer, entry_id: entry.map(|e| e.id), first_name, staff }
}

/// Read a code or a card for a screen that stands apart from the desk. The visit is written down as at the desk, and whoever is
/// refused stands in line there. The barcode of an item is nobody's card here. Only a person can do this.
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
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/screen/scan");
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    let read = Scan { club_id: club.id, point_id: body.point_id, text: body.text, again: body.again, by_hand: false };
    let answer = short(scanned(tx, &caller.actor(), &read, false).await?, &club, body.seen_by);
    change.finish(&app, Answer::unversioned(StatusCode::OK, &answer)?).await
}

/// More scans than a full hall makes, and few enough that nobody tries all the card numbers with the key of a screen.
const SCANS: Limit = Limit { name: "screen", most: 120, seconds: 60 };

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EntranceScan {
    /// What the scanner typed, or the camera read.
    pub text: String,
    /// The same was read here a moment ago and nobody was found, so it is the whole number.
    #[serde(default)]
    pub again: bool,
}

/// All that a screen nobody is signed in at may know.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct EntranceAnswer {
    pub answer: AtScreen,
    pub first_name: Option<String>,
}

/// Whether the key of a screen still works. The screen asks twice a minute, so that one that was switched off does not go on looking alive.
#[utoipa::path(get, path = "/v1/machine/screen", operation_id = "readEntrance", tag = "Machines", params(("X-Harbor-Machine" = String, Header)),
    responses((status = 200, body = ScreenRule), (status = 401, body = Problem)))]
pub async fn entrance(State(app): State<App>, AtEntrance(at): AtEntrance) -> Result<Json<ScreenRule>> {
    Ok(Json(ScreenRule { card_lengths: rule(&mut *app.pool.acquire().await?, at.club.id).await?.card_lengths }))
}

/// Read a code or a card at a screen that nobody is signed in at. The visit is written down as at the desk, and whoever is refused
/// stands in line there. The answer never says why.
#[utoipa::path(post, path = "/v1/machine/screen/scan", operation_id = "scanAtEntrance", tag = "Machines", params(("X-Harbor-Machine" = String, Header)),
    request_body = EntranceScan, responses((status = 200, body = EntranceAnswer), (status = 401, body = Problem), (status = 422, body = Problem)))]
pub async fn at_entrance(State(app): State<App>, AtEntrance(at): AtEntrance, body: Sent<EntranceScan>) -> Result<Json<EntranceAnswer>> {
    let Json(body) = body?;
    count(&app.pool, None, &SCANS, &at.id.to_string()).await?;
    if body.text.trim().is_empty() || body.text.len() > 400 {
        return Err(Error::invalid("text", "Scan again."));
    }
    let mut tx = app.pool.begin().await?;
    let actor = json!({ "kind": "machine", "id": at.id, "name": at.name });
    let read = Scan { club_id: at.club.id, point_id: Some(at.point), text: body.text, again: body.again, by_hand: false };
    let said = short(scanned(&mut tx, &actor, &read, false).await?, &at.club, SeenBy::Members);
    tx.commit().await?;
    app.publish().await;
    Ok(Json(EntranceAnswer { answer: said.answer, first_name: said.first_name }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LetInSince {
    /// They came in after they were refused, and it was not taken back.
    pub let_in: bool,
}

async fn let_in_since(db: &mut PgConnection, entry: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM access.entry was JOIN access.entry e ON e.person_id = was.person_id AND e.club_id = was.club_id
           WHERE was.id = $1 AND e.let_in AND (e.happened_at, e.id) > (was.happened_at, was.id)
             AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id))",
    )
    .bind(entry)
    .fetch_one(db)
    .await?)
}

/// Whether somebody who was refused has been let in since, so that the screen can say so while they still stand in front of it.
#[utoipa::path(get, path = "/v1/desk/screen/entries/{id}", operation_id = "readScreenEntry", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 200, body = LetInSince), (status = 404, body = Problem)))]
pub async fn since(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<LetInSince>> {
    caller.need_any(&["desk.use"])?;
    let mut db = app.pool.acquire().await?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM access.entry WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    caller.need_of("desk.use", club.ok_or_else(|| Error::not_found("entry"))?, "entry")?;
    Ok(Json(LetInSince { let_in: let_in_since(&mut db, id).await? }))
}
