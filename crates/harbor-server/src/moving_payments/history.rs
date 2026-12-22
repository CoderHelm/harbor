//! What another system billed and took. It is only read: nothing here changes what anybody owes.
//! An old payment becomes one of Harbor's own when money has to go back for it.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::paying::{Next, cause};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::billing::invoices::hold;
use crate::billing::ledger::PAYER;
use crate::billing::provider::{About, Notice, Outcome, RefundOutcome};
use crate::billing::{failures, payments};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

pub fn file(name: &str, csv: csv::Writer<Vec<u8>>) -> Result<Response> {
    let bytes = csv.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    let named = format!("attachment; filename=\"{name}\"");
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, named)], bytes).into_response())
}

/// Records what a notice says about a payment another system took. What fits nobody, several
/// payers or a club with keys of its own is kept and listed.
pub async fn told(tx: &mut PgConnection, account: Uuid, notice: &Notice) -> Result<&'static str> {
    let provider = payments::provider_account(tx, account).await?;
    let seen = &notice.seen;
    // One of Harbor's own, at a club with other keys. It has to arrive at that club's own address.
    if let About::Charge { reference, provider_ref, .. } | About::Refund { reference, provider_ref, .. } = &notice.about {
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM billing.payment WHERE cause <> 'history' AND (id = $1 OR (provider = $2 AND provider_ref = $3))) OR EXISTS (SELECT 1 FROM billing.refund WHERE id = $1)",
        )
        .bind(reference)
        .bind(&provider.provider)
        .bind(provider_ref)
        .fetch_one(&mut *tx)
        .await?;
        if known {
            return Ok("other_club");
        }
    }
    match &notice.about {
        About::Charge { provider_ref, outcome, .. } => {
            let (result, amount) = match outcome {
                Outcome::Paid { amount_minor, .. } => ("paid", Some(*amount_minor)),
                Outcome::Pending { .. } => ("pending", seen.amount_minor),
                Outcome::Declined { .. } => ("declined", seen.amount_minor),
                Outcome::Never => return Ok("not_ours"),
            };
            // A payment known already only changes how it ended. A late notice never takes back that it was paid.
            let known = sqlx::query("UPDATE billing.old_payment SET result = $3, updated_at = now() WHERE provider = $1 AND payment_ref = $2 AND result <> $3 AND (result = 'pending' OR $3 = 'paid')")
                .bind(&provider.provider)
                .bind(provider_ref)
                .bind(result)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            let there: Option<i32> = sqlx::query_scalar("SELECT 1 FROM billing.old_payment WHERE provider = $1 AND payment_ref = $2")
                .bind(&provider.provider)
                .bind(provider_ref)
                .fetch_optional(&mut *tx)
                .await?;
            if known > 0 || there.is_some() {
                return Ok("history");
            }
            let (Some(payer), Some(amount)) = (&seen.payer, amount.filter(|a| *a >= 0)) else { return Ok("not_ours") };
            let who: Vec<Uuid> = sqlx::query_scalar(
                "SELECT DISTINCT a.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE m.provider = $2 AND m.payer_ref = $3
                   AND (a.club_id = $1 OR a.club_id IN (SELECT club_id FROM billing.provider_account WHERE provider = $2 AND settings ->> 'merchant_account' = $4))",
            )
            .bind(provider.club_id)
            .bind(&provider.provider)
            .bind(payer)
            .bind(provider.settings.get("merchant_account").and_then(|v| v.as_str()))
            .fetch_all(&mut *tx)
            .await?;
            let [who] = who.as_slice() else { return Ok(if who.is_empty() { "not_ours" } else { "several" }) };
            sqlx::query(
                "INSERT INTO billing.old_payment (id, account_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref, merchant_account, heard_by)
                 SELECT $1, a.id, ($2::timestamptz AT TIME ZONE c.time_zone)::date, $3, $4, $5, $6, $7, $8, $9, 'notice' FROM billing.account a JOIN platform.club c ON c.id = a.club_id WHERE a.id = $10",
            )
            .bind(Uuid::now_v7())
            .bind(seen.at.unwrap_or_else(Utc::now))
            .bind(if seen.kind.as_deref() == Some("bank") { "bank" } else { "card" })
            .bind(if seen.on_file { "recurring" } else { "other" })
            .bind(result)
            .bind(amount)
            .bind(&provider.provider)
            .bind(provider_ref)
            .bind(provider.settings.get("merchant_account").and_then(|v| v.as_str()))
            .bind(who)
            .execute(tx)
            .await?;
            Ok("history")
        }
        About::Refund { outcome: RefundOutcome::Done { .. }, .. } => {
            let (Some(payment), Some(amount)) = (&seen.payment_ref, seen.amount_minor) else { return Ok("not_ours") };
            // Never more than the payment, also when the file that was brought over had this refund in it.
            let known = sqlx::query("UPDATE billing.old_payment SET refunded_minor = least(amount_minor, refunded_minor + $3), updated_at = now() WHERE provider = $1 AND payment_ref = $2 AND result = 'paid'")
                .bind(&provider.provider)
                .bind(payment)
                .bind(amount)
                .execute(tx)
                .await?;
            Ok(if known.rows_affected() > 0 { "history" } else { "not_ours" })
        }
        _ => Ok("not_ours"),
    }
}

/// Records a dispute about a payment another system took. While that system still charges, it
/// also deals with the dispute, and here it is only shown.
pub async fn disputed(tx: &mut PgConnection, account: Uuid, payment_ref: &str, back: payments::TakenBack<'_>) -> Result<bool> {
    let provider = payments::provider_account(tx, account).await?;
    let old: Option<(Uuid, Uuid)> = sqlx::query_as("SELECT id, account_id FROM billing.old_payment WHERE provider = $1 AND payment_ref = $2")
        .bind(&provider.provider)
        .bind(payment_ref)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((old, payer)) = old else { return Ok(false) };
    sqlx::query("UPDATE billing.old_payment SET dispute = $2, updated_at = now() WHERE id = $1 AND (dispute IS NULL OR dispute = 'open')")
        .bind(old)
        .bind(if back.state == "back" { "won" } else { back.state })
        .execute(&mut *tx)
        .await?;
    if payments::may_charge(tx, payer).await? {
        let payment = adopt(tx, old).await?;
        let (payer, pay) = payments::held(tx, payment).await?;
        payments::dispute_said(tx, &payer, &pay, back).await?;
    } else if back.state == "lost" {
        // What the bank says about an account holds for whoever charges it later.
        let method: Option<(Uuid, String)> =
            sqlx::query_as("SELECT m.id, m.kind FROM billing.old_payment p JOIN billing.payment_method m ON m.id = p.method_id WHERE p.id = $1")
                .bind(old)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some((method, kind)) = method.filter(|m| m.1 == "bank") {
            let cause = cause(&kind, back.code);
            if matches!(cause.next(), Next::Another | Next::Stop) {
                failures::finish(tx, method, cause).await?;
            }
        }
    }
    Ok(true)
}

/// A question about a payment another system took. That system has to answer it.
pub async fn warned(tx: &mut PgConnection, account: Uuid, payment_ref: &str, kind: &str) -> Result<bool> {
    let provider = payments::provider_account(tx, account).await?;
    let old: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.old_payment WHERE provider = $1 AND payment_ref = $2")
        .bind(&provider.provider)
        .bind(payment_ref)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(old) = old else { return Ok(false) };
    event(tx, &crate::billing::harbor(), "old_payment.questioned", ("old_payment", old), 1, json!({ "kind": kind })).await?;
    Ok(true)
}

/// Makes an old payment one of Harbor's, so that money can go back for it. It posts nothing:
/// what the payer owes already counts it.
async fn adopt(tx: &mut PgConnection, id: Uuid) -> Result<Uuid> {
    #[derive(FromRow)]
    struct Old {
        account_id: Uuid,
        club_id: Uuid,
        currency: String,
        kind: String,
        result: String,
        amount_minor: i64,
        refunded_minor: i64,
        provider: Option<String>,
        payment_ref: Option<String>,
        merchant_account: Option<String>,
        method_id: Option<Uuid>,
        payment_id: Option<Uuid>,
    }
    let account: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.old_payment WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::not_found("payment"))?;
    hold(tx, account).await?;
    let old: Old = sqlx::query_as(
        "SELECT p.account_id, a.club_id, a.currency::text AS currency, p.kind, p.result, p.amount_minor, p.refunded_minor, p.provider, p.payment_ref, p.merchant_account, p.method_id, p.payment_id
         FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE p.id = $1 FOR UPDATE OF p",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(done) = old.payment_id {
        return Ok(done);
    }
    let left = old.amount_minor - old.refunded_minor;
    if old.result != "paid" || left <= 0 {
        return Err(Error::conflict("Nothing is left of this payment to give back."));
    }
    let through: Option<Uuid> = match (old.kind.as_str(), &old.payment_ref) {
        ("card" | "bank", Some(_)) => {
            let found: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM billing.provider_account WHERE club_id = $1 AND provider = $2 AND ($3::text IS NULL OR settings ->> 'merchant_account' IS NULL OR settings ->> 'merchant_account' = $3)
                 ORDER BY state = 'on' DESC, $4 = ANY(kinds) DESC, updated_at DESC LIMIT 1",
            )
            .bind(old.club_id)
            .bind(&old.provider)
            .bind(&old.merchant_account)
            .bind(&old.kind)
            .fetch_optional(&mut *tx)
            .await?;
            Some(
                found.ok_or_else(|| {
                    Error::conflict("The provider account this was paid through is not set up in Harbor. Add it in the billing settings first.")
                })?,
            )
        }
        ("card" | "bank", None) => {
            return Err(Error::conflict(
                "The old system gave no provider reference for this payment, so it can only be given back at the provider or by hand.",
            ));
        }
        ("cash" | "check", _) => None,
        _ => return Err(Error::conflict("Harbor does not know how this was paid. Give it back by hand.")),
    };
    let payment = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, actor, created_at, settled_at)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, 'paid', 'history', $10, $11, '{\"kind\": \"harbor\", \"name\": \"Harbor\"}', d.at, d.at
         FROM (SELECT o.paid_on::timestamp AT TIME ZONE c.time_zone AS at FROM billing.old_payment o, platform.club c WHERE o.id = $12 AND c.id = $2) d",
    )
    .bind(payment)
    .bind(old.club_id)
    .bind(old.account_id)
    .bind(old.method_id)
    .bind(through)
    .bind(&old.kind)
    .bind(old.amount_minor)
    .bind(left)
    .bind(&old.currency)
    .bind(through.and(old.provider.as_ref()))
    .bind(through.and(old.payment_ref.as_ref()))
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE billing.old_payment SET payment_id = $2, updated_at = now() WHERE id = $1").bind(id).bind(payment).execute(tx).await?;
    Ok(payment)
}

#[derive(Serialize, ToSchema)]
pub struct TakenOn {
    /// The payment to refund with `refundPayment`.
    pub payment_id: Uuid,
}

/// Get a payment of the old system ready to be refunded through Harbor. Refused while the old
/// system still charges, since then it has to know of the refund.
#[utoipa::path(post, path = "/v1/old-payments/{id}/take-on", operation_id = "takeOnOldPayment", tag = "Moving payments", params(("id" = Uuid, Path)),
    responses((status = 200, body = TakenOn), (status = 409, body = Problem)))]
pub async fn take_on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("billing.write")?;
    let row: Option<(Uuid, Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT a.club_id, a.id, a.person_id FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE p.id = $1")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    let (club, account, person) = row.ok_or_else(|| Error::not_found("payment"))?;
    caller.need_at("billing.write", club)?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/old-payments/{id}/take-on"));
    let tx = &mut change.tx;
    if !payments::may_charge(tx, account).await? {
        return Err(Error::conflict("The old system still charges this payer. Give the money back there, so that both know of it."));
    }
    let payment_id = adopt(tx, id).await?;
    audit(tx, &caller.actor(), "old_payment.taken_on", ("account", account), person, None, Some(json!({ "payment_id": payment_id }))).await?;
    let answer = Answer { status: StatusCode::OK, version: None, body: serde_json::to_value(TakenOn { payment_id })? };
    change.finish(&app, answer).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OldFind {
    pub account_id: Option<Uuid>,
    /// `paid`, `declined`, `pending`, `refunded` or `disputed`.
    pub result: Option<String>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub search: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

/// A payment the old system took.
#[derive(Serialize, FromRow, ToSchema)]
pub struct OldPayment {
    pub id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub membership_id: Option<Uuid>,
    pub plan: Option<String>,
    pub paid_on: NaiveDate,
    pub period_from: Option<NaiveDate>,
    pub period_to: Option<NaiveDate>,
    /// `card`, `bank`, `cash`, `check` or `other`.
    pub kind: String,
    /// `recurring`, `joining`, `desk` or `other`.
    pub cause: String,
    /// `paid`, `declined` or `pending`.
    pub result: String,
    pub amount_minor: i64,
    pub refunded_minor: i64,
    pub currency: String,
    pub method: Option<String>,
    pub provider: Option<String>,
    pub payment_ref: Option<String>,
    /// `open`, `won` or `lost`.
    pub dispute: Option<String>,
    /// `file` when it was brought over, `notice` when the provider told of it.
    pub heard_by: String,
    /// Harbor's own record of it, once money went back through Harbor.
    pub payment_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct OldPayments {
    pub payments: Vec<OldPayment>,
    pub count: i64,
    pub paid_minor: i64,
    pub refunded_minor: i64,
    pub declined: i64,
    /// When the provider last told of one.
    pub last_heard: Option<DateTime<Utc>>,
}

/// The payments the old system took at a club, newest first. They are only shown.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/payments", operation_id = "listOldPayments", tag = "Moving payments", params(("id" = Uuid, Path), OldFind), responses((status = 200, body = OldPayments)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<OldFind>) -> Result<Json<OldPayments>> {
    caller.need_at("billing.read", id)?;
    if q.result.as_deref().is_some_and(|r| !["paid", "declined", "pending", "refunded", "disputed"].contains(&r)) {
        return Err(Error::invalid("result", "That is not something these can be filtered by."));
    }
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let from = format!(
        "FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND ($2::uuid IS NULL OR a.id = $2)
           AND ($3::text IS NULL OR p.result = $3 OR ($3 = 'refunded' AND p.refunded_minor > 0) OR ($3 = 'disputed' AND p.dispute IS NOT NULL))
           AND ($4::date IS NULL OR p.paid_on >= $4) AND ($5::date IS NULL OR p.paid_on <= $5) AND ($6::text IS NULL OR lower({PAYER}) LIKE $6 OR lower(p.payment_ref) LIKE $6)"
    );
    let page = format!(
        "SELECT p.id, a.id AS account_id, a.person_id, {PAYER} AS payer, p.membership_id, (SELECT x.name FROM memberships.membership m JOIN catalog.plan x ON x.id = m.plan_id WHERE m.id = p.membership_id) AS plan,
           p.paid_on, p.period_from, p.period_to, p.kind, p.cause, p.result, p.amount_minor, p.refunded_minor, a.currency::text AS currency,
           coalesce((SELECT label FROM billing.payment_method WHERE id = p.method_id), p.method_was) AS method, p.provider, p.payment_ref, p.dispute, p.heard_by, p.payment_id
         {from} ORDER BY p.paid_on DESC, p.id LIMIT $7 OFFSET $8"
    );
    let payments = sqlx::query_as(fixed(page))
        .bind(id)
        .bind(q.account_id)
        .bind(&q.result)
        .bind(q.from)
        .bind(q.to)
        .bind(&search)
        .bind(q.limit.unwrap_or(50).clamp(1, 200))
        .bind(q.offset.unwrap_or(0).max(0))
        .fetch_all(&app.pool)
        .await?;
    let sums = format!(
        "SELECT count(*), coalesce(sum(p.amount_minor) FILTER (WHERE p.result = 'paid'), 0)::bigint, coalesce(sum(p.refunded_minor), 0)::bigint, count(*) FILTER (WHERE p.result = 'declined'),
           max(p.created_at) FILTER (WHERE p.heard_by = 'notice') {from}"
    );
    let (count, paid_minor, refunded_minor, declined, last_heard) =
        sqlx::query_as(fixed(sums)).bind(id).bind(q.account_id).bind(&q.result).bind(q.from).bind(q.to).bind(&search).fetch_one(&app.pool).await?;
    Ok(Json(OldPayments { payments, count, paid_minor, refunded_minor, declined, last_heard }))
}

/// A bill the old system made.
#[derive(Serialize, FromRow, ToSchema)]
pub struct OldInvoice {
    pub id: Uuid,
    pub membership_id: Option<Uuid>,
    pub number: Option<String>,
    pub description: Option<String>,
    pub issued_on: NaiveDate,
    pub due_on: Option<NaiveDate>,
    pub period_from: Option<NaiveDate>,
    pub period_to: Option<NaiveDate>,
    pub amount_minor: i64,
    /// What was open when it was brought over. What is owed now is on the account.
    pub open_minor: i64,
    pub currency: String,
}

/// The bills the old system made for one payer, newest first.
#[utoipa::path(get, path = "/v1/billing/accounts/{id}/old-invoices", operation_id = "listOldInvoices", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = [OldInvoice])))]
pub async fn invoices(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<OldInvoice>>> {
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.account WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_at("billing.read", club.ok_or_else(|| Error::not_found("account"))?)?;
    Ok(Json(
        sqlx::query_as(
            "SELECT i.id, i.membership_id, i.number, i.description, i.issued_on, i.due_on, i.period_from, i.period_to, i.amount_minor, i.open_minor, a.currency::text AS currency
             FROM billing.old_invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.id = $1 ORDER BY i.issued_on DESC, i.id LIMIT 500",
        )
        .bind(id)
        .fetch_all(&app.pool)
        .await?,
    ))
}
