//! Links with which members store a card or bank account themselves, on the provider's own
//! page, when what they had cannot be moved.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ready;
use crate::address::Address;
use crate::app::App;
use crate::auth::{self, Caller};
use crate::billing::accounts::{begin_store, origin};
use crate::billing::agreements::{self, Wording};
use crate::billing::invoices::{self, hold};
use crate::billing::ledger::PAYER;
use crate::billing::pay_links;
use crate::billing::payments::send;
use crate::change::{Answer, Secret, audit, event};
use crate::db::{fixed, not_long};
use crate::developer::waiting;
use crate::error::{Error, Problem, Result};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewLinks {
    /// Payers to make a link for. Empty for everybody who has no way to pay that works.
    #[serde(default)]
    pub account_ids: Vec<Uuid>,
    /// `card` or `bank`.
    pub kind: String,
}

#[derive(Serialize, ToSchema)]
pub struct MethodLinkMade {
    pub account_id: Uuid,
    pub payer: Option<String>,
    pub email: Option<String>,
    /// Shown this once. Harbor keeps only what it takes to recognize it.
    pub url: Secret,
}

/// Make a link for each payer. A link replaces the ones made for them before, and works for 30 days.
#[utoipa::path(post, path = "/v1/clubs/{id}/method-links", operation_id = "makeMethodLinks", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = NewLinks,
    responses((status = 201, body = [MethodLinkMade]), (status = 422, body = Problem)))]
pub async fn create(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<NewLinks>,
) -> Result<(StatusCode, Json<Vec<MethodLinkMade>>)> {
    caller.need_at("billing.write", id)?;
    if !["card", "bank"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Choose a card or a bank account."));
    }
    let mut tx = app.pool.begin().await?;
    // Nobody named, so everybody whom the state of the club's payments lists for want of a card.
    let chosen = if body.account_ids.is_empty() { ready::need_another(&mut tx, id).await? } else { body.account_ids };
    let sql = format!(
        "SELECT a.id, {PAYER}, coalesce((SELECT value FROM people.person_contact WHERE person_id = a.person_id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1),
           (SELECT coalesce(bill_email, contact_email) FROM people.company WHERE id = a.company_id)) FROM billing.account a
         WHERE a.club_id = $1 AND a.id = ANY($2) ORDER BY 2, 1 LIMIT 5000"
    );
    let payers: Vec<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(fixed(sql)).bind(id).bind(&chosen).fetch_all(&mut *tx).await?;
    if payers.is_empty() {
        return Err(Error::invalid("account_ids", "Nobody here needs a link."));
    }
    let (origin, actor) = (origin(&app, &headers), caller.actor());
    let part = Uuid::now_v7();
    let mut out = Vec::with_capacity(payers.len());
    for (account_id, payer, email) in payers {
        let secret = auth::secret();
        sqlx::query("UPDATE billing.method_link SET expires_at = now() WHERE account_id = $1 AND what = 'store' AND expires_at > now()")
            .bind(account_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO billing.method_link (id, account_id, kind, secret_hash, expires_at, made_by) VALUES ($1, $2, $3, $4, now() + interval '30 days', $5)",
        )
        .bind(Uuid::now_v7())
        .bind(account_id)
        .bind(&body.kind)
        .bind(auth::hash(&secret))
        .bind(&actor)
        .execute(&mut *tx)
        .await?;
        let person: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(account_id).fetch_one(&mut *tx).await?;
        audit(&mut tx, &actor, "method_link.made", ("account", account_id), person, None, Some(json!({ "kind": body.kind, "part_of": part }))).await?;
        out.push(MethodLinkMade { account_id, payer, email, url: Secret(format!("{origin}/pay#{secret}")) });
    }
    audit(&mut tx, &actor, "method_links.made", ("club", id), None, None, Some(json!({ "count": out.len(), "kind": body.kind, "part_of": part }))).await?;
    event(&mut tx, &actor, "method_links.made", ("club", id), 1, json!({ "links": out.len() })).await?;
    tx.commit().await?;
    app.publish().await;
    Ok((StatusCode::CREATED, Json(out)))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LinkRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub kind: String,
    /// `made`, `opened`, `done` or `expired`.
    pub state: String,
    pub created_at: DateTime<Utc>,
    pub opened_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

/// Who has a link, and who has used it.
#[utoipa::path(get, path = "/v1/clubs/{id}/method-links", operation_id = "listMethodLinks", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = [LinkRow])))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<LinkRow>>> {
    caller.need_at("billing.read", id)?;
    let sql = format!(
        "SELECT * FROM (SELECT DISTINCT ON (l.account_id) l.id, l.account_id, a.person_id, {PAYER} AS payer, l.kind,
             CASE WHEN s.state = 'done' THEN 'done' WHEN l.expires_at < now() THEN 'expired' WHEN l.opened_at IS NOT NULL THEN 'opened' ELSE 'made' END AS state, l.created_at, l.opened_at, l.expires_at
           FROM billing.method_link l JOIN billing.account a ON a.id = l.account_id LEFT JOIN billing.method_setup s ON s.id = l.setup_id WHERE a.club_id = $1 AND l.what = 'store'
           ORDER BY l.account_id, s.state = 'done' DESC NULLS LAST, l.created_at DESC) x ORDER BY state = 'done', payer, id LIMIT 5000"
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(id).fetch_all(&app.pool).await?))
}

/// A link's secret. It is only ever sent in a body, because addresses end up in logs.
#[derive(Deserialize, ToSchema)]
pub struct LinkSecret {
    /// What follows the # in the link.
    pub secret: String,
}

#[derive(Deserialize, ToSchema)]
pub struct OpenLink {
    pub secret: String,
    /// The version of the words on the page, which the payer agrees to by going on. A link to pay what is owed has none.
    #[serde(default)]
    pub agreed: Option<String>,
}

/// What the page behind a link shows. It names the club and nobody else.
#[derive(Serialize, ToSchema)]
pub struct LinkPage {
    pub club: String,
    /// `store` to add a way to pay, or `pay` to pay what is due.
    pub what: String,
    pub kind: String,
    /// `new`, `asked`, `ready` once there is a page to go to, `failed` or `done`. For paying also
    /// `refused` when the bank said no and the page can be tried again, `on_its_way` while a payment has no answer yet, `closing` when the page was closed
    /// and it is not certain yet that nothing was paid on it, and `settled` when nothing is due.
    pub state: String,
    pub url: Option<Secret>,
    /// What the payer agrees to by going on: to store a way to pay, or to what comes after the first payment of a membership.
    pub words: Option<Wording>,
    /// What is due now, or what the page that is open asks for.
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
}

#[derive(FromRow)]
struct Behind {
    id: Uuid,
    account_id: Uuid,
    club: String,
    what: String,
    kind: String,
    state: Option<String>,
    url: Option<Secret>,
    stale: bool,
}

async fn behind(db: &mut PgConnection, secret: &str) -> Result<Behind> {
    sqlx::query_as(
        "SELECT l.id, l.account_id, c.name AS club, l.what, l.kind, s.state, s.url, coalesce(s.created_at < now() - interval '30 minutes', false) AS stale FROM billing.method_link l JOIN billing.account a ON a.id = l.account_id
         JOIN platform.club c ON c.id = a.club_id LEFT JOIN billing.method_setup s ON s.id = l.setup_id WHERE l.secret_hash = $1 AND (l.expires_at > now() OR s.state = 'done')",
    )
    .bind(auth::hash(secret))
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::not_found("link"))
}

async fn page(db: &mut PgConnection, secret: &str) -> Result<LinkPage> {
    let b = behind(db, secret).await?;
    if b.what == "pay" {
        let payer = invoices::payer(db, b.account_id).await?;
        let now = pay_links::shown(db, b.id, &payer).await?;
        return Ok(LinkPage {
            club: b.club,
            what: b.what,
            kind: b.kind,
            state: now.state.into(),
            url: now.url,
            words: waiting::words(db, b.id).await?,
            amount_minor: Some(now.amount_minor),
            currency: Some(now.currency),
        });
    }
    let words = Some(agreements::wording(&b.kind, &b.club));
    let state = b.state.unwrap_or_else(|| "new".into());
    Ok(LinkPage { club: b.club, what: b.what, kind: b.kind, state, url: b.url, words, amount_minor: None, currency: None })
}

/// Read a link. Whoever has it needs no sign in.
#[utoipa::path(post, path = "/v1/method-links/read", operation_id = "readMethodLink", tag = "Moving payments", security(()), request_body = LinkSecret, responses((status = 200, body = LinkPage), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, Json(body): Json<LinkSecret>) -> Result<Json<LinkPage>> {
    Ok(Json(page(&mut *app.pool.acquire().await?, &body.secret).await?))
}

/// Go to the provider's page from a link. Asking twice gives the same page while it is fresh.
#[utoipa::path(post, path = "/v1/method-links/open", operation_id = "openMethodLink", tag = "Moving payments", security(()), request_body = OpenLink,
    responses((status = 200, body = LinkPage), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn open(State(app): State<App>, from: Address, headers: HeaderMap, Json(OpenLink { secret, agreed }): Json<OpenLink>) -> Result<Answer> {
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    let link = behind(&mut tx, &secret).await?;
    let payer = hold(&mut tx, link.account_id).await?;
    // Read again now that nobody else can open it.
    let link = behind(&mut tx, &secret).await?;
    let mut ask = None;
    let origin = origin(&app, &headers);
    if link.what == "pay" {
        ask = pay_links::begin(&mut tx, &payer, link.id, &link.kind, &origin).await?;
        waiting::agree(&mut tx, link.id, agreed.as_deref(), &from, &headers).await?;
    } else if !matches!((link.state.as_deref(), link.stale), (Some("done"), _) | (Some("asked" | "ready"), false)) {
        let (setup, question) = begin_store(&mut tx, &payer, &link.kind, |_| format!("{origin}/pay")).await?;
        let by = agreements::Given {
            version: agreed.as_deref().unwrap_or_default(),
            how: "link",
            from: &from,
            headers: &headers,
            by: json!({ "kind": "link", "id": link.id, "name": "The payer" }),
        };
        agreements::keep(&mut tx, &payer, setup, &link.kind, by).await?;
        sqlx::query("UPDATE billing.method_link SET setup_id = $2, opened_at = coalesce(opened_at, now()) WHERE id = $1")
            .bind(link.id)
            .bind(setup)
            .execute(&mut *tx)
            .await?;
        ask = Some(question);
    }
    tx.commit().await?;
    if let Some(ask) = ask {
        send(&app, ask).await?;
    }
    let shown = page(&mut *app.pool.acquire().await?, &secret).await?;
    Answer::unversioned(StatusCode::OK, &shown)
}

/// Say that the payer is back from the provider's page. What came of it is asked at the provider.
#[utoipa::path(post, path = "/v1/method-links/back", operation_id = "backFromMethodLink", tag = "Moving payments", security(()), request_body = LinkSecret,
    responses((status = 200, body = LinkPage), (status = 404, body = Problem)))]
pub async fn back(State(app): State<App>, Json(LinkSecret { secret }): Json<LinkSecret>) -> Result<Answer> {
    let link = behind(&mut *app.pool.acquire().await?, &secret).await?;
    if link.what == "pay" {
        pay_links::back(&app, link.account_id).await?;
    }
    let shown = page(&mut *app.pool.acquire().await?, &secret).await?;
    Answer::unversioned(StatusCode::OK, &shown)
}
