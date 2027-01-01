//! The words, colors, photos and sounds of the front desk and the scan screens, for all clubs or for one.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::Club;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};

/// Stands in the welcome where the first name goes.
const NAME: &str = "{first name}";
/// How many letters a word of an answer has at most, and the second line.
const LETTERS: usize = 40;
const MORE_LETTERS: usize = 80;

/// The words of a club. One that is empty is Harbor's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct ScreenWords {
    /// At the front desk: Checked in.
    pub checked_in: Option<String>,
    /// At the front desk: Not checked in yet.
    pub not_yet: Option<String>,
    /// At the front desk: Can't check in.
    pub cannot: Option<String>,
    /// At the front desk: Scan again.
    pub again: Option<String>,
    /// On a scan screen: Scan your card or phone.
    pub waiting: Option<String>,
    /// On a scan screen: Welcome, {first name}. The only one that can hold the name.
    pub welcome: Option<String>,
    /// On a scan screen: Please see the front desk.
    pub see_desk: Option<String>,
    /// A second line under it.
    pub see_desk_more: Option<String>,
    /// On a scan screen: Scan again.
    pub scan_again: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenAccent {
    #[default]
    None,
    Green,
    Teal,
    Blue,
    Violet,
    Red,
    Orange,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenBackground {
    Light,
    #[default]
    Dark,
    /// Light or dark as the computer is set.
    Computer,
}

/// The colors of the answers. In both, a yes and a no look different and can be read from across a room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenColors {
    #[default]
    Soft,
    Strong,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSound {
    #[default]
    Soft,
    Clear,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct ScreenSounds {
    pub yes: ScreenSound,
    pub no: ScreenSound,
    pub again: ScreenSound,
}

/// What happens when somebody without a photo checks in at the front desk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoPhoto {
    /// The desk asks for one before they are checked in.
    #[default]
    Ask,
    /// They are checked in, and the desk is reminded.
    Remind,
    Off,
}

/// How the front desk and the scan screens answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct CheckInScreens {
    pub words: ScreenWords,
    /// An image of the library, shown while a scan screen waits.
    pub logo: Option<Uuid>,
    /// The color of a line while a scan screen waits.
    pub accent: ScreenAccent,
    pub background: ScreenBackground,
    pub answers: ScreenColors,
    /// A scan screen shows the photo of an adult who checked in.
    pub photo: bool,
    /// A scan screen welcomes them by their first name.
    pub first_name: bool,
    /// The front desk says how much is overdue beside the answer.
    pub amount: bool,
    pub no_photo: NoPhoto,
    /// After so many years the front desk asks for a new photo of a child. 0 never does.
    pub photo_years_child: i32,
    /// The same for an adult.
    pub photo_years_adult: i32,
    pub sounds: ScreenSounds,
}

impl Default for CheckInScreens {
    fn default() -> Self {
        Self {
            words: ScreenWords::default(),
            logo: None,
            accent: ScreenAccent::default(),
            background: ScreenBackground::default(),
            answers: ScreenColors::default(),
            photo: true,
            first_name: true,
            amount: true,
            no_photo: NoPhoto::default(),
            photo_years_child: 1,
            photo_years_adult: 5,
            sounds: ScreenSounds::default(),
        }
    }
}

impl CheckInScreens {
    /// The words as they are kept, or the field that does not do.
    fn checked(mut self) -> Result<Self> {
        let w = &mut self.words;
        let all = [
            ("words.checked_in", &mut w.checked_in, LETTERS),
            ("words.not_yet", &mut w.not_yet, LETTERS),
            ("words.cannot", &mut w.cannot, LETTERS),
            ("words.again", &mut w.again, LETTERS),
            ("words.waiting", &mut w.waiting, LETTERS),
            ("words.welcome", &mut w.welcome, LETTERS),
            ("words.see_desk", &mut w.see_desk, LETTERS),
            ("words.see_desk_more", &mut w.see_desk_more, MORE_LETTERS),
            ("words.scan_again", &mut w.scan_again, LETTERS),
        ];
        for (field, word, most) in all {
            *word = word.take().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty());
            let Some(text) = word.as_deref() else { continue };
            if text.chars().count() > most {
                return Err(Error::invalid(field, format!("Use up to {most} letters.")));
            }
            if text.chars().any(char::is_control) {
                return Err(Error::invalid(field, "Use letters, digits and punctuation."));
            }
            let names = text.matches(NAME).count();
            if field != "words.welcome" && names > 0 {
                return Err(Error::invalid(field, "Only the welcome can hold the first name."));
            }
            if names > 1 {
                return Err(Error::invalid(field, "Use the first name once."));
            }
        }
        for (field, years) in [("photo_years_child", self.photo_years_child), ("photo_years_adult", self.photo_years_adult)] {
            if !(0..=20).contains(&years) {
                return Err(Error::invalid(field, "Use 0 to 20 years."));
            }
        }
        Ok(self)
    }
}

/// The settings that hold at a club: its own, or else those for all clubs.
pub async fn of(db: &mut PgConnection, club: Uuid) -> Result<CheckInScreens> {
    let kept: Option<Value> = sqlx::query_scalar(
        "SELECT settings FROM access.check_in_screens WHERE settings IS NOT NULL AND (club_id = $1 OR club_id IS NULL) ORDER BY club_id NULLS LAST LIMIT 1",
    )
    .bind(club)
    .fetch_optional(db)
    .await?;
    Ok(kept.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CheckInScreensOf {
    /// This club has settings of its own.
    pub own: bool,
    pub settings: CheckInScreens,
    pub version: i32,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ScreensOf {
    /// Left out for the settings of all clubs.
    pub club_id: Option<Uuid>,
}

async fn read_of(db: &mut PgConnection, club: Option<Uuid>) -> Result<CheckInScreensOf> {
    let row: Option<(Option<Value>, i32)> = sqlx::query_as("SELECT settings, version FROM access.check_in_screens WHERE club_id IS NOT DISTINCT FROM $1")
        .bind(club)
        .fetch_optional(&mut *db)
        .await?;
    let version = row.as_ref().map_or(0, |r| r.1);
    Ok(match (row.and_then(|r| r.0), club) {
        (Some(own), _) => CheckInScreensOf { own: true, settings: serde_json::from_value(own)?, version },
        (None, Some(club)) => CheckInScreensOf { own: false, settings: of(db, club).await?, version },
        (None, None) => CheckInScreensOf { own: false, settings: CheckInScreens::default(), version },
    })
}

/// What a club shows and says when somebody checks in, or what holds for all clubs.
#[utoipa::path(get, path = "/v1/access/screens", operation_id = "readCheckInScreens", tag = "Access", params(ScreensOf),
    responses((status = 200, body = CheckInScreensOf), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<ScreensOf>) -> Result<Json<CheckInScreensOf>> {
    caller.need_any(&OF_A_CLUB)?;
    let mut db = app.pool.acquire().await?;
    if let Some(club) = q.club_id {
        may_set(&caller, club)?;
        Club::read(&mut db, club).await?;
    }
    Ok(Json(read_of(&mut db, q.club_id).await?))
}

/// Whoever sets the entry rules of a club sets its screens as well. Those of all clubs are for `settings.manage` alone.
const OF_A_CLUB: [&str; 2] = ["settings.manage", "access.manage"];

fn may_set(caller: &Caller, club: Uuid) -> Result<()> {
    caller.need_at(OF_A_CLUB[0], club).or_else(|_| caller.need_of(OF_A_CLUB[1], club, "club"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SaveCheckInScreens {
    /// Left out for the settings of all clubs. A club that gets settings of its own no longer follows them.
    pub club_id: Option<Uuid>,
    pub settings: CheckInScreens,
    /// The version you read.
    pub version: i32,
}

/// Change what is shown and said when somebody checks in. Send the version you read. Only a person can do this.
#[utoipa::path(put, path = "/v1/access/screens", operation_id = "saveCheckInScreens", tag = "Access", request_body = SaveCheckInScreens,
    responses((status = 200, body = CheckInScreensOf), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SaveCheckInScreens>) -> Result<Answer> {
    caller.need_any(&OF_A_CLUB)?;
    caller.person()?;
    let Json(body) = body?;
    match body.club_id {
        Some(club) => may_set(&caller, club)?,
        None => caller.need("settings.manage")?,
    }
    let settings = body.settings.clone().checked()?;
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/access/screens");
    let tx = &mut change.tx;
    if let Some(club) = body.club_id {
        Club::read(tx, club).await?;
    }
    if let Some(logo) = settings.logo {
        let ready: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM catalog.image WHERE id = $1 AND state = 'ready')").bind(logo).fetch_one(&mut **tx).await?;
        if !ready {
            return Err(Error::invalid("logo", "Choose an image from the library."));
        }
    }
    let version = keep(tx, &caller, body.club_id, body.version, Some(&settings)).await?;
    let saved = CheckInScreensOf { own: true, settings, version };
    change.finish(&app, Answer::new(StatusCode::OK, version, &saved)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct FollowCheckInScreens {
    pub club_id: Uuid,
    /// The version you read.
    pub version: i32,
}

/// Remove the settings a club has of its own, so that it follows those for all clubs again. Only a person can do this.
#[utoipa::path(post, path = "/v1/access/screens/follow", operation_id = "followCheckInScreens", tag = "Access", request_body = FollowCheckInScreens,
    responses((status = 200, body = CheckInScreensOf), (status = 412, body = Problem)))]
pub async fn follow(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<FollowCheckInScreens>) -> Result<Answer> {
    caller.need_any(&OF_A_CLUB)?;
    caller.person()?;
    let Json(body) = body?;
    may_set(&caller, body.club_id)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/access/screens/follow");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let version = keep(tx, &caller, Some(body.club_id), body.version, None).await?;
    let now = CheckInScreensOf { own: false, settings: of(tx, body.club_id).await?, version };
    change.finish(&app, Answer::new(StatusCode::OK, version, &now)?).await
}

/// Writes them down with what they were before. Nothing for a club that follows the others again.
async fn keep(tx: &mut PgConnection, caller: &Caller, club: Option<Uuid>, was: i32, settings: Option<&CheckInScreens>) -> Result<i32> {
    let before = read_of(tx, club).await?;
    let after = settings.map(serde_json::to_value).transpose()?;
    let version: Option<i32> = sqlx::query_scalar(
        "INSERT INTO access.check_in_screens AS s (id, club_id, settings) SELECT $1::uuid, $2::uuid, $3::jsonb
           WHERE $4 = 0 OR EXISTS (SELECT 1 FROM access.check_in_screens WHERE club_id IS NOT DISTINCT FROM $2)
         ON CONFLICT (club_id) DO UPDATE SET settings = excluded.settings, version = s.version + 1, updated_at = now() WHERE s.version = $4
         RETURNING version",
    )
    .bind(Uuid::now_v7())
    .bind(club)
    .bind(&after)
    .bind(was)
    .fetch_optional(&mut *tx)
    .await?;
    let version = version.ok_or_else(Error::stale)?;
    let actor = caller.actor();
    let about = ("check_in_screens", club.unwrap_or_default());
    audit(
        tx,
        &actor,
        if settings.is_some() { "check_in_screens.set" } else { "check_in_screens.followed" },
        about,
        None,
        Some(serde_json::to_value(&before.settings)?),
        after,
    )
    .await?;
    event(tx, &actor, "check_in_screens.changed", about, version, json!({ "club_id": club })).await?;
    Ok(version)
}
