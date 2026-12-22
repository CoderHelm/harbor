//! The back office, built into the program.

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Built;

pub async fn page(uri: Uri) -> Response {
    serve(&uri, false)
}

/// The same pages, told that they are the demo.
pub fn demo_page(uri: &Uri) -> Response {
    serve(uri, true)
}

fn serve(uri: &Uri, demo: bool) -> Response {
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
            let mut html = String::from_utf8_lossy(&file.data).into_owned();
            if demo {
                html = html.replacen("<html ", "<html data-demo ", 1);
            }
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response()
        }
        None => (StatusCode::NOT_FOUND, "The back office is not built into this program. Run: npm --prefix web run build").into_response(),
    }
}
