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

/// Tells the back office to leave out what a club's own site or app needs.
const NO_APPS: &str = "data-no-apps ";

pub async fn page(parts: Option<Extension<Shared>>, uri: Uri) -> Response {
    serve(&uri, if parts.is_some_and(|p| p.ready()) { "" } else { NO_APPS })
}

/// The same pages, told that they are the demo.
pub fn demo_page(uri: &Uri) -> Response {
    serve(uri, &format!("data-demo {NO_APPS}"))
}

/// The page of one team on a server with many, where no club's own site or app is let in.
pub(crate) fn team_page(uri: &Uri) -> Response {
    serve(uri, &format!("data-hosting=\"team\" {NO_APPS}"))
}

/// The same pages where no team answers, told what is at the address they were opened at.
pub(crate) fn marked_page(uri: &Uri, hosting: &'static str) -> Response {
    let mark = match hosting {
        "" => "",
        "front" => "data-hosting=\"front\" ",
        "closed" => "data-hosting=\"closed\" ",
        "updating" => "data-hosting=\"updating\" ",
        "making" => "data-hosting=\"making\" ",
        _ => "data-hosting=\"nothing\" ",
    };
    serve(uri, mark)
}

/// The page with what it has to know from the start. By its version it notices when the answers come from another release.
fn marked(html: &str, mark: &str, version: &str) -> String {
    let version: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || "._+-".contains(*c)).collect();
    html.replacen("<html ", &format!("<html data-version=\"{version}\" {mark}"), 1)
}

fn serve(uri: &Uri, mark: &str) -> Response {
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
            let html = marked(&String::from_utf8_lossy(&file.data), mark, &crate::version());
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response()
        }
        None => (StatusCode::NOT_FOUND, "The back office is not built into this program. Run: npm --prefix web run build").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::{NO_APPS, marked};

    #[test]
    fn a_page_knows_its_version() {
        assert_eq!(marked("<html lang=\"en\">", "data-demo ", "v1.2.3"), "<html data-version=\"v1.2.3\" data-demo lang=\"en\">");
        assert_eq!(marked("<html lang=\"en\">", "", "\"><i>v2"), "<html data-version=\"iv2\" lang=\"en\">");
    }

    #[test]
    fn a_page_is_told_what_to_leave_out() {
        assert_eq!(marked("<html lang=\"en\">", NO_APPS, "v1.2.3"), "<html data-version=\"v1.2.3\" data-no-apps lang=\"en\">");
    }
}
