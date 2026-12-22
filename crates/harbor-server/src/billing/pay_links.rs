//! Links with which a payer pays what is due by themselves, on the provider's own page. While
//! such a page is open nothing else is charged, so the same money is never taken twice.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::accounts::{origin, provider_for};
use super::invoices::{Payer, hold};
use super::payments::{self, NOT_OURS, Payment, question, send};
use super::provider::{About, Ask, Notice, Outcome, PayPage, What, sign_demo_notice};
use super::settings;
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, Secret, audit, event};
use crate::error::{Error, Problem, Result};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPayLink {
    /// `card` or `bank`.
    pub kind: String,
}

#[derive(Serialize, ToSchema)]
pub struct PayLinkMade {
    /// Shown this once. Harbor keeps only what it takes to recognize it.
    pub url: Secret,
    /// What is due now. Whoever opens the link pays what is due then.
    pub amount_minor: i64,
    pub currency: String,
    pub expires_at: DateTime<Utc>,
}

/// Make a link with which a payer pays what is due. It replaces the one made before, and works for 30 days.
#[utoipa::path(post, path = "/v1/billing/accounts/{id}/pay-link", operation_id = "makePayLink", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewPayLink,
    responses((status = 201, body = PayLinkMade), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewPayLink>) -> Result<Answer> {
    caller.need("billing.write")?;
    if !["card", "bank"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Choose a card or a bank account."));
    }
    let mut tx = app.pool.begin().await?;
    let payer = hold(&mut tx, id).await?;
    caller.need_at("billing.write", payer.club_id)?;
    if !payments::may_charge(&mut tx, id).await? {
        return Err(Error::conflict(NOT_OURS));
    }
    provider_for(&mut tx, payer.club_id, &body.kind).await?;
    let amount_minor = due(&mut tx, &payer).await?;
    if amount_minor <= 0 {
        return Err(Error::conflict("Nothing is due, so there is nothing to pay."));
    }
    sqlx::query("UPDATE billing.method_link SET expires_at = now() WHERE account_id = $1 AND what = 'pay' AND expires_at > now()")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let secret = auth::secret();
    let expires_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO billing.method_link (id, account_id, what, kind, secret_hash, expires_at, made_by) VALUES ($1, $2, 'pay', $3, $4, now() + interval '30 days', $5) RETURNING expires_at",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(&body.kind)
    .bind(auth::hash(&secret))
    .bind(caller.actor())
    .fetch_one(&mut *tx)
    .await?;
    audit(&mut tx, &caller.actor(), "pay_link.made", ("account", id), payer.person_id, None, Some(json!({ "kind": body.kind }))).await?;
    event(&mut tx, &caller.actor(), "pay_link.made", ("account", id), 1, json!({})).await?;
    tx.commit().await?;
    app.publish().await;
    let url = Secret(format!("{}/pay#{secret}", origin(&app, &headers)));
    Answer::unversioned(StatusCode::CREATED, &PayLinkMade { url, amount_minor, currency: payer.currency, expires_at })
}

/// What a payer owes today, as the steps of a debt count it, less the credit they have.
async fn due(db: &mut PgConnection, payer: &Payer) -> Result<i64> {
    let club = settings::club(&mut *db, payer.club_id).await?;
    let sql = "SELECT greatest(0, billing.overdue($1, $2::date + 1) + coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'credit'), 0))::bigint";
    Ok(sqlx::query_scalar(sql).bind(payer.id).bind(club.today).fetch_one(db).await?)
}

/// What stands between a payer and paying.
#[derive(FromRow)]
struct Open {
    id: Uuid,
    amount_minor: i64,
    cause: String,
    state: String,
    url: Option<Secret>,
    created_at: DateTime<Utc>,
}

async fn open(db: &mut PgConnection, account: Uuid) -> Result<Option<Open>> {
    Ok(sqlx::query_as(
        "SELECT p.id, p.amount_minor, p.cause, p.state, l.url, p.created_at FROM billing.payment p LEFT JOIN billing.method_link l ON l.payment_id = p.id
         WHERE p.account_id = $1 AND p.state IN ('sent', 'unknown', 'pending') ORDER BY p.id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(db)
    .await?)
}

pub(crate) struct Shown {
    pub state: &'static str,
    pub url: Option<Secret>,
    pub amount_minor: i64,
    pub currency: String,
}

/// How a link to pay stands now.
pub(crate) async fn shown(db: &mut PgConnection, link: Uuid, payer: &Payer) -> Result<Shown> {
    let currency = payer.currency.clone();
    if let Some(open) = open(db, payer.id).await? {
        let page = open.cause == "link" && open.state == "sent";
        let state = match (page, &open.url) {
            (true, _) if ended(open.created_at) => "closing",
            (true, Some(_)) => "ready",
            (true, None) => "asked",
            _ => "on_its_way",
        };
        return Ok(Shown { state, url: open.url.filter(|_| state == "ready"), amount_minor: open.amount_minor, currency });
    }
    let last: Option<(String, bool)> =
        sqlx::query_as("SELECT p.state, l.url IS NOT NULL FROM billing.method_link l JOIN billing.payment p ON p.id = l.payment_id WHERE l.id = $1")
            .bind(link)
            .fetch_optional(&mut *db)
            .await?;
    let amount_minor = due(db, payer).await?;
    let state = match last {
        Some((state, _)) if state == "paid" && amount_minor <= 0 => "done",
        _ if amount_minor <= 0 => "settled",
        // Nobody has seen a page, so nobody can have paid on it.
        Some((state, false)) if state == "missed" => "failed",
        _ => "new",
    };
    Ok(Shown { state, url: None, amount_minor, currency })
}

fn ended(opened_at: DateTime<Utc>) -> bool {
    Utc::now() >= opened_at + PayPage::LASTS
}

/// Asks for a page for what is due now. The payer must be held. Nothing comes back when a page
/// is open already or another payment is on its way.
pub(crate) async fn begin(tx: &mut PgConnection, payer: &Payer, link: Uuid, kind: &str, origin: &str) -> Result<Option<Ask>> {
    if let Some(open) = open(tx, payer.id).await? {
        let asked_before = Utc::now() - open.created_at > chrono::TimeDelta::minutes(1);
        if open.cause != "link" || open.state != "sent" {
            return Ok(None);
        }
        if ended(open.created_at) {
            return state_of(tx, open.id, None).await;
        }
        if open.url.is_some() || !asked_before {
            return Ok(None);
        }
        // The question may never have left. Asked again under its key, it gives the same page.
        let ask: Option<Value> = sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1 AND what = 'pay_page' ORDER BY id LIMIT 1")
            .bind(open.id)
            .fetch_optional(tx)
            .await?;
        return Ok(ask.map(serde_json::from_value).transpose()?);
    }
    if !payments::may_charge(tx, payer.id).await? {
        return Err(Error::conflict("The club does not take payments here yet. Ask your club how to pay."));
    }
    let amount_minor = due(tx, payer).await?;
    if amount_minor <= 0 {
        return Ok(None);
    }
    let account = provider_for(tx, payer.club_id, kind).await?;
    let id = Uuid::now_v7();
    let opened_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'sent', 'link', $8, $9) ON CONFLICT DO NOTHING RETURNING created_at",
    )
    .bind(id)
    .bind(payer.club_id)
    .bind(payer.id)
    .bind(account.id)
    .bind(kind)
    .bind(amount_minor)
    .bind(&payer.currency)
    .bind(&account.provider)
    .bind(json!({ "kind": "link", "id": link, "name": "The payer" }))
    .fetch_optional(&mut *tx)
    .await?;
    let Some(opened_at) = opened_at else { return Ok(None) };
    sqlx::query("UPDATE billing.method_link SET payment_id = $2, url = NULL, page_ref = NULL, opened_at = coalesce(opened_at, now()) WHERE id = $1")
        .bind(link)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let country = settings::club(tx, payer.club_id).await?.country;
    let page = PayPage {
        reference: id,
        amount_minor,
        currency: payer.currency.clone(),
        country,
        kind: kind.into(),
        return_url: format!("{origin}/pay"),
        opened_at,
        page_ref: None,
        result: None,
    };
    Ok(Some(question(tx, &account, "pay_page", id, What::PayPage(page)).await?))
}

/// What to ask to learn what became of a page. The provider may give the payer something to
/// bring back, which is what it wants to see for an answer.
pub(crate) async fn state_of(tx: &mut PgConnection, payment: Uuid, result: Option<String>) -> Result<Option<Ask>> {
    let first: Option<(Value, DateTime<Utc>, Option<String>)> = sqlx::query_as(
        "SELECT q.body, p.created_at, l.page_ref FROM billing.provider_ask q JOIN billing.payment p ON p.id = q.subject_id LEFT JOIN billing.method_link l ON l.payment_id = p.id
         WHERE q.subject_id = $1 AND q.what = 'pay_page' ORDER BY q.id LIMIT 1",
    )
    .bind(payment)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((first, opened_at, page_ref)) = first else { return Ok(None) };
    let first: Ask = serde_json::from_value(first)?;
    let What::PayPage(page) = first.what else { return Ok(None) };
    let page = PayPage { page_ref, result, opened_at, ..page };
    let account = payments::where_it_was_asked(tx, first.provider_account, payment).await?;
    Ok(Some(question(tx, &account, "pay_page_state", payment, What::PayPageState(page)).await?))
}

/// Hears from the payer's browser that they are back, and asks the provider about it. What the
/// browser says is never believed: it only holds other charges back until the provider has spoken.
pub(crate) async fn back(app: &App, account: Uuid, result: String) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    hold(&mut tx, account).await?;
    let ask = match open(&mut tx, account).await? {
        Some(o) if o.cause == "link" && o.state == "sent" => state_of(&mut tx, o.id, Some(result)).await?,
        _ => None,
    };
    tx.commit().await?;
    match ask {
        Some(ask) => send(app, ask).await,
        None => Ok(()),
    }
}

/// Keeps the page a provider made for a payment.
pub(super) async fn made(tx: &mut PgConnection, payment: Uuid, url: &str, page_ref: &str) -> Result<()> {
    sqlx::query("UPDATE billing.method_link SET url = $2, page_ref = $3 WHERE payment_id = $1").bind(payment).bind(url).bind(page_ref).execute(tx).await?;
    Ok(())
}

/// Ends a payment nobody made. With `no_page` only when the payer never got a page: asked for
/// twice, the second answer can fail after the first one gave it.
pub(super) async fn over(tx: &mut PgConnection, payment: Uuid, why: &str, no_page: bool) -> Result<()> {
    sqlx::query(
        "UPDATE billing.payment SET state = 'missed', decline_text = $2, settled_at = now(), version = version + 1
         WHERE id = $1 AND state = 'sent' AND NOT ($3 AND EXISTS (SELECT 1 FROM billing.method_link WHERE payment_id = $1 AND url IS NOT NULL))",
    )
    .bind(payment)
    .bind(why)
    .bind(no_page)
    .execute(tx)
    .await?;
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PretendToPay {
    /// Whether the pretend bank says yes.
    pub paid: bool,
}

/// Finish the demo provider's pretend page for paying. It sends the same signed notice a real provider would.
#[utoipa::path(post, path = "/v1/payments/{id}/pretend", operation_id = "pretendToPay", tag = "Billing", params(("id" = Uuid, Path)), request_body = PretendToPay,
    responses((status = 200, body = Payment), (status = 409, body = Problem)))]
pub async fn pretend(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Json(body): Json<PretendToPay>) -> Result<Json<Payment>> {
    caller.need("billing.write")?;
    let mut db = app.pool.acquire().await?;
    let Payment { row, .. } = payments::one(&mut db, id).await?;
    caller.need_at("billing.write", row.club_id)?;
    let account: Option<Uuid> = sqlx::query_scalar("SELECT provider_account_id FROM billing.payment WHERE id = $1 AND provider = 'demo' AND cause = 'link'")
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .flatten();
    drop(db);
    let Some(account) = account else {
        return Err(Error::conflict("Only the demo provider has a pretend page."));
    };
    let provider_ref = format!("demo_{}", id.simple());
    let outcome = if body.paid {
        Outcome::Paid { provider_ref: provider_ref.clone(), amount_minor: row.amount_minor, currency: row.currency }
    } else {
        Outcome::Declined {
            provider_ref: Some(provider_ref.clone()),
            code: "insufficient_funds".into(),
            text: "There was not enough money in the account.".into(),
        }
    };
    let name = if body.paid { "paid".to_string() } else { Uuid::now_v7().to_string() };
    let about = About::Charge { reference: Some(id), provider_ref, outcome };
    let notice = Notice { id: format!("page_{}_{name}", id.simple()), kind: "page".into(), about, seen: Default::default() };
    let bytes = serde_json::to_vec(&notice)?;
    let mut headers = HeaderMap::new();
    headers.insert("x-demo-signature", sign_demo_notice(&bytes).parse().map_err(|_| Error::Broken(anyhow::anyhow!("a signature is not a header")))?);
    payments::notice(State(app.clone()), Path(account), headers, bytes.into()).await?;
    Ok(Json(payments::one(&mut *app.pool.acquire().await?, id).await?))
}
