//! What the billing page opens with: where the money is and what waits for somebody.

use axum::Json;
use axum::extract::{Query, State};
use chrono::Days;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use super::failures::{self, COLLECTS_UNTIL, ReturnRate};
use super::matching::MatchFind;
use super::runs::{RunFind, RunRow};
use super::tries::{self, LeftOutOfRun};
use super::{owed, put_back, runs, settings};
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::Result;
use crate::moving_payments::nobody::{self, NobodyCharges};

#[derive(FromRow, Serialize, ToSchema)]
pub struct Waits {
    /// Debts that are open, and what is due on them.
    pub debts: i64,
    pub debts_minor: i64,
    /// Debts whose steps have come to one that needs a person.
    pub needs_person: i64,
    pub write_offs: i64,
    /// Payments and refunds the provider has not answered for.
    pub unanswered: i64,
    /// Payments somebody should look at.
    pub look: i64,
    /// Payments that wait until a person decides what follows.
    pub decide: i64,
    /// Payout lines and deposits that do not match.
    pub unmatched: i64,
    /// Taken this month, less what was given back.
    pub collected_minor: i64,
    /// Taken and not in the bank yet.
    pub on_the_way_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BillingOverview {
    pub currency: String,
    /// The first day of the month to bill next.
    pub next_month: chrono::NaiveDate,
    pub has_provider: bool,
    /// Set when nobody charges the members of this club, as far as Harbor knows.
    pub nobody_charges: Option<NobodyCharges>,
    /// Set when bank debits come back too often, or nearly.
    pub returns: Option<ReturnRate>,
    /// Whoever a run left out because something went wrong, until they are billed or owe nothing for these days.
    pub left_out: Vec<LeftOutOfRun>,
    /// Payments and refunds from before the database was restored to an earlier time that only a person can look up.
    pub asked_before: i64,
    #[serde(flatten)]
    pub waits: Waits,
    pub runs: Vec<RunRow>,
}

/// A club's billing at a glance.
#[utoipa::path(get, path = "/v1/billing", operation_id = "readBilling", tag = "Billing", params(MatchFind), responses((status = 200, body = BillingOverview)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<MatchFind>) -> Result<Json<BillingOverview>> {
    caller.need_at("billing.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = settings::club(&mut db, q.club_id).await?;
    let first = owed::month_of(club.today).0;
    let sql = format!(
        "SELECT d.debts, d.debts_minor, d.needs_person,
           (SELECT count(*) FROM billing.write_off w JOIN billing.debt_case c ON c.id = w.case_id WHERE c.club_id = $1 AND w.state = 'asked') AS write_offs,
           (SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state IN ('sent', 'unknown') AND NOT (cause = 'link' AND state = 'sent'))
             + (SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1 AND r.state IN ('sent', 'unknown')) AS unanswered,
           (SELECT count(*) FROM billing.payment p WHERE club_id = $1 AND (look IS NOT NULL OR {COLLECTS_UNTIL} <= now())) AS look,
           (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1 AND f.lifted_at IS NULL AND f.next IN ('person', 'stop')) AS decide,
           (SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
              WHERE v.club_id = $1 AND l.problem IS NOT NULL AND l.settled_by IS NULL) + (SELECT count(*) FROM billing.deposit WHERE club_id = $1 AND state = 'waiting') AS unmatched,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line
              WHERE club_id = $1 AND entry_date >= $2 AND kind IN ('payment', 'refund') AND ledger_code IN ('clearing', 'undeposited', 'bank', 'unmatched')) AS collected_minor,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('clearing', 'undeposited')) AS on_the_way_minor
         FROM (SELECT count(*) AS debts, coalesce(sum(billing.overdue(account_id, $3)), 0)::bigint AS debts_minor,
             count(*) FILTER (WHERE billing.needs_person(debt_case)) AS needs_person
           FROM billing.debt_case WHERE club_id = $1 AND state = 'open') d"
    );
    let waits = sqlx::query_as(fixed(sql)).bind(club.id).bind(first).bind(club.today + Days::new(1)).fetch_one(&mut *db).await?;
    let last: Option<chrono::NaiveDate> =
        sqlx::query_scalar("SELECT max(period_start) FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done'")
            .bind(club.id)
            .fetch_one(&mut *db)
            .await?;
    let has_provider: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = $1 AND state = 'on')")
        .bind(club.id)
        .fetch_one(&mut *db)
        .await?;
    let nobody_charges = nobody::found(&mut db, Some(&[club.id])).await?.pop();
    let returns = failures::rates(&mut db, Some(&[club.id])).await?.into_iter().find(|r| r.warning);
    let left_out = tries::left_out(&mut db, club.id).await?;
    let asked_before = put_back::by_hand(&mut db, club.id).await?;
    drop(db);
    let Json(runs) = runs::list(State(app), caller, Query(RunFind { club_id: Some(club.id), kind: Some("bill".into()) })).await?;
    let next_month = last.map_or(first, |l| l + chrono::Months::new(1)).max(first);
    Ok(Json(BillingOverview { currency: club.currency, next_month, has_provider, nobody_charges, returns, left_out, asked_before, waits, runs }))
}
