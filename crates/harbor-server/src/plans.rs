use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgPool};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, FromRow, ToSchema)]
pub struct Club {
    pub id: Uuid,
    pub name: String,
    pub time_zone: String,
    pub currency: String,
    pub state: String,
    /// The region it is in.
    pub region_id: Option<Uuid>,
}

#[utoipa::path(get, path = "/v1/clubs", operation_id = "listClubs", tag = "Clubs", responses((status = 200, body = [Club])))]
pub async fn clubs(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Club>>> {
    // Names of clubs, for whoever has anything to do there.
    let sql = "SELECT c.id, c.name, c.time_zone, c.currency::text AS currency, c.state, x.region_id FROM platform.club c
      LEFT JOIN platform.club_region x ON x.club_id = c.id WHERE $1::uuid[] IS NULL OR c.id = ANY($1) ORDER BY c.name, c.id";
    Ok(Json(sqlx::query_as(sql).bind(caller.any_clubs()).fetch_all(&app.pool).await?))
}

/// The clock of a time zone, by the rules Harbor goes by.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ClubClock {
    pub time_zone: String,
    /// When the clock changes, in seconds since 1970.
    pub moments: Vec<i64>,
    /// Seconds from UTC: the first is before every moment, and each of the others from its moment on.
    pub offsets: Vec<i32>,
}

/// The clocks your clubs go by, each once. Use them to show a time at a club, since what your own software knows of time zones may be older.
#[utoipa::path(get, path = "/v1/clubs/clocks", operation_id = "listClubClocks", tag = "Clubs", responses((status = 200, body = [ClubClock])))]
pub async fn clocks(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ClubClock>>> {
    Ok(Json(clocks_of(&app.pool, caller.any_clubs()).await?))
}

pub(crate) async fn clocks_of(pool: &PgPool, clubs: Option<Vec<Uuid>>) -> sqlx::Result<Vec<ClubClock>> {
    let sql = "SELECT DISTINCT ON (time_zone) time_zone, ARRAY(SELECT extract(epoch FROM m)::bigint FROM unnest(zone_moments) WITH ORDINALITY x(m, n) ORDER BY n) AS moments, zone_offsets AS offsets
               FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1) ORDER BY time_zone, id";
    sqlx::query_as(sql).bind(clubs).fetch_all(pool).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewClub {
    pub name: String,
    /// Such as Europe/Amsterdam. Days begin and end by it.
    pub time_zone: String,
    /// Three letters, such as EUR.
    pub currency: String,
    /// Two letters, such as NL.
    pub country: String,
}

/// Add a club. The first one is how a new Harbor begins when nothing is brought from another system.
#[utoipa::path(post, path = "/v1/clubs", operation_id = "addClub", tag = "Clubs", request_body = NewClub,
    responses((status = 201, body = Club), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_club(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewClub>) -> Result<Answer> {
    caller.need("settings.manage")?;
    let Json(body) = body?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Give the club a name."));
    }
    if body.time_zone.parse::<harbor_core::zone::Zone>().is_err() {
        return Err(Error::invalid("time_zone", "Choose a time zone, such as Europe/Amsterdam."));
    }
    let letters = |text: &str, n: usize| text.len() == n && text.bytes().all(|b| b.is_ascii_uppercase());
    if !letters(&body.currency, 3) {
        return Err(Error::invalid("currency", "Choose a currency, such as EUR."));
    }
    if !letters(&body.country, 2) {
        return Err(Error::invalid("country", "Choose a country."));
    }
    let mut c = match change::begin(&app, &caller, &headers, &body, "addClub").await? {
        Begin::New(c) => c,
        Begin::Repeat(a) => return Ok(a),
    };
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key("clubs")).execute(&mut *c.tx).await?;
    let (there,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM platform.club WHERE lower(name) = lower($1))").bind(name).fetch_one(&mut *c.tx).await?;
    if there {
        return Err(Error::conflict("There is already a club with that name."));
    }
    let club: Club = sqlx::query_as(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, $2, $3, $4, $5) RETURNING id, name, time_zone, currency::text AS currency, state, NULL::uuid AS region_id",
    )
    .bind(Uuid::now_v7())
    .bind(name)
    .bind(&body.time_zone)
    .bind(&body.currency)
    .bind(&body.country)
    .fetch_one(&mut *c.tx)
    .await?;
    audit(&mut c.tx, &caller.actor(), "club.added", ("club", club.id), None, None, Some(serde_json::to_value(&body)?)).await?;
    event(&mut c.tx, &caller.actor(), "club.added", ("club", club.id), 1, json!({})).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &club)?;
    c.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PlanTermsAt {
    pub clubs: Vec<Uuid>,
    pub commitment_months: Option<i32>,
    pub notice_days: Option<i32>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Plan {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub billing_cadence: String,
    pub commitment_months: Option<i32>,
    pub notice_days: Option<i32>,
    /// Other terms at some clubs. What is missing in one is as above.
    #[schema(value_type = Vec<PlanTermsAt>)]
    pub at_clubs: Stored<Vec<PlanTermsAt>>,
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

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtClub {
    /// Only plans that somebody at this club is or was on, with the numbers and the usual price of this club.
    pub club_id: Option<Uuid>,
}

#[utoipa::path(get, path = "/v1/plans", operation_id = "listPlans", tag = "Catalog", params(AtClub), responses((status = 200, body = [Plan])))]
pub async fn plans(State(app): State<App>, caller: Caller, Query(at): Query<AtClub>) -> Result<Json<Vec<Plan>>> {
    let mut clubs = caller.clubs("people.read")?;
    if let Some(club) = at.club_id {
        caller.need_of("people.read", club, "club")?;
        clubs = Some(vec![club]);
    }
    let plans = sqlx::query_as(
        "WITH priced AS MATERIALIZED (SELECT * FROM memberships.prices_on($1, NULL)),
         held AS (
           SELECT m.plan_id, x.usual_minor AS amount_minor, x.currency FROM memberships.membership m JOIN priced x ON x.membership_id = m.id
           WHERE m.state IN ('active', 'frozen')),
         n AS (SELECT plan_id, count(*) FILTER (WHERE state IN ('active', 'frozen')) AS live, count(*) FILTER (WHERE state = 'frozen') AS frozen,
                 count(*) FILTER (WHERE state = 'ended') AS ended FROM memberships.membership
               WHERE $1::uuid[] IS NULL OR club_id = ANY($1) GROUP BY plan_id)
         SELECT p.id, p.name, p.description, p.billing_cadence, p.commitment_months, p.notice_days, p.at_clubs, p.people_covered,
           coalesce(n.live, 0) AS live, coalesce(n.frozen, 0) AS frozen, coalesce(n.ended, 0) AS ended, u.amount_minor AS usual_minor, u.currency::text AS currency,
           (SELECT min(r.source_key) FROM platform.import_record r WHERE r.target_id = p.id AND r.file = 'plans') AS old_id
         FROM catalog.plan p LEFT JOIN n ON n.plan_id = p.id
         LEFT JOIN LATERAL (SELECT amount_minor, currency FROM held WHERE plan_id = p.id AND amount_minor IS NOT NULL
           GROUP BY amount_minor, currency ORDER BY count(*) DESC, amount_minor LIMIT 1) u ON true
         WHERE NOT $2 OR n.plan_id IS NOT NULL ORDER BY live DESC, p.name, p.id",
    ).bind(clubs).bind(at.club_id.is_some()).fetch_all(&app.pool).await?;
    Ok(Json(plans))
}
