use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};
use crate::moves::again::{self, StandsStill};
use crate::moving_payments::nobody::{self, NobodyCharges};

#[derive(Serialize, FromRow, ToSchema)]
pub struct Totals {
    pub people: i64,
    pub households: i64,
    pub active: i64,
    pub frozen: i64,
    pub pending: i64,
    /// Active memberships with a last day in the next 30 days.
    pub ending_soon: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ClubStanding {
    pub id: Uuid,
    pub name: String,
    pub active: i64,
    pub frozen: i64,
    /// What live monthly memberships are worth each month.
    pub monthly_minor: i64,
    pub currency: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Month {
    pub month: NaiveDate,
    pub started: i64,
    pub ended: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Attention {
    pub code: String,
    pub count: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Overview {
    pub totals: Totals,
    pub clubs: Vec<ClubStanding>,
    pub months: Vec<Month>,
    /// Only what needs someone. Empty when all is well.
    pub attention: Vec<Attention>,
    /// Clubs whose members nobody charges, as far as Harbor knows. Empty when all is well.
    pub nobody_charges: Vec<NobodyCharges>,
    /// Switches to Harbor, or back, that do not come to their end by themselves. Empty when all is well.
    pub stands_still: Vec<StandsStill>,
}

/// How the clubs stand today.
#[utoipa::path(get, path = "/v1/overview", operation_id = "readOverview", tag = "Overview", responses((status = 200, body = Overview)))]
pub async fn overview(State(app): State<App>, caller: Caller) -> Result<Json<Overview>> {
    let mine = caller.clubs("people.read")?;
    let totals: Totals = sqlx::query_as(
        "SELECT (SELECT count(*) FROM people.person p WHERE status = 'active' AND people.at_clubs(p.id, $1)) AS people,
           (SELECT count(*) FROM people.household h WHERE $1::uuid[] IS NULL OR EXISTS (SELECT 1 FROM people.household_member hm WHERE hm.household_id = h.id AND people.at_clubs(hm.person_id, $1))) AS households,
           count(*) FILTER (WHERE state = 'active') AS active, count(*) FILTER (WHERE state = 'frozen') AS frozen,
           count(*) FILTER (WHERE state = 'pending') AS pending,
           count(*) FILTER (WHERE state = 'active' AND ends_on BETWEEN current_date AND current_date + 30) AS ending_soon
         FROM memberships.membership WHERE $1::uuid[] IS NULL OR club_id = ANY($1)",
    )
    .bind(&mine)
    .fetch_one(&app.pool)
    .await?;
    let clubs = sqlx::query_as(
        "SELECT c.id, c.name, count(m.id) FILTER (WHERE m.state = 'active') AS active, count(m.id) FILTER (WHERE m.state = 'frozen') AS frozen,
           coalesce(sum(l.amount) FILTER (WHERE m.state = 'active' AND p.billing_cadence = 'monthly'), 0)::bigint AS monthly_minor, c.currency::text AS currency
         FROM platform.club c LEFT JOIN memberships.membership m ON m.club_id = c.id LEFT JOIN catalog.plan p ON p.id = m.plan_id
         LEFT JOIN LATERAL (SELECT sum(amount_minor) AS amount FROM memberships.membership_price_line
           WHERE membership_id = m.id AND currency = c.currency AND (ends_on IS NULL OR ends_on >= current_date)) l ON true
         WHERE c.state <> 'closed' AND ($1::uuid[] IS NULL OR c.id = ANY($1)) GROUP BY c.id ORDER BY active DESC, c.name",
    )
    .bind(&mine)
    .fetch_all(&app.pool)
    .await?;
    let months = sqlx::query_as(
        "SELECT month::date AS month,
           (SELECT count(*) FROM memberships.membership WHERE starts_on >= month AND starts_on < month + interval '1 month' AND starts_on <= current_date AND ($1::uuid[] IS NULL OR club_id = ANY($1))) AS started,
           (SELECT count(*) FROM memberships.membership WHERE state = 'ended' AND ends_on >= month AND ends_on < month + interval '1 month' AND ($1::uuid[] IS NULL OR club_id = ANY($1))) AS ended
         FROM generate_series(date_trunc('month', current_date) - interval '11 months', date_trunc('month', current_date), interval '1 month') month ORDER BY month",
    ).bind(&mine).fetch_all(&app.pool).await?;
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT 'owes', count(*) FROM (SELECT a.id FROM billing.account a JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable' WHERE $1::uuid[] IS NULL OR a.club_id = ANY($1) GROUP BY a.id HAVING sum(l.amount_minor) > 0) x
         UNION ALL SELECT 'no_payment_method', count(DISTINCT m.account_id) FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id
           WHERE m.state = 'active' AND ($1::uuid[] IS NULL OR m.club_id = ANY($1)) AND p.billing_cadence <> 'once' AND NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = m.account_id AND is_default)
             AND EXISTS (SELECT 1 FROM memberships.membership_price_line WHERE membership_id = m.id AND amount_minor > 0)
         UNION ALL SELECT 'nobody_covered', count(*) FROM memberships.membership m WHERE m.state IN ('active', 'frozen') AND ($1::uuid[] IS NULL OR m.club_id = ANY($1)) AND NOT EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id)
         UNION ALL SELECT 'no_guardian', count(*) FROM people.person p WHERE p.status = 'active' AND people.at_clubs(p.id, $1) AND p.id IN (SELECT person_id FROM people.adult_now WHERE NOT adult)
           AND NOT EXISTS (SELECT 1 FROM people.relationship WHERE to_person_id = p.id AND 'sign_for' = ANY(rights) AND (ends_on IS NULL OR ends_on >= current_date))
         UNION ALL SELECT 'endless_freeze', count(DISTINCT person_id) FROM memberships.endless_freeze WHERE $1::uuid[] IS NULL OR club_id = ANY($1)
         UNION ALL SELECT 'not_billed_yet', count(DISTINCT l.account_id) FROM platform.last_charge_now l JOIN billing.account a ON a.id = l.account_id WHERE l.open AND ($1::uuid[] IS NULL OR a.club_id = ANY($1))
         UNION ALL SELECT 'ending_soon', count(*) FROM memberships.membership WHERE state = 'active' AND ends_on BETWEEN current_date AND current_date + 30 AND ($1::uuid[] IS NULL OR club_id = ANY($1))",
    ).bind(&mine).fetch_all(&app.pool).await?;
    let attention = counts.into_iter().filter(|c| c.1 > 0).map(|(code, count)| Attention { code, count }).collect();
    let mut db = app.pool.acquire().await?;
    let nobody_charges = nobody::found(&mut db, mine.as_deref()).await?;
    let stands_still = again::standing(&mut db, mine.as_deref()).await?;
    Ok(Json(Overview { totals, clubs, months, attention, nobody_charges, stands_still }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct AuditEntry {
    pub id: Uuid,
    pub occurred_at: DateTime<Utc>,
    #[schema(value_type = Object)]
    pub actor: Value,
    pub action: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    /// The name of the member of staff, role, key or provider it is about.
    pub subject_name: Option<String>,
    pub person_id: Option<Uuid>,
    pub person_name: Option<String>,
    #[schema(value_type = Option<Object>)]
    pub before: Option<Value>,
    #[schema(value_type = Option<Object>)]
    pub after: Option<Value>,
}

#[derive(Serialize, ToSchema)]
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    pub next: Option<Uuid>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditFind {
    pub person_id: Option<Uuid>,
    /// The id of the last entry you have.
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

/// Who did what, newest first.
#[utoipa::path(get, path = "/v1/audit-log", operation_id = "readAuditLog", tag = "Audit", params(AuditFind), responses((status = 200, body = AuditPage)))]
pub async fn audit_log(State(app): State<App>, caller: Caller, Query(q): Query<AuditFind>) -> Result<Json<AuditPage>> {
    // Someone at some clubs sees what was done to people there. The rest reaches every club.
    let mine = caller.clubs("audit.read")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    if let Some(after) = q.after {
        let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.audit_log WHERE id = $1").bind(after).fetch_optional(&app.pool).await?;
        known.ok_or_else(|| Error::invalid("after", "Start from the first page again."))?;
    }
    let mut entries: Vec<AuditEntry> = sqlx::query_as(
        "SELECT a.id, a.occurred_at, a.actor, a.action, a.subject_type, a.subject_id,
           COALESCE(CASE a.subject_type
             WHEN 'staff_user' THEN (SELECT name FROM platform.staff_user WHERE id = a.subject_id)
             WHEN 'role' THEN (SELECT name FROM platform.role WHERE id = a.subject_id)
             WHEN 'sign_in_provider' THEN (SELECT name FROM platform.sign_in_provider WHERE id = a.subject_id)
             WHEN 'api_key' THEN (SELECT name FROM platform.api_key WHERE id = a.subject_id) END, a.after->>'name', a.before->>'name') AS subject_name, a.person_id,
           (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id) AS person_name, a.before, a.after
         FROM platform.audit_log a
         WHERE ($1::uuid IS NULL OR a.person_id = $1) AND ($4::uuid[] IS NULL OR people.at_clubs(a.person_id, $4))
           AND ($2::uuid IS NULL OR (a.occurred_at, a.id) < (SELECT occurred_at, id FROM platform.audit_log WHERE id = $2))
         ORDER BY a.occurred_at DESC, a.id DESC LIMIT $3",
    )
    .bind(q.person_id)
    .bind(q.after)
    .bind(limit + 1)
    .bind(mine)
    .fetch_all(&app.pool)
    .await?;
    let more = entries.len() as i64 > limit;
    entries.truncate(limit as usize);
    let next = entries.last().filter(|_| more).map(|e| e.id);
    Ok(Json(AuditPage { entries, next }))
}
