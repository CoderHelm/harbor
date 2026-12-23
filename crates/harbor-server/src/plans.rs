use axum::Json;
use axum::extract::State;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::Result;

#[derive(Serialize, FromRow, ToSchema)]
pub struct Club {
    pub id: Uuid,
    pub name: String,
    pub time_zone: String,
    pub currency: String,
    pub state: String,
}

#[utoipa::path(get, path = "/v1/clubs", operation_id = "listClubs", tag = "Clubs", responses((status = 200, body = [Club])))]
pub async fn clubs(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Club>>> {
    // Names of clubs, for whoever has anything to do there.
    let sql = "SELECT id, name, time_zone, currency::text AS currency, state FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1) ORDER BY name, id";
    Ok(Json(sqlx::query_as(sql).bind(caller.any_clubs()).fetch_all(&app.pool).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Plan {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub billing_cadence: String,
    pub commitment_months: Option<i32>,
    pub notice_days: Option<i32>,
    pub people_covered: i32,
    /// Memberships on it today, frozen ones included.
    pub live: i64,
    pub frozen: i64,
    pub ended: i64,
    /// The price most live memberships pay.
    pub usual_minor: Option<i64>,
    pub currency: Option<String>,
    /// Its number in the system it came from.
    pub old_id: Option<String>,
}

#[utoipa::path(get, path = "/v1/plans", operation_id = "listPlans", tag = "Catalog", responses((status = 200, body = [Plan])))]
pub async fn plans(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Plan>>> {
    let clubs = caller.clubs("people.read")?;
    let plans = sqlx::query_as(
        "WITH held AS (
           SELECT m.plan_id, m.state, l.amount_minor, l.currency FROM memberships.membership m
           LEFT JOIN memberships.membership_price_line l ON l.membership_id = m.id AND (l.ends_on IS NULL OR l.ends_on >= current_date)
           WHERE $1::uuid[] IS NULL OR m.club_id = ANY($1)),
         n AS (SELECT plan_id, count(*) FILTER (WHERE state IN ('active', 'frozen')) AS live, count(*) FILTER (WHERE state = 'frozen') AS frozen,
                 count(*) FILTER (WHERE state = 'ended') AS ended FROM memberships.membership
               WHERE $1::uuid[] IS NULL OR club_id = ANY($1) GROUP BY plan_id)
         SELECT p.id, p.name, p.description, p.billing_cadence, p.commitment_months, p.notice_days, p.people_covered,
           coalesce(n.live, 0) AS live, coalesce(n.frozen, 0) AS frozen, coalesce(n.ended, 0) AS ended, u.amount_minor AS usual_minor, u.currency::text AS currency,
           (SELECT min(r.source_key) FROM platform.import_record r WHERE r.target_id = p.id AND r.file = 'plans') AS old_id
         FROM catalog.plan p LEFT JOIN n ON n.plan_id = p.id
         LEFT JOIN LATERAL (SELECT amount_minor, currency FROM held WHERE plan_id = p.id AND state IN ('active', 'frozen') AND amount_minor IS NOT NULL
           GROUP BY amount_minor, currency ORDER BY count(*) DESC, amount_minor LIMIT 1) u ON true
         ORDER BY live DESC, p.name, p.id",
    ).bind(clubs).fetch_all(&app.pool).await?;
    Ok(Json(plans))
}
