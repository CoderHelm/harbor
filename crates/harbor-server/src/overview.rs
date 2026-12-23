use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::Result;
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
    /// The `standing` that finds these people.
    pub code: String,
    /// How many people it finds, counted up to 1,000.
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
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Stand {
    /// Counts what needs someone at this club only. The rest stays about every club.
    pub club_id: Option<Uuid>,
}

/// How the clubs stand today.
#[utoipa::path(get, path = "/v1/overview", operation_id = "readOverview", tag = "Overview", params(Stand), responses((status = 200, body = Overview)))]
pub async fn overview(State(app): State<App>, caller: Caller, Query(q): Query<Stand>) -> Result<Json<Overview>> {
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
    let counts = crate::people::count_each(&app.pool, q.club_id, &mine).await?;
    let attention = counts.into_iter().filter(|c| c.1 > 0).map(|(code, count)| Attention { code, count }).collect();
    let nobody_charges = nobody::found(&mut *app.pool.acquire().await?, mine.as_deref()).await?;
    Ok(Json(Overview { totals, clubs, months, attention, nobody_charges }))
}
