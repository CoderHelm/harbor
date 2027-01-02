//! What members and other websites come to. No server of Harbor answers there: each says that it has no such address.

use std::collections::BTreeSet;

use axum::extract::Request;
use axum::http::Uri;
use axum::middleware::Next;
use axum::response::Response;
use serde_json::Value;
use utoipa::openapi::OpenApi;

use crate::app::App;

const CLOSED: &[&str] =
    &["/v1/me", "/v1/oauth", "/v1/public", "/v1/apps", "/v1/member-sign-in", "/v1/email-changes", "/elements", "/.well-known/oauth-authorization-server"];

/// What staff set up for members. It is told, shown and answered only where members can come in.
const WITH_MEMBERS: &[&str] = &["/v1/space-bookings", "/v1/spaces/{id}/online"];

pub fn is_closed(path: &str) -> bool {
    CLOSED.iter().any(|area| path.strip_prefix(area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

/// Whether the pages of members can be opened here: on the day their routes are, and until then in a copy of the demo only.
/// Staff are shown what changes those pages only where this is so.
pub fn to_members(app: &App) -> bool {
    app.place.is_some() || !is_closed("/v1/me")
}

/// Stands before everything else, so that nothing about another website, a token or a method tells that there is more.
/// Such a request goes on to an address that nobody has, and gets the very answer that one gives.
pub async fn stand(mut request: Request, next: Next) -> Response {
    if is_closed(request.uri().path()) {
        *request.uri_mut() = Uri::from_static("/v1/nothing-here");
    }
    next.run(request).await
}

/// The description a server gives out names only what it answers: no heading, no way to sign in and no kind of record that
/// only the closed routes have.
pub fn shown(mut spec: OpenApi) -> serde_json::Result<OpenApi> {
    let early = is_closed("/v1/me");
    spec.paths.paths.retain(|path, _| !is_closed(path) && !(early && WITH_MEMBERS.iter().any(|area| path.starts_with(area))));
    // Only what is closed has words of its own there.
    spec.tags = None;
    let Some(all) = spec.components.as_mut() else { return Ok(spec) };
    let (routes, schemas) = (serde_json::to_value(&spec.paths)?, serde_json::to_value(&all.schemas)?);
    let (mut used, mut look) = (BTreeSet::new(), vec![&routes]);
    let mut ways = BTreeSet::new();
    while let Some(value) = look.pop() {
        match value {
            Value::Object(fields) => {
                look.extend(fields.values());
                if let Some(name) = fields.get("$ref").and_then(Value::as_str).and_then(|r| r.strip_prefix("#/components/schemas/"))
                    && used.insert(name.to_string())
                {
                    look.extend(schemas.get(name));
                }
                for way in fields.get("security").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
                    ways.extend(way.keys().cloned());
                }
            }
            Value::Array(values) => look.extend(values),
            _ => {}
        }
    }
    all.schemas.retain(|name, _| used.contains(name));
    all.security_schemes.retain(|name, _| ways.contains(name));
    Ok(spec)
}
