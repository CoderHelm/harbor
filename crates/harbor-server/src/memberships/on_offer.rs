//! The memberships a desk can sell, those that people join most first.

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{store, terms};
use crate::app::App;
use crate::auth::Caller;
use crate::error::Result;
use crate::people::like;

/// As many as fit on the desk. Whoever wants another types its name.
const SHOWN: i64 = 8;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeskPlanFind {
    pub club_id: Uuid,
    /// Part of the name.
    pub text: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct DeskPlan {
    pub id: Uuid,
    pub name: String,
    /// `once`, `monthly` or `yearly`.
    pub cadence: String,
    pub commitment_months: Option<i32>,
    pub people_covered: i32,
    /// The price published at this club today. An offer may make it less, which the preview of the sale says. None cannot be sold.
    #[sqlx(skip)]
    pub price_minor: Option<i64>,
    #[sqlx(skip)]
    pub currency: String,
    /// How many joined on it at this club in the last 90 days.
    pub sold_lately: i64,
    #[serde(skip)]
    #[schema(ignore)]
    total: i64,
}

#[derive(Serialize, ToSchema)]
pub struct DeskPlans {
    /// The first eight, the most sold first.
    pub plans: Vec<DeskPlan>,
    /// How many match.
    pub total: i64,
}

/// The memberships that can be sold at a club today, with their prices there.
#[utoipa::path(get, path = "/v1/desk/plans", operation_id = "listDeskPlans", tag = "Front desk", params(DeskPlanFind), responses((status = 200, body = DeskPlans)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<DeskPlanFind>) -> Result<Json<DeskPlans>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    crate::access::Club::read(&mut db, q.club_id).await?;
    let today = store::club_today(&mut db, q.club_id).await?;
    let mut plans: Vec<DeskPlan> = sqlx::query_as(
        "WITH sold AS (SELECT plan_id, count(*) AS n FROM memberships.membership WHERE club_id = $1 AND starts_on BETWEEN $2::date - 90 AND $2::date + 90 GROUP BY plan_id)
         SELECT p.id, p.name, p.billing_cadence AS cadence, nullif(catalog.term_at(p, $1, 'commitment_months'), 0) AS commitment_months, p.people_covered, coalesce(s.n, 0)::bigint AS sold_lately, count(*) OVER () AS total
         FROM catalog.plan p LEFT JOIN sold s ON s.plan_id = p.id
         WHERE ($3::text IS NULL OR lower(p.name) LIKE $3)
           AND NOT coalesce((SELECT v.retires FROM catalog.standing_version v WHERE v.item_id = p.id AND (v.starts_on IS NULL OR v.starts_on <= $2)
             ORDER BY v.starts_on DESC NULLS LAST, v.number DESC LIMIT 1), false)
         ORDER BY sold_lately DESC, p.name, p.id LIMIT $4",
    )
    .bind(q.club_id)
    .bind(today)
    .bind(q.text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(|t| like(&t.to_lowercase())))
    .bind(SHOWN)
    .fetch_all(&mut *db)
    .await?;
    let ids: Vec<Uuid> = plans.iter().map(|p| p.id).collect();
    let (currency, prices) = terms::listed(&mut db, q.club_id, today, &ids).await?;
    for (p, price) in plans.iter_mut().zip(prices) {
        (p.price_minor, p.currency) = (price, currency.clone());
    }
    let total = plans.first().map_or(0, |p| p.total);
    Ok(Json(DeskPlans { plans, total }))
}
