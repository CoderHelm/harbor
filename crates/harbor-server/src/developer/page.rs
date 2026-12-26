//! The sign-in pages, written out whole on the server. Only passkeys need a script.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use super::apps::SCOPES;
use super::my_sign_in::Mine;
use super::oauth::{NewForm, Shown, Ways};
use super::passwords::Mode;

pub fn safe(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

pub async fn file(Path(name): Path<String>) -> Response {
    let (kind, bytes): (&str, &'static [u8]) = match name.as_str() {
        "page.css" => ("text/css; charset=utf-8", include_bytes!("page.css")),
        "passkey.js" => ("text/javascript; charset=utf-8", include_bytes!("passkey.js")),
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
    // A page without a passkey on it may run no script at all.
    let passkey = body.contains("data-passkey");
    let script = if passkey { "<script type=\"module\" src=\"/v1/pages/passkey.js\"></script>" } else { "" };
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{0}</title><meta name=\"robots\" content=\"noindex\"><link rel=\"stylesheet\" href=\"/v1/pages/page.css\">{script}</head>\
         <body class=\"sign\"><main>{body}</main></body></html>",
        safe(title)
    );
    let back = back.and_then(|b| url::Url::parse(b).ok()).map(|u| if u.has_host() { u.origin().ascii_serialization() } else { format!("{}:", u.scheme()) });
    let policy = format!(
        "default-src 'none'; {}style-src 'self'; font-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self' {}",
        if passkey { "script-src 'self'; connect-src 'self'; " } else { "" },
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
    let to = to.zip(s.site);
    to.map(|(to, site)| format!("<p class=\"after\"><a href=\"{}\">Back to {}</a></p>", safe(&to), safe(&site.name))).unwrap_or_default()
}

/// A form that a passkey fills in. It is hidden until the script knows that the browser can do it.
fn passkey(new: bool, action: &str, ask: &str, fields: &str, button: &str) -> String {
    format!(
        "<form method=\"post\" action=\"{action}\" data-passkey=\"{}\" data-ask=\"{ask}\" hidden>{fields}<input type=\"hidden\" name=\"credential\">\
         <button>{button}</button><p class=\"problem\" role=\"alert\" data-trouble hidden>That did not work. Try again.</p></form>",
        if new { "new" } else { "one" }
    )
}

fn sees(s: &Shown<'_>) -> String {
    SCOPES.iter().filter(|k| s.scopes.iter().any(|x| x == k.0)).map(|k| format!("<li>{}</li>", k.1)).collect()
}

pub fn email(s: &Shown<'_>, ways: &Ways, why: Option<&str>, typed: &str) -> Response {
    let list = sees(s);
    let (to, sees) = match s.site {
        Some(site) if !list.is_empty() => (format!("to {}", safe(&site.name)), format!("<h2>{} will be able to see</h2><ul>{list}</ul>", safe(&site.name))),
        Some(site) => (format!("to {}", safe(&site.name)), String::new()),
        None => ("to see and change how you sign in".into(), String::new()),
    };
    let providers = ways
        .providers
        .iter()
        .map(|(id, name)| format!("<a class=\"other\" href=\"/v1/oauth/provider?attempt={}&amp;provider={id}\">Continue with {}</a>", s.id, safe(name)));
    let mut others = providers.collect::<String>();
    if ways.passkeys {
        others.insert_str(
            0,
            &passkey(false, "/v1/oauth/passkey", "/v1/oauth/passkey/ask", &hidden(s.id), "Use a passkey").replace("<button>", "<button class=\"other\">"),
        );
    }
    let others = if others.is_empty() { others } else { format!("<div class=\"others\">{others}</div>") };
    if !ways.code && !ways.takes_passwords() {
        // There is no use for an email.
        let none = if others.is_empty() { "<p>You cannot sign in here right now. Ask the club.</p>" } else { "" };
        let body = format!("<h1>Sign in</h1><p class=\"lead\">{to}</p>{}{none}{others}{sees}{}", problem(why), cancel(s));
        return write(200, "Sign in", &body, Some(s.redirect));
    }
    let body = format!(
        "<h1>Sign in</h1><p class=\"lead\">{to}</p><form method=\"post\" action=\"/v1/oauth/email\">{}<label for=\"email\">Email</label>\
         <input id=\"email\" name=\"email\" type=\"email\" autocomplete=\"{}\" required autofocus value=\"{}\"{}>{}<button>{}</button></form>{others}{sees}{}",
        hidden(s.id),
        if ways.passkeys { "username webauthn" } else { "email" },
        safe(typed),
        marks(why),
        problem(why),
        if ways.takes_passwords() { "Continue" } else { "Send me a code" },
        cancel(s)
    );
    write(200, "Sign in", &body, Some(s.redirect))
}

pub fn password(s: &Shown<'_>, email: &str, code: bool, why: Option<&str>) -> Response {
    let instead = if code {
        format!(
            "<form method=\"post\" action=\"/v1/oauth/email\" class=\"after\">{}<input type=\"hidden\" name=\"by\" value=\"code\"><input type=\"hidden\" name=\"email\" value=\"{}\">\
             <button class=\"link\">Send me a code instead</button></form>",
            hidden(s.id),
            safe(email)
        )
    } else {
        String::new()
    };
    let body = format!(
        "<h1>Your password</h1><p class=\"lead\">{email}</p><form method=\"post\" action=\"/v1/oauth/password\">{hidden}\
         <input type=\"text\" name=\"username\" value=\"{email}\" autocomplete=\"username\" hidden><label for=\"password\">Password</label>\
         <input id=\"password\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required autofocus{marks}>{problem}<button>Sign in</button></form>{instead}{cancel}",
        email = safe(email),
        hidden = hidden(s.id),
        marks = marks(why),
        problem = problem(why),
        cancel = cancel(s),
    );
    write(200, "Your password", &body, Some(s.redirect))
}

/// Somebody came from a provider that nobody here is linked to yet.
pub fn link(s: &Shown<'_>, provider: &str) -> Response {
    let body = format!(
        "<h1>One more step</h1><p class=\"lead\">This is the first time you use {} here. Write the email the club has for you, and we send a code to it. After that you do not need one.</p>\
         <form method=\"post\" action=\"/v1/oauth/email\">{}<label for=\"email\">Email</label>\
         <input id=\"email\" name=\"email\" type=\"email\" autocomplete=\"email\" required autofocus><button>Send me a code</button></form>{}",
        safe(provider),
        hidden(s.id),
        cancel(s)
    );
    write(200, "One more step", &body, Some(s.redirect))
}

/// Shown while a provider has not answered. The page asks again by itself.
pub fn wait() -> Response {
    let mut response = write(200, "One moment", "<h1>One moment</h1><p class=\"lead\">We are checking your sign-in.</p>", None);
    response.headers_mut().insert(header::REFRESH, HeaderValue::from_static("2"));
    response
}

pub fn offer(s: &Shown<'_>, why: Option<&str>) -> Response {
    let body = format!(
        "<h1>Sign in faster next time?</h1><p class=\"lead\">With a passkey you use your face, your finger or the code of this device. There is no code to wait for, and a false website cannot use it.</p>{}{}\
         <form method=\"post\" action=\"/v1/oauth/go-on\" class=\"after\" data-without-passkey>{}<button class=\"link\">Not now</button></form>",
        passkey(true, "/v1/oauth/passkey", "/v1/oauth/passkey/ask", &hidden(s.id), "Add a passkey"),
        problem(why),
        hidden(s.id)
    );
    write(200, "Sign in faster next time?", &body, Some(s.redirect))
}

pub fn agree(s: &Shown<'_>, company: &str) -> Response {
    let (name, list) = (safe(s.site.map_or("", |s| &s.name)), sees(s));
    let body = format!(
        "<h1>Let {name} in?</h1><p class=\"lead\">{name} is run by {}, and not by the club. It asks for this:</p><ul class=\"asks\">{list}</ul>\
         <form method=\"post\" action=\"/v1/oauth/go-on\">{}<button name=\"agree\" value=\"yes\">Allow</button><button name=\"agree\" value=\"no\" class=\"other\">Do not allow</button></form>\
         <p class=\"after quiet\">You can take this back at any time on the page about how you sign in.</p>",
        safe(company),
        hidden(s.id)
    );
    write(200, "Let an app in?", &body, Some(s.redirect))
}

/// Harbor's own page about how a member signs in.
pub fn mine(m: &Mine, said: Option<&str>, why: Option<&str>) -> Response {
    let row = |what: &str, more: &str, act: &str, id: &str, button: &str| {
        let form = format!(
            "<form method=\"post\" action=\"/v1/oauth/my-sign-in\"><input type=\"hidden\" name=\"id\" value=\"{id}\"><button class=\"link\" name=\"act\" value=\"{act}\" aria-label=\"{button}: {}\">{button}</button></form>",
            safe(what)
        );
        format!("<li><span>{}<small>{}</small></span>{}</li>", safe(what), safe(more), if act.is_empty() { String::new() } else { form })
    };
    let day = |at: chrono::DateTime<chrono::Utc>| at.format("%-d %B %Y").to_string();
    let list = |title: &str, rows: String, none: &str| {
        format!("<h2>{title}</h2>{}", if rows.is_empty() { format!("<p class=\"none\">{none}</p>") } else { format!("<ul class=\"mine\">{rows}</ul>") })
    };
    // Somebody who proved less than others here ask for may look, and end sign-ins.
    let act = |name: &'static str| if m.strong { name } else { "" };
    let mut body = format!("<h1>How you sign in</h1><p class=\"lead\">{}, {}</p>", safe(&m.name), safe(&m.email));
    body += &said.map(|s| format!("<p class=\"said\" role=\"status\">{}</p>", safe(s))).unwrap_or_default();
    body += &problem(why);
    if !m.strong {
        body += "<p class=\"said\">Other members have the same email. To change anything about how you sign in, come in with your passkey or password. If you lost it, go to the club.</p>";
    }
    if m.can_passkey {
        let rows = m.passkeys.iter().map(|p| {
            let name = if p.device.is_empty() { "Passkey" } else { &p.device };
            row(name, &format!("Added {}", day(p.at)), act("passkey_remove"), &p.id.to_string(), "Remove")
        });
        body += &list("Passkeys", rows.collect(), "None yet. A passkey uses your face, your finger or the code of your device.");
        if m.strong {
            body += &passkey(
                true,
                "/v1/oauth/my-sign-in",
                "/v1/oauth/my-sign-in/ask",
                "<input type=\"hidden\" name=\"act\" value=\"passkey_add\">",
                "Add a passkey",
            );
        }
    }
    if m.password_mode != Mode::Off {
        let rows = m.password.map(|at| row("Password", &format!("Changed {}", day(at)), act("password_remove"), "", "Remove")).unwrap_or_default();
        body += &list("Password", rows, "None. You do not need one.");
        if m.strong {
            body += &format!(
                "<form method=\"post\" action=\"/v1/oauth/my-sign-in\"><input type=\"text\" name=\"username\" value=\"{}\" autocomplete=\"username\" hidden>\
                 <label for=\"password\">New password</label><input id=\"password\" name=\"password\" type=\"password\" autocomplete=\"new-password\" required>\
                 <button class=\"other\" name=\"act\" value=\"password_set\">Save password</button></form>",
                safe(&m.email)
            );
        }
    }
    if !m.accounts.is_empty() {
        let rows = m.accounts.iter().map(|a| row(&a.name, &format!("Linked {}", day(a.at)), act("account_remove"), &a.id.to_string(), "Remove"));
        body += &list("Other accounts", rows.collect(), "");
    }
    if !m.apps.is_empty() {
        let rows = m.apps.iter().map(|a| row(&a.name, &format!("Run by {}. Allowed {}", a.run_by, day(a.at)), "app_end", &a.id.to_string(), "Take back"));
        body += &list("Apps of other companies", rows.collect(), "");
    }
    let rows = m.places.iter().map(|p| {
        let more = if p.device.is_empty() { day(p.at) } else { format!("{}, since {}", p.device, day(p.at)) };
        row(&p.app, &more, "place_end", &p.id.to_string(), "Sign out")
    });
    body += &list("Where you are signed in", rows.collect(), "Nowhere.");
    body += "<form method=\"post\" action=\"/v1/oauth/my-sign-in\"><button name=\"act\" value=\"everywhere\" class=\"other\">Sign out everywhere</button><button name=\"act\" value=\"done\">Done</button></form>";
    write(200, "How you sign in", &body, None)
}

pub fn code(s: &Shown<'_>, email: &str, why: Option<&str>) -> Response {
    let body = format!(
        "<h1>Check your email</h1><p class=\"lead\">If {email} can sign in, a code is on its way. It works for 10 minutes.</p>\
         <form method=\"post\" action=\"/v1/oauth/code\">{hidden}<label for=\"code\">Code</label>\
         <input id=\"code\" name=\"code\" class=\"code\" inputmode=\"numeric\" autocomplete=\"one-time-code\" maxlength=\"9\" required autofocus{marks}>{problem}<button>Sign in</button></form>\
         <form method=\"post\" action=\"/v1/oauth/email\" class=\"after\">{hidden}<input type=\"hidden\" name=\"by\" value=\"code\"><input type=\"hidden\" name=\"email\" value=\"{email}\"><button class=\"link\">Send another code</button></form>{cancel}",
        email = safe(email),
        hidden = hidden(s.id),
        marks = marks(why),
        problem = problem(why),
        cancel = cancel(s),
    );
    write(200, "Check your email", &body, Some(s.redirect))
}

pub fn not_me(token: &str) -> Response {
    let body = format!(
        "<h1>You did not change your email?</h1><p class=\"lead\">We will sign everybody out and let nobody in until the club has spoken to you.</p>\
         <form method=\"post\" action=\"/v1/oauth/not-me\"><input type=\"hidden\" name=\"token\" value=\"{}\"><button>It was not me</button></form>",
        safe(token)
    );
    write(200, "You did not change your email?", &body, None)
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
