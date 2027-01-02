//! What the description of the API says beyond each route: who may call what, the answers every
//! route can give, and the reference page made from it.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Query;
use axum::http::header;
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::OnceCell;
use utoipa::openapi::path::{Operation, PathItem};
use utoipa::openapi::security::{ApiKey, ApiKeyValue, AuthorizationCode, Flow, OAuth2, Scopes, SecurityRequirement, SecurityScheme};
use utoipa::openapi::{Content, OpenApi, Ref, RefOr, Response, tag::Tag};

use super::apps::SCOPES;
use super::page::safe;
use crate::error::{Error, Result};

const ABOUT: &str = "The API of one Harbor install. Every install is its own: send requests to your club's Harbor address.\n\n\
A program sends a secret key in `X-Api-Key`, which opens what its permissions name. Keep it on a server and never in a page or an app.\n\n\
Every change takes an `Idempotency-Key` header, so a repeat never does it twice. What moves money or changes what is owed is refused without one. A problem is always `application/problem+json` with a `type` to branch on and a `detail` to show. \
Within `/v1` fields and routes are added, never taken away or given another meaning.";

const TAGS: &[(&str, &str)] = &[
    ("Public", "What a club shows everybody. Send the publishable key in `X-Harbor-Key`."),
    ("Member sign-in", "OAuth 2.1 with PKCE. `client_id` is the publishable key."),
    ("Me", "A signed in member and the children they are responsible for. Send `Authorization: Bearer`."),
    ("Developers", "The websites and apps that may use the two above. For staff who may change settings."),
];

/// What opens a few routes and nothing else: the name, its header, and where one gets it.
const OWN_WAYS: &[(&str, &str, &str)] = &[
    ("pairing_code", "X-Harbor-Pair", "The code that staff read out for a machine. It works once."),
    ("machine", "X-Harbor-Machine", "The key a machine got when it was paired."),
    ("signing_link", "X-Harbor-Link", "The code from a link to sign."),
    ("sender_signature", "Harbor-Signature", "Signed with the secret of the sender."),
];

/// Adds what is the same for many routes.
pub fn finish(mut spec: OpenApi) -> OpenApi {
    spec.info.description = Some(ABOUT.into());
    spec.tags = Some(
        TAGS.iter()
            .map(|(name, about)| {
                let mut tag = Tag::new(*name);
                tag.description = Some((*about).into());
                tag
            })
            .collect(),
    );
    let all = spec.components.get_or_insert_with(Default::default);
    let key = |name: &str, about: &str| ApiKeyValue::with_description(name, about);
    all.add_security_scheme("staff", SecurityScheme::ApiKey(ApiKey::Cookie(key("__Host-harbor", "Staff signed in to the back office."))));
    all.add_security_scheme(
        "secret_key",
        SecurityScheme::ApiKey(ApiKey::Header(key("X-Api-Key", "A secret key, for servers only. Never put it in a page or an app."))),
    );
    all.add_security_scheme(
        "publishable_key",
        SecurityScheme::ApiKey(ApiKey::Header(key(
            "X-Harbor-Key",
            "An app's publishable key. Not a secret: it opens only what the club shows everybody, and only from the app's own origins.",
        ))),
    );
    for (name, header, about) in OWN_WAYS {
        all.add_security_scheme(*name, SecurityScheme::ApiKey(ApiKey::Header(key(header, about))));
    }
    let flow = AuthorizationCode::with_refresh_url("/v1/oauth/authorize", "/v1/oauth/token", Scopes::from_iter(SCOPES.iter().copied()), "/v1/oauth/token");
    all.add_security_scheme("member", SecurityScheme::OAuth2(OAuth2::with_description([Flow::AuthorizationCode(flow)], "A signed in member.")));
    for (path, item) in &mut spec.paths.paths {
        for operation in operations(item) {
            describe(path, operation);
        }
    }
    spec
}

fn operations(item: &mut PathItem) -> impl Iterator<Item = &mut Operation> {
    [&mut item.get, &mut item.post, &mut item.put, &mut item.patch, &mut item.delete].into_iter().flatten()
}

fn describe(path: &str, o: &mut Operation) {
    // Written beside the route as `security(())`.
    let for_anyone = o.security.as_ref().is_some_and(|s| s.iter().all(|one| *one == SecurityRequirement::default()));
    let none: [&str; 0] = [];
    let (needs, limited) = match path {
        p if p.starts_with("/v1/oauth/") => (vec![], true),
        p if p.starts_with("/v1/public/") => (vec![SecurityRequirement::new("publishable_key", none)], true),
        p if p == "/v1/me" || p.starts_with("/v1/me/") => (vec![SecurityRequirement::new("member", scope(path))], true),
        _ if for_anyone => (vec![], false),
        _ if let Some(own) = own_way(o) => (vec![SecurityRequirement::new(own, none)], false),
        _ => (vec![SecurityRequirement::new("staff", none), SecurityRequirement::new("secret_key", none)], false),
    };
    let open = needs.is_empty();
    o.security = Some(needs);
    if o.summary.is_none() {
        o.summary = o.operation_id.as_deref().map(title);
    }
    let answers = &mut o.responses.responses;
    let mut say = |code: &str, about: &str| {
        answers.entry(code.into()).or_insert_with(|| {
            let mut r = Response::new(about);
            r.content.insert("application/problem+json".into(), RefOr::T(Content::new(Some(Ref::from_schema_name("Problem")))));
            RefOr::T(r)
        });
    };
    if !open {
        say("401", "Nobody is signed in, or the key or token is not known");
    }
    if !open && !path.starts_with("/v1/public/") {
        say("403", "Signed in, but not allowed to do this");
    }
    if limited {
        say("429", words("429"));
    }
    for (code, answer) in answers.iter_mut() {
        if let RefOr::T(r) = answer {
            if r.description.is_empty() {
                r.description = words(code).into();
            }
            // Problems have their own type, so a program can tell one from an answer.
            if code.starts_with('4')
                && let Some(content) = r.content.shift_remove("application/json")
            {
                r.content.insert("application/problem+json".into(), content);
            }
        }
    }
}

/// The one that a route names among its headers.
fn own_way(o: &Operation) -> Option<&'static str> {
    let headers = o.parameters.as_ref()?;
    OWN_WAYS.iter().find(|way| headers.iter().any(|h| matches!(h, RefOr::T(p) if p.name == way.1))).map(|way| way.0)
}

fn scope(path: &str) -> Vec<&'static str> {
    match path.trim_start_matches("/v1/me").split('/').nth(1).unwrap_or_default() {
        "" | "household" | "messages" => vec!["profile"],
        "bookings" | "classes" | "clubs" | "spaces" | "space-bookings" | "usual-classes" | "coach-photos" | "images" | "look" => vec!["bookings"],
        "entry-code" | "entry-cards" | "visits" => vec!["entry"],
        "memberships" => vec!["membership"],
        "documents" | "sign-links" => vec!["documents"],
        "balance" | "receipts" | "payment-pages" => vec!["billing"],
        _ => vec![],
    }
}

fn words(code: &str) -> &'static str {
    match code {
        "200" => "Done",
        "201" => "Made",
        "202" => "Accepted, and still to be done",
        "204" => "Done, with nothing to say",
        "400" => "The request cannot be read",
        "401" => "Nobody is signed in, or the key or token is not known",
        "403" => "Signed in, but not allowed to do this",
        "404" => "There is none, or none that you may see",
        "409" => "It does not fit with how things are now",
        "412" => "Somebody changed it since you read it. Read it again",
        "413" => "Too large",
        "422" => "A value is not right. `field` says which one",
        "428" => "Send `If-Match` with the version you read",
        "429" => "Too many requests. `Retry-After` says how many seconds to wait",
        _ => "See the problem",
    }
}

// ------------------------------------------------------------ the reference

/// The description as it is sent, and the pages made from it.
struct Finished {
    file: Bytes,
    /// By the name of the part. The first page has no name.
    pages: HashMap<String, Bytes>,
}

/// Made when somebody first asks, away from the threads that answer: it is far too much work for one of those, and every
/// start of the program would wait for it.
async fn finished(spec: Arc<OpenApi>) -> Result<&'static Finished> {
    static FINISHED: OnceCell<Finished> = OnceCell::const_new();
    let make = || async {
        let made = tokio::task::spawn_blocking(move || -> serde_json::Result<Finished> {
            let spec = super::open::shown(Arc::unwrap_or_clone(spec))?;
            let pages = render(&serde_json::to_value(&spec)?).into_iter().map(|(name, page)| (name, page.into())).collect();
            Ok(Finished { file: serde_json::to_vec(&spec)?.into(), pages })
        });
        made.await.map_err(|e| Error::Broken(e.into()))?.map_err(|e| Error::Broken(e.into()))
    };
    FINISHED.get_or_try_init(make).await
}

/// The description of the API, for programs. Any website may read it.
pub async fn file(spec: Arc<OpenApi>) -> Result<impl IntoResponse> {
    Ok(([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CONTENT_TYPE, "application/json")], finished(spec).await?.file.clone()))
}

#[derive(Deserialize)]
pub struct Part {
    #[serde(default)]
    part: String,
}

/// The reference as pages: no script, nothing from anywhere else.
pub async fn reference(Query(asked): Query<Part>, spec: Arc<OpenApi>) -> Result<impl IntoResponse> {
    let page = finished(spec).await?.pages.get(&asked.part).ok_or_else(|| Error::not_found("page"))?;
    Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "public, max-age=300")], page.clone()))
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// What stands in backticks, as code.
fn code(s: &str) -> String {
    s.split('`').enumerate().map(|(n, part)| if n % 2 == 1 { format!("<code>{part}</code>") } else { part.to_string() }).collect()
}

/// Escaped, with `code` in backticks and a blank line between paragraphs.
fn prose(s: &str) -> String {
    safe(s).split("\n\n").map(code).collect::<Vec<_>>().join("</p><p>")
}

/// `listClubs` reads "List clubs."
fn title(id: &str) -> String {
    let mut out = String::new();
    for (n, c) in id.chars().enumerate() {
        match c {
            _ if n == 0 => out.extend(c.to_uppercase()),
            _ if c.is_uppercase() => {
                out.push(' ');
                out.extend(c.to_lowercase());
            }
            _ => out.push(c),
        }
    }
    out + "."
}

fn slug(s: &str) -> String {
    s.to_lowercase().replace(' ', "-")
}

/// The method, the address and the description of a route.
type Route<'a> = (&'a str, &'a str, &'a Value);
/// A part of the API by name.
type Group<'a> = (String, Vec<Route<'a>>);

/// What other people's apps use is one page, and each part of the back office is one, or a browser would have all of it to lay out.
fn render(spec: &Value) -> HashMap<String, String> {
    // The parts for other people's apps first, then the back office in order of name.
    let mut groups: Vec<Group> = TAGS.iter().map(|t| (t.0.to_string(), vec![])).collect();
    let empty = serde_json::Map::new();
    for (path, item) in spec["paths"].as_object().unwrap_or(&empty) {
        for method in ["get", "post", "put", "patch", "delete"] {
            let o = &item[method];
            let Some(tag) = o["tags"][0].as_str() else { continue };
            match groups.iter_mut().find(|g| g.0 == tag) {
                Some(g) => g.1.push((method, path, o)),
                None => groups.push((tag.into(), vec![(method, path, o)])),
            }
        }
    }
    groups[TAGS.len()..].sort_by(|a, b| a.0.cmp(&b.0));
    let office = groups.split_off(TAGS.len());
    groups.retain(|g| !g.1.is_empty());
    let mut first = format!("<section id=\"start\"><h2>Start here</h2><p>{}</p></section>", prose(text(&spec["info"], "description")));
    for group in &groups {
        section(&mut first, spec, group);
    }
    let mut pages = HashMap::from([(String::new(), page(spec, &groups, &office, "", &first))]);
    for group in &office {
        let mut body = String::new();
        section(&mut body, spec, group);
        pages.insert(slug(&group.0), page(spec, &groups, &office, &group.0, &body));
    }
    pages
}

fn section(body: &mut String, spec: &Value, (tag, routes): &Group) {
    let about = TAGS.iter().find(|t| t.0 == tag).map(|t| format!("<p>{}</p>", prose(t.1))).unwrap_or_default();
    let _ = write!(body, "<section id=\"{}\"><h2>{}</h2>{about}", slug(tag), safe(tag));
    for (method, path, o) in routes {
        route(body, spec, method, path, o);
    }
    body.push_str("</section>");
}

fn page(spec: &Value, groups: &[Group], office: &[Group], shown: &str, body: &str) -> String {
    let mut nav = String::from("<a href=\"/v1/reference#start\">Start here</a>");
    for (tag, _) in groups {
        let _ = write!(nav, "<a href=\"/v1/reference#{}\">{}</a>", slug(tag), safe(tag));
    }
    nav.push_str("<b>Back office</b>");
    for (tag, _) in office {
        let here = if tag == shown { " aria-current=\"page\"" } else { "" };
        let _ = write!(nav, "<a href=\"/v1/reference?part={}\"{here}>{}</a>", slug(tag), safe(tag));
    }
    let title = if shown.is_empty() { "Harbor API".to_string() } else { format!("{}, Harbor API", safe(shown)) };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title}</title>\
         <link rel=\"stylesheet\" href=\"/v1/pages/page.css\"></head><body class=\"ref\"><header><h1>Harbor API</h1><p class=\"lead\">Version {}. <a href=\"/v1/openapi.json\">OpenAPI file</a></p></header>\
         <div class=\"cols\"><nav aria-label=\"Parts of the API\">{nav}</nav><main>{body}</main></div></body></html>",
        safe(text(&spec["info"], "version"))
    )
}

fn route(out: &mut String, spec: &Value, method: &str, path: &str, o: &Value) {
    let _ = write!(
        out,
        "<details id=\"{}\"><summary><span class=\"m\">{}</span><b>{}</b><code>{}</code></summary><div>",
        safe(text(o, "operationId")),
        method.to_uppercase(),
        code(&safe(text(o, "summary").trim_end_matches('.'))),
        safe(path)
    );
    if !text(o, "description").is_empty() {
        let _ = write!(out, "<p>{}</p>", prose(text(o, "description")));
    }
    let mut rows = String::new();
    for p in o["parameters"].as_array().into_iter().flatten() {
        let place = match text(p, "in") {
            "path" => "in the address",
            "query" => "after the ?",
            _ => "header",
        };
        row(&mut rows, text(p, "name"), &format!("{}, {place}", kind(&p["schema"])), p["required"] == true, text(p, "description"));
    }
    table(out, "Parameters", &rows);
    if let Some((kind, content)) = o["requestBody"]["content"].as_object().and_then(|c| c.iter().next()) {
        let mut rows = String::new();
        fields(&mut rows, spec, &content["schema"], "", 0);
        table(out, "Body", &rows);
        if kind == "application/json" {
            example(out, spec, &content["schema"]);
        }
    }
    let empty = serde_json::Map::new();
    let answers = o["responses"].as_object().unwrap_or(&empty);
    let mut rows = String::new();
    for (code, r) in answers {
        row(&mut rows, code, "", true, text(r, "description"));
    }
    table(out, "Answers", &rows);
    if let Some(good) = answers.iter().find(|a| a.0.starts_with('2')).map(|a| &a.1["content"]["application/json"]["schema"]).filter(|s| !s.is_null()) {
        let mut rows = String::new();
        fields(&mut rows, spec, good, "", 0);
        table(out, "What comes back", &rows);
        example(out, spec, good);
    }
    out.push_str("</div></details>");
}

fn table(out: &mut String, title: &str, rows: &str) {
    if !rows.is_empty() {
        let _ = write!(out, "<h3>{title}</h3><table><tbody>{rows}</tbody></table>");
    }
}

fn row(out: &mut String, name: &str, kind: &str, required: bool, about: &str) {
    let small = match (kind, required) {
        ("", _) => String::new(),
        (k, true) => format!("<small>{}</small>", safe(k)),
        (k, false) => format!("<small>{}, optional</small>", safe(k)),
    };
    let _ = write!(out, "<tr><td><code>{}</code>{small}</td><td>{}</td></tr>", safe(name), prose(about));
}

/// The schema itself, after following a reference or a "this or null".
fn real<'a>(spec: &'a Value, s: &'a Value) -> &'a Value {
    if let Some(name) = s["$ref"].as_str().and_then(|r| r.rsplit('/').next()) {
        return real(spec, &spec["components"]["schemas"][name]);
    }
    let or_null = s["oneOf"].as_array().filter(|a| a.len() == 2 && a[0]["type"] == "null");
    or_null.map_or(s, |a| real(spec, &a[1]))
}

fn kind(s: &Value) -> String {
    let name = |t: &str, s: &Value| match (t, text(s, "format")) {
        ("string", "uuid") => "id".to_string(),
        ("string", "date") => "date".into(),
        ("string", "date-time") => "time".into(),
        ("string", _) => "text".into(),
        ("integer", _) => "whole number".into(),
        ("number", _) => "number".into(),
        ("boolean", _) => "true or false".into(),
        ("array", _) => "list".into(),
        _ => "object".into(),
    };
    match &s["type"] {
        Value::String(t) => name(t, s),
        Value::Array(all) => {
            let t = all.iter().filter_map(Value::as_str).find(|t| *t != "null").unwrap_or("object");
            format!("{} or null", name(t, s))
        }
        _ if s["oneOf"][0]["type"] == "null" => "object or null".into(),
        _ => "object".into(),
    }
}

/// Every field, and the fields inside it as `price.currency`, to a depth a person can still read.
fn fields(out: &mut String, spec: &Value, schema: &Value, before: &str, depth: u8) {
    let schema = real(spec, schema);
    if !schema["items"].is_null() {
        return fields(out, spec, &schema["items"], &format!("{before}[]"), depth);
    }
    for part in ["allOf", "oneOf"].iter().flat_map(|k| schema[*k].as_array().into_iter().flatten()) {
        fields(out, spec, part, before, depth);
    }
    let empty = serde_json::Map::new();
    for (name, f) in schema["properties"].as_object().unwrap_or(&empty) {
        let full = if before.is_empty() { name.clone() } else { format!("{before}.{name}") };
        let inner = real(spec, f);
        let about = [text(f, "description"), text(inner, "description")].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
        let mut about = about.to_string();
        if let Some(all) = inner["enum"].as_array() {
            let all: Vec<String> = all.iter().filter_map(Value::as_str).map(|v| format!("`{v}`")).collect();
            let _ = write!(about, " One of {}.", all.join(", "));
        }
        let shown = if f["oneOf"].is_null() { kind(inner) } else { format!("{} or null", kind(inner)) };
        let required = schema["required"].as_array().is_some_and(|r| r.iter().any(|x| x == name.as_str()));
        row(out, &full, &shown, required, about.trim());
        if depth < 2 {
            fields(out, spec, inner, &full, depth + 1);
        }
    }
}

fn example(out: &mut String, spec: &Value, schema: &Value) {
    let shown = serde_json::to_string_pretty(&sample(spec, schema, 0)).unwrap_or_default();
    let _ = write!(out, "<h3>Example</h3><pre tabindex=\"0\">{}</pre>", safe(&shown));
}

fn sample(spec: &Value, schema: &Value, depth: u8) -> Value {
    if !schema["example"].is_null() {
        return schema["example"].clone();
    }
    let s = real(spec, schema);
    if !s["example"].is_null() {
        return s["example"].clone();
    }
    if depth > 6 {
        return Value::Null;
    }
    if let Some(first) = s["enum"].as_array().and_then(|e| e.first()) {
        return first.clone();
    }
    if let Some(all) = s["allOf"].as_array() {
        let parts = all.iter().filter_map(|p| sample(spec, p, depth + 1).as_object().cloned());
        return Value::Object(parts.flatten().collect());
    }
    if let Some(first) = s["oneOf"].as_array().and_then(|o| o.first()) {
        return sample(spec, first, depth + 1);
    }
    let t = s["type"].as_str().or_else(|| s["type"].as_array().and_then(|a| a.iter().filter_map(Value::as_str).find(|t| *t != "null")));
    match (t.unwrap_or_default(), text(s, "format")) {
        ("string", "uuid") => "0197a3c2-5b1e-7c40-9d0a-3f6b8e21c754".into(),
        ("string", "date") => "2030-01-07".into(),
        ("string", "date-time") => "2030-01-07T23:00:00Z".into(),
        ("string", _) => "text".into(),
        ("integer" | "number", _) => 1.into(),
        ("boolean", _) => true.into(),
        ("array", _) => Value::Array(vec![sample(spec, &s["items"], depth + 1)]),
        _ => {
            let empty = serde_json::Map::new();
            Value::Object(s["properties"].as_object().unwrap_or(&empty).iter().map(|(k, v)| (k.clone(), sample(spec, v, depth + 1))).collect())
        }
    }
}
