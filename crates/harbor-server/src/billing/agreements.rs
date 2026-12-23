//! What payers agreed to before a card or bank account was stored: the words as they saw them,
//! when, and from where. A bank asks for it when a debit is said to be unauthorized.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::paying::agree;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::invoices::Payer;
use crate::address::Address;
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// The words a payer reads before a way to pay is stored.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Wording {
    /// Sent back to say that the payer agreed to these words and no others.
    pub version: String,
    pub text: String,
}

pub(crate) fn wording(kind: &str, club: &str) -> Wording {
    Wording { version: agree::VERSION.into(), text: agree::words(kind, club) }
}

/// What the browser says it is, as far as it is worth keeping.
pub(crate) fn browser(headers: &HeaderMap) -> Option<String> {
    headers.get("user-agent").and_then(|v| v.to_str().ok()).map(|v| v.chars().take(300).collect())
}

/// Somebody agreeing, and how Harbor knows.
pub(crate) struct Given<'a> {
    pub version: &'a str,
    /// `link` or `desk`.
    pub how: &'a str,
    pub from: &'a Address,
    pub headers: &'a HeaderMap,
    pub by: Value,
}

/// Keeps what a payer agreed to, before the provider's page is opened.
pub(crate) async fn keep(tx: &mut PgConnection, payer: &Payer, setup: Uuid, kind: &str, given: Given<'_>) -> Result<()> {
    if given.version != agree::VERSION {
        return Err(Error::invalid("agreed", "The words have changed since. Read them again."));
    }
    let club: String = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(payer.club_id).fetch_one(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO billing.agreement (id, account_id, setup_id, kind, how, words_version, words, came_from, browser, recorded_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(payer.id)
    .bind(setup)
    .bind(kind)
    .bind(given.how)
    .bind(given.version)
    .bind(agree::words(kind, &club))
    .bind(given.from.known())
    .bind(browser(given.headers))
    .bind(given.by)
    .execute(tx)
    .await?;
    Ok(())
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct GivenAgreement {
    /// The way to pay it was for. Empty when the payer never finished storing one.
    pub method_id: Option<Uuid>,
    pub kind: String,
    pub label: Option<String>,
    /// `link` when the payer agreed on the page of a link, `desk` when they were there and staff
    /// recorded it, or `brought` when another system knew of it.
    pub how: String,
    pub agreed_on: NaiveDate,
    pub agreed_at: Option<DateTime<Utc>>,
    /// Exactly what they read. Another system's words stay there.
    pub words: Option<String>,
    pub words_version: Option<String>,
    /// The address the request came from, as Harbor saw it. Never one the caller wrote.
    pub came_from: Option<String>,
    pub browser: Option<String>,
    pub recorded_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Agreements {
    pub payer: Option<String>,
    /// What the payer has to read before a card is stored now.
    pub card: Wording,
    /// What the payer has to read before a bank account is stored now.
    pub bank: Wording,
    pub agreements: Vec<GivenAgreement>,
}

/// What a payer agreed to, newest first, and the words for a new agreement.
#[utoipa::path(get, path = "/v1/billing/accounts/{id}/agreements", operation_id = "listAgreements", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = Agreements), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Agreements>> {
    caller.need_any(&["billing.read"])?;
    let sql = format!("SELECT c.id, c.name, {} FROM billing.account a JOIN platform.club c ON c.id = a.club_id WHERE a.id = $1", super::ledger::PAYER);
    let row: Option<(Uuid, String, Option<String>)> = sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_optional(&app.pool).await?;
    let (club, name, payer) = row.ok_or_else(|| Error::not_found("account"))?;
    caller.need_of("billing.read", club, "account")?;
    let agreements = sqlx::query_as(
        "SELECT g.method_id, g.kind, m.label, g.how, (g.agreed_at AT TIME ZONE c.time_zone)::date AS agreed_on, g.agreed_at, g.words, g.words_version, g.came_from, g.browser, g.recorded_by ->> 'name' AS recorded_by
         FROM billing.agreement g JOIN billing.account a ON a.id = g.account_id JOIN platform.club c ON c.id = a.club_id LEFT JOIN billing.payment_method m ON m.id = g.method_id WHERE g.account_id = $1
         UNION ALL SELECT m.id, m.kind, m.label, 'brought', m.agreed_on, NULL, NULL, NULL, NULL, NULL, NULL FROM billing.payment_method m WHERE m.account_id = $1 AND m.agreed_on IS NOT NULL
         ORDER BY agreed_on DESC, agreed_at DESC NULLS LAST LIMIT 200",
    )
    .bind(id)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(Agreements { payer, card: wording("card", &name), bank: wording("bank", &name), agreements }))
}
