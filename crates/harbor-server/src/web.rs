//! The back office, built into the program.

use axum::Extension;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

use crate::developer::parts::Shared;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Built;

pub async fn page(parts: Option<Extension<Shared>>, uri: Uri) -> Response {
    serve(&uri, false, parts.is_some_and(|p| p.ready()))
}

/// The same pages, told that they are the demo.
pub fn demo_page(uri: &Uri) -> Response {
    serve(uri, true, false)
}

/// The first page, told what the back office has to leave out.
fn told(html: &str, demo: bool, apps: bool) -> String {
    let demo = if demo { " data-demo" } else { "" };
    let apps = if apps { "" } else { " data-no-apps" };
    html.replacen("<html", &format!("<html{demo}{apps}"), 1)
}

fn serve(uri: &Uri, demo: bool, apps: bool) -> Response {
    let path = uri.path().trim_start_matches('/');
    if let Some(file) = Built::get(path).filter(|_| !path.is_empty()) {
        // Files under assets carry a fingerprint in their name, so they never change.
        let keep = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        let kind = mime_guess::from_path(path).first_or_octet_stream();
        return ([(header::CONTENT_TYPE, kind.as_ref()), (header::CACHE_CONTROL, keep)], file.data).into_response();
    }
    if path.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Built::get("index.html") {
        Some(file) => {
            let html = told(&String::from_utf8_lossy(&file.data), demo, apps);
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response()
        }
        None => (StatusCode::NOT_FOUND, "The back office is not built into this program. Run: npm --prefix web run build").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::told;

    #[test]
    fn a_page_is_told_what_to_leave_out() {
        let page = "<!doctype html><html lang=\"en\">";
        assert_eq!(told(page, false, true), page);
        assert_eq!(told(page, false, false), "<!doctype html><html data-no-apps lang=\"en\">");
        assert_eq!(told(page, true, false), "<!doctype html><html data-demo data-no-apps lang=\"en\">");
    }
}
