//! What providers paid out, over all clubs, and the payments each payout is made of.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::ledger::PAYER;
use super::money::read_only;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PayoutFind {
    /// `club:<id>`. Left out it is every club you may see.
    pub scope: Option<String>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// Only those with a line that does not match and nobody has settled.
    #[serde(default)]
    pub problems: bool,
    /// What `next` said.
    pub after: Option<String>,
    /// 50 when left out, 200 at most.
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PaidOut {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub provider: String,
    pub provider_ref: String,
    /// The day the provider gives for it. The bank does not tell Harbor when it is there.
    pub arrived_on: NaiveDate,
    /// What the payments, refunds and disputes in it come to. Less the fees it is what was paid out.
    pub gross_minor: i64,
    pub fee_minor: i64,
    pub net_minor: i64,
    pub currency: String,
    pub payments: i64,
    pub lines: i64,
    /// Lines that do not match and nobody has settled.
    pub problems: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PaidOutSum {
    pub currency: String,
    pub count: i64,
    pub net_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct PayoutPage {
    /// The newest first.
    pub rows: Vec<PaidOut>,
    pub next: Option<String>,
    pub total: i64,
    /// All of them, not only the ones on this page.
    pub sums: Vec<PaidOutSum>,
}

fn payouts(which: &str) -> String {
    format!(
        "SELECT o.id, v.club_id, c.name AS club, v.provider, o.provider_ref, o.arrived_on, l.gross::bigint AS gross_minor, l.fee::bigint AS fee_minor, o.net_minor, o.currency::text AS currency,
           l.payments, l.lines, l.problems
         FROM ({which}) o JOIN billing.provider_account v ON v.id = o.provider_account_id JOIN platform.club c ON c.id = v.club_id
         CROSS JOIN LATERAL (SELECT coalesce(sum(gross_minor) FILTER (WHERE kind <> 'fee'), 0) AS gross, coalesce(sum(fee_minor), 0) - coalesce(sum(gross_minor) FILTER (WHERE kind = 'fee'), 0) AS fee,
           count(*) FILTER (WHERE kind = 'payment') AS payments, count(*) AS lines, count(*) FILTER (WHERE problem IS NOT NULL AND settled_by IS NULL) AS problems
           FROM billing.payout_line WHERE payout_id = o.id) l
         ORDER BY o.arrived_on DESC, o.id DESC"
    )
}

/// What was paid out, the newest first.
#[utoipa::path(get, path = "/v1/money/payouts", operation_id = "listPayouts", tag = "Billing", params(PayoutFind), responses((status = 200, body = PayoutPage), (status = 422, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<PayoutFind>) -> Result<Json<PayoutPage>> {
    let may = caller.clubs("billing.read")?;
    let unknown = || Error::invalid("scope", "Choose one of your clubs.");
    let one: Option<Uuid> = match q.scope.as_deref() {
        None => None,
        Some(s) => Some(s.strip_prefix("club:").and_then(|id| id.parse().ok()).filter(|c| may.as_ref().is_none_or(|m| m.contains(c))).ok_or_else(unknown)?),
    };
    let after: Option<(NaiveDate, Uuid)> = match &q.after {
        None => None,
        Some(a) => Some(
            a.split_once('_')
                .and_then(|(day, id)| Some((day.parse().ok()?, id.parse().ok()?)))
                .ok_or_else(|| Error::invalid("after", "Load the list again."))?,
        ),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut tx = read_only(&app).await?;
    let accounts: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid IS NULL OR club_id = $2)")
            .bind(&may)
            .bind(one)
            .fetch_all(&mut *tx)
            .await?;
    if let Some(one) = one
        && !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM platform.club WHERE id = $1)").bind(one).fetch_one(&mut *tx).await?
    {
        return Err(unknown());
    }
    let filter = "o.provider_account_id = ANY($1) AND ($2::date IS NULL OR o.arrived_on >= $2) AND ($3::date IS NULL OR o.arrived_on <= $3)
        AND (NOT $4 OR EXISTS (SELECT 1 FROM billing.payout_line WHERE payout_id = o.id AND problem IS NOT NULL AND settled_by IS NULL))";
    let page = format!(
        "SELECT * FROM billing.payout o WHERE {filter} AND ($5::date IS NULL OR (o.arrived_on, o.id) < ($5, $6)) ORDER BY o.arrived_on DESC, o.id DESC LIMIT $7"
    );
    let mut rows: Vec<PaidOut> = sqlx::query_as(fixed(payouts(&page)))
        .bind(&accounts)
        .bind(q.from)
        .bind(q.to)
        .bind(q.problems)
        .bind(after.map(|a| a.0))
        .bind(after.map(|a| a.1))
        .bind(limit + 1)
        .fetch_all(&mut *tx)
        .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = rows.last().filter(|_| more).map(|r| format!("{}_{}", r.arrived_on, r.id));
    let sums: Vec<PaidOutSum> = sqlx::query_as(fixed(format!(
        "SELECT o.currency::text AS currency, count(*) AS count, sum(o.net_minor)::bigint AS net_minor FROM billing.payout o WHERE {filter} GROUP BY 1 ORDER BY 1"
    )))
    .bind(&accounts)
    .bind(q.from)
    .bind(q.to)
    .bind(q.problems)
    .fetch_all(&mut *tx)
    .await?;
    let total = sums.iter().map(|s| s.count).sum();
    Ok(Json(PayoutPage { rows, next, total, sums }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PayoutLinesFind {
    /// What `next` said.
    pub after: Option<Uuid>,
    /// 50 when left out, 200 at most.
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PaidOutLine {
    pub id: Uuid,
    /// `payment`, `refund`, `dispute`, `fee` or `other`.
    pub kind: String,
    pub provider_ref: Option<String>,
    pub gross_minor: i64,
    /// Empty when the payout names none for this line.
    pub fee_minor: Option<i64>,
    /// The payment, also for a refund or a dispute of it.
    pub payment_id: Option<Uuid>,
    pub payer: Option<String>,
    /// The first invoice the payment pays.
    pub invoice_id: Option<Uuid>,
    pub invoice: Option<String>,
    /// `unknown`, `amount`, `again`, `not_paid_here` or `sum`.
    pub problem: Option<String>,
    pub unmatched_minor: i64,
    pub settled_note: Option<String>,
    pub settled_by: Option<String>,
}

/// The lines of one kind together.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PaidOutPart {
    /// The kind of its lines, or `not_matched` for those that match nothing and nobody has settled.
    pub kind: String,
    pub lines: i64,
    pub gross_minor: i64,
    /// None when the report names no fee for any of them.
    pub fee_minor: Option<i64>,
    pub net_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct PaidOutLines {
    pub payout: PaidOut,
    /// All of it by kind. The `net_minor` of the parts come to that of the payout.
    pub made_of: Vec<PaidOutPart>,
    pub rows: Vec<PaidOutLine>,
    pub next: Option<Uuid>,
    pub total: i64,
}

/// One payout with the payments, refunds, disputes and fees it is made of. They come to its sum.
#[utoipa::path(get, path = "/v1/money/payouts/{id}", operation_id = "tracePayout", tag = "Billing", params(("id" = Uuid, Path), PayoutLinesFind),
    responses((status = 200, body = PaidOutLines), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<PayoutLinesFind>) -> Result<Json<PaidOutLines>> {
    caller.need_any(&["billing.read"])?;
    let mut tx = read_only(&app).await?;
    let payout: Option<PaidOut> = sqlx::query_as(fixed(payouts("SELECT * FROM billing.payout WHERE id = $1"))).bind(id).fetch_optional(&mut *tx).await?;
    let payout = payout.ok_or_else(|| Error::not_found("payout"))?;
    caller.need_of("billing.read", payout.club_id, "payout")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut rows: Vec<PaidOutLine> = sqlx::query_as(fixed(format!(
        "SELECT l.id, l.kind, l.provider_ref, l.gross_minor, nullif(l.fee_minor, 0) AS fee_minor, p.id AS payment_id, {PAYER} AS payer, i.id AS invoice_id, i.prefix || lpad(i.number::text, 5, '0') AS invoice,
           l.problem, l.unmatched_minor, l.settled_note, l.settled_by ->> 'name' AS settled_by
         FROM (SELECT * FROM billing.payout_line WHERE payout_id = $1 AND ($2::uuid IS NULL OR id > $2) ORDER BY id LIMIT $3) l
         LEFT JOIN billing.payment p ON p.id = coalesce(l.payment_id, (SELECT payment_id FROM billing.refund WHERE id = l.refund_id))
         LEFT JOIN billing.account a ON a.id = p.account_id
         LEFT JOIN billing.invoice i ON i.id = coalesce(p.invoice_id, (SELECT invoice_id FROM billing.settlement WHERE source_id = p.id ORDER BY created_at, id LIMIT 1))
         ORDER BY l.id"
    )))
    .bind(id)
    .bind(q.after)
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = rows.last().filter(|_| more).map(|r| r.id);
    let made_of: Vec<PaidOutPart> = sqlx::query_as(
        "SELECT x.kind, count(*) AS lines, sum(gross_minor)::bigint AS gross_minor, sum(nullif(fee_minor, 0))::bigint AS fee_minor, sum(gross_minor - fee_minor)::bigint AS net_minor
         FROM (SELECT CASE WHEN problem IS NOT NULL AND settled_by IS NULL THEN 'not_matched' ELSE kind END AS kind, gross_minor, fee_minor FROM billing.payout_line WHERE payout_id = $1) x
         GROUP BY x.kind ORDER BY array_position(ARRAY['payment', 'refund', 'dispute', 'fee', 'other', 'not_matched'], x.kind)",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let total = payout.lines;
    Ok(Json(PaidOutLines { payout, made_of, rows, next, total }))
}
