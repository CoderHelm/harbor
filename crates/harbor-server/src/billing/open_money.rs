//! What does not add up: money at the provider that nobody here knows, payouts with another sum, money that is on its way
//! for too long. This lists it, says who takes care, and closes what has turned out to be fine. It moves no money: where money
//! has to move, it is settled where it was before.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices::reason;
use super::ledger::PAYER;
use super::money::read_only;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

/// Everything that is open at the clubs `$1`. A dispute that is open or lost explains why a payment is in no payout.
const OPEN: &str = "SELECT 'payout_line' AS kind, l.id AS subject_id, v.club_id, o.created_at AS since, l.unmatched_minor AS amount_minor, o.currency::text AS currency, l.payment_id,
      l.problem AS why, coalesce(l.provider_ref, o.provider_ref) AS reference
    FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
    WHERE l.problem IS NOT NULL AND l.settled_by IS NULL AND v.club_id = ANY($1)
  UNION ALL SELECT 'notice', md5(n.provider_account_id || ' ' || n.notice_id)::uuid, v.club_id, n.received_at, (n.seen ->> 'amount_minor')::bigint, n.seen ->> 'currency', NULL,
      n.outcome, coalesce(n.about #>> '{charge,provider_ref}', n.about #>> '{refund,provider_ref}', n.about #>> '{dispute,payment_ref}', n.about #>> '{warned,payment_ref}', n.seen ->> 'payment_ref')
    FROM billing.provider_notice n JOIN billing.provider_account v ON v.id = n.provider_account_id
    WHERE (n.outcome IN ('not_ours', 'several', 'other_club', 'unknown') OR (n.outcome = 'waiting' AND (n.about -> 'dispute' IS NOT NULL OR n.received_at < now() - interval '1 day')))
      AND v.club_id = ANY($1)
  UNION ALL SELECT 'deposit', d.id, d.club_id, d.created_at, d.amount_minor, d.currency::text, NULL, 'no_owner', d.reference
    FROM billing.deposit d WHERE d.state = 'waiting' AND d.club_id = ANY($1)
  UNION ALL SELECT CASE WHEN p.how IN ('card', 'bank') THEN 'on_its_way' ELSE 'not_deposited' END, p.id, p.club_id, n.since, m.left_minor, p.currency::text, p.id, p.how, coalesce(p.reference, p.provider_ref)
    FROM billing.not_banked n JOIN billing.payment p ON p.id = n.payment_id
    CROSS JOIN LATERAL (SELECT (p.taken_minor - coalesce(sum(amount_minor), 0))::bigint AS left_minor FROM billing.refund WHERE payment_id = p.id AND state = 'done') m
    WHERE n.club_id = ANY($1) AND n.since < now() - interval '7 days' AND m.left_minor > 0
      AND NOT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = p.id AND state <> 'won')
  UNION ALL SELECT 'no_answer', p.id, p.club_id, p.created_at, p.amount_minor, p.currency::text, p.id, p.state, p.provider_ref
    FROM billing.payment p WHERE p.state IN ('sent', 'unknown') AND p.created_at < now() - interval '1 hour' AND p.club_id = ANY($1)
  UNION ALL SELECT 'no_report', v.id, v.club_id, r.last::timestamptz, NULL, NULL, NULL, v.provider, NULL
    FROM billing.provider_account v CROSS JOIN LATERAL (
      SELECT max(x.arrived_on) AS last, max(x.gap) AS longest, count(x.gap) AS gaps
      FROM (SELECT arrived_on, arrived_on - lag(arrived_on) OVER (ORDER BY arrived_on) AS gap
        FROM (SELECT arrived_on FROM billing.payout WHERE provider_account_id = v.id ORDER BY arrived_on DESC LIMIT 13) y) x) r
    WHERE v.state = 'on' AND v.club_id = ANY($1) AND r.gaps >= 3 AND platform.today(v.club_id) - r.last > greatest(r.longest, 1)
      AND EXISTS (SELECT 1 FROM billing.not_banked n JOIN billing.payment p ON p.id = n.payment_id WHERE n.club_id = v.club_id AND p.provider_account_id = v.id)";

/// Which ones there are, in the order somebody should look at them.
const KINDS: &[&str] = &["notice", "payout_line", "no_answer", "deposit", "on_its_way", "not_deposited", "no_report"];

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OpenFind {
    /// `club:<id>`. Left out it is every club you may see.
    pub scope: Option<String>,
    /// Only one kind.
    pub kind: Option<String>,
    /// `nobody` for what no one takes care of, or the id of a staff member.
    pub who: Option<String>,
    /// What a person has closed, in place of what is open.
    #[serde(default)]
    pub closed: bool,
    /// What `next` said.
    pub after: Option<String>,
    /// 50 when left out, 200 at most.
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OpenMoney {
    /// `notice` for money at the provider that fits nobody here. `payout_line` for a line of a payout that does not match.
    /// `no_answer` for a payment the provider has said nothing about for an hour. `deposit` for money at the bank without an owner.
    /// `on_its_way` and `not_deposited` for a payment that is in no payout or deposit after a week. `no_report` for a provider
    /// that has sent no payout for longer than between any of its last ones, while money is on its way.
    pub kind: String,
    pub subject_id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub since: DateTime<Utc>,
    /// What is not placed. Empty when nobody knows.
    pub amount_minor: Option<i64>,
    /// Empty when a notice did not say.
    pub currency: Option<String>,
    pub payment_id: Option<Uuid>,
    pub payer: Option<String>,
    /// More about it: what is wrong with a line, what a notice says, how a payment was made, or which provider.
    pub why: Option<String>,
    pub reference: Option<String>,
    pub staff_id: Option<Uuid>,
    /// Who takes care of it.
    pub staff: Option<String>,
    pub note: Option<String>,
    /// Who closed it, when and why. Empty while it is open.
    pub closed_by: Option<String>,
    pub closed_at: Option<DateTime<Utc>>,
    pub closed_why: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct OpenSum {
    pub currency: String,
    pub amount_minor: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct OpenKind {
    pub kind: String,
    pub count: i64,
    /// How many of them no one takes care of.
    pub nobody: i64,
    /// Since when the oldest of them is open.
    pub oldest: DateTime<Utc>,
    /// How many have no amount, so that they are in no sum.
    pub without_amount: i64,
    #[schema(value_type = Vec<OpenSum>)]
    pub sums: Stored<Vec<OpenSum>>,
}

#[derive(Serialize, ToSchema)]
pub struct OpenPage {
    pub kinds: Vec<OpenKind>,
    /// The oldest first.
    pub rows: Vec<OpenMoney>,
    pub next: Option<String>,
    /// How many there are with these filters.
    pub total: i64,
}

const WITH_WHO: &str = "SELECT x.*, k.staff_id, s.name AS staff, k.note, c.closed_by, c.closed_why, c.closed_at FROM open x
    LEFT JOIN billing.looked_after k ON k.kind = x.kind AND k.subject_id = x.subject_id LEFT JOIN platform.staff_user s ON s.id = k.staff_id
    LEFT JOIN LATERAL (SELECT k.closed_by ->> 'name' AS closed_by, k.closed_why, k.closed_at
      WHERE k.closed_at IS NOT NULL AND k.closed_since = x.since AND k.closed_minor IS NOT DISTINCT FROM x.amount_minor) c ON true
    WHERE (c.closed_at IS NOT NULL) = $2";

/// What does not add up, with who takes care of it.
#[utoipa::path(get, path = "/v1/money/open", operation_id = "listOpenMoney", tag = "Billing", params(OpenFind), responses((status = 200, body = OpenPage), (status = 422, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<OpenFind>) -> Result<Json<OpenPage>> {
    let may = caller.clubs("billing.read")?;
    let one = match q.scope.as_deref() {
        None => None,
        Some(s) => {
            let club = s.strip_prefix("club:").and_then(|id| id.parse::<Uuid>().ok()).filter(|c| may.as_ref().is_none_or(|m| m.contains(c)));
            Some(club.ok_or_else(|| Error::invalid("scope", "Choose one of your clubs."))?)
        }
    };
    if q.kind.as_deref().is_some_and(|k| !KINDS.contains(&k)) {
        return Err(Error::invalid("kind", "Nothing of this kind is listed here."));
    }
    let staff: Option<Uuid> = match q.who.as_deref() {
        None | Some("nobody") => None,
        Some(id) => Some(id.parse().map_err(|_| Error::invalid("who", "Choose nobody or a staff member."))?),
    };
    let after: Option<(DateTime<Utc>, Uuid)> = match &q.after {
        None => None,
        Some(a) => Some(
            a.split_once('_')
                .and_then(|(at, id)| Some((DateTime::parse_from_rfc3339(at).ok()?.to_utc(), id.parse().ok()?)))
                .ok_or_else(|| Error::invalid("after", "Load the list again."))?,
        ),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut tx = read_only(&app).await?;
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club WHERE ($1::uuid[] IS NULL OR id = ANY($1)) AND ($2::uuid IS NULL OR id = $2)")
        .bind(&may)
        .bind(one)
        .fetch_all(&mut *tx)
        .await?;
    if one.is_some() && clubs.is_empty() {
        return Err(Error::invalid("scope", "Choose one of your clubs."));
    }
    let all = format!("WITH open AS MATERIALIZED ({OPEN}), known AS ({WITH_WHO})");
    let mut kinds: Vec<OpenKind> = sqlx::query_as(fixed(format!(
        "{all} SELECT kind, sum(n)::bigint AS count, sum(nobody)::bigint AS nobody, min(oldest) AS oldest, sum(n) FILTER (WHERE amount IS NULL)::bigint AS without_amount,
           coalesce(jsonb_agg(jsonb_build_object('currency', currency, 'amount_minor', amount) ORDER BY currency) FILTER (WHERE amount IS NOT NULL), '[]') AS sums
         FROM (SELECT kind, currency, count(*) AS n, count(*) FILTER (WHERE staff_id IS NULL) AS nobody, min(since) AS oldest, sum(amount)::bigint AS amount
             FROM (SELECT kind, currency, staff_id, since, CASE WHEN currency IS NOT NULL THEN amount_minor END AS amount FROM known) y GROUP BY kind, currency, amount IS NULL) x GROUP BY kind"
    )))
    .bind(&clubs)
        .bind(q.closed)
    .fetch_all(&mut *tx)
    .await?;
    kinds.sort_by_key(|k| KINDS.iter().position(|n| *n == k.kind));
    let filter = "($3::text IS NULL OR k.kind = $3) AND (NOT $4 OR k.staff_id IS NULL) AND ($5::uuid IS NULL OR k.staff_id = $5)";
    let nobody = q.who.as_deref() == Some("nobody");
    let total = sqlx::query_scalar(fixed(format!("{all} SELECT count(*) FROM known k WHERE {filter}")))
        .bind(&clubs)
        .bind(q.closed)
        .bind(&q.kind)
        .bind(nobody)
        .bind(staff)
        .fetch_one(&mut *tx)
        .await?;
    let mut rows: Vec<OpenMoney> = sqlx::query_as(fixed(format!(
        "{all} SELECT k.*, c.name AS club, {PAYER} AS payer FROM known k JOIN platform.club c ON c.id = k.club_id LEFT JOIN billing.payment p ON p.id = k.payment_id
         LEFT JOIN billing.account a ON a.id = p.account_id
         WHERE {filter} AND ($6::timestamptz IS NULL OR (k.since, k.subject_id) > ($6, $7)) ORDER BY k.since, k.subject_id LIMIT $8"
    )))
    .bind(&clubs)
        .bind(q.closed)
    .bind(&q.kind)
    .bind(nobody)
    .bind(staff)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = rows.last().filter(|_| more).map(|r| format!("{}_{}", r.since.to_rfc3339_opts(chrono::SecondsFormat::Micros, true), r.subject_id));
    Ok(Json(OpenPage { kinds, rows, next, total }))
}

#[derive(FromRow)]
struct Found {
    club_id: Uuid,
    since: DateTime<Utc>,
    amount_minor: Option<i64>,
    currency: Option<String>,
}

/// One of them, at a club where the caller may change something.
async fn one(tx: &mut PgConnection, caller: &Caller, kind: &str, id: Uuid) -> Result<Found> {
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)")
        .bind(caller.clubs("billing.write")?)
        .fetch_all(&mut *tx)
        .await?;
    let sql = format!("SELECT club_id, since, amount_minor, currency FROM ({OPEN}) x WHERE kind = $2 AND subject_id = $3");
    let found: Option<Found> = sqlx::query_as(fixed(sql)).bind(&clubs).bind(kind).bind(id).fetch_optional(tx).await?;
    found.ok_or_else(|| Error::not_found("open question"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TakeCare {
    /// Who takes care of it. Left out, nobody does.
    pub staff_id: Option<Uuid>,
    /// What is known so far, for whoever looks next.
    pub note: Option<String>,
}

/// Says who takes care of something that does not add up. It moves no money.
#[utoipa::path(post, path = "/v1/money/open/{kind}/{id}", operation_id = "takeCareOfOpenMoney", tag = "Billing", params(("kind" = String, Path), ("id" = Uuid, Path)), request_body = TakeCare,
    responses((status = 200, body = TakeCare), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn take_care(
    State(app): State<App>,
    caller: Caller,
    Path((kind, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<TakeCare>,
) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/money/open/{kind}/{id}"));
    let tx = &mut change.tx;
    let found = one(tx, &caller, &kind, id).await?;
    let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.chars().count() > 500) {
        return Err(Error::invalid("note", "Use at most 500 characters."));
    }
    if let Some(staff) = body.staff_id {
        let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.staff_user WHERE id = $1 AND disabled_at IS NULL)")
            .bind(staff)
            .fetch_one(&mut **tx)
            .await?;
        if !there {
            return Err(Error::invalid("staff_id", "Choose somebody who works here."));
        }
    }
    let actor = caller.actor();
    let was: Option<(Option<Uuid>, Option<String>)> =
        sqlx::query_as("SELECT staff_id, note FROM billing.looked_after WHERE kind = $1 AND subject_id = $2 FOR UPDATE")
            .bind(&kind)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    sqlx::query(
        "INSERT INTO billing.looked_after (kind, subject_id, club_id, staff_id, note, actor) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (kind, subject_id) DO UPDATE SET staff_id = excluded.staff_id, note = excluded.note, actor = excluded.actor, version = billing.looked_after.version + 1, updated_at = now()",
    )
    .bind(&kind)
    .bind(id)
    .bind(found.club_id)
    .bind(body.staff_id)
    .bind(note)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    let action = if body.staff_id.is_some() { "open_money.taken" } else { "open_money.left" };
    let before = was.map(|(staff, note)| json!({ "with_id": staff, "note": note }));
    let after = json!({ "kind": kind, "club_id": found.club_id, "with_id": body.staff_id, "note": note, "amount_minor": found.amount_minor, "currency": found.currency });
    audit(tx, &actor, action, ("open_money", id), None, before, Some(after)).await?;
    let answer = Answer::new(StatusCode::OK, 1, &TakeCare { staff_id: body.staff_id, note: note.map(String::from) })?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CloseOpen {
    /// Why it is fine as it is.
    pub reason: String,
}

/// Which ones a person can close. For the others money has to be put somewhere, and that closes them.
const CLOSED_BY_HAND: &[&str] = &["notice", "on_its_way", "not_deposited", "no_report"];

/// Closes something that has turned out to be fine. It needs a reason and a person, whose name stays with it. It moves no money
/// and changes nothing that is owed. When the sum or the day changes afterwards, it is open again.
#[utoipa::path(post, path = "/v1/money/open/{kind}/{id}/close", operation_id = "closeOpenMoney", tag = "Billing", params(("kind" = String, Path), ("id" = Uuid, Path)), request_body = CloseOpen,
    responses((status = 200, body = CloseOpen), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn close(
    State(app): State<App>,
    caller: Caller,
    Path((kind, id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<CloseOpen>,
) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.person()?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/money/open/{kind}/{id}/close"));
    let tx = &mut change.tx;
    let found = one(tx, &caller, &kind, id).await?;
    if !CLOSED_BY_HAND.contains(&kind.as_str()) {
        return Err(Error::conflict("Say first where this money belongs, or what became of the payment. That closes it."));
    }
    let actor = caller.actor();
    sqlx::query(
        "INSERT INTO billing.looked_after (kind, subject_id, club_id, actor, closed_by, closed_why, closed_at, closed_minor, closed_since) VALUES ($1, $2, $3, $4, $4, $5, now(), $6, $7)
         ON CONFLICT (kind, subject_id) DO UPDATE SET actor = excluded.actor, closed_by = excluded.closed_by, closed_why = excluded.closed_why, closed_at = excluded.closed_at,
           closed_minor = excluded.closed_minor, closed_since = excluded.closed_since, version = billing.looked_after.version + 1, updated_at = now()",
    )
    .bind(&kind)
    .bind(id)
    .bind(found.club_id)
    .bind(&actor)
    .bind(why)
    .bind(found.amount_minor)
    .bind(found.since)
    .execute(&mut **tx)
    .await?;
    let after = json!({ "kind": kind, "club_id": found.club_id, "reason": why, "amount_minor": found.amount_minor, "currency": found.currency });
    audit(tx, &actor, "open_money.closed", ("open_money", id), None, None, Some(after)).await?;
    let answer = Answer::new(StatusCode::OK, 1, &CloseOpen { reason: why.into() })?;
    change.finish(&app, answer).await
}
