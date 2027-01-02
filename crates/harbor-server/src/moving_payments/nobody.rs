//! Clubs whose members nobody charges, as far as Harbor knows. Nothing there looks wrong by
//! itself: no payment fails and nobody owes anything. So it is said wherever staff look first.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::billing::harbor;
use crate::change::event;
use crate::error::{Problem, Result};

/// The members Harbor bills already at a club that is otherwise still with its other system.
macro_rules! some_here {
    () => {
        "platform.person_here WHERE ended_at IS NULL AND since IS NOT NULL AND charge_from <= now()"
    };
}

/// Who bills the members of each club, as `club_id` and `billed_by`: `harbor`, `some_members` where Harbor bills only some of
/// them, `other_system` while a move is planned, or `nobody_said`.
macro_rules! billed_by {
    () => {
        concat!(
            "(SELECT c.id AS club_id, CASE WHEN p.runner IS NULL OR (p.runner = 'here' AND p.charge_from <= now()) THEN 'harbor'
                WHEN p.runner = 'there' AND c.id IN (SELECT club_id FROM ",
            $crate::moving_payments::nobody::some_here!(),
            ") THEN 'some_members'
                WHEN p.runner = 'there' AND EXISTS (SELECT 1 FROM platform.move v WHERE v.club_id = c.id AND v.state IN ('preparing', 'switched')) THEN 'other_system'
                ELSE 'nobody_said' END AS billed_by
              FROM platform.club c LEFT JOIN platform.run_by p ON p.club_id = c.id AND p.area = 'payments')"
        )
    };
}

/// What Harbor bills a month, by club and currency. Where only some members are billed by it, only theirs is counted, as
/// `catalog.count_plans` does.
macro_rules! billed_monthly {
    ($today:literal) => {
        concat!(
            "(SELECT club_id, currency, sum(month_minor)::bigint AS month_minor FROM (
                SELECT club_id, currency, month_minor FROM catalog.plan_counts(",
            $today,
            ") WHERE club_id NOT IN (SELECT club_id FROM platform.run_by WHERE area = 'payments' AND runner = 'there')
                UNION ALL SELECT m.club_id, coalesce(x.currency::char(3), c.currency),
                  round(coalesce(sum(x.amount_minor) FILTER (WHERE m.state = 'active'), 0) / CASE p.billing_cadence WHEN 'yearly' THEN 12 ELSE 1 END * (p.billing_cadence <> 'once')::int)::bigint
                FROM (SELECT person_id, club_id FROM ",
            $crate::moving_payments::nobody::some_here!(),
            ") h JOIN platform.run_by r ON r.club_id = h.club_id AND r.area = 'payments' AND r.runner = 'there'
                  JOIN billing.account a ON a.person_id = h.person_id AND a.club_id = h.club_id
                  JOIN memberships.membership m ON m.account_id = a.id AND m.club_id = h.club_id AND m.state IN ('active', 'frozen')
                  JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = m.club_id
                  LEFT JOIN LATERAL memberships.price_on(m.id, ",
            $today,
            ") x ON true
                GROUP BY m.plan_id, m.club_id, 2, p.billing_cadence) x GROUP BY club_id, currency)"
        )
    };
}
pub(crate) use {billed_by, billed_monthly, some_here};

#[derive(Serialize, FromRow, ToSchema)]
pub struct NobodyCharges {
    pub club_id: Uuid,
    pub club: String,
    /// `nobody_said` when the memberships came from another system and no move is planned, or
    /// `not_confirmed` when Harbor took over and nobody confirmed that the other system stopped.
    pub why: String,
    pub since: DateTime<Utc>,
    /// Live memberships with a price that Harbor does not charge.
    pub memberships: i64,
    /// What they come to in a month. A yearly price counts for a twelfth.
    pub monthly_minor: i64,
    pub currency: String,
}

/// The clubs nobody charges, out of these or of all.
pub async fn found(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Vec<NobodyCharges>> {
    // The prices are worked out first and once. Joined where they are used, they are worked out again for every membership.
    Ok(sqlx::query_as(
        "WITH told AS MATERIALIZED (
           SELECT c.id, c.name, c.currency::text AS currency, CASE r.runner WHEN 'there' THEN 'nobody_said' ELSE 'not_confirmed' END AS why, r.since
           FROM platform.run_by r JOIN platform.club c ON c.id = r.club_id
           WHERE r.area = 'payments' AND c.state <> 'closed' AND ($1::uuid[] IS NULL OR c.id = ANY($1))
             AND ((r.runner = 'here' AND r.charge_from IS NULL AND platform.billed_by_harbor(c.id, NULL))
               OR (r.runner = 'there' AND NOT EXISTS (SELECT 1 FROM platform.move v WHERE v.club_id = c.id AND v.state IN ('preparing', 'switched'))))),
         priced AS MATERIALIZED (SELECT * FROM memberships.prices_on(ARRAY(SELECT id FROM told), NULL)),
         unpaid AS MATERIALIZED (
           SELECT m.club_id, l.currency, count(*) AS memberships,
             sum(CASE p.billing_cadence WHEN 'yearly' THEN round(l.amount_minor / 12.0) ELSE l.amount_minor END)::bigint AS monthly_minor
           FROM priced l JOIN memberships.membership m ON m.id = l.membership_id JOIN catalog.plan p ON p.id = m.plan_id JOIN billing.account a ON a.id = m.account_id
           WHERE m.state IN ('active', 'frozen') AND p.billing_cadence <> 'once' AND l.amount_minor > 0 AND NOT platform.may_charge(m.club_id, a.person_id)
           GROUP BY m.club_id, l.currency)
         SELECT t.id AS club_id, t.name AS club, t.why, t.since, n.memberships, n.monthly_minor, t.currency
         FROM told t JOIN unpaid n ON n.club_id = t.id AND n.currency = t.currency ORDER BY t.name, t.id",
    )
    .bind(clubs)
    .fetch_all(db)
    .await?)
}

/// Clubs with memberships that nobody charges, as far as Harbor knows.
#[utoipa::path(get, path = "/v1/billing/nobody-charges", operation_id = "listNobodyCharges", tag = "Billing", responses((status = 200, body = Vec<NobodyCharges>), (status = 403, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<NobodyCharges>>> {
    let clubs = caller.clubs("billing.read")?;
    Ok(Json(found(&mut *app.pool.acquire().await?, clubs.as_deref()).await?))
}

/// Says it once a day for as long as it is so.
pub async fn daily(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('billing.nobody_charges', 0))").execute(&mut *tx).await?;
    for n in found(&mut tx, None).await? {
        let said: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM platform.outbox_event WHERE type = 'billing.nobody_charges' AND subject_id = $1 AND occurred_at > now() - interval '20 hours')",
        )
        .bind(n.club_id)
        .fetch_one(&mut *tx)
        .await?;
        if !said {
            tracing::warn!(club = %n.club_id, memberships = n.memberships, why = n.why, "nobody charges the members of this club");
            event(&mut tx, &harbor(), "billing.nobody_charges", ("club", n.club_id), 1, json!({ "why": n.why, "memberships": n.memberships })).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
