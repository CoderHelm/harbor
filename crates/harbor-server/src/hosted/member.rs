//! The demo as a member of the club sees it: one invented member in each visitor's copy, and what they do by themselves.
//!
//! Only `hosted::front` reaches this, so it exists where the server runs as the demo and nowhere else. It signs nobody in:
//! no session is kept, and no route for staff takes what a visitor gets here.

mod bills;
mod classes;
mod mine;
mod papers;
mod programs;
mod scene;

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::Path;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use serde::Serialize;
use sqlx::FromRow;
use uuid::Uuid;

use crate::app::App;
use crate::auth;
use crate::content::photos;
use crate::developer::door::{Member, Site};
use crate::developer::{me, memberships, parts};
use crate::error::{Error, Result};

/// What a member may do here. Joining a plan is not among it.
const SCOPES: [&str; 5] = ["profile", "bookings", "documents", "billing", "membership"];

pub fn routes() -> Router<App> {
    let shared: parts::Shared = Arc::new(mine::Mine);
    Router::new()
        .route("/v1/demo/me", get(me::read))
        .route("/v1/demo/me/household", get(me::household))
        .route("/v1/demo/me/clubs", get(classes::clubs))
        .route("/v1/demo/me/classes", get(classes::list))
        .route("/v1/demo/me/bookings", get(me::bookings).post(me::book))
        .route("/v1/demo/me/bookings/{id}", delete(me::cancel_booking))
        .route("/v1/demo/me/programs", get(programs::list))
        .route("/v1/demo/me/programs/{id}", get(programs::read))
        .route("/v1/demo/me/programs/{id}/quote", get(programs::quote))
        .route("/v1/demo/me/programs/{id}/places", post(programs::take))
        .route("/v1/demo/me/places", get(programs::places))
        .route("/v1/demo/me/places/{id}", delete(programs::leave))
        .route("/v1/demo/me/entry-code", get(mine::entry_code))
        .route("/v1/demo/me/messages", get(mine::messages))
        .route("/v1/demo/me/documents", get(me::documents))
        .route("/v1/demo/me/documents/signed", get(papers::signed))
        .route("/v1/demo/me/documents/{id}/file", get(papers::file))
        .route("/v1/demo/me/sign-links", post(me::sign_link))
        .route("/v1/demo/me/balance", get(me::balance))
        .route("/v1/demo/me/receipts", get(me::receipts))
        .route("/v1/demo/me/receipts/{id}", get(bills::bill))
        .route("/v1/demo/me/payments", post(bills::pay))
        .route("/v1/demo/me/card", post(bills::card))
        .route("/v1/demo/me/memberships", get(memberships::list))
        .route("/v1/demo/me/memberships/{id}/options", get(memberships::options))
        .route("/v1/demo/me/memberships/{id}/changes/preview", post(memberships::preview))
        .route("/v1/demo/me/memberships/{id}/changes", post(memberships::change))
        .route("/v1/demo/me/{*rest}", axum::routing::any(|| async { Error::not_found("page") }))
        .layer(Extension(shared))
}

/// What the page of the member starts with.
#[derive(Serialize)]
pub struct Visit {
    /// Good for this copy and as long as it is there. The page keeps it in memory only.
    access_token: String,
    club: ItsClub,
    /// A picture for each kind of class, by its name, and one of the club under an empty name.
    pictures: HashMap<String, String>,
}

#[derive(Serialize, FromRow)]
struct ItsClub {
    id: Uuid,
    name: String,
    time_zone: String,
    phone: Option<String>,
}

/// The one token of a copy. It says nothing about the cookie it is made from, which no page can read.
fn token(secret: &str) -> String {
    auth::hash(&format!("the member of a demo {secret}"))
}

pub async fn enter(app: &App, secret: &str) -> Result<Visit> {
    let id = scene::ready(app).await?;
    let club = sqlx::query_as(
        "SELECT c.id, c.name, c.time_zone, (SELECT r.phone FROM messages.club_rule r WHERE r.club_id = c.id) AS phone FROM people.person p JOIN platform.club c ON c.id = p.home_club_id WHERE p.id = $1",
    )
    .bind(id)
    .fetch_one(&app.pool)
    .await?;
    let pictures = PICTURES.iter().map(|(name, word)| ((*name).into(), format!("/v1/demo/pictures/{word}"))).collect();
    Ok(Visit { access_token: token(secret), club, pictures })
}

/// The member of this copy, when the request brings its token as well as its cookie.
pub async fn known(app: &App, secret: &str, headers: &HeaderMap) -> Result<Member> {
    let sent = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).ok_or_else(Error::signed_out)?;
    // Compared by their hashes, so how long it takes says nothing about the token.
    if auth::hash(sent) != auth::hash(&token(secret)) {
        return Err(Error::signed_out());
    }
    let (id, name) = scene::member(&mut *app.pool.acquire().await?).await?.ok_or_else(Error::signed_out)?;
    let scopes: Vec<String> = SCOPES.map(String::from).into();
    let site = Site {
        id: Uuid::nil(),
        name: "Harbor".into(),
        key: String::new(),
        origins: Vec::new(),
        redirects: Vec::new(),
        scopes: scopes.clone(),
        clubs: None,
        may_join: false,
    };
    Ok(Member { id, name, session: Uuid::nil(), scopes, site })
}

/// Photographs of rooms and of sport, and of no member.
const PICTURES: &[(&str, &str)] = &[
    ("", "hall"),
    ("Row 45", "rowers"),
    ("Ride 45", "bikes"),
    ("Strength Hour", "weights"),
    ("Boxing Basics", "gym"),
    ("Morning Flow", "studio"),
    ("Slow Yoga", "studio"),
    ("Mat Pilates", "studio"),
    ("Aqua Fit", "hall"),
    ("Masters Swim", "pool"),
    ("Learn to Swim", "water"),
];

/// The same for everybody, and nothing of a club.
pub async fn picture(Path(word): Path<String>) -> Result<Response> {
    let bytes = photos::named(&word).ok_or_else(|| Error::not_found("picture"))?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=86400")], bytes).into_response())
}

/// A page of a list, from the `limit` that was asked for.
fn size(limit: Option<i64>) -> usize {
    limit.unwrap_or(25).clamp(1, 100) as usize
}

/// So that one place answers with JSON that nothing on the way keeps.
fn unkept<T: Serialize>(what: T) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(what)).into_response()
}
