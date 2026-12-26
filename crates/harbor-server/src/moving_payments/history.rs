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
use crate::billing::desk::Sight;
use crate::billing::harbor;
use crate::billing::invoices::{hold, reason};
use crate::billing::ledger::PAYER;
use crate::billing::owed::{Before, billed_before};
use crate::billing::provider::{About, Notice, Outcome, RefundOutcome, Seen};
use crate::billing::{accounts, failures, payments};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::privacy::kept_back::findable;

pub fn file(name: &str, csv: csv::Writer<Vec<u8>>) -> Result<Response> {
    let bytes = csv.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    let named = format!("attachment; filename=\"{name}\"");
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, named)], bytes).into_response())
}

/// What is missing in a notice for Harbor to know whether an old system charged somebody: who paid,
/// or whether they were there. None when it tells nothing about that, such as a sale at the desk.
fn lacks(seen: &Seen) -> Option<&'static str> {
    match (&seen.payer, seen.on_file) {
        _ if seen.kind.is_none() => None,
        (None, Some(false)) => None,
        (None, _) => Some("payer"),
        (Some(_), None) => Some("how"),
        (Some(_), Some(_)) => Some("nothing"),
    }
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
                Outcome::Never | Outcome::Begun | Outcome::NotKnown => return Ok("not_ours"),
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
            if let Some(lacks) = lacks(seen) {
                sqlx::query("UPDATE billing.provider_notice SET lacks = $3 WHERE provider_account_id = $1 AND notice_id = $2")
                    .bind(account)
                    .bind(notice.id.chars().take(200).collect::<String>())
                    .bind(lacks)
                    .execute(&mut *tx)
                    .await?;
                if lacks == "nothing" {
                    // The settings at the provider were turned on, so nobody has to compare any more.
                    sqlx::query(
                        "UPDATE billing.switch_exception e SET settled_at = now(), settled_by = $2, settled_why = 'The notices say enough now.'
                         WHERE e.problem = 'old_charges_unseen' AND e.settled_at IS NULL AND billing.old_charges_unseen(e.club_id) IS NULL AND e.club_id IN (
                           SELECT o.club_id FROM billing.provider_account v JOIN billing.provider_account o ON o.id = v.id
                             OR (o.provider = v.provider AND o.settings ->> 'merchant_account' = v.settings ->> 'merchant_account') WHERE v.id = $1)",
                    )
                    .bind(account)
                    .bind(harbor())
                    .execute(&mut *tx)
                    .await?;
                }
            }
            let (Some(payer), Some(amount)) = (&seen.payer, amount.filter(|a| *a >= 0)) else { return Ok("not_ours") };
            let who: Vec<Uuid> = sqlx::query_scalar(
                "SELECT DISTINCT a.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE m.provider = $2 AND m.payer_ref = $3
                   AND (a.club_id = $1 OR a.club_id IN (SELECT club_id FROM billing.provider_account WHERE provider = $2 AND settings ->> 'merchant_account' = $4)) ORDER BY a.id",
            )
            .bind(provider.club_id)
            .bind(&provider.provider)
            .bind(payer)
            .bind(provider.settings.get("merchant_account").and_then(|v| v.as_str()))
            .fetch_all(&mut *tx)
            .await?;
            // A sale to somebody who was there holds nobody back, so nobody has to say whose it was.
            let one = match who.as_slice() {
                [] => return Ok("not_ours"),
                [one] => Some(*one),
                _ if seen.on_file == Some(false) => return Ok("several"),
                _ => None,
            };
            // A charge of Harbor's that is being made waits for this, or has been made.
            for payer in &who {
                hold(tx, *payer).await?;
            }
            let id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO billing.old_payment (id, account_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref, merchant_account, heard_by, taken_at)
                 SELECT $1, $11, platform.local($2::timestamptz, c.zone_moments, c.zone_offsets)::date, $3, $4, $5, $6, $7, $8, $9, 'notice', $2 FROM billing.account a JOIN platform.club c ON c.id = a.club_id WHERE a.id = $10",
            )
            .bind(id)
            .bind(seen.at.unwrap_or_else(Utc::now))
            .bind(if seen.kind.as_deref() == Some("bank") { "bank" } else { "card" })
            // When it does not say, it may have been a charge of the old system.
            .bind(if seen.on_file.unwrap_or(true) { "recurring" } else { "other" })
            .bind(result)
            .bind(amount)
            .bind(&provider.provider)
            .bind(provider_ref)
            .bind(provider.settings.get("merchant_account").and_then(|v| v.as_str()))
            .bind(who.first())
            .bind(one)
            .execute(&mut *tx)
            .await?;
            if one.is_none() {
                sqlx::query("INSERT INTO billing.old_payment_fits (old_payment_id, account_id) SELECT $1, x FROM unnest($2::uuid[]) x")
                    .bind(id)
                    .bind(&who)
                    .execute(&mut *tx)
                    .await?;
            }
            let beside: bool =
                sqlx::query_scalar("SELECT billing.beside_harbor(p) FROM billing.old_payment p WHERE p.id = $1").bind(id).fetch_one(&mut *tx).await?;
            if beside {
                let about = if one.is_some() { json!({ "account_id": one }) } else { json!({ "account_ids": who }) };
                event(tx, &harbor(), "old_payment.needs_a_person", ("old_payment", id), 1, about).await?;
            }
            Ok(if one.is_some() || beside { "history" } else { "several" })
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
pub(crate) async fn disputed(tx: &mut PgConnection, account: Uuid, payment_ref: &str, back: payments::TakenBack<'_>) -> Result<bool> {
    let provider = payments::provider_account(tx, account).await?;
    let old: Option<(Uuid, Option<Uuid>, Option<Uuid>)> =
        sqlx::query_as("SELECT id, account_id, method_id FROM billing.old_payment WHERE provider = $1 AND payment_ref = $2")
            .bind(&provider.provider)
            .bind(payment_ref)
            .fetch_optional(&mut *tx)
            .await?;
    // While nobody has said whose payment it was, a person has to look at this too.
    let Some((old, Some(payer), method)) = old else { return Ok(false) };
    payments::hold_card(tx, payer, method).await?;
    let state = back.outcome();
    sqlx::query("UPDATE billing.old_payment SET dispute = $2, updated_at = now() WHERE id = $1 AND (dispute IS NULL OR dispute = 'open')")
        .bind(old)
        .bind(state)
        .execute(&mut *tx)
        .await?;
    if payments::may_charge(tx, payer).await? {
        let payment = adopt(tx, old).await?;
        let (payer, pay) = payments::held(tx, payment).await?;
        payments::dispute_said(tx, &payer, &pay, back).await?;
    } else if state == "lost" {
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
    event(tx, &harbor(), "old_payment.questioned", ("old_payment", old), 1, json!({ "kind": kind })).await?;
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
    let account: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.old_payment WHERE id = $1 AND account_id IS NOT NULL")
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
         FROM (SELECT platform.moment(o.paid_on::timestamp, c.zone_moments, c.zone_offsets) AS at FROM billing.old_payment o, platform.club c WHERE o.id = $12 AND c.id = $2) d",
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
    caller.need_any(&["billing.write"])?;
    let row: Option<(Uuid, Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT a.club_id, a.id, a.person_id FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE p.id = $1")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    let (club, account, person) = row.ok_or_else(|| Error::not_found("payment"))?;
    caller.need_of("billing.write", club, "payment")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/old-payments/{id}/take-on"));
    let tx = &mut change.tx;
    if !payments::may_charge(tx, account).await? {
        return Err(Error::conflict("The old system still charges this payer. Give the money back there, so that both know of it."));
    }
    let payment_id = adopt(tx, id).await?;
    let (amount, currency): (i64, String) =
        sqlx::query_as("SELECT amount_minor, currency::text FROM billing.payment WHERE id = $1").bind(payment_id).fetch_one(&mut **tx).await?;
    let about = json!({ "amount_minor": amount, "currency": currency, "with_id": payment_id });
    audit(tx, &caller.actor(), "old_payment.taken_on", ("account", account), person, None, Some(about)).await?;
    let answer = Answer::unversioned(StatusCode::OK, &TakenOn { payment_id })?;
    change.finish(&app, answer).await
}

/// A payment the old system took although Harbor charges its payer. Until somebody says what it
/// was for, or it is given back, Harbor charges this payer nothing by itself.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PaidThere {
    pub id: Uuid,
    /// The club and the payer it is from. Empty while `fits` says whom it may be from.
    pub club_id: Option<Uuid>,
    pub account_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    /// Whom it may be from, when it fits several. Harbor charges none of them by itself until somebody says to whom it belongs.
    #[sqlx(skip)]
    pub fits: Vec<Fits>,
    /// It may also be from somebody at a club you do not see.
    #[sqlx(skip)]
    pub fits_elsewhere: bool,
    pub taken_at: DateTime<Utc>,
    pub amount_minor: i64,
    pub refunded_minor: i64,
    pub currency: String,
    pub provider: Option<String>,
    pub payment_ref: Option<String>,
    /// What Harbor took, or is about to take, from the same payer within a month of it. Empty when
    /// Harbor held back.
    pub harbor_payment_id: Option<Uuid>,
    pub harbor_amount_minor: Option<i64>,
}

/// A payer that a payment of the old system may be from.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Fits {
    pub club_id: Uuid,
    pub club: String,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    /// What Harbor took, or is about to take, from this payer within a month of it.
    pub harbor_payment_id: Option<Uuid>,
    pub harbor_amount_minor: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ThereFind {
    pub club_id: Option<Uuid>,
}

/// Payers the old system charged since Harbor charges them. The latest 500.
#[utoipa::path(get, path = "/v1/billing/paid-there", operation_id = "listPaidThere", tag = "Moving payments", params(ThereFind), responses((status = 200, body = Vec<PaidThere>)))]
pub async fn paid_there(State(app): State<App>, caller: Caller, Query(q): Query<ThereFind>) -> Result<Json<Vec<PaidThere>>> {
    let clubs = caller.clubs("billing.read")?;
    let taken_here = "LEFT JOIN LATERAL (SELECT x.id, x.amount_minor FROM billing.payment x WHERE x.account_id = a.id AND x.cause NOT IN ('history', 'desk') AND x.state IN ('sent', 'unknown', 'pending', 'paid')
           AND x.created_at BETWEEN p.taken_at - interval '31 days' AND p.taken_at + interval '31 days' ORDER BY x.created_at DESC, x.id DESC LIMIT 1) h ON true";
    let sql = format!(
        "SELECT p.id, a.club_id, a.id AS account_id, a.person_id, {PAYER} AS payer, p.taken_at, p.amount_minor, p.refunded_minor, a.currency::text AS currency, p.provider, p.payment_ref,
           h.id AS harbor_payment_id, h.amount_minor AS harbor_amount_minor
         FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id
         {taken_here}
         WHERE ($1::uuid[] IS NULL OR a.club_id = ANY($1)) AND ($2::uuid IS NULL OR a.club_id = $2) AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p)
         ORDER BY p.taken_at DESC, p.id LIMIT 500"
    );
    let mut db = app.pool.acquire().await?;
    let mut all: Vec<PaidThere> = sqlx::query_as(fixed(sql)).bind(&clubs).bind(q.club_id).fetch_all(&mut *db).await?;
    let several = "SELECT p.id, NULL::uuid AS club_id, NULL::uuid AS account_id, NULL::uuid AS person_id, NULL::text AS payer, p.taken_at, p.amount_minor, p.refunded_minor,
           (SELECT min(a.currency)::text FROM billing.old_payment_fits f JOIN billing.account a ON a.id = f.account_id WHERE f.old_payment_id = p.id) AS currency,
           p.provider, p.payment_ref, NULL::uuid AS harbor_payment_id, NULL::bigint AS harbor_amount_minor
         FROM billing.old_payment p WHERE p.account_id IS NULL AND p.heard_by = 'notice' AND p.decided_at IS NULL
           AND EXISTS (SELECT 1 FROM billing.old_payment_fits f JOIN billing.account a ON a.id = f.account_id WHERE f.old_payment_id = p.id AND ($1::uuid[] IS NULL OR a.club_id = ANY($1)))
           AND ($2::uuid IS NULL OR EXISTS (SELECT 1 FROM billing.old_payment_fits f JOIN billing.account a ON a.id = f.account_id WHERE f.old_payment_id = p.id AND a.club_id = $2))
           AND billing.beside_harbor(p) ORDER BY p.taken_at DESC, p.id LIMIT 500";
    let several: Vec<PaidThere> = sqlx::query_as(several).bind(&clubs).bind(q.club_id).fetch_all(&mut *db).await?;
    let whose = format!(
        "SELECT a.club_id, c.name AS club, a.id AS account_id, a.person_id, {PAYER} AS payer, h.id AS harbor_payment_id, h.amount_minor AS harbor_amount_minor
         FROM billing.old_payment_fits f JOIN billing.old_payment p ON p.id = f.old_payment_id JOIN billing.account a ON a.id = f.account_id JOIN platform.club c ON c.id = a.club_id
         {taken_here} WHERE p.id = $1 ORDER BY c.name, payer, a.id"
    );
    for mut p in several {
        let fits: Vec<Fits> = sqlx::query_as(fixed(whose.clone())).bind(p.id).fetch_all(&mut *db).await?;
        let (seen, hidden): (Vec<Fits>, Vec<Fits>) = fits.into_iter().partition(|f| clubs.as_ref().is_none_or(|c| c.contains(&f.club_id)));
        (p.fits, p.fits_elsewhere) = (seen, !hidden.is_empty());
        all.push(p);
    }
    all.sort_by_key(|p| (std::cmp::Reverse(p.taken_at), p.id));
    all.truncate(500);
    Ok(Json(all))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PaidDays {
    pub membership_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct WhatFor {
    /// The days it paid for, which Harbor then never bills. Empty when it was for something else,
    /// and Harbor goes on as usual.
    pub days: Vec<PaidDays>,
    /// Whose it was, when it fits several and `days` names no membership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid>,
    pub reason: String,
}

#[derive(FromRow)]
struct Whose {
    club_id: Uuid,
    account_id: Uuid,
    person_id: Option<Uuid>,
}

/// Everybody the payment may be from, in the order in which they are held, and the one that is meant.
async fn may_be_from(app: &App, caller: &Caller, payment: Uuid, body: &WhatFor) -> Result<(Vec<Uuid>, Whose)> {
    let mut all: Vec<Whose> = sqlx::query_as(
        "SELECT a.club_id, a.id AS account_id, a.person_id FROM billing.old_payment p JOIN billing.account a
           ON a.id = p.account_id OR (p.account_id IS NULL AND a.id IN (SELECT account_id FROM billing.old_payment_fits WHERE old_payment_id = p.id)) WHERE p.id = $1 ORDER BY a.id",
    )
    .bind(payment)
    .fetch_all(&app.pool)
    .await?;
    let ids: Vec<Uuid> = all.iter().map(|f| f.account_id).collect();
    let clubs = caller.clubs("billing.write")?;
    all.retain(|f| clubs.as_ref().is_none_or(|c| c.contains(&f.club_id)));
    if all.is_empty() {
        return Err(Error::not_found("payment"));
    }
    if ids.len() == 1 && body.account_id.is_none_or(|a| a == ids[0]) {
        return Ok((ids, all.remove(0)));
    }
    let named = match (body.account_id, body.days.first()) {
        (Some(account), _) => Some(account),
        (None, Some(d)) => {
            sqlx::query_scalar("SELECT account_id FROM memberships.membership WHERE id = $1").bind(d.membership_id).fetch_optional(&app.pool).await?
        }
        (None, None) => return Err(Error::invalid("account_id", "It fits several payers. Say whose it was.")),
    };
    let meant = all.into_iter().find(|f| Some(f.account_id) == named);
    Ok((ids, meant.ok_or_else(|| Error::invalid("account_id", "It cannot be from this payer."))?))
}

/// Say what a payment was for that the old system took beside Harbor. Days that Harbor has billed
/// already are refused: then one of the two has to be given back. A payment that fits several payers
/// belongs to the one you name, and Harbor goes on charging the others.
#[utoipa::path(post, path = "/v1/old-payments/{id}/what-for", operation_id = "sayWhatOldPaymentWasFor", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = WhatFor,
    responses((status = 200, body = [PaidDays]), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn what_for(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<WhatFor>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let why = reason(&body.reason)?;
    let (all, meant) = may_be_from(&app, &caller, id, &body).await?;
    let Whose { club_id: club, account_id: account, person_id: person } = meant;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/old-payments/{id}/what-for"));
    let tx = &mut change.tx;
    for payer in all {
        hold(tx, payer).await?;
    }
    let known: Option<Option<String>> =
        sqlx::query_scalar("SELECT p.payment_ref FROM billing.old_payment p WHERE p.id = $1 AND (p.account_id IS NULL OR p.account_id = $2) AND billing.beside_harbor(p) FOR UPDATE")
            .bind(id)
            .bind(account)
            .fetch_optional(&mut **tx)
            .await?;
    let reference = known.ok_or_else(|| Error::conflict("Nobody has to decide about this payment any more."))?;
    for d in &body.days {
        let theirs: Option<String> = sqlx::query_scalar(
            "SELECT coalesce((SELECT min(r.source) FROM platform.import_record r WHERE r.file = 'memberships' AND r.target_id = m.id AND r.source <> 'harbor'), 'another system')
             FROM memberships.membership m WHERE m.id = $1 AND m.account_id = $2",
        )
        .bind(d.membership_id)
        .bind(account)
        .fetch_optional(&mut **tx)
        .await?;
        let billed_by = theirs.ok_or_else(|| Error::invalid("days", "This membership is paid by somebody else."))?;
        let before =
            Before { membership_id: d.membership_id, from: d.from, to: d.to, billed_by: &billed_by, reference: reference.as_deref(), amount_minor: None };
        billed_before(tx, before).await?;
    }
    sqlx::query(
        "UPDATE billing.old_payment p SET decided_at = now(), decided_by = $2, decided_why = $3, updated_at = now(), account_id = $4,
           paid_on = CASE WHEN p.account_id IS NULL THEN platform.local(p.taken_at, c.zone_moments, c.zone_offsets)::date ELSE p.paid_on END FROM platform.club c WHERE p.id = $1 AND c.id = $5",
    )
        .bind(id)
        .bind(caller.actor())
        .bind(why)
        .bind(account)
        .bind(club)
        .execute(&mut **tx)
        .await?;
    let (amount, currency): (i64, String) =
        sqlx::query_as("SELECT p.amount_minor, a.currency::text FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE p.id = $1")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    let about = json!({ "with_id": id, "amount_minor": amount, "currency": currency, "days": body.days, "reason": why });
    audit(tx, &caller.actor(), "old_payment.decided", ("account", account), person, None, Some(about)).await?;
    event(tx, &caller.actor(), "old_payment.decided", ("old_payment", id), 2, json!({ "account_id": account })).await?;
    let answer = Answer::unversioned(StatusCode::OK, &body.days)?;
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

/// The payments the old system took at a club, newest first. They are only shown. With the account of one member it takes
/// `accounts.read`, otherwise `billing.read`.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/payments", operation_id = "listOldPayments", tag = "Moving payments", params(("id" = Uuid, Path), OldFind), responses((status = 200, body = OldPayments)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<OldFind>) -> Result<Json<OldPayments>> {
    let right = match q.account_id {
        Some(account) => accounts::shown_by(&mut *app.pool.acquire().await?, account).await?,
        None => "billing.read",
    };
    caller.need_at(right, id)?;
    if q.result.as_deref().is_some_and(|r| !["paid", "declined", "pending", "refunded", "disputed"].contains(&r)) {
        return Err(Error::invalid("result", "That is not something these can be filtered by."));
    }
    let findable = findable("a.person_id");
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let from = format!(
        "FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND ($2::uuid IS NULL OR a.id = $2)
           AND ($3::text IS NULL OR p.result = $3 OR ($3 = 'refunded' AND p.refunded_minor > 0) OR ($3 = 'disputed' AND p.dispute IS NOT NULL))
           AND ($4::date IS NULL OR p.paid_on >= $4) AND ($5::date IS NULL OR p.paid_on <= $5) AND ($6::text IS NULL OR {findable}lower({PAYER}) LIKE $6 OR lower(p.payment_ref) LIKE $6)"
    );
    let page = format!(
        "SELECT p.id, a.id AS account_id, a.person_id, {PAYER} AS payer, p.membership_id, (SELECT x.name FROM memberships.membership m JOIN catalog.plan x ON x.id = m.plan_id WHERE m.id = p.membership_id) AS plan,
           p.paid_on, p.period_from, p.period_to, p.kind, p.cause, p.result, p.amount_minor, p.refunded_minor, a.currency::text AS currency,
           coalesce((SELECT label FROM billing.payment_method WHERE id = p.method_id), p.method_was) AS method, p.provider, p.payment_ref, p.dispute, p.heard_by, p.payment_id
         {from} ORDER BY p.paid_on DESC, p.id LIMIT $7 OFFSET $8"
    );
    let payments: Vec<OldPayment> = sqlx::query_as(fixed(page))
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
    let sight = Sight::of(&caller);
    let payments = payments.into_iter().map(|p| sight.old(id, p)).collect();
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
    caller.need_any(&["accounts.read"])?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.account WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    let club = club.ok_or_else(|| Error::not_found("account"))?;
    caller.need_of(accounts::shown_by(&mut *app.pool.acquire().await?, id).await?, club, "account")?;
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
