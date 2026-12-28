//! The sign-in pages, written out whole on the server. They need no script.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use super::apps::SCOPES;
use super::oauth::{NewForm, Shown};

pub fn safe(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

pub async fn file(Path(name): Path<String>) -> Response {
    let (kind, bytes): (&str, &'static [u8]) = match name.as_str() {
        "page.css" => ("text/css; charset=utf-8", include_bytes!("page.css")),
        "inter-cyrillic-ext.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-cyrillic-ext.woff2")),
        "inter-cyrillic.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-cyrillic.woff2")),
        "inter-greek-ext.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-greek-ext.woff2")),
        "inter-greek.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-greek.woff2")),
        "inter-latin-ext.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-latin-ext.woff2")),
        "inter-latin.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-latin.woff2")),
        "inter-vietnamese.woff2" => ("font/woff2", include_bytes!("../../../../web/src/fonts/inter-vietnamese.woff2")),
        _ => return crate::error::Error::not_found("file").into_response(),
    };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "public, max-age=3600")], bytes).into_response()
}

/// `back` is where a form may end up, which a browser checks along the way.
fn write(status: u16, title: &str, body: &str, back: Option<&str>) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{0}</title><meta name=\"robots\" content=\"noindex\"><link rel=\"stylesheet\" href=\"/v1/pages/page.css\"></head>\
         <body class=\"sign\"><main>{body}</main></body></html>",
        safe(title)
    );
    let back = back.and_then(|b| url::Url::parse(b).ok()).map(|u| if u.has_host() { u.origin().ascii_serialization() } else { format!("{}:", u.scheme()) });
    let policy = format!(
        "default-src 'none'; style-src 'self'; font-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self' {}",
        back.unwrap_or_default()
    );
    let mut response = (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
    if let Ok(policy) = HeaderValue::from_str(policy.trim()) {
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    response
}

pub fn sorry(status: u16, title: &str, why: &str) -> Response {
    write(status, title, &format!("<h1>{}</h1><p class=\"lead\">{}</p>", safe(title), safe(why)), None)
}

fn problem(why: Option<&str>) -> String {
    why.map(|w| format!("<p class=\"problem\" role=\"alert\" id=\"problem\">{}</p>", safe(w))).unwrap_or_default()
}

fn marks(why: Option<&str>) -> &'static str {
    if why.is_some() { " aria-invalid=\"true\" aria-describedby=\"problem\"" } else { "" }
}

fn hidden(id: Uuid) -> String {
    format!("<input type=\"hidden\" name=\"attempt\" value=\"{id}\">")
}

fn cancel(s: &Shown<'_>) -> String {
    let to = url::Url::parse(s.redirect).ok().filter(|u| u.has_host()).map(|u| u.origin().ascii_serialization());
    to.map(|to| format!("<p class=\"after\"><a href=\"{}\">Back to {}</a></p>", safe(&to), safe(&s.site.name))).unwrap_or_default()
}

pub fn email(s: &Shown<'_>, why: Option<&str>, typed: &str) -> Response {
    let sees = SCOPES.iter().filter(|k| s.scopes.iter().any(|x| x == k.0)).map(|k| format!("<li>{}</li>", k.1)).collect::<String>();
    let sees = if sees.is_empty() { String::new() } else { format!("<h2>{} will be able to see</h2><ul>{sees}</ul>", safe(&s.site.name)) };
    let body = format!(
        "<h1>Sign in</h1><p class=\"lead\">to {}</p><form method=\"post\" action=\"/v1/oauth/email\">{}<label for=\"email\">Email</label>\
         <input id=\"email\" name=\"email\" type=\"email\" autocomplete=\"email\" required autofocus value=\"{}\"{}>{}<button>Send me a code</button></form>{sees}{}",
        safe(&s.site.name),
        hidden(s.id),
        safe(typed),
        marks(why),
        problem(why),
        cancel(s)
    );
    write(200, "Sign in", &body, Some(s.redirect))
}

pub fn code(s: &Shown<'_>, email: &str, why: Option<&str>) -> Response {
    let body = format!(
        "<h1>Check your email</h1><p class=\"lead\">If {email} can sign in, a code is on its way. It works for 10 minutes.</p>\
         <form method=\"post\" action=\"/v1/oauth/code\">{hidden}<label for=\"code\">Code</label>\
         <input id=\"code\" name=\"code\" class=\"code\" inputmode=\"numeric\" autocomplete=\"one-time-code\" maxlength=\"9\" required autofocus{marks}>{problem}<button>Sign in</button></form>\
         <form method=\"post\" action=\"/v1/oauth/email\" class=\"after\">{hidden}<input type=\"hidden\" name=\"email\" value=\"{email}\"><button class=\"link\">Send another code</button></form>{cancel}",
        email = safe(email),
        hidden = hidden(s.id),
        marks = marks(why),
        problem = problem(why),
        cancel = cancel(s),
    );
    write(200, "Check your email", &body, Some(s.redirect))
}

pub fn choose(s: &Shown<'_>, people: &[(Uuid, String)]) -> Response {
    let rows =
        people.iter().map(|(id, name)| format!("<li><button name=\"person\" value=\"{id}\" class=\"row\">{}</button></li>", safe(name))).collect::<String>();
    let body = format!(
        "<h1>Who is signing in?</h1><p class=\"lead\">More than one member has this email.</p><form method=\"post\" action=\"/v1/oauth/person\">{}<ul class=\"rows\">{rows}</ul></form>{}",
        hidden(s.id),
        cancel(s)
    );
    write(200, "Who is signing in?", &body, Some(s.redirect))
}

pub fn newcomer(s: &Shown<'_>, why: Option<&str>, form: &NewForm) -> Response {
    let body = format!(
        "<h1>Your details</h1><p class=\"lead\">You are new here, so we need your name and birth date.</p><form method=\"post\" action=\"/v1/oauth/person\">{}\
         <label for=\"first\">First name</label><input id=\"first\" name=\"first_name\" autocomplete=\"given-name\" required autofocus maxlength=\"200\" value=\"{}\">\
         <label for=\"last\">Last name</label><input id=\"last\" name=\"last_name\" autocomplete=\"family-name\" required maxlength=\"200\" value=\"{}\">\
         <label for=\"born\">Birth date</label><input id=\"born\" name=\"birth_date\" type=\"date\" autocomplete=\"bday\" required value=\"{}\">{}<button>Continue</button></form>{}",
        hidden(s.id),
        safe(&form.first_name),
        safe(&form.last_name),
        safe(&form.birth_date),
        problem(why),
        cancel(s)
    );
    write(200, "Your details", &body, Some(s.redirect))
}
