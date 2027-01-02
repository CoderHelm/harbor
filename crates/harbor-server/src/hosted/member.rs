//! The demo as a member of the club sees it: one invented member in each visitor's copy, and what they do by themselves.
//!
//! Only `hosted::front` reaches this, so it exists where the server runs as the demo and nowhere else. It signs nobody in:
//! no session is kept, and no route for staff takes what a visitor gets here.

mod bills;
mod scene;

use std::sync::Arc;

use axum::http::{HeaderMap, header};
use axum::routing::{delete, get, post};
use axum::{Extension, Router};
use chrono::Utc;
use serde::Serialize;
use sqlx::FromRow;
use uuid::Uuid;

use crate::app::App;
use crate::auth;
use crate::connected::mine as requests;
use crate::developer::door::{Member, Site};
use crate::developer::{bills as receipts, classes, me, memberships, mine, papers, parts, spaces};
use crate::error::{Error, Result};
use crate::members_look::{self, MyLook};
use crate::schedule::coach_card;

/// What a member may do here. Joining a plan is not among it.
const SCOPES: [&str; 6] = ["profile", "bookings", "documents", "billing", "membership", "entry"];

pub fn routes() -> Router<App> {
    let shared: parts::Shared = Arc::new(mine::Mine);
    Router::new()
        .route("/v1/demo/me", get(me::read).patch(me::update))
        .route("/v1/demo/me/household", get(me::household))
        .route("/v1/demo/me/clubs", get(classes::clubs))
        .route("/v1/demo/me/clubs/{id}/today", get(classes::club_day))
        .route("/v1/demo/me/look", get(members_look::mine))
        .route("/v1/demo/me/images/{id}/{width}", get(members_look::picture))
        .route("/v1/demo/me/coach-photos/{id}", get(coach_card::photo))
        .route("/v1/demo/me/classes", get(classes::list))
        .route("/v1/demo/me/classes/{id}/cover", get(classes::cover))
        .route("/v1/demo/me/classes/fits", get(classes::fits))
        .route("/v1/demo/me/usual-classes", get(classes::usual))
        .route("/v1/demo/me/bookings", get(me::bookings).post(me::book))
        .route("/v1/demo/me/bookings/{id}", delete(me::cancel_booking))
        .route("/v1/demo/me/requests", get(requests::all))
        .route("/v1/demo/me/requests/{id}", get(requests::one))
        .route("/v1/demo/me/spaces", get(spaces::free))
        .route("/v1/demo/me/space-bookings", get(spaces::list).post(spaces::book))
        .route("/v1/demo/me/space-bookings/{id}", delete(spaces::cancel))
        .route("/v1/demo/me/entry-code", get(mine::entry_code))
        .route("/v1/demo/me/messages", get(mine::messages))
        .route("/v1/demo/me/documents", get(me::documents))
        .route("/v1/demo/me/documents/signed", get(papers::signed))
        .route("/v1/demo/me/documents/{id}/file", get(papers::file))
        .route("/v1/demo/me/sign-links", post(me::sign_link))
        .route("/v1/demo/me/balance", get(me::balance))
        .route("/v1/demo/me/receipts", get(me::receipts))
        .route("/v1/demo/me/receipts/{id}", get(receipts::bill))
        .route("/v1/demo/me/receipts/{id}/file", get(receipts::file))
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
    /// So that the first page is never in another color than the one the club chose.
    look: MyLook,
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
    let mut db = app.pool.acquire().await?;
    let club: ItsClub = sqlx::query_as(
        "SELECT c.id, c.name, c.time_zone, (SELECT r.phone FROM messages.club_rule r WHERE r.club_id = c.id) AS phone FROM people.person p JOIN platform.club c ON c.id = p.home_club_id WHERE p.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let look = members_look::of(&mut db, club.id).await?.into();
    Ok(Visit { access_token: token(secret), club, look })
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
        run_by: None,
        needs_key: false,
        has_secret: false,
    };
    Ok(Member { id, name, session: Uuid::nil(), scopes, site, proved_at: Utc::now(), handed_over: false })
}
