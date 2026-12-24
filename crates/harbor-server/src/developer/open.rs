//! What members and other websites come to. No server of Harbor answers there: each says that it has no such address.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use utoipa::openapi::OpenApi;

use crate::error::Error;

const CLOSED: &[&str] = &["/v1/me", "/v1/oauth", "/v1/public", "/v1/apps", "/elements", "/.well-known/oauth-authorization-server"];

pub fn is_closed(path: &str) -> bool {
    CLOSED.iter().any(|area| path.strip_prefix(area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

/// Stands before everything else, so that nothing about another website, a token or a method tells that there is more.
pub async fn stand(request: Request, next: Next) -> Response {
    if is_closed(request.uri().path()) { Error::not_found("page").into_response() } else { next.run(request).await }
}

/// The description a server gives out names only what it answers.
pub fn shown(mut spec: OpenApi) -> OpenApi {
    spec.paths.paths.retain(|path, _| !is_closed(path));
    // Only what is closed has words of its own there.
    spec.tags = None;
    spec
}
