//! The company directories staff sign in with, as an administrator sets them up.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{self, Answer, Begin, audit, event};
use crate::directory::{self, Question};
use crate::error::{Error, Problem, Result, Sent};
use crate::{regions, signin};

#[derive(Serialize, FromRow, ToSchema)]
pub struct GroupRule {
    pub id: Uuid,
    /// The group as the directory sends it.
    pub group_value: String,
    /// What people call it.
    pub label: String,
    pub role_id: Uuid,
    pub role: String,
    /// Null is every club.
    pub clubs: Option<Vec<Uuid>>,
    /// The region it is over. `clubs` is empty then.
    pub region_id: Option<Uuid>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ProviderRow {
    pub id: Uuid,
    /// `microsoft`, `okta`, `google` or `openid`.
    pub kind: String,
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub address: String,
    pub domains: Vec<String>,
    pub groups_claim: Option<String>,
    pub proof_claim: Option<String>,
    pub proof_values: Vec<String>,
    /// `checking`, `problem`, `checked` when it can be tried, `tried` when it can be switched on, or `on`.
    pub state: String,
    pub problem: Option<String>,
    pub tried_at: Option<DateTime<Utc>>,
    /// What came back the last time it was tried.
    #[schema(value_type = Option<Object>)]
    pub trial: Option<Value>,
    pub on_at: Option<DateTime<Utc>>,
    /// People who sign in this way.
    pub people: i64,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct Provider {
    #[serde(flatten)]
    pub row: ProviderRow,
    /// The address to give the provider, exactly.
    pub return_address: String,
    pub groups: Vec<GroupRule>,
}

const ROW: &str = "SELECT p.id, p.kind, p.name, p.issuer, p.client_id, p.address, p.domains, p.groups_claim, p.proof_claim, p.proof_values,
    CASE WHEN p.on_at IS NOT NULL THEN 'on' WHEN p.asked IS NOT NULL THEN 'checking' WHEN p.checked_at IS NULL THEN 'problem'
      WHEN p.tried_at IS NOT NULL THEN 'tried' ELSE 'checked' END AS state,
    p.problem, p.tried_at, p.trial, p.on_at, (SELECT count(DISTINCT staff_user_id) FROM platform.staff_identity WHERE provider_id = p.id) AS people, p.version
    FROM platform.sign_in_provider p WHERE p.removed_at IS NULL";

async fn whole(app: &App, db: &mut PgConnection, row: ProviderRow) -> Result<Provider> {
    let groups = sqlx::query_as(
        "SELECT g.id, g.group_value, g.label, g.role_id, r.name AS role, g.clubs, g.region_id FROM (
           SELECT id, provider_id, group_value, label, role_id, clubs, NULL::uuid AS region_id FROM platform.group_rule
           UNION ALL SELECT id, provider_id, group_value, label, role_id, '{}', region_id FROM platform.group_over) g JOIN platform.role r ON r.id = g.role_id
         WHERE g.provider_id = $1 ORDER BY lower(COALESCE(NULLIF(g.label, ''), g.group_value)), r.name, g.region_id NULLS FIRST",
    )
    .bind(row.id)
    .fetch_all(db)
    .await?;
    Ok(Provider { return_address: format!("{}/sign-in", signin::back_at(app, &row.address)), groups, row })
}

async fn one(app: &App, db: &mut PgConnection, id: Uuid) -> Result<Provider> {
    let row = sqlx::query_as(crate::db::fixed(format!("{ROW} AND p.id = $1"))).bind(id).fetch_optional(&mut *db).await?;
    whole(app, db, row.ok_or_else(|| Error::not_found("provider"))?).await
}

/// Reads the answers that have come in since.
pub async fn settle(app: &App) -> Result<()> {
    let waiting: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(
        "SELECT id, asked, updated_at < now() - interval '2 minutes' FROM platform.sign_in_provider WHERE asked IS NOT NULL AND removed_at IS NULL",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, asked, late) in waiting {
        let answer = match directory::answer_to(&app.files, asked).await? {
            Some(a) => a,
            None if late => directory::Answer {
                trouble: Some(directory::Trouble {
                    kind: directory::TroubleKind::Unreachable,
                    text: "The check did not finish. Save it again to repeat it.".into(),
                    after: None,
                }),
                ..Default::default()
            },
            None => continue,
        };
        let good = answer.trouble.is_none();
        sqlx::query(
            "UPDATE platform.sign_in_provider SET asked = NULL, problem = $3, checked_at = CASE WHEN $4 THEN now() ELSE checked_at END,
               authorize_url = COALESCE($5, authorize_url), scopes = COALESCE($6, scopes) WHERE id = $1 AND asked = $2",
        )
        .bind(id)
        .bind(asked)
        .bind(answer.trouble.map(|t| t.text))
        .bind(good)
        .bind(answer.authorize_url)
        .bind(answer.scopes)
        .execute(&app.pool)
        .await?;
        directory::forget_answer(&app.files, asked).await?;
    }
    Ok(())
}

/// The company directories that are set up here.
#[utoipa::path(get, path = "/v1/sign-in/providers", operation_id = "listProviders", tag = "Administration", responses((status = 200, body = [Provider])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Provider>>> {
    caller.need("settings.manage")?;
    settle(&app).await?;
    let mut db = app.pool.acquire().await?;
    let rows: Vec<ProviderRow> = sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY p.created_at, p.id"))).fetch_all(&mut *db).await?;
    let mut all = Vec::with_capacity(rows.len());
    for row in rows {
        all.push(whole(&app, &mut db, row).await?);
    }
    Ok(Json(all))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ProviderProof {
    /// `amr` or `acr`, whichever the provider sends.
    pub claim: String,
    /// Any one of these is enough.
    pub values: Vec<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewProvider {
    pub kind: String,
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    /// Kept encrypted where only the sign-in function can read it, and never shown again.
    #[serde(skip_serializing)]
    pub client_secret: String,
    /// The address people open Harbor at.
    pub address: String,
    /// The email domains people may have.
    pub domains: Vec<String>,
    pub groups_claim: Option<String>,
    /// Proof of a second step to insist on.
    pub proof: Option<ProviderProof>,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
pub struct ProviderChange {
    pub name: Option<String>,
    /// Only until it has been checked once.
    pub issuer: Option<String>,
    pub client_id: Option<String>,
    #[serde(skip_serializing)]
    pub client_secret: Option<String>,
    pub address: Option<String>,
    pub domains: Option<Vec<String>>,
    /// Empty for no groups.
    pub groups_claim: Option<String>,
    /// An empty claim asks for no proof.
    pub proof: Option<ProviderProof>,
}

fn admin(caller: &Caller) -> Result<()> {
    caller.need("settings.manage")?;
    caller.person()?;
    caller.just_proved()
}

fn clean(field: &str, text: &str, what: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 500 || text.chars().any(char::is_control) { Err(Error::invalid(field, what)) } else { Ok(text.into()) }
}

fn issuer(kind: &str, given: &str) -> Result<String> {
    let given = clean("issuer", given, "Give the issuer.")?;
    let shared = ["/common", "/organizations", "/consumers"].iter().any(|t| given.contains(t));
    match kind {
        "google" => Ok("https://accounts.google.com".into()),
        // Those answer for every company in the world.
        "microsoft" if shared => Err(Error::invalid("issuer", "Use your own directory's tenant ID, and not common or organizations.")),
        "microsoft" if !given.starts_with("https://login.microsoftonline.") || !given.ends_with("/v2.0") => {
            Err(Error::invalid("issuer", "It looks like https://login.microsoftonline.com/ then your tenant ID and /v2.0."))
        }
        _ => Ok(given),
    }
}

fn domains(given: &[String]) -> Result<Vec<String>> {
    let mut all: Vec<String> = given.iter().map(|d| d.trim().trim_start_matches('@').to_lowercase()).filter(|d| !d.is_empty()).collect();
    all.sort();
    all.dedup();
    let good = |d: &String| d.contains('.') && d.len() < 254 && d.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-');
    if all.is_empty() || !all.iter().all(good) {
        return Err(Error::invalid("domains", "Name the email domains people have, such as example.com."));
    }
    Ok(all)
}

fn proof(given: Option<&ProviderProof>) -> Result<(Option<String>, Vec<String>)> {
    let Some(p) = given.filter(|p| !p.claim.is_empty()) else { return Ok((None, Vec::new())) };
    let values: Vec<String> = p.values.iter().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
    if !["amr", "acr"].contains(&p.claim.as_str()) || values.is_empty() {
        return Err(Error::invalid("proof", "Choose amr or acr, and at least one value to accept."));
    }
    Ok((Some(p.claim.clone()), values))
}

fn unique(e: sqlx::Error) -> Error {
    match e.as_database_error() {
        Some(d) if d.is_unique_violation() => Error::conflict("This provider is already set up with that client ID."),
        _ => e.into(),
    }
}

/// Seals a secret, making the install's key first when this is the first one ever.
pub(crate) async fn seal(app: &App, provider: Uuid, secret: &str) -> Result<String> {
    let secret = clean("client_secret", secret, "Paste the client secret.")?;
    when_ready(|| directory::seal(&app.files, app.team_id(), provider, &secret), || app.ask(Uuid::now_v7(), Question::Ready)).await
}

/// Seals something, and wakes whoever makes the key for it when there is none yet.
pub(crate) async fn when_ready<S, W>(seal: impl Fn() -> S, wake: impl Fn() -> W) -> Result<String>
where
    S: Future<Output = anyhow::Result<Option<String>>>,
    W: Future<Output = Result<()>>,
{
    for tries in 0..25 {
        if let Some(sealed) = seal().await? {
            return Ok(sealed);
        }
        if tries == 0 {
            wake().await?;
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }
    Err(Error::because(503, "not_ready", "Harbor is still getting ready to keep secrets. Try again in a minute. Nothing was saved."))
}

/// Set a provider up. It is checked at once, and nobody else sees it yet.
#[utoipa::path(post, path = "/v1/sign-in/providers", operation_id = "addProvider", tag = "Administration", request_body = NewProvider,
    responses((status = 201, body = Provider), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewProvider>) -> Result<Answer> {
    admin(&caller)?;
    let Json(body) = body?;
    if !["microsoft", "okta", "google", "openid"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Choose microsoft, okta, google or openid."));
    }
    let name = clean("name", &body.name, "Give it the name people should see on the button.")?;
    let issuer = issuer(&body.kind, &body.issuer)?;
    let client_id = clean("client_id", &body.client_id, "Paste the client ID.")?;
    let address = signin::own_origin(&app, &body.address)?;
    let domains = domains(&body.domains)?;
    let (proof_claim, proof_values) = proof(body.proof.as_ref())?;
    let groups_claim = body.groups_claim.as_deref().map(str::trim).filter(|g| !g.is_empty() && body.kind != "google");
    let (id, asked) = (Uuid::now_v7(), Uuid::now_v7());
    let sealed = seal(&app, id, &body.client_secret).await?;
    // The secret is not part of what is compared for a repeat, not even as a fingerprint.
    let mut c = match change::begin(&app, &caller, &headers, &body, "addProvider").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains, groups_claim, proof_claim, proof_values, asked)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(&body.kind)
    .bind(&name)
    .bind(&issuer)
    .bind(&client_id)
    .bind(&address)
    .bind(&domains)
    .bind(groups_claim)
    .bind(&proof_claim)
    .bind(&proof_values)
    .bind(asked)
    .execute(&mut *c.tx)
    .await
    .map_err(unique)?;
    let after = json!({ "name": name, "kind": body.kind, "issuer": issuer, "client_id": client_id, "domains": domains });
    audit(&mut c.tx, &caller.actor(), "provider.added", ("sign_in_provider", id), None, None, Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "sign_in.provider_added", ("sign_in_provider", id), 1, json!({})).await?;
    let made = one(&app, &mut c.tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    let answer = c.finish(&app, answer).await?;
    app.ask(asked, Question::Check { provider: id, kind: body.kind, issuer, client_id, secret: Some(sealed) }).await?;
    Ok(answer)
}

/// Change how a provider is set up. What decides who gets in has to be tried again before it is on.
#[utoipa::path(patch, path = "/v1/sign-in/providers/{id}", operation_id = "changeProvider", tag = "Administration", request_body = ProviderChange,
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), responses((status = 200, body = Provider), (status = 412, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ProviderChange>) -> Result<Answer> {
    admin(&caller)?;
    let Json(body) = body?;
    // Anything else could point the directory at people of someone else's choosing.
    let more = [&body.name, &body.issuer, &body.client_id, &body.address, &body.groups_claim].iter().any(|f| f.is_some());
    if caller.in_an_emergency() && (more || body.domains.is_some() || body.proof.is_some()) {
        return Err(Error::because(403, "emergency", "The emergency sign in can only paste a new client secret here."));
    }
    settle(&app).await?;
    let expected = change::expected_version(&headers)?;
    let sealed = match body.client_secret.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(secret) => Some(seal(&app, id, secret).await?),
        None => None,
    };
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body, expected, sealed.is_some()), "changeProvider").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    auth::knows_regions(&mut c.tx).await?;
    sqlx::query("SELECT 1 FROM platform.sign_in_provider WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *c.tx).await?;
    let was = one(&app, &mut c.tx, id).await?.row;
    if was.version != expected {
        return Err(Error::stale());
    }
    let (ever_checked,): (bool,) =
        sqlx::query_as("SELECT checked_at IS NOT NULL FROM platform.sign_in_provider WHERE id = $1").bind(id).fetch_one(&mut *c.tx).await?;
    let new_issuer = body.issuer.as_deref().map(|i| issuer(&was.kind, i)).transpose()?.unwrap_or_else(|| was.issuer.clone());
    if new_issuer != was.issuer && ever_checked {
        // The people and invitations of this provider would become someone else's to answer for.
        return Err(Error::conflict("A provider that has been checked keeps its issuer. Add the other one as a new provider."));
    }
    let name = body.name.as_deref().map(|n| clean("name", n, "Give it a name.")).transpose()?.unwrap_or_else(|| was.name.clone());
    let client_id = body.client_id.as_deref().map(|n| clean("client_id", n, "Paste the client ID.")).transpose()?.unwrap_or_else(|| was.client_id.clone());
    let address = body.address.as_deref().map(|a| signin::own_origin(&app, a)).transpose()?.unwrap_or_else(|| was.address.clone());
    let new_domains = body.domains.as_deref().map(domains).transpose()?.unwrap_or_else(|| was.domains.clone());
    let groups_claim = match body.groups_claim.as_deref().map(str::trim) {
        None => was.groups_claim.clone(),
        Some(g) => Some(g.to_string()).filter(|g| !g.is_empty() && was.kind != "google"),
    };
    let (proof_claim, proof_values) = match &body.proof {
        None => (was.proof_claim.clone(), was.proof_values.clone()),
        given => proof(given.as_ref())?,
    };
    let look_up = new_issuer != was.issuer || client_id != was.client_id || sealed.is_some() || was.state == "problem" || was.problem.is_some();
    // A new secret alone keeps it on: an old one runs out, and people still have to come in.
    let try_again = new_issuer != was.issuer
        || client_id != was.client_id
        || address != was.address
        || groups_claim != was.groups_claim
        || (&proof_claim, &proof_values) != (&was.proof_claim, &was.proof_values);
    if try_again && was.on_at.is_some() {
        way_left(&app, &mut c.tx, id).await?;
    }
    let asked = look_up.then(Uuid::now_v7);
    sqlx::query(
        "UPDATE platform.sign_in_provider SET name = $2, issuer = $3, client_id = $4, address = $5, domains = $6, groups_claim = $7, proof_claim = $8, proof_values = $9,
           asked = COALESCE($10, asked), problem = CASE WHEN $10 IS NULL THEN problem END,
           tried_at = CASE WHEN $11 THEN NULL ELSE tried_at END, on_at = CASE WHEN $11 THEN NULL ELSE on_at END, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&name)
    .bind(&new_issuer)
    .bind(&client_id)
    .bind(&address)
    .bind(&new_domains)
    .bind(&groups_claim)
    .bind(&proof_claim)
    .bind(&proof_values)
    .bind(asked)
    .bind(try_again)
    .execute(&mut *c.tx)
    .await
    .map_err(unique)?;
    if try_again && was.on_at.is_some() {
        end_sessions(&mut c.tx, id).await?;
    }
    let before = json!({ "name": was.name, "client_id": was.client_id, "address": was.address, "domains": was.domains, "groups_claim": was.groups_claim, "proof": was.proof_values });
    let after = json!({ "name": name, "client_id": client_id, "address": address, "domains": new_domains, "groups_claim": groups_claim, "proof": proof_values, "new_secret": sealed.is_some() });
    audit(&mut c.tx, &caller.actor(), "provider.changed", ("sign_in_provider", id), None, Some(before), Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "sign_in.provider_changed", ("sign_in_provider", id), expected + 1, json!({})).await?;
    let now = one(&app, &mut c.tx, id).await?;
    let answer = Answer::new(StatusCode::OK, expected + 1, &now)?;
    let answer = c.finish(&app, answer).await?;
    if let Some(asked) = asked {
        app.ask(asked, Question::Check { provider: id, kind: was.kind, issuer: new_issuer, client_id, secret: sealed }).await?;
    }
    Ok(answer)
}

/// Refuses to take away the last way an administrator has in.
async fn way_left(app: &App, db: &mut PgConnection, without: Uuid) -> Result<()> {
    if app.sign_in.links {
        return Ok(());
    }
    // Two providers switched off at once must not each count on the other.
    auth::hold_administrators(db).await?;
    let (left,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.administrator a JOIN platform.staff_identity i ON i.staff_user_id = a.id
           LEFT JOIN platform.sign_in_provider p ON p.id = i.provider_id WHERE (i.provider_id IS NULL AND $2) OR (p.on_at IS NOT NULL AND p.id <> $1))",
    )
    .bind(without)
    .bind(app.sign_in.password.is_some())
    .fetch_one(db)
    .await?;
    if left { Ok(()) } else { Err(Error::conflict("No administrator could sign in any more. Give one of them another way in first.")) }
}

async fn end_sessions(db: &mut PgConnection, provider: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE platform.staff_session s SET ended_at = now() FROM platform.staff_identity i WHERE i.id = s.identity_id AND i.provider_id = $1 AND s.ended_at IS NULL",
    )
    .bind(provider)
    .execute(db)
    .await?;
    Ok(())
}

async fn switch(app: App, caller: Caller, id: Uuid, headers: HeaderMap, action: &str) -> Result<Answer> {
    admin(&caller)?;
    settle(&app).await?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, action), "switchProvider").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    sqlx::query("SELECT 1 FROM platform.sign_in_provider WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *c.tx).await?;
    let was = one(&app, &mut c.tx, id).await?;
    let sql = match action {
        "provider.on" => {
            if was.row.on_at.is_some() {
                return Answer::new(StatusCode::OK, was.row.version, &was);
            }
            if was.row.state != "tried" {
                return Err(Error::conflict("Try it first. It can be switched on once it has signed you in."));
            }
            "UPDATE platform.sign_in_provider SET on_at = now(), version = version + 1, updated_at = now() WHERE id = $1"
        }
        _ => {
            if was.row.on_at.is_some() {
                way_left(&app, &mut c.tx, id).await?;
                end_sessions(&mut c.tx, id).await?;
            }
            if action == "provider.off" {
                "UPDATE platform.sign_in_provider SET on_at = NULL, version = version + 1, updated_at = now() WHERE id = $1"
            } else {
                "UPDATE platform.sign_in_provider SET on_at = NULL, asked = NULL, removed_at = now(), version = version + 1, updated_at = now() WHERE id = $1"
            }
        }
    };
    sqlx::query(sql).bind(id).execute(&mut *c.tx).await?;
    audit(&mut c.tx, &caller.actor(), action, ("sign_in_provider", id), None, None, Some(json!({ "name": was.row.name }))).await?;
    event(&mut c.tx, &caller.actor(), &format!("sign_in.{}", action.replace('.', "_")), ("sign_in_provider", id), was.row.version + 1, json!({})).await?;
    if action == "provider.removed" {
        sqlx::query("DELETE FROM platform.group_rule WHERE provider_id = $1").bind(id).execute(&mut *c.tx).await?;
        let answer = c.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await?;
        app.ask(Uuid::now_v7(), Question::Forget { provider: id }).await?;
        return Ok(answer);
    }
    let now = one(&app, &mut c.tx, id).await?;
    let answer = Answer::new(StatusCode::OK, now.row.version, &now)?;
    c.finish(&app, answer).await
}

/// Put it on the sign-in page. It has to have signed an administrator in first.
#[utoipa::path(post, path = "/v1/sign-in/providers/{id}/on", operation_id = "switchProviderOn", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200, body = Provider), (status = 409, body = Problem)))]
pub async fn on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    switch(app, caller, id, headers, "provider.on").await
}

/// Take it off the sign-in page, and sign everyone out who came in with it.
#[utoipa::path(post, path = "/v1/sign-in/providers/{id}/off", operation_id = "switchProviderOff", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200, body = Provider), (status = 409, body = Problem)))]
pub async fn off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    switch(app, caller, id, headers, "provider.off").await
}

/// Remove a provider and throw its secret away.
#[utoipa::path(delete, path = "/v1/sign-in/providers/{id}", operation_id = "removeProvider", tag = "Administration", params(("id" = Uuid, Path)),
    responses((status = 200), (status = 409, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    switch(app, caller, id, headers, "provider.removed").await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewGroupRule {
    /// The group exactly as the directory sends it: a name, or an id for Microsoft.
    pub group_value: String,
    #[serde(default)]
    pub label: String,
    pub role_id: Uuid,
    /// Left out for every club. An empty list with a region.
    pub clubs: Option<Vec<Uuid>>,
    /// The region the role is over, in place of clubs.
    #[serde(default)]
    pub region_id: Option<Uuid>,
}

/// Give everyone in a directory group a role.
#[utoipa::path(post, path = "/v1/sign-in/providers/{id}/groups", operation_id = "addGroupRule", tag = "Administration", request_body = NewGroupRule,
    params(("id" = Uuid, Path)), responses((status = 201, body = Provider), (status = 403, body = Problem)))]
pub async fn add_group(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewGroupRule>) -> Result<Answer> {
    admin(&caller)?;
    caller.need("staff.manage")?;
    let Json(body) = body?;
    let group = clean("group_value", &body.group_value, "Give the group as the directory sends it.")?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, &body), "addGroupRule").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    let was = one(&app, &mut c.tx, id).await?;
    if was.row.kind == "google" {
        return Err(Error::conflict("Google does not send groups. Give roles to people one by one under Staff."));
    }
    auth::hold_regions(&mut c.tx, false).await?;
    auth::knows_regions(&mut c.tx).await?;
    let over = match body.region_id {
        Some(_) if body.clubs.as_ref().is_none_or(|c| !c.is_empty()) => {
            return Err(Error::invalid("clubs", "A role over a region takes an empty list of clubs."));
        }
        Some(region) => Some(regions::clubs(&mut c.tx, region, "region_id").await?),
        None => None,
    };
    let role = crate::staff::may_hand_out(&mut c.tx, &caller, body.role_id, over.as_deref().or(body.clubs.as_deref())).await?;
    let insert = match body.region_id {
        Some(region) => sqlx::query("INSERT INTO platform.group_over (provider_id, group_value, label, role_id, region_id) VALUES ($1, $2, $3, $4, $5)")
            .bind(id)
            .bind(&group)
            .bind(body.label.trim())
            .bind(body.role_id)
            .bind(region),
        None => sqlx::query("INSERT INTO platform.group_rule (provider_id, group_value, label, role_id, clubs) VALUES ($1, $2, $3, $4, $5)")
            .bind(id)
            .bind(&group)
            .bind(body.label.trim())
            .bind(body.role_id)
            .bind(&body.clubs),
    };
    insert.execute(&mut *c.tx).await.map_err(|e| match e.as_database_error() {
        Some(d) if d.is_unique_violation() => Error::conflict("That group already gives this role."),
        Some(d) if d.is_check_violation() => Error::invalid("clubs", "Choose at least one club, or every club."),
        _ => e.into(),
    })?;
    let after =
        json!({ "group": group, "label": body.label.trim(), "role": role, "clubs": body.clubs, "region": regions::name(&mut c.tx, body.region_id).await? });
    audit(&mut c.tx, &caller.actor(), "group_rule.added", ("sign_in_provider", id), None, None, Some(after)).await?;
    event(&mut c.tx, &caller.actor(), "sign_in.group_rule_added", ("sign_in_provider", id), was.row.version, json!({ "role_id": body.role_id })).await?;
    let now = one(&app, &mut c.tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, now.row.version, &now)?;
    c.finish(&app, answer).await
}

/// Stop a group from giving a role. It takes effect at once.
#[utoipa::path(delete, path = "/v1/sign-in/providers/{id}/groups/{rule}", operation_id = "removeGroupRule", tag = "Administration",
    params(("id" = Uuid, Path), ("rule" = Uuid, Path)), responses((status = 200, body = Provider), (status = 404, body = Problem)))]
pub async fn remove_group(State(app): State<App>, caller: Caller, Path((id, rule)): Path<(Uuid, Uuid)>, headers: HeaderMap) -> Result<Answer> {
    admin(&caller)?;
    caller.need("staff.manage")?;
    let mut c = match change::begin(&app, &caller, &headers, &(id, rule), "removeGroupRule").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    auth::hold_regions(&mut c.tx, false).await?;
    auth::knows_regions(&mut c.tx).await?;
    let was: Option<(String, Uuid, Option<Vec<Uuid>>, Option<Uuid>)> = sqlx::query_as(
        "WITH named AS (DELETE FROM platform.group_rule WHERE id = $1 AND provider_id = $2 RETURNING group_value, role_id, clubs),
           over AS (DELETE FROM platform.group_over WHERE id = $1 AND provider_id = $2 RETURNING group_value, role_id, region_id)
         SELECT group_value, role_id, clubs, NULL::uuid FROM named UNION ALL SELECT group_value, role_id, platform.region_clubs(region_id), region_id FROM over",
    )
    .bind(rule)
    .bind(id)
    .fetch_optional(&mut *c.tx)
    .await?;
    let (group, role_id, clubs, region) = was.ok_or_else(|| Error::not_found("group rule"))?;
    let role = crate::staff::may_hand_out(&mut c.tx, &caller, role_id, clubs.as_deref()).await?;
    let clubs = if region.is_some() { Some(vec![]) } else { clubs };
    let region = regions::name(&mut c.tx, region).await?;
    audit(
        &mut c.tx,
        &caller.actor(),
        "group_rule.removed",
        ("sign_in_provider", id),
        None,
        Some(json!({ "group": group, "role": role, "clubs": clubs, "region": region })),
        None,
    )
    .await?;
    let now = one(&app, &mut c.tx, id).await?;
    event(&mut c.tx, &caller.actor(), "sign_in.group_rule_removed", ("sign_in_provider", id), now.row.version, json!({ "role_id": role_id })).await?;
    let answer = Answer::new(StatusCode::OK, now.row.version, &now)?;
    c.finish(&app, answer).await
}
