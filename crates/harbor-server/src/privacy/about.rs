//! What the club says about itself: who answers for the data, its notice, and the record of processing (Articles 13, 14, 30).

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection, types::Json as Kept};
use utoipa::ToSchema;

use super::held::{self, PURPOSES, Purpose};
use super::periods;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::error::{Error, Problem, Result};
use crate::moves::csv_file;

/// Somebody outside the club who gets data.
#[derive(Clone, Serialize, Deserialize, PartialEq, ToSchema)]
pub struct Receiver {
    #[schema(example = "Payroll office")]
    pub name: String,
    pub what: String,
    /// The country, and outside Europe what allows it to be sent there.
    pub place: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, FromRow, ToSchema)]
pub struct PrivacySettings {
    /// The legal name of who answers for the data.
    pub controller: Option<String>,
    pub address: Option<String>,
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
    /// The data protection officer, if the club has one.
    pub officer: Option<String>,
    /// The representative in Europe, for a club that is not there.
    pub representative: Option<String>,
    /// Where people can complain.
    pub authority: Option<String>,
    /// From this age a child agrees by itself: 13 to 16. It differs by country, so ask your lawyer.
    pub child_age: i32,
    /// Where the data is, when Harbor cannot tell by itself.
    pub region: Option<String>,
    #[schema(value_type = Vec<Receiver>)]
    pub receivers: Kept<Vec<Receiver>>,
    /// How the club keeps the data safe outside Harbor.
    pub security: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PrivacyPage {
    #[serde(flatten)]
    pub settings: PrivacySettings,
    /// The AWS region Harbor runs in. Empty when it does not run there.
    pub runs_in: Option<String>,
    /// Whoever Harbor is set up to send data to.
    pub connected: Vec<Receiver>,
    /// Harbor runs on the server of an operator, who works for the club.
    pub hosted: bool,
    pub version: i32,
}
const COLUMNS: &str = "controller, address, contact_name, contact_email, officer, representative, authority, child_age, region, receivers, security";

async fn settings(db: &mut PgConnection) -> Result<(PrivacySettings, i32)> {
    let row = sqlx::query_as(crate::db::fixed(format!("SELECT {COLUMNS} FROM privacy.setting"))).fetch_one(&mut *db).await?;
    Ok((row, sqlx::query_scalar("SELECT version FROM privacy.setting").fetch_one(db).await?))
}

/// Read from the settings of Harbor itself, so that nobody has to remember them.
async fn connected(app: &App, db: &mut PgConnection) -> Result<Vec<Receiver>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT coalesce(name, provider), 'Payments: name, amounts, card or bank account' FROM billing.provider_account WHERE state = 'on'
         UNION SELECT name, CASE channel WHEN 'sms' THEN 'Text messages: phone number and text' ELSE 'Email: address and text' END FROM messages.adapter WHERE switched_on
         UNION SELECT name, 'Connected program: what happened, by id' FROM platform.webhook_endpoint WHERE switched_off_at IS NULL
         UNION SELECT name, 'Sign-in of staff: name and email address' FROM platform.sign_in_provider WHERE on_at IS NOT NULL AND removed_at IS NULL ORDER BY 1, 2",
    )
    .fetch_all(db)
    .await?;
    let mut out: Vec<Receiver> = rows.into_iter().map(|(name, what)| Receiver { name, what, place: None }).collect();
    if let Some(region) = region() {
        out.insert(0, Receiver { name: "Amazon Web Services".into(), what: "Runs the computers, the database and the files".into(), place: Some(region) });
    }
    if app.team.is_some() {
        out.insert(0, Receiver { name: "The operator of this Harbor".into(), what: "Runs Harbor for the club".into(), place: None });
    }
    Ok(out)
}

fn region() -> Option<String> {
    std::env::var("AWS_REGION").ok().filter(|r| !r.is_empty())
}

async fn page(app: &App, db: &mut PgConnection) -> Result<PrivacyPage> {
    let (settings, version) = settings(&mut *db).await?;
    Ok(PrivacyPage { settings, runs_in: region(), connected: connected(app, db).await?, hosted: app.team.is_some(), version })
}

/// Who answers for the data, and where it is.
#[utoipa::path(get, path = "/v1/privacy/settings", operation_id = "readPrivacySettings", tag = "Privacy", responses((status = 200, body = PrivacyPage)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<PrivacyPage>> {
    caller.need("settings.manage")?;
    Ok(Json(page(&app, &mut *app.pool.acquire().await?).await?))
}

/// Change who answers for the data.
#[utoipa::path(put, path = "/v1/privacy/settings", operation_id = "changePrivacySettings", tag = "Privacy", params(("If-Match" = String, Header)), request_body = PrivacySettings,
    responses((status = 200, body = PrivacyPage), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<PrivacySettings>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    if !(13..=16).contains(&body.child_age) {
        return Err(Error::invalid("child_age", "Choose 13, 14, 15 or 16."));
    }
    if body.contact_email.as_deref().is_some_and(|e| !e.trim().is_empty() && harbor_core::check::email(e.trim()).is_none()) {
        return Err(Error::invalid("contact_email", "This is not an email address."));
    }
    let clean = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    let fields = [
        ("controller", &body.controller),
        ("address", &body.address),
        ("contact_name", &body.contact_name),
        ("officer", &body.officer),
        ("representative", &body.representative),
        ("authority", &body.authority),
        ("region", &body.region),
        ("security", &body.security),
    ];
    for (field, text) in fields {
        if text.as_ref().is_some_and(|t| t.chars().count() > 2_000) {
            return Err(Error::invalid(field, "This is longer than 2,000 characters."));
        }
    }
    if body.receivers.len() > 100 || body.receivers.iter().any(|r| r.name.trim().is_empty() || r.what.trim().is_empty() || r.name.len() + r.what.len() > 1_000)
    {
        return Err(Error::invalid("receivers", "Write a name for each, and what they get."));
    }
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/privacy/settings {expected}"));
    let tx = &mut change.tx;
    sqlx::query("SELECT 1 FROM privacy.setting FOR UPDATE").execute(&mut **tx).await?;
    let (was, version) = settings(tx).await?;
    if version != expected {
        return Err(Error::stale());
    }
    sqlx::query(crate::db::fixed(format!(
        "UPDATE privacy.setting SET ({COLUMNS}) = ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11), version = version + 1, updated_at = now()"
    )))
    .bind(clean(&body.controller))
    .bind(clean(&body.address))
    .bind(clean(&body.contact_name))
    .bind(clean(&body.contact_email))
    .bind(clean(&body.officer))
    .bind(clean(&body.representative))
    .bind(clean(&body.authority))
    .bind(body.child_age)
    .bind(clean(&body.region))
    .bind(&body.receivers)
    .bind(clean(&body.security))
    .execute(&mut **tx)
    .await?;
    let now = page(&app, tx).await?;
    let (actor, id) = (caller.actor(), uuid::Uuid::nil());
    audit(tx, &actor, "privacy_settings.changed", ("setting", id), None, Some(serde_json::to_value(&was)?), Some(serde_json::to_value(&now.settings)?)).await?;
    event(tx, &actor, "privacy_settings.changed", ("setting", id), now.version, json!({})).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

// ------------------------------------------------------------------ the notice

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PrivacyNotice {
    pub number: i32,
    /// Where it is on the club's website.
    pub link: Option<String>,
    /// Or the text itself.
    pub words: Option<String>,
    pub made_at: DateTime<Utc>,
}
const NOTICE: &str = "SELECT number, link, words, made_at FROM privacy.notice ORDER BY number DESC";

/// Every version of the club's privacy notice, the newest first.
#[utoipa::path(get, path = "/v1/privacy/notices", operation_id = "listPrivacyNotices", tag = "Privacy", responses((status = 200, body = [PrivacyNotice])))]
pub async fn notices(State(app): State<App>, caller: Caller) -> Result<Json<Vec<PrivacyNotice>>> {
    caller.need("settings.manage")?;
    Ok(Json(sqlx::query_as(NOTICE).fetch_all(&app.pool).await?))
}

/// The club's privacy notice, for everybody.
#[utoipa::path(get, path = "/v1/privacy/notice", operation_id = "readPrivacyNotice", tag = "Privacy", security(()), responses((status = 200, body = PrivacyNotice), (status = 404, body = Problem)))]
pub async fn notice(State(app): State<App>) -> Result<Json<PrivacyNotice>> {
    let found = sqlx::query_as(crate::db::fixed(format!("{NOTICE} LIMIT 1"))).fetch_optional(&app.pool).await?;
    found.map(Json).ok_or_else(|| Error::not_found("notice"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPrivacyNotice {
    pub link: Option<String>,
    pub words: Option<String>,
}

/// Publish a new version of the club's privacy notice. The ones before stay.
#[utoipa::path(post, path = "/v1/privacy/notices", operation_id = "addPrivacyNotice", tag = "Privacy", request_body = NewPrivacyNotice,
    responses((status = 201, body = PrivacyNotice), (status = 422, body = Problem)))]
pub async fn add_notice(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewPrivacyNotice>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.person()?;
    let clean = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    let (link, words) = (clean(&body.link), clean(&body.words));
    match (&link, &words) {
        (Some(l), None) if l.starts_with("https://") && l.len() <= 500 && !l.contains(char::is_whitespace) => {}
        (Some(_), None) => return Err(Error::invalid("link", "Start the link with https://.")),
        (None, Some(w)) if w.chars().count() <= 50_000 => {}
        (None, Some(_)) => return Err(Error::invalid("words", "This is longer than 50,000 characters.")),
        _ => return Err(Error::invalid("link", "Give a link or the text, one of the two.")),
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/privacy/notices");
    let tx = &mut change.tx;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key("the privacy notice")).execute(&mut **tx).await?;
    let actor = caller.actor();
    let made: PrivacyNotice = sqlx::query_as(
        "INSERT INTO privacy.notice (number, link, words, made_by) SELECT coalesce(max(number), 0) + 1, $1, $2, $3 FROM privacy.notice RETURNING number, link, words, made_at",
    )
    .bind(link)
    .bind(words)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await?;
    let id = uuid::Uuid::nil();
    audit(tx, &actor, "privacy_notice.added", ("privacy_notice", id), None, None, Some(json!({ "number": made.number, "link": made.link }))).await?;
    event(tx, &actor, "privacy_notice.added", ("privacy_notice", id), made.number, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

// ------------------------------------------------------------------ the record of processing

#[derive(Serialize, ToSchema)]
pub struct Processing {
    pub name: String,
    /// What it is done for.
    pub purpose: String,
    /// A proposal for the legal ground. The club decides.
    pub ground: String,
    pub whose: String,
    pub data: Vec<String>,
    pub kept: String,
}

#[derive(Serialize, ToSchema)]
pub struct ProcessingRecord {
    pub made_at: DateTime<Utc>,
    pub settings: PrivacySettings,
    pub region: Option<String>,
    pub processing: Vec<Processing>,
    pub receivers: Vec<Receiver>,
    pub safety: Vec<String>,
    /// What the club has not filled in or chosen yet.
    pub open: Vec<String>,
}

async fn make(app: &App, db: &mut PgConnection) -> Result<ProcessingRecord> {
    let page = page(app, &mut *db).await?;
    let periods = periods::all(&mut *db).await?;
    let papers: Vec<(String, i32, i32)> = sqlx::query_as("SELECT kind, years, version FROM documents.keep_rule ORDER BY kind").fetch_all(&mut *db).await?;
    let period = |code: &str| match periods.iter().find(|p| p.kind == code) {
        Some(p) if p.months.is_some() => format!("{} months", p.months.unwrap_or_default()),
        _ => "Not chosen yet".into(),
    };
    let kept = |purpose: Purpose| match purpose {
        Purpose::Contact | Purpose::Family | Purpose::Notes | Purpose::Membership | Purpose::SignIn | Purpose::Company => {
            format!("Members: while they are one, then {}. People who never joined: {}", period("former"), period("leads"))
        }
        Purpose::Money => format!("Names on bills of erased people: {}", period("books")),
        Purpose::Visits => period("visits"),
        Purpose::Classes => period("bookings"),
        Purpose::Messages => period("messages"),
        Purpose::Papers => papers.iter().filter(|p| p.0 != "health").map(|(k, y, _)| format!("{k}: {y} years")).collect::<Vec<_>>().join(", "),
        Purpose::Health => match papers.iter().find(|p| p.0 == "health") {
            Some((_, years, version)) if *version > 1 => format!("{years} years"),
            _ => "Not chosen yet".into(),
        },
        Purpose::Moving => format!("Files of a move: {}. Problems of an import: {}", period("moves"), period("imports")),
        Purpose::Log => format!("Lines stay. Details: {}", period("log")),
        Purpose::Privacy => format!("Requests: {}. Prints of erased people: {}", period("requests"), period("prints")),
        Purpose::Staff | Purpose::Teams | Purpose::Club => "While they work here".into(),
    };
    let processing: Vec<Processing> = PURPOSES
        .iter()
        .filter(|p| !matches!(p, Purpose::Teams | Purpose::Club))
        .filter_map(|p| {
            let mut data: Vec<String> =
                held::all().filter(|h| h.purpose == *p && (h.is_about_a_person() || *p == Purpose::Staff)).map(|h| h.what.to_string()).collect();
            data.dedup();
            let whose = match p {
                Purpose::Staff => "Staff and instructors",
                Purpose::Company => "Employees of a company with an agreement",
                _ => "Members, their family, guests, and people who asked about joining",
            };
            (!data.is_empty()).then(|| Processing {
                name: p.title().into(),
                purpose: p.why().into(),
                ground: p.ground().into(),
                whose: whose.into(),
                data,
                kept: kept(*p),
            })
        })
        .collect();
    let mut open = Vec::new();
    let s = &page.settings;
    for (missing, what) in [
        (s.controller.is_none(), "Who answers for the data"),
        (s.address.is_none(), "The address"),
        (s.contact_email.is_none(), "Whom to write to about privacy"),
        (s.authority.is_none(), "The authority people can complain to"),
        (page.runs_in.is_none() && s.region.is_none(), "Where the data is"),
        (sqlx::query_scalar::<_, bool>("SELECT NOT EXISTS (SELECT 1 FROM privacy.notice)").fetch_one(&mut *db).await?, "The privacy notice"),
    ] {
        if missing {
            open.push(what.to_string());
        }
    }
    open.extend(periods.iter().filter(|p| p.months.is_none()).map(|p| format!("How long to keep: {}", p.title.to_lowercase())));
    if papers.iter().any(|p| p.0 == "health" && p.2 == 1) {
        open.push("How long to keep: health answers".into());
    }
    let mut receivers = page.connected;
    receivers.extend(page.settings.receivers.iter().cloned());
    let safety = [
        "Every member of staff has an account of their own, with rights by role and by club",
        "Health answers and identity papers open only with a right of their own, and each look is written down",
        "Every change is written to an audit log that is only added to, and sealed",
        "Card numbers are never stored in Harbor",
        "Connections are encrypted",
    ];
    let mut safety: Vec<String> = safety.iter().map(|s| s.to_string()).collect();
    safety.extend(page.settings.security.clone());
    Ok(ProcessingRecord {
        made_at: Utc::now(),
        region: page.runs_in.or_else(|| page.settings.region.clone()),
        settings: page.settings,
        processing,
        receivers,
        safety,
        open,
    })
}

/// The record of processing (Article 30), made from what Harbor holds and what the club has set.
#[utoipa::path(get, path = "/v1/privacy/record", operation_id = "readProcessingRecord", tag = "Privacy", responses((status = 200, body = ProcessingRecord)))]
pub async fn record(State(app): State<App>, caller: Caller) -> Result<Json<ProcessingRecord>> {
    caller.need("settings.manage")?;
    Ok(Json(make(&app, &mut *app.pool.acquire().await?).await?))
}

/// The same as a spreadsheet.
#[utoipa::path(get, path = "/v1/privacy/record.csv", operation_id = "processingRecordFile", tag = "Privacy", responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn record_file(State(app): State<App>, caller: Caller) -> Result<Response> {
    caller.need("settings.manage")?;
    let r = make(&app, &mut *app.pool.acquire().await?).await?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut line = |part: &str, name: &str, text: String| rows.push(vec![part.into(), name.into(), text]);
    let s = &r.settings;
    for (name, text) in [
        ("Who answers for the data", &s.controller),
        ("Address", &s.address),
        ("Contact", &s.contact_name),
        ("Email", &s.contact_email),
        ("Data protection officer", &s.officer),
        ("Representative in Europe", &s.representative),
        ("Authority", &s.authority),
        ("Where the data is", &r.region),
    ] {
        line("The club", name, text.clone().unwrap_or_else(|| "Not filled in".into()));
    }
    for p in &r.processing {
        line(&p.name, "Purpose", p.purpose.clone());
        line(&p.name, "Legal ground, a proposal", p.ground.clone());
        line(&p.name, "Whose data", p.whose.clone());
        line(&p.name, "Data", p.data.join("; "));
        line(&p.name, "Kept", p.kept.clone());
    }
    for x in &r.receivers {
        line("Who receives data", &x.name, [Some(x.what.clone()), x.place.clone()].into_iter().flatten().collect::<Vec<_>>().join(". "));
    }
    for x in &r.safety {
        line("How it is kept safe", "", x.clone());
    }
    for x in &r.open {
        line("Open", "", x.clone());
    }
    csv_file("record-of-processing.csv", &["part", "what", "text"], rows.into_iter())
}
