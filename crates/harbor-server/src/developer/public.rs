//! What a club shows everybody, for its own website. A publishable key opens this and nothing else.

use axum::extract::{Query, State};
use axum::http::{HeaderName, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{Days, NaiveDate, SecondsFormat};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::Site;
use super::parts::{Class, PublicPlan, Read, Shared};
use crate::app::App;
use crate::error::{Error, Problem, Result};

/// A minute in the browser, which also keeps a busy page from asking again and again.
const KEEP: [(HeaderName, &str); 1] = [(header::CACHE_CONTROL, "public, max-age=60")];
type Kept<T> = ([(HeaderName, &'static str); 1], Dated<T>);
const MOST_DAYS: u64 = 31;

/// An answer that says when it was true, in `Harbor-As-Of`.
pub struct Dated<T>(pub Read<T>);

impl<T: Serialize> IntoResponse for Dated<T> {
    fn into_response(self) -> Response {
        let at = self.0.as_of.to_rfc3339_opts(SecondsFormat::Secs, true);
        ([(HeaderName::from_static("harbor-as-of"), at)], Json(self.0.data)).into_response()
    }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PublicClub {
    pub id: Uuid,
    #[schema(example = "Tidewater Harbour")]
    pub name: String,
    #[schema(example = "America/New_York")]
    pub time_zone: String,
    #[schema(example = "USD")]
    pub currency: String,
    #[schema(example = "US")]
    pub country: String,
}

/// The clubs that are open.
#[utoipa::path(get, path = "/v1/public/clubs", operation_id = "listPublicClubs", tag = "Public", responses((status = 200, body = [PublicClub]), (status = 401, body = Problem)))]
pub async fn clubs(State(app): State<App>, site: Site) -> Result<Kept<Vec<PublicClub>>> {
    let clubs = sqlx::query_as(
        "SELECT id, name, time_zone, currency::text AS currency, country::text AS country FROM platform.club
         WHERE state = 'open' AND ($1::uuid[] IS NULL OR id = ANY($1)) ORDER BY name, id",
    )
    .bind(&site.clubs)
    .fetch_all(&app.pool)
    .await?;
    Ok((KEEP, Dated(Read::now(clubs))))
}

/// The club's zone and today's date there, for a club this app shows.
pub async fn club_today(db: &mut PgConnection, site: &Site, club: Uuid) -> Result<(String, NaiveDate)> {
    site.shows(club)?;
    let row = sqlx::query_as("SELECT time_zone, (now() AT TIME ZONE time_zone)::date FROM platform.club WHERE id = $1 AND state = 'open'")
        .bind(club)
        .fetch_optional(db)
        .await?;
    row.ok_or_else(|| Error::not_found("club"))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PlanFind {
    pub club_id: Uuid,
}

/// The plans a club shows on its website, with today's prices.
#[utoipa::path(get, path = "/v1/public/plans", operation_id = "listPublicPlans", tag = "Public", params(PlanFind),
    responses((status = 200, body = [PublicPlan]), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn plans(State(app): State<App>, Extension(parts): Extension<Shared>, site: Site, Query(q): Query<PlanFind>) -> Result<Kept<Vec<PublicPlan>>> {
    let mut db = app.pool.acquire().await?;
    let (_, today) = club_today(&mut db, &site, q.club_id).await?;
    let mut plans = parts.plans(&mut db, q.club_id, today).await?;
    for p in &mut plans.data {
        p.can_join &= site.may_join;
    }
    Ok((KEEP, Dated(plans)))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ScheduleFind {
    pub club_id: Uuid,
    /// The first day, at the club. Leave out for today.
    #[param(example = "2030-01-07")]
    pub from: Option<NaiveDate>,
    /// The last day, at most 30 days later. Leave out for a week.
    #[param(example = "2030-01-13")]
    pub to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct PublicTimetable {
    pub club_id: Uuid,
    /// Show the times in this zone.
    pub time_zone: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub classes: Vec<Class>,
}

/// The timetable of a club.
#[utoipa::path(get, path = "/v1/public/schedule", operation_id = "readPublicSchedule", tag = "Public", params(ScheduleFind),
    responses((status = 200, body = PublicTimetable), (status = 401, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn schedule(State(app): State<App>, Extension(parts): Extension<Shared>, site: Site, Query(q): Query<ScheduleFind>) -> Result<Kept<PublicTimetable>> {
    let mut db = app.pool.acquire().await?;
    let (time_zone, today) = club_today(&mut db, &site, q.club_id).await?;
    let from = q.from.unwrap_or(today);
    let to = q.to.unwrap_or(from + Days::new(6));
    if to < from || to - from >= chrono::Duration::days(MOST_DAYS as i64) {
        return Err(Error::invalid("to", format!("Choose a last day within {} days of the first.", MOST_DAYS - 1)));
    }
    let Read { data: classes, as_of } = parts.timetable(&mut db, q.club_id, from, to).await?;
    Ok((KEEP, Dated(Read { data: PublicTimetable { club_id: q.club_id, time_zone, from, to, classes }, as_of })))
}
