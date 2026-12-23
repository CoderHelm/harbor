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
use crate::change::{audit, event};
use crate::error::{Problem, Result};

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
    let clubs = caller.clubs("billing.read").or_else(|_| caller.clubs("people.read"))?;
    Ok(Json(found(&mut *app.pool.acquire().await?, clubs.as_deref()).await?))
}

/// Says once for each club that its former system goes on charging, because members or ways to pay came from there.
/// The database decides that when they are brought over. Where a move is planned, the move says it.
pub(crate) async fn left_there(tx: &mut PgConnection) -> Result<()> {
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.club_id FROM platform.run_by r WHERE r.area = 'payments' AND r.runner = 'there' AND NOT EXISTS (SELECT 1 FROM platform.move m WHERE m.club_id = r.club_id)
           AND NOT EXISTS (SELECT 1 FROM platform.audit_log l WHERE l.action = 'payments.left_there' AND l.subject_id = r.club_id) ORDER BY r.club_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    for club in clubs {
        let about = json!({ "why": "Its members or their ways to pay came from there, and nobody has switched it" });
        audit(tx, &harbor(), "payments.left_there", ("club", club), None, None, Some(about)).await?;
    }
    Ok(())
}

/// Says it once a day for as long as it is so.
pub async fn daily(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('billing.nobody_charges', 0))").execute(&mut *tx).await?;
    left_there(&mut tx).await?;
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
