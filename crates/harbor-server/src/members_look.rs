//! How a club looks to its members: one color, a logo, and the pictures of what it offers. For all clubs, or for one.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::Club;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::content::image;
use crate::developer::door::Member;
use crate::error::{Error, Problem, Result, Sent};

pub mod shades;
use shades::MembersShades;

/// What members see. Everything that is empty is Harbor's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct MembersLook {
    /// The one color the club chose.
    #[schema(example = "#0062a8")]
    pub color: Option<String>,
    /// What Harbor made of it when it was saved. An update never changes them.
    pub shades: Option<MembersShades>,
    /// An image of the library, in the round mark beside the name of the club.
    pub logo: Option<Uuid>,
    /// An image of the library, on the first page and on the card of a membership.
    pub picture: Option<Uuid>,
    /// Members see the photo and the words of each coach who agreed. Otherwise they see the name only.
    pub coaches: bool,
}

/// The look that holds at a club: its own, or else that of all clubs.
pub async fn of(db: &mut PgConnection, club: Uuid) -> Result<MembersLook> {
    let kept: Option<Value> = sqlx::query_scalar(
        "SELECT settings FROM members.look WHERE settings IS NOT NULL AND (club_id = $1 OR club_id IS NULL) ORDER BY club_id NULLS LAST LIMIT 1",
    )
    .bind(club)
    .fetch_optional(db)
    .await?;
    Ok(kept.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

// ------------------------------------------------------------------- staff

/// Something members can book, and the picture they see of it.
#[derive(Debug, Serialize, Deserialize, FromRow, ToSchema)]
pub struct ActivityPicture {
    pub id: Uuid,
    #[schema(example = "Ride 45")]
    pub name: String,
    /// The kind of activity.
    #[schema(example = "Cycling")]
    pub group: String,
    /// Empty when every club offers it. Its picture is then the same at every club.
    pub club_id: Option<Uuid>,
    pub picture: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MembersLookOf {
    /// This club has a look of its own.
    pub own: bool,
    pub look: MembersLook,
    pub version: i32,
    /// What members can book at this club, or at any.
    pub activities: Vec<ActivityPicture>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LookOf {
    /// Left out for the look of all clubs.
    pub club_id: Option<Uuid>,
}

async fn read_of(db: &mut PgConnection, club: Option<Uuid>) -> Result<MembersLookOf> {
    let row: Option<(Option<Value>, i32)> =
        sqlx::query_as("SELECT settings, version FROM members.look WHERE club_id IS NOT DISTINCT FROM $1").bind(club).fetch_optional(&mut *db).await?;
    let version = row.as_ref().map_or(0, |r| r.1);
    let activities = sqlx::query_as(
        r#"SELECT a.id, a.name, g.name AS "group", a.club_id, a.member_image_id AS picture
           FROM bookings.activity a JOIN bookings.activity_group g ON g.id = a.group_id JOIN bookings.activity_kind k ON k.code = a.kind
           WHERE a.state = 'offered' AND k.books = 'place' AND ($1::uuid IS NULL OR a.club_id IS NULL OR a.club_id = $1)
             AND NOT EXISTS (SELECT 1 FROM bookings.activity_club c WHERE c.activity_id = a.id AND c.club_id = $1 AND NOT c.offered)
           ORDER BY lower(g.name), lower(a.name), a.id"#,
    )
    .bind(club)
    .fetch_all(&mut *db)
    .await?;
    let (own, look) = match (row.and_then(|r| r.0), club) {
        (Some(own), _) => (true, serde_json::from_value(own)?),
        (None, Some(club)) => (false, of(db, club).await?),
        (None, None) => (false, MembersLook::default()),
    };
    Ok(MembersLookOf { own, look, version, activities })
}

/// How a club looks to its members, or how all of them do.
#[utoipa::path(get, path = "/v1/members/look", operation_id = "readMembersLook", tag = "Clubs", params(LookOf),
    responses((status = 200, body = MembersLookOf), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<LookOf>) -> Result<Json<MembersLookOf>> {
    caller.need_any(&["settings.manage"])?;
    let mut db = app.pool.acquire().await?;
    if let Some(club) = q.club_id {
        caller.need_at("settings.manage", club)?;
        Club::read(&mut db, club).await?;
    }
    Ok(Json(read_of(&mut db, q.club_id).await?))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TryColor {
    #[param(example = "#0062a8")]
    pub color: String,
}

/// What Harbor would make of a color, before it is saved.
#[utoipa::path(get, path = "/v1/members/look/shades", operation_id = "tryMembersColor", tag = "Clubs", params(TryColor),
    responses((status = 200, body = MembersShades), (status = 422, body = Problem)))]
pub async fn try_color(caller: Caller, Query(q): Query<TryColor>) -> Result<Json<MembersShades>> {
    caller.need_any(&["settings.manage"])?;
    Ok(Json(shades::of(&q.color).ok_or_else(no_color)?))
}

fn no_color() -> Error {
    Error::invalid("color", "Write the color as # and six letters or digits, such as #0062a8.")
}

/// What a club chooses. The shades are never sent, because Harbor works them out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChosenLook {
    /// Left out for Harbor's own.
    #[schema(example = "#0062a8")]
    pub color: Option<String>,
    pub logo: Option<Uuid>,
    pub picture: Option<Uuid>,
    /// Members see the photo and the words of each coach who agreed.
    #[serde(default)]
    pub coaches: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SaveMembersLook {
    /// Left out for the look of all clubs. A club that gets a look of its own no longer follows it, in nothing.
    pub club_id: Option<Uuid>,
    /// Left out when only pictures of activities change. The club then goes on following the look of all clubs.
    pub look: Option<ChosenLook>,
    /// The pictures that change, by activity. Empty takes one away.
    #[serde(default)]
    pub pictures: BTreeMap<Uuid, Option<Uuid>>,
    /// The version you read.
    pub version: i32,
}

/// Change how a club looks to its members. Send the version you read. Only a person can do this.
#[utoipa::path(put, path = "/v1/members/look", operation_id = "saveMembersLook", tag = "Clubs", request_body = SaveMembersLook,
    responses((status = 200, body = MembersLookOf), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SaveMembersLook>) -> Result<Answer> {
    caller.need_any(&["settings.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    match body.club_id {
        Some(club) => caller.need_at("settings.manage", club)?,
        None => caller.need("settings.manage")?,
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/members/look");
    let tx = &mut change.tx;
    if let Some(club) = body.club_id {
        Club::read(tx, club).await?;
    }
    for (activity, picture) in &body.pictures {
        picture_of(tx, &caller, *activity, *picture).await?;
    }
    if let Some(chosen) = &body.look {
        let before = read_of(tx, body.club_id).await?;
        for (field, id) in [("logo", chosen.logo), ("picture", chosen.picture)] {
            ready(tx, field, id).await?;
        }
        let color = chosen.color.as_deref().map(str::trim).map(str::to_ascii_lowercase).filter(|c| !c.is_empty());
        let shades = match &color {
            None => None,
            // The same color keeps the shades it has, also when they would be worked out in another way today.
            Some(c) if before.look.color.as_ref() == Some(c) && before.look.shades.is_some() => before.look.shades.clone(),
            Some(c) => Some(shades::of(c).ok_or_else(no_color)?),
        };
        let look = MembersLook { color, shades, logo: chosen.logo, picture: chosen.picture, coaches: chosen.coaches };
        keep(tx, &caller, body.club_id, body.version, &before.look, Some(&look)).await?;
    }
    let now = read_of(tx, body.club_id).await?;
    if body.look.is_none() && now.version != body.version {
        return Err(Error::stale());
    }
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

/// Only an image that is there, and that somebody finished sending.
async fn ready(tx: &mut PgConnection, field: &str, id: Option<Uuid>) -> Result<()> {
    let Some(id) = id else { return Ok(()) };
    let ready: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM catalog.image WHERE id = $1 AND state = 'ready')").bind(id).fetch_one(tx).await?;
    if ready { Ok(()) } else { Err(Error::invalid(field, "Choose an image from the library.")) }
}

/// What every club offers has one picture for all of them, so that is for whoever sets all of them.
async fn picture_of(tx: &mut PgConnection, caller: &Caller, activity: Uuid, picture: Option<Uuid>) -> Result<()> {
    let found: Option<(Option<Uuid>, Option<Uuid>)> =
        sqlx::query_as("SELECT club_id, member_image_id FROM bookings.activity WHERE id = $1 FOR UPDATE").bind(activity).fetch_optional(&mut *tx).await?;
    let (club, before) = found.ok_or_else(|| Error::not_found("activity"))?;
    match club {
        Some(club) => caller.need_of("settings.manage", club, "activity")?,
        None => caller.need("settings.manage")?,
    }
    if before == picture {
        return Ok(());
    }
    ready(tx, "pictures", picture).await?;
    let version: i32 =
        sqlx::query_scalar("UPDATE bookings.activity SET member_image_id = $2, version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
            .bind(activity)
            .bind(picture)
            .fetch_one(&mut *tx)
            .await?;
    let (actor, about) = (caller.actor(), ("activity", activity));
    audit(tx, &actor, "activity.changed", about, None, Some(json!({ "picture": before })), Some(json!({ "picture": picture }))).await?;
    event(tx, &actor, "activity.updated", about, version, json!({})).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct FollowMembersLook {
    pub club_id: Uuid,
    /// The version you read.
    pub version: i32,
}

/// Remove the look a club has of its own, so that it follows that of all clubs again. Only a person can do this.
#[utoipa::path(post, path = "/v1/members/look/follow", operation_id = "followMembersLook", tag = "Clubs", request_body = FollowMembersLook,
    responses((status = 200, body = MembersLookOf), (status = 412, body = Problem)))]
pub async fn follow(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<FollowMembersLook>) -> Result<Answer> {
    caller.need_any(&["settings.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("settings.manage", body.club_id)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/members/look/follow");
    let tx = &mut change.tx;
    Club::read(tx, body.club_id).await?;
    let before = read_of(tx, Some(body.club_id)).await?;
    keep(tx, &caller, Some(body.club_id), body.version, &before.look, None).await?;
    let now = read_of(tx, Some(body.club_id)).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

/// Writes it down with what it was before. Nothing for a club that follows the others again.
async fn keep(tx: &mut PgConnection, caller: &Caller, club: Option<Uuid>, was: i32, before: &MembersLook, look: Option<&MembersLook>) -> Result<()> {
    let after = look.map(serde_json::to_value).transpose()?;
    let version: Option<i32> = sqlx::query_scalar(
        "INSERT INTO members.look AS s (id, club_id, settings) SELECT $1::uuid, $2::uuid, $3::jsonb
           WHERE $4 = 0 OR EXISTS (SELECT 1 FROM members.look WHERE club_id IS NOT DISTINCT FROM $2)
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
    let (actor, about) = (caller.actor(), ("members_look", club.unwrap_or_default()));
    let done = if look.is_some() { "members_look.set" } else { "members_look.followed" };
    // The shades follow from the color, so nobody has to read them here.
    let said = |l: &MembersLook| json!({ "color": l.color, "logo": l.logo, "picture": l.picture, "coaches": l.coaches });
    audit(tx, &actor, done, about, None, Some(said(before)), look.map(said)).await?;
    event(tx, &actor, "members_look.changed", about, version, json!({ "club_id": club })).await
}

// ------------------------------------------------------------------ member

/// How the pages of a member look. Everything that is empty is for the page to fill in.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MyLook {
    pub shades: Option<MembersShades>,
    /// An image for `/v1/me/images/{id}/{width}`.
    pub logo: Option<Uuid>,
    /// The same, for the first page.
    pub picture: Option<Uuid>,
}

impl From<MembersLook> for MyLook {
    fn from(l: MembersLook) -> Self {
        Self { shades: l.shades, logo: l.logo, picture: l.picture }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtClub {
    club_id: Uuid,
}

/// How a club looks to its members.
#[utoipa::path(get, path = "/v1/me/look", operation_id = "readMyLook", tag = "Me", params(AtClub),
    responses((status = 200, body = MyLook), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn mine(State(app): State<App>, me: Member, Query(q): Query<AtClub>) -> Result<Json<MyLook>> {
    me.asks("bookings")?;
    me.site.shows(q.club_id)?;
    let mut db = app.pool.acquire().await?;
    Club::read(&mut db, q.club_id).await?;
    Ok(Json(of(&mut db, q.club_id).await?.into()))
}

/// An image that the look of a club or something members can book shows. Every other image of the library is not there.
#[utoipa::path(get, path = "/v1/me/images/{id}/{width}", operation_id = "readMyImage", tag = "Me", params(("id" = Uuid, Path), ("width" = u32, Path)),
    responses((status = 200, description = "The image", content_type = "image/jpeg"), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn picture(State(app): State<App>, me: Member, Path((id, width)): Path<(Uuid, u32)>) -> Result<Response> {
    me.asks("bookings")?;
    let shown: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM members.look l WHERE (l.settings ->> 'logo' = $1::text OR l.settings ->> 'picture' = $1::text) AND (l.club_id IS NULL OR $2::uuid[] IS NULL OR l.club_id = ANY($2)))
           OR EXISTS (SELECT 1 FROM bookings.activity a WHERE a.member_image_id = $1 AND (a.club_id IS NULL OR $2::uuid[] IS NULL OR a.club_id = ANY($2)))",
    )
    .bind(id)
    .bind(&me.site.clubs)
    .fetch_one(&app.pool)
    .await?;
    if !shown {
        return Err(Error::not_found("image"));
    }
    image::picture(&app, id, width, "private, max-age=31536000, immutable").await
}
