//! What the billing page opens with: where the money is and what waits for somebody.

use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::failures::{self, COLLECTS_UNTIL, ReturnRate, TO_ANSWER};
use super::ledger::OWING;
use super::matching::{LATE, MatchFind, USUAL};
use super::runs::{RunFind, RunRow};
use super::tries::{self, LeftOutOfRun};
use super::{owed, payments, put_back, runs, settings};
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Result};
use crate::moving_payments::nobody::{self, NobodyCharges};

#[derive(FromRow, Serialize, ToSchema)]
pub struct Waits {
    /// Accounts with something that is not paid, and all of it, with what is not due yet.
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
    /// Of these, the ones the bank takes an answer for during less than three more days.
    pub answer_soon: i64,
    /// Payments and refunds from before the database was restored to an earlier time that only a person can look up.
    pub asked_before: i64,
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
    pub next_month: NaiveDate,
    pub has_provider: bool,
    /// Set when nobody charges the members of this club, as far as Harbor knows.
    pub nobody_charges: Option<NobodyCharges>,
    /// Set when bank debits come back too often, or nearly.
    pub returns: Option<ReturnRate>,
    /// Whoever a run left out because something went wrong, until they are billed or owe nothing for these days.
    pub left_out: Vec<LeftOutOfRun>,
    #[serde(flatten)]
    pub waits: Waits,
    pub runs: Vec<RunRow>,
}

/// The billing of one club in a line.
#[derive(FromRow, Serialize, ToSchema)]
pub struct ClubBilling {
    pub club_id: Uuid,
    pub club: String,
    pub currency: String,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub waits: Waits,
    /// Card and bank payments that no payout has named, though the provider usually needs less time.
    pub late: i64,
    /// Cash, checks and wires that are in no deposit, and what they come to.
    pub to_deposit: i64,
    pub to_deposit_minor: i64,
    pub last_payout_on: Option<NaiveDate>,
    /// What the club has not set up yet: `provider` or `address`.
    pub missing: Vec<String>,
    /// Whoever a run left out because something went wrong, until they are billed or owe nothing for these days.
    #[sqlx(skip)]
    pub left_out: Vec<LeftOutOfRun>,
    /// The newest billing run.
    #[sqlx(skip)]
    pub run: Option<RunRow>,
}

/// All clubs in one go, or those that are named.
async fn glances(db: &mut PgConnection, clubs: Option<Vec<Uuid>>) -> Result<Vec<ClubBilling>> {
    let late = payments::late();
    let asked_before = put_back::by_hand("c.id");
    let sql = format!(
        "WITH {USUAL}, owing AS MATERIALIZED (SELECT a.club_id, count(*) AS debts, sum(o.open_minor)::bigint AS debts_minor FROM billing.account a JOIN ({OWING}) o ON o.account_id = a.id GROUP BY a.club_id)
         SELECT c.id AS club_id, c.name AS club, c.currency::text AS currency, coalesce(o.debts, 0) AS debts, coalesce(o.debts_minor, 0) AS debts_minor, d.needs_person,
           (SELECT count(*) FROM billing.write_off w JOIN billing.debt_case x ON x.id = w.case_id WHERE x.club_id = c.id AND w.state = 'asked') AS write_offs,
           (SELECT count(*) FROM billing.payment WHERE club_id = c.id AND state IN ('sent', 'unknown') AND NOT (cause = 'link' AND state = 'sent'))
             + (SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = c.id AND r.state IN ('sent', 'unknown')) AS unanswered,
           (SELECT count(*) FROM billing.payment p WHERE p.club_id = c.id AND (p.look IS NOT NULL OR {late} OR {COLLECTS_UNTIL} <= now())) AS look,
           (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = c.id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop')) AS decide,
           (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = c.id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop')
              AND f.answer_by > now() AND f.answer_by < now() + interval '3 days' AND {TO_ANSWER}) AS answer_soon,
           {asked_before} AS asked_before,
           (SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
              WHERE v.club_id = c.id AND l.problem IS NOT NULL AND l.settled_by IS NULL) + (SELECT count(*) FROM billing.deposit WHERE club_id = c.id AND state = 'waiting') AS unmatched,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line
              WHERE club_id = c.id AND entry_date >= date_trunc('month', t.today)::date AND kind IN ('payment', 'refund') AND ledger_code IN ('clearing', 'undeposited', 'bank', 'unmatched')) AS collected_minor,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = c.id AND ledger_code IN ('clearing', 'undeposited')) AS on_the_way_minor,
           m.late, m.to_deposit, m.to_deposit_minor,
           (SELECT max(o.arrived_on) FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = c.id) AS last_payout_on,
           array_remove(ARRAY[
             CASE WHEN NOT EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = c.id AND state = 'on') THEN 'provider' END,
             CASE WHEN s.address IS NULL THEN 'address' END], NULL) AS missing
         FROM platform.club c LEFT JOIN billing.club_settings s ON s.club_id = c.id LEFT JOIN owing o ON o.club_id = c.id
         CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date AS today) t
         CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE billing.needs_person(debt_case)) AS needs_person
           FROM billing.debt_case WHERE club_id = c.id AND state = 'open') d
         CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE by_card) AS late, count(*) FILTER (WHERE NOT by_card) AS to_deposit, coalesce(sum(kept) FILTER (WHERE NOT by_card), 0)::bigint AS to_deposit_minor
           FROM (SELECT p.how IN ('card', 'bank') AS by_card, p.taken_minor - (SELECT coalesce(sum(amount_minor), 0) FROM billing.refund WHERE payment_id = p.id AND state = 'done') AS kept
             FROM billing.payment p LEFT JOIN usual u ON u.provider_account_id = p.provider_account_id
             CROSS JOIN LATERAL (SELECT coalesce(p.received_on, (p.settled_at AT TIME ZONE c.time_zone)::date) AS on, (now() AT TIME ZONE c.time_zone)::date AS today) t
             WHERE p.club_id = c.id AND p.state = 'paid' AND p.cause <> 'history' AND CASE WHEN p.how IN ('card', 'bank') THEN {LATE}
               ELSE p.cause <> 'deposit' AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id) END) w WHERE kept > 0) m
         WHERE $1::uuid[] IS NULL OR c.id = ANY($1) ORDER BY c.name, c.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(clubs).fetch_all(db).await?)
}

/// The billing of every club, each with its newest run and what waits there.
#[utoipa::path(get, path = "/v1/billing/clubs", operation_id = "listBillingClubs", tag = "Billing", responses((status = 200, body = [ClubBilling])))]
pub async fn clubs(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ClubBilling>>> {
    let own = caller.clubs("billing.read")?;
    let mut db = app.pool.acquire().await?;
    let mut clubs = glances(&mut db, own.clone()).await?;
    let mut runs = runs::newest(&mut db, own).await?;
    for club in &mut clubs {
        club.left_out = tries::left_out(&mut db, club.club_id).await?;
        club.run = runs.iter().position(|r| r.club_id == club.club_id).map(|n| runs.swap_remove(n));
    }
    Ok(Json(clubs))
}

/// A club's billing at a glance.
#[utoipa::path(get, path = "/v1/billing", operation_id = "readBilling", tag = "Billing", params(MatchFind), responses((status = 200, body = BillingOverview)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<MatchFind>) -> Result<Json<BillingOverview>> {
    caller.need_at("billing.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = settings::club(&mut db, q.club_id).await?;
    let first = owed::month_of(club.today).0;
    let waits = glances(&mut db, Some(vec![club.id])).await?.pop().ok_or_else(|| Error::not_found("club"))?.waits;
    let last: Option<NaiveDate> = sqlx::query_scalar("SELECT max(period_start) FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done'")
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
    drop(db);
    let Json(runs) = runs::list(State(app), caller, Query(RunFind { club_id: Some(club.id), kind: Some("bill".into()) })).await?;
    let next_month = last.map_or(first, |l| l + chrono::Months::new(1)).max(first);
    Ok(Json(BillingOverview { currency: club.currency, next_month, has_provider, nobody_charges, returns, left_out, waits, runs }))
}
