//! The domains a club sends email from. Harbor sets one up in Amazon SES, shows the records it needs, and looks
//! whether they are there. Only the updater function can speak to AWS, so each question is a file for it.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::records;
use crate::app::{App, Job, Work};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result, Sent};

/// An answer takes some seconds. After this long none is coming.
const ANSWERS_IN: TimeDelta = TimeDelta::minutes(3);
/// How often Harbor asks by itself while somebody waits for the records.
const AGAIN: TimeDelta = TimeDelta::seconds(55);
const MOST: i64 = 20;

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct DomainRecord {
    pub name: String,
    pub value: String,
    /// `there`, `missing`, `twice` when the domain was added to the name once more, or `unknown`.
    #[serde(default)]
    pub seen: Option<String>,
}

/// What may be sent from the AWS account.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct SendingAccount {
    /// It can write to anybody. Until AWS allows that, only to addresses that are verified in Amazon SES.
    pub everyone: bool,
    /// AWS lets it send. It stops an account with too many complaints.
    pub sending: bool,
    /// How many emails AWS lets it send in 24 hours.
    pub a_day: i64,
    /// How the last request to write to anybody went: `PENDING`, `DENIED`, `GRANTED` or `FAILED`.
    pub review: Option<String>,
    pub region: String,
}

#[derive(Clone, Deserialize)]
struct Identity {
    verified: bool,
    status: String,
    records: Vec<DomainRecord>,
}

/// What the updater function writes down for one domain.
#[derive(Clone, Deserialize)]
struct Found {
    asked: Option<Uuid>,
    checked_at: DateTime<Utc>,
    problem: Option<String>,
    identity: Option<Identity>,
    account: Option<SendingAccount>,
    zone: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SendingDomain {
    pub id: Uuid,
    pub domain: String,
    /// `asking` before the first answer, `waiting` for the records, `verified`, `stopped` when Amazon SES no longer looks for them, or `unknown`.
    pub state: String,
    /// A question is on its way.
    pub busy: bool,
    pub records: Vec<DomainRecord>,
    /// The Route 53 zone of this Harbor, when Harbor can add the records there itself.
    pub zone: Option<String>,
    pub account: Option<SendingAccount>,
    /// What went wrong the last time.
    pub problem: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SendingDomains {
    /// Whether this Harbor can set up a domain. Only one that runs on AWS for one organization can.
    pub can: bool,
    pub domains: Vec<SendingDomain>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSendingDomain {
    /// Such as `example.com`.
    pub domain: String,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    domain: String,
    asked: Option<Uuid>,
    asked_at: Option<DateTime<Utc>>,
    found: Option<Value>,
    checked_at: Option<DateTime<Utc>>,
    #[sqlx(json)]
    seen: BTreeMap<String, String>,
}
const ROW: &str = "SELECT id, domain, asked, asked_at, found, checked_at, seen FROM messages.sending_domain";

impl Row {
    fn found(&self) -> Option<Found> {
        self.found.clone().and_then(|f| serde_json::from_value(f).ok())
    }

    fn busy(&self) -> bool {
        self.asked.is_some() && self.asked_at.is_some_and(|at| at > Utc::now() - ANSWERS_IN)
    }

    fn shown(self) -> SendingDomain {
        let (found, busy) = (self.found(), self.busy());
        let (identity, problem, zone, account) = match found.clone() {
            Some(f) => (f.identity, f.problem, f.zone, f.account),
            None => (None, None, None, None),
        };
        let state = match &identity {
            Some(i) if i.verified => "verified",
            Some(i) if i.status == "FAILED" => "stopped",
            Some(_) => "waiting",
            None if found.is_none() && busy => "asking",
            None => "unknown",
        };
        let problem = if self.asked.is_some() && !busy {
            Some("AWS was asked and no answer came. Check again.".to_string())
        } else if problem.is_none() && state == "unknown" && !busy {
            Some("Amazon SES does not have this domain. Add it again.".to_string())
        } else {
            problem
        };
        let mut records = identity.map(|i| i.records).unwrap_or_default();
        for r in &mut records {
            r.seen = self.seen.get(&r.name).cloned();
        }
        SendingDomain { id: self.id, domain: self.domain, state: state.into(), busy, records, zone, account, problem, checked_at: self.checked_at }
    }
}

/// Only an install on AWS for one organization has an SES of its own. Teams share the address of their server.
pub fn can(app: &App) -> bool {
    app.place.is_none() && app.team.is_none() && app.work == Work::Queue
}

fn only_here(app: &App) -> Result<()> {
    if can(app) { Ok(()) } else { Err(Error::conflict("This Harbor has no Amazon SES of its own, so there is no domain to set up.")) }
}

/// A domain as SES takes it. What somebody copied around it, such as an address or a page, is left off.
fn domain_of(typed: &str) -> Option<String> {
    let typed = typed.trim().to_ascii_lowercase();
    let typed = typed.strip_prefix("https://").or_else(|| typed.strip_prefix("http://")).unwrap_or(&typed);
    let typed = typed.rsplit_once('@').map_or(typed, |(_, d)| d);
    let domain = typed.split('/').next().unwrap_or_default().trim_end_matches('.');
    let domain = domain.strip_prefix("www.").unwrap_or(domain);
    let good = |l: &str| !l.is_empty() && l.len() < 64 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let last = domain.rsplit('.').next().unwrap_or_default();
    (domain.contains('.') && domain.len() < 180 && domain.split('.').all(good) && last.len() > 1 && last.starts_with(|c: char| c.is_ascii_alphabetic()))
        .then(|| domain.to_string())
}

/// Leaves a question for the updater function. `id` is how its answer is known.
async fn ask(app: &App, id: Uuid, domain: &str, act: &str) -> Result<()> {
    let ask = json!({ "email": { "id": id, "domain": domain, "act": act } });
    Ok(app.files.put(&format!("updates/requests/{id}.json"), serde_json::to_vec(&ask)?).await?)
}

/// Writes down the answers that came, and has the records of each looked up.
pub async fn settle(app: &App) -> Result<()> {
    let open: Vec<(Uuid, String, Uuid)> =
        sqlx::query_as("SELECT id, domain, asked FROM messages.sending_domain WHERE asked IS NOT NULL").fetch_all(&app.pool).await?;
    for (id, domain, asked) in open {
        let Some(file) = app.files.get(&format!("updates/email/{domain}.json")).await? else { continue };
        let Ok(answer) = serde_json::from_slice::<Value>(&file) else { continue };
        let Ok(found) = serde_json::from_value::<Found>(answer.clone()) else { continue };
        if found.asked != Some(asked) {
            continue;
        }
        // What was known stays when AWS could not say anything this time.
        let kept = sqlx::query(
            "UPDATE messages.sending_domain SET asked = NULL, checked_at = $4,
               found = CASE WHEN $5 AND found IS NOT NULL THEN found || jsonb_build_object('problem', $3::jsonb -> 'problem') ELSE $3 END
             WHERE id = $1 AND asked = $2",
        )
        .bind(id)
        .bind(asked)
        .bind(&answer)
        .bind(found.checked_at)
        .bind(found.problem.is_some() && found.identity.is_none())
        .execute(&app.pool)
        .await?
        .rows_affected();
        if kept > 0 && found.identity.is_some_and(|i| !i.verified && !i.records.is_empty()) {
            app.start(Job::Domain(id)).await?;
        }
    }
    Ok(())
}

/// Asks AWS about the domains once more, unless it was asked a moment ago.
async fn look_again(app: &App, verified_too: bool, after: TimeDelta) -> Result<()> {
    let due: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE messages.sending_domain SET asked = gen_random_uuid(), asked_at = now()
         WHERE (asked_at IS NULL OR asked_at < now() - make_interval(secs => $2)) AND ($1 OR (found -> 'identity' ->> 'verified') IS DISTINCT FROM 'true') RETURNING asked, domain",
    )
    .bind(verified_too)
    .bind(after.num_seconds() as f64)
    .fetch_all(&app.pool)
    .await?;
    for (id, domain) in due {
        ask(app, id, &domain, "look").await?;
    }
    Ok(())
}

/// Looks at every domain by itself, so that records somebody takes away later are noticed.
pub async fn keep(app: &App) -> Result<()> {
    if !can(app) {
        return Ok(());
    }
    settle(app).await?;
    look_again(app, true, TimeDelta::minutes(50)).await
}

/// The domains as they were found last.
pub async fn all(app: &App) -> Result<Vec<SendingDomain>> {
    let rows: Vec<Row> = sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY domain"))).fetch_all(&app.pool).await?;
    Ok(rows.into_iter().map(Row::shown).collect())
}

/// The domains for email, the records each needs and what is still missing. It is looked at again while this is asked for.
#[utoipa::path(get, path = "/v1/sending-domains", operation_id = "listSendingDomains", tag = "Messages", responses((status = 200, body = SendingDomains)))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<SendingDomains>> {
    caller.need("settings.manage")?;
    if can(&app) {
        settle(&app).await?;
        look_again(&app, false, AGAIN).await?;
    }
    Ok(Json(SendingDomains { can: can(&app), domains: all(&app).await? }))
}

async fn one(db: &mut PgConnection, id: Uuid, locked: bool) -> Result<Row> {
    let sql = format!("{ROW} WHERE id = $1{}", if locked { " FOR UPDATE" } else { "" });
    sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("domain"))
}

/// Set up a domain for email in Amazon SES. One that is there already is only read. Only a person can do this.
#[utoipa::path(post, path = "/v1/sending-domains", operation_id = "addSendingDomain", tag = "Messages", request_body = NewSendingDomain,
    responses((status = 202, body = SendingDomain), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewSendingDomain>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    only_here(&app)?;
    let Json(body) = body?;
    let domain = domain_of(&body.domain).ok_or_else(|| Error::invalid("domain", "Write a domain, such as example.com."))?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/sending-domains");
    let tx = &mut *change.tx;
    let others: i64 = sqlx::query_scalar("SELECT count(*) FROM messages.sending_domain WHERE domain <> $1").bind(&domain).fetch_one(&mut *tx).await?;
    if others >= MOST {
        return Err(Error::conflict("Harbor looks after 20 domains at most."));
    }
    let (new, asked) = (Uuid::now_v7(), Uuid::now_v7());
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO messages.sending_domain (id, domain, asked, asked_at) VALUES ($1, $2, $3, now())
         ON CONFLICT (domain) DO UPDATE SET asked = excluded.asked, asked_at = now() RETURNING id",
    )
    .bind(new)
    .bind(&domain)
    .bind(asked)
    .fetch_one(&mut *tx)
    .await?;
    if id == new {
        audit(tx, &caller.actor(), "sending_domain.added", ("sending_domain", id), None, None, Some(json!({ "domain": domain }))).await?;
    }
    let now = one(tx, id, false).await?.shown();
    let answer = change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &now)?).await?;
    ask(&app, asked, &domain, "make").await?;
    Ok(answer)
}

/// Look at a domain again now. Only a person can do this.
#[utoipa::path(post, path = "/v1/sending-domains/{id}/check", operation_id = "checkSendingDomain", tag = "Messages", params(("id" = Uuid, Path)),
    responses((status = 202, body = SendingDomain), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn check(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<(StatusCode, Json<SendingDomain>)> {
    caller.need("settings.manage")?;
    caller.person()?;
    only_here(&app)?;
    let asked = Uuid::now_v7();
    // Pressed twice, it asks once.
    let domain: Option<String> = sqlx::query_scalar(
        "UPDATE messages.sending_domain SET asked = $2, asked_at = now() WHERE id = $1 AND (asked IS NULL OR asked_at < now() - interval '3 minutes') RETURNING domain",
    )
    .bind(id)
    .bind(asked)
    .fetch_optional(&app.pool)
    .await?;
    if let Some(domain) = domain {
        ask(&app, asked, &domain, "look").await?;
    }
    let now = one(&mut *app.pool.acquire().await?, id, false).await?;
    Ok((StatusCode::ACCEPTED, Json(now.shown())))
}

/// Add the records of a domain to the Route 53 zone of this Harbor. A record that is there already stays as it is. Only a person can do this.
#[utoipa::path(post, path = "/v1/sending-domains/{id}/records", operation_id = "addSendingDomainRecords", tag = "Messages", params(("id" = Uuid, Path)),
    responses((status = 202, body = SendingDomain), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn add_records(State(app): State<App>, caller: Caller, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    only_here(&app)?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/sending-domains/{id}/records"));
    let tx = &mut *change.tx;
    let was = one(tx, id, true).await?.shown();
    if was.busy {
        return Err(Error::conflict("AWS is being asked about this domain. Try again in a few seconds."));
    }
    let Some(zone) = was.zone.filter(|_| !was.records.is_empty()) else {
        return Err(Error::conflict("The records of this domain are not in the Route 53 zone of this Harbor. Add them where the domain is managed."));
    };
    let asked = Uuid::now_v7();
    sqlx::query("UPDATE messages.sending_domain SET asked = $2, asked_at = now() WHERE id = $1").bind(id).bind(asked).execute(&mut *tx).await?;
    let names: Vec<&str> = was.records.iter().map(|r| r.name.as_str()).collect();
    let what = json!({ "domain": was.domain, "zone": zone, "records": names });
    audit(tx, &caller.actor(), "sending_domain.records_added", ("sending_domain", id), None, None, Some(what)).await?;
    let now = one(tx, id, false).await?.shown();
    let answer = change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &now)?).await?;
    ask(&app, asked, &was.domain, "records").await?;
    Ok(answer)
}

/// The domain and the names of its records, to look them up.
pub async fn wanted(db: &mut PgConnection, id: Uuid) -> Result<(String, Vec<String>)> {
    let row = one(db, id, false).await?;
    let names = row.found().and_then(|f| f.identity).map(|i| i.records.into_iter().map(|r| r.name).collect()).unwrap_or_default();
    Ok((row.domain, names))
}

/// Which of these names have a key, from a place that can call out.
pub async fn look_up(domain: String, names: Vec<String>) -> BTreeMap<String, String> {
    tokio::task::spawn_blocking(move || records::seen(&domain, &names)).await.unwrap_or_default()
}

pub async fn save_seen(app: &App, id: Uuid, seen: &BTreeMap<String, String>) -> Result<()> {
    sqlx::query("UPDATE messages.sending_domain SET seen = $2, seen_at = now() WHERE id = $1")
        .bind(id)
        .bind(sqlx::types::Json(seen))
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Whether Amazon SES found the key of this domain, or of one it is a part of. Nothing where Harbor did not set it up.
pub async fn signs(db: &mut PgConnection, domain: &str) -> Result<Option<bool>> {
    Ok(sqlx::query_scalar(
        "SELECT (found -> 'identity' ->> 'verified')::bool FROM messages.sending_domain
         WHERE found -> 'identity' ->> 'verified' IS NOT NULL AND ($1 = domain OR right($1, length(domain) + 1) = '.' || domain) ORDER BY length(domain) DESC LIMIT 1",
    )
    .bind(domain)
    .fetch_optional(db)
    .await?)
}

/// The sender that invitations to staff can come from: a way out at a domain Amazon SES has verified, in an account that can write to anybody.
pub async fn invites_from(db: &mut PgConnection) -> Result<Option<String>> {
    let senders: Vec<String> =
        sqlx::query_scalar("SELECT settings ->> 'from' FROM messages.adapter WHERE kind = 'ses' AND channel = 'email' AND switched_on AND settings ->> 'from' IS NOT NULL ORDER BY id")
            .fetch_all(&mut *db)
            .await?;
    for from in senders {
        let Some(domain) = super::setup::domain_in(&from) else { continue };
        let good: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM messages.sending_domain WHERE ($1 = domain OR right($1, length(domain) + 1) = '.' || domain)
               AND (found -> 'identity' ->> 'verified')::bool AND (found -> 'account' ->> 'everyone')::bool AND (found -> 'account' ->> 'sending')::bool)",
        )
        .bind(domain)
        .fetch_one(&mut *db)
        .await?;
        if good {
            return Ok(Some(from));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_is_taken_however_it_was_copied() {
        for typed in ["tidewater.example", " Tidewater.Example. ", "https://www.tidewater.example/about", "hello@tidewater.example"] {
            assert_eq!(domain_of(typed).as_deref(), Some("tidewater.example"), "{typed}");
        }
        assert_eq!(domain_of("mail.tidewater.co.uk").as_deref(), Some("mail.tidewater.co.uk"));
        for bad in
            ["", "tidewater", "..", "a..b", "-a.example", "a-.example", "../updates/status", "tide water.example", "10.0.0.1", "t\u{ef}dewater.example", "a.b"]
        {
            assert_eq!(domain_of(bad), None, "{bad}");
        }
    }
}
