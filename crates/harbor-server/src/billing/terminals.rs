//! Card readers at the desk. The member holds the card to the reader, so nothing is stored and
//! nobody's agreed payments are touched.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::invoices::hold;
use super::payments::{self, Pay, Payment, fresh, provider_account, question, send_saved};
use super::provider::{Account, AtDesk, Charge, What};
use super::settings;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result};
use crate::hosted::teams::paying::{NOT_TRIED, TAKEN_READER};

/// The question about a payment at a reader.
pub(crate) async fn at(tx: &mut PgConnection, terminal: Uuid, pay: &Pay) -> Result<AtDesk> {
    let device: String = sqlx::query_scalar("SELECT device FROM billing.terminal WHERE id = $1").bind(terminal).fetch_one(tx).await?;
    let charge = Charge {
        reference: pay.id,
        token: String::new(),
        payer: None,
        amount_minor: pay.amount_minor,
        currency: pay.currency.clone(),
        kind: "card".into(),
        asked_at: pay.created_at,
        scheduled: false,
    };
    Ok(AtDesk { device, charge })
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Terminal {
    pub id: Uuid,
    pub provider_account_id: Uuid,
    /// The provider's own name for it, often printed on the reader.
    pub device: String,
    /// What staff call it.
    pub name: String,
    pub created_at: DateTime<Utc>,
}

/// The card readers of a club.
#[utoipa::path(get, path = "/v1/clubs/{id}/terminals", operation_id = "listTerminals", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = [Terminal])))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Terminal>>> {
    caller.need_at("billing.read", id)?;
    Ok(Json(
        sqlx::query_as(
            "SELECT id, provider_account_id, device, name, created_at FROM billing.terminal WHERE club_id = $1 AND ended_at IS NULL ORDER BY name, id",
        )
        .bind(id)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewTerminal {
    pub provider_account_id: Uuid,
    pub device: String,
    pub name: String,
}

/// Add a card reader.
#[utoipa::path(post, path = "/v1/clubs/{id}/terminals", operation_id = "addTerminal", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewTerminal,
    responses((status = 201, body = Terminal), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewTerminal>) -> Result<Answer> {
    caller.need_at("settings.manage", id)?;
    let (device, name) = (body.device.trim(), body.name.trim());
    if !(3..=60).contains(&device.len()) || !device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(Error::invalid("device", "Write it as the provider does, with letters, digits and a hyphen."));
    }
    if name.is_empty() {
        return Err(Error::invalid("name", "Give it a name staff will recognize."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/terminals"));
    let tx = &mut change.tx;
    let account = provider_account(tx, body.provider_account_id).await?;
    if account.club_id != id || account.provider != "adyen" {
        return Err(Error::invalid("provider_account_id", "Choose an Adyen account of this club. Other providers' readers are not supported yet."));
    }
    let terminal: Option<Terminal> = sqlx::query_as(
        "INSERT INTO billing.terminal (id, club_id, provider_account_id, device, name) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING RETURNING id, provider_account_id, device, name, created_at",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(account.id)
    .bind(device)
    .bind(name)
    .fetch_optional(&mut **tx)
    .await?;
    let terminal = terminal.ok_or_else(|| Error::conflict("This reader has been added already."))?;
    if let Some(team) = &app.team {
        let claim: Option<sqlx::types::Json<Account>> =
            sqlx::query_scalar("SELECT claim FROM billing.provider_account WHERE id = $1").bind(account.id).fetch_one(&mut **tx).await?;
        let live = claim.ok_or_else(|| Error::conflict(NOT_TRIED))?.live;
        if !team.claim(&account.provider, "reader", &Account { reference: device.into(), live }, account.id).await? {
            return Err(Error::conflict(TAKEN_READER));
        }
    }
    audit(tx, &caller.actor(), "terminal.added", ("terminal", terminal.id), None, None, Some(json!({ "name": name, "club_id": id }))).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &terminal)?;
    change.finish(&app, answer).await
}

/// Take a card reader out of use.
#[utoipa::path(delete, path = "/v1/terminals/{id}", operation_id = "removeTerminal", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<StatusCode> {
    caller.need_any(&["settings.manage"])?;
    let mut tx = app.pool.begin().await?;
    let ended: Option<(Uuid, String, String, bool)> = sqlx::query_as(
        "UPDATE billing.terminal t SET ended_at = now() WHERE id = $1 AND ended_at IS NULL RETURNING club_id, name, device,
             EXISTS (SELECT 1 FROM billing.terminal o WHERE o.device = t.device AND o.id <> t.id AND o.ended_at IS NULL)",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let (club, name, device, used_elsewhere) = ended.ok_or_else(|| Error::not_found("card reader"))?;
    caller.need_of("settings.manage", club, "card reader")?;
    audit(&mut tx, &caller.actor(), "terminal.removed", ("terminal", id), None, None, Some(json!({ "name": name, "club_id": club }))).await?;
    tx.commit().await?;
    if let Some(team) = app.team.as_ref().filter(|_| !used_elsewhere) {
        team.release_reader("adyen", &device).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DeskPayment {
    pub account_id: Uuid,
    pub amount_minor: i64,
    /// The bill it is for. The oldest ones when left out.
    pub invoice_id: Option<Uuid>,
    /// What they owed on the screen of whoever takes it. When that has changed meanwhile, nothing is taken. Not looked at with an invoice.
    pub owed_minor: Option<i64>,
    /// Take the same amount although it was taken from them in the last ten minutes. Not needed with an invoice.
    #[serde(default)]
    pub again: bool,
    /// Take more than they owe. The rest becomes account credit.
    #[serde(default)]
    pub more_than_owed: bool,
}

/// Take a payment at a card reader. The answer comes when the member has held the card to it, or a little later.
#[utoipa::path(post, path = "/v1/terminals/{id}/payments", operation_id = "payAtTerminal", tag = "Billing", params(("id" = Uuid, Path)), request_body = DeskPayment,
    responses((status = 201, body = Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn pay(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<DeskPayment>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    if body.amount_minor <= 0 {
        return Err(Error::invalid("amount_minor", "Choose an amount above zero."));
    }
    let mut change = match crate::change::begin(&app, &caller, &headers, &body, &format!("POST /v1/terminals/{id}/payments")).await? {
        crate::change::Begin::New(change) => change,
        crate::change::Begin::Repeat(answer) => return fresh(&app, answer).await,
    };
    let tx = &mut change.tx;
    let row: Option<(Uuid, Uuid, String)> =
        sqlx::query_as("SELECT club_id, provider_account_id, device FROM billing.terminal WHERE id = $1 AND ended_at IS NULL")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, account, device) = row.ok_or_else(|| Error::not_found("card reader"))?;
    caller.need_of("billing.write", club, "card reader")?;
    let payer = hold(tx, body.account_id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    if payer.club_id != club {
        return Err(Error::invalid("account_id", "This payer belongs to another club."));
    }
    let actor = caller.actor();
    let at = settings::club(tx, club).await?;
    if body.invoice_id.is_none() {
        payments::as_seen(tx, &payer, &payments::Meant { amount: body.amount_minor, saw_owed: body.owed_minor, again: body.again }).await?;
    }
    payments::not_too_much(tx, &at, &payer, body.invoice_id, body.amount_minor, body.more_than_owed, &actor).await?;
    let account = provider_account(tx, account).await?;
    let payment = Uuid::now_v7();
    let asked_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO billing.payment (id, club_id, account_id, invoice_id, provider_account_id, terminal_id, how, amount_minor, currency, state, cause, provider, actor)
         VALUES ($1, $2, $3, $4, $5, $6, 'card', $7, $8, 'sent', 'desk', $9, $10) ON CONFLICT DO NOTHING RETURNING created_at",
    )
    .bind(payment)
    .bind(club)
    .bind(payer.id)
    .bind(body.invoice_id)
    .bind(account.id)
    .bind(id)
    .bind(body.amount_minor)
    .bind(&payer.currency)
    .bind(&account.provider)
    .bind(&actor)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(asked_at) = asked_at else { return Err(Error::conflict(payments::not_saved(tx, payer.id).await?)) };
    let charge = Charge {
        reference: payment,
        token: String::new(),
        payer: None,
        amount_minor: body.amount_minor,
        currency: payer.currency.clone(),
        kind: "card".into(),
        asked_at,
        scheduled: false,
    };
    let ask = question(tx, &account, "desk_charge", payment, What::DeskCharge(AtDesk { device, charge })).await?;
    let about = json!({ "amount_minor": body.amount_minor, "currency": payer.currency, "with_id": id });
    audit(tx, &actor, "payment.asked", ("payment", payment), payer.person_id, None, Some(about)).await?;
    let shown = payments::one(tx, payment).await?;
    let answer = Answer::new(StatusCode::CREATED, shown.row.version, &shown)?;
    let answer = change.finish(&app, answer).await?;
    send_saved(&app, ask).await;
    fresh(&app, answer).await
}

/// Ask the provider to stop a payment nobody has an answer for. It says later whether that worked.
#[utoipa::path(post, path = "/v1/payments/{id}/cancel", operation_id = "cancelPayment", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = Payment), (status = 409, body = Problem)))]
pub async fn cancel(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let mut tx = app.pool.begin().await?;
    let (payer, pay) = payments::held(&mut tx, id).await?;
    caller.need_of("billing.write", pay.club_id, "payment")?;
    let (true, Some(account)) = (matches!(pay.state.as_str(), "sent" | "unknown"), pay.provider_account_id) else {
        return Err(Error::conflict("Only a payment without an answer can be stopped. Refund this one instead."));
    };
    let account = payments::where_it_was_asked(&mut tx, account, id).await?;
    let charge = Charge {
        reference: pay.id,
        token: String::new(),
        payer: None,
        amount_minor: pay.amount_minor,
        currency: pay.currency.clone(),
        kind: pay.how.clone(),
        asked_at: pay.created_at,
        scheduled: false,
    };
    let ask = question(&mut tx, &account, "cancel", id, What::Cancel(charge)).await?;
    audit(
        &mut tx,
        &caller.actor(),
        "payment.cancel_asked",
        ("payment", id),
        payer.person_id,
        None,
        Some(json!({ "amount_minor": pay.amount_minor, "currency": pay.currency })),
    )
    .await?;
    let shown = payments::one(&mut tx, id).await?;
    let answer = Answer::new(StatusCode::OK, shown.row.version, &shown)?;
    tx.commit().await?;
    send_saved(&app, ask).await;
    fresh(&app, answer).await
}
