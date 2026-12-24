//! The back office, built into the program.

use axum::Extension;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

use crate::developer::parts::Shared;
use crate::side::Side;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Built;

/// Tells the back office to leave out what a club's own site or app needs.
const NO_APPS: &str = "data-no-apps ";

/// The pages for members are built apart, so that nobody of them loads the back office.
const FOR_MEMBERS: &str = "for-members/";

pub fn page(parts: Option<Extension<Shared>>, side: Side, uri: &Uri) -> Response {
    match side {
        Side::Staff => serve(uri, if parts.is_some_and(|p| p.ready()) { "" } else { NO_APPS }),
        Side::Members => from(FOR_MEMBERS, uri, ""),
    }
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

fn serve(uri: &Uri, mark: &str) -> Response {
    from("", uri, mark)
}

fn from(folder: &str, uri: &Uri, mark: &str) -> Response {
    let path = uri.path().trim_start_matches('/');
    if let Some(file) = Built::get(&format!("{folder}{path}")).filter(|_| !path.is_empty() && !path.starts_with(FOR_MEMBERS)) {
        // Files under assets carry a fingerprint in their name, so they never change.
        let keep = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        let kind = mime_guess::from_path(path).first_or_octet_stream();
        return ([(header::CONTENT_TYPE, kind.as_ref()), (header::CACHE_CONTROL, keep)], file.data).into_response();
    }
    if path.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Built::get(&format!("{folder}index.html")) {
        Some(file) => {
            let html = told(&String::from_utf8_lossy(&file.data), mark);
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response()
        }
        None => (StatusCode::NOT_FOUND, "The pages are not built into this program. Run: npm --prefix web run build").into_response(),
    }
}

fn told(html: &str, mark: &str) -> String {
    html.replacen("<html ", &format!("<html {mark}"), 1)
}

#[cfg(test)]
mod tests {
    use super::{NO_APPS, told};

    #[test]
    fn a_page_is_told_what_to_leave_out() {
        let page = "<!doctype html><html lang=\"en\">";
        assert_eq!(told(page, ""), page);
        assert_eq!(told(page, NO_APPS), "<!doctype html><html data-no-apps lang=\"en\">");
    }
}
