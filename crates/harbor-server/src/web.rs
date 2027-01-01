//! The back office, built into the program.

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Built;

const DEMO: &str = "data-demo ";

pub async fn page(uri: Uri) -> Response {
    serve(&uri, "")
}

/// The same pages, told that they are the demo.
pub fn demo_page(uri: &Uri) -> Response {
    serve(uri, DEMO)
}

/// The same pages on a server with many teams, told what is at the address they were opened at.
pub(crate) fn marked_page(uri: &Uri, hosting: &'static str) -> Response {
    let mark = match hosting {
        "" => "",
        "team" => "data-hosting=\"team\" ",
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

/// The pages of a member are only in the demo. Anywhere else the same page says that there is nothing here.
fn status_of(path: &str, mark: &str) -> StatusCode {
    if (path == "my" || path.starts_with("my/")) && mark != DEMO { StatusCode::NOT_FOUND } else { StatusCode::OK }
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
    let status = status_of(path, mark);
    match Built::get("index.html") {
        Some(file) => {
            let html = marked(&String::from_utf8_lossy(&file.data), mark, &crate::version());
            (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response()
        }
        None => (StatusCode::NOT_FOUND, "The back office is not built into this program. Run: npm --prefix web run build").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::{DEMO, status_of};

    #[test]
    fn the_pages_of_a_member_are_only_in_the_demo() {
        for path in ["my", "my/", "my/classes", "my/sign"] {
            assert_eq!(status_of(path, DEMO), StatusCode::OK, "{path}");
            for mark in ["", "data-hosting=\"team\" ", "data-hosting=\"front\" "] {
                assert_eq!(status_of(path, mark), StatusCode::NOT_FOUND, "{path} with {mark}");
            }
        }
        // The page of a coach is another one, and so is every other page.
        for path in ["my-day", "", "members", "sign-in"] {
            assert_eq!(status_of(path, ""), StatusCode::OK, "{path}");
        }
    }

    #[test]
    fn a_page_knows_its_version() {
        assert_eq!(super::marked("<html lang=\"en\">", "data-demo ", "v1.2.3"), "<html data-version=\"v1.2.3\" data-demo lang=\"en\">");
        assert_eq!(super::marked("<html lang=\"en\">", "", "\"><i>v2"), "<html data-version=\"iv2\" lang=\"en\">");
    }
}
