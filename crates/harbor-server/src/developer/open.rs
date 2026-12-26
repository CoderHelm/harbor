//! What members and other websites come to. No server of Harbor answers there: each says that it has no such address.
//! Behind that, whether members can sign in is off until somebody switches it on, and until then their routes answer
//! like an address Harbor does not have.

use axum::Extension;
use axum::extract::{Request, State};
use axum::http::Uri;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sqlx::PgPool;
use utoipa::openapi::OpenApi;

use super::{door, parts};
use crate::app::App;
use crate::error::{Error, Result};

const CLOSED: &[&str] = &["/v1/me", "/v1/oauth", "/v1/public", "/v1/apps", "/v1/member-sign-in", "/elements", "/.well-known/oauth-authorization-server"];

fn is_under(path: &str, area: &str) -> bool {
    path.strip_prefix(area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn is_closed(path: &str) -> bool {
    CLOSED.iter().any(|area| is_under(path, area))
}

/// Stands before everything else, so that nothing about another website, a token or a method tells that there is more.
/// Such a request goes on to an address that nobody has, and gets the very answer that one gives.
pub async fn stand(mut request: Request, next: Next) -> Response {
    if is_closed(request.uri().path()) {
        *request.uri_mut() = Uri::from_static("/v1/nothing-here");
    }
    next.run(request).await
}

/// The description a server gives out names only what it answers.
pub fn shown(mut spec: OpenApi) -> OpenApi {
    spec.paths.paths.retain(|path, _| !is_closed(path));
    // Only what is closed has words of its own there.
    spec.tags = None;
    spec
}

/// The routes a member, or an app on their behalf, comes to.
pub fn is_for_members(path: &str) -> bool {
    ["/v1/me", "/v1/oauth", door::ABOUT].iter().any(|area| is_under(path, area))
}

pub async fn is_on(pool: &PgPool) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT open FROM members.setting").fetch_one(pool).await?)
}

/// Lets nobody to the routes of members before somebody has switched them on.
pub async fn once_switched_on(State(app): State<App>, parts: Option<Extension<parts::Shared>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !is_for_members(path) {
        return next.run(request).await;
    }
    match is_on(&app.pool).await {
        Ok(true) => next.run(request).await,
        Ok(false) if path.starts_with("/v1/") => Error::not_found("page").into_response(),
        Ok(false) => crate::web::page(parts, request.uri().clone()).await,
        Err(e) => e.into_response(),
    }
}
