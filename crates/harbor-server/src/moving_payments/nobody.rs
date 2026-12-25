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
                UNION ALL SELECT m.club_id, coalesce(w.currency, l.currency, c.currency),
                  round(coalesce(sum(coalesce(w.amount_minor, l.amount_minor)) FILTER (WHERE m.state = 'active'), 0) / CASE p.billing_cadence WHEN 'yearly' THEN 12 ELSE 1 END * (p.billing_cadence <> 'once')::int)::bigint
                FROM (SELECT person_id, club_id FROM ",
            $crate::moving_payments::nobody::some_here!(),
            ") h JOIN platform.run_by r ON r.club_id = h.club_id AND r.area = 'payments' AND r.runner = 'there'
                  JOIN billing.account a ON a.person_id = h.person_id AND a.club_id = h.club_id
                  JOIN memberships.membership m ON m.account_id = a.id AND m.club_id = h.club_id AND m.state IN ('active', 'frozen')
                  JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = m.club_id
                  LEFT JOIN memberships.membership_price_line l ON l.membership_id = m.id AND NOT l.for_a_while AND l.starts_on <= ",
            $today,
            " AND (l.ends_on IS NULL OR l.ends_on >= ",
            $today,
            ")
                  LEFT JOIN memberships.membership_price_line w ON w.membership_id = m.id AND w.for_a_while AND w.starts_on <= ",
            $today,
            " AND (w.ends_on IS NULL OR w.ends_on >= ",
            $today,
            ")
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
    Ok(sqlx::query_as(
        "SELECT c.id AS club_id, c.name AS club, CASE r.runner WHEN 'there' THEN 'nobody_said' ELSE 'not_confirmed' END AS why, r.since, n.memberships, n.monthly_minor, c.currency::text AS currency
         FROM platform.run_by r JOIN platform.club c ON c.id = r.club_id CROSS JOIN LATERAL (SELECT platform.today(c.id) AS today) d
         CROSS JOIN LATERAL (
           SELECT count(*) AS memberships, coalesce(sum(CASE p.billing_cadence WHEN 'yearly' THEN round(l.amount / 12.0) ELSE l.amount END), 0)::bigint AS monthly_minor
           FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id JOIN billing.account a ON a.id = m.account_id
           CROSS JOIN LATERAL (SELECT sum(amount_minor) AS amount FROM memberships.membership_price_line
             WHERE membership_id = m.id AND currency = c.currency AND starts_on <= d.today AND (ends_on IS NULL OR ends_on >= d.today)) l
           WHERE m.club_id = c.id AND m.state IN ('active', 'frozen') AND p.billing_cadence <> 'once' AND l.amount > 0 AND NOT platform.may_charge(c.id, a.person_id)) n
         WHERE r.area = 'payments' AND c.state <> 'closed' AND n.memberships > 0 AND ($1::uuid[] IS NULL OR c.id = ANY($1))
           AND ((r.runner = 'here' AND r.charge_from IS NULL)
             OR (r.runner = 'there' AND NOT EXISTS (SELECT 1 FROM platform.move v WHERE v.club_id = c.id AND v.state IN ('preparing', 'switched'))))
         ORDER BY c.name, c.id",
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
