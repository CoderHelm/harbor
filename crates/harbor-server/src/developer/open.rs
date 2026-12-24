//! Whether members can sign in here at all. It is off until somebody switches it on, and until then the routes for
//! members answer like an address Harbor does not have.

use axum::Extension;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sqlx::PgPool;

use super::{door, parts};
use crate::app::App;
use crate::error::{Error, Result};

/// The routes a member, or an app on their behalf, comes to.
pub fn is_for_members(path: &str) -> bool {
    let under = |area: &str| path.strip_prefix(area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    under("/v1/me") || under("/v1/oauth") || path == door::ABOUT
}

pub async fn is_on(pool: &PgPool) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT open FROM members.setting").fetch_one(pool).await?)
}

/// Stands before everything else, so that nothing about another website, a token or a method tells that there is more.
pub async fn stand(State(app): State<App>, parts: Option<Extension<parts::Shared>>, request: Request, next: Next) -> Response {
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
