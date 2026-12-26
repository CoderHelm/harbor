//! Finding a plan, a club or a company to choose, and counting how much hangs on each plan.

use axum::Json;
use axum::extract::{Query, State};

use crate::app::App;
use crate::auth::Caller;
use crate::companies::SEEN_BY;
use crate::content::RECORDS;
use crate::error::{Problem, Result};
use crate::lists::{Choice, ChoiceList, Seek};

/// Find a plan to choose.
#[utoipa::path(get, path = "/v1/find/plans", operation_id = "findPlan", tag = "Catalog", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    let mut ask = q.ask()?;
    ask.filters.extend(["kind:any:plan".into(), "state:none:gone".into()]);
    let asked = RECORDS.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("people.read")?).await?;
    let ids = asked.top(&app.pool).await?;
    let columns = "r.id, r.name, NULL::text AS number, nullif(r.state, 'live') AS state, NULL::text AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason, r.place AS detail";
    Ok(Json(ChoiceList::new(asked.read::<Choice>(&app.pool, columns, &ids).await?, q.limit())))
}

/// Find a club to choose, among those the caller has anything to do with.
#[utoipa::path(get, path = "/v1/find/clubs", operation_id = "findClub", tag = "Clubs", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find_club(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    let rows: Vec<Choice> = sqlx::query_as(
        "SELECT id, name, NULL::text AS number, country::text AS detail, nullif(state, 'open') AS state, NULL::text AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason
         FROM platform.club WHERE ($1::uuid[] IS NULL OR id = ANY($1)) AND ($2::uuid[] IS NULL OR id = ANY($2)) AND lower(name) LIKE ALL ($3::text[]) ORDER BY lower(name), id LIMIT $4",
    )
    .bind(caller.any_clubs())
    .bind(q.ids()?)
    .bind(q.words())
    .bind(q.limit() + 1)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ChoiceList::new(rows, q.limit())))
}

/// Find a company to choose.
#[utoipa::path(get, path = "/v1/find/companies", operation_id = "findCompany", tag = "Companies", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find_company(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    caller.need_any(&["people.read"])?;
    caller.need_any(SEEN_BY)?;
    let rows: Vec<Choice> = sqlx::query_as(
        "SELECT id, name, NULL::text AS number, contact_name AS detail, NULL::text AS state, NULL::text AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason
         FROM people.company WHERE ($1::uuid[] IS NULL OR id = ANY($1)) AND lower(name) LIKE ALL ($2::text[]) ORDER BY lower(name), id LIMIT $3",
    )
    .bind(q.ids()?)
    .bind(q.words())
    .bind(q.limit() + 1)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ChoiceList::new(rows, q.limit())))
}

/// Counts again what changed since the last time.
pub async fn keep_counts(app: &App) -> Result<()> {
    sqlx::query("SELECT catalog.keep_plan_counts(platform.today(NULL))").execute(&app.pool).await?;
    Ok(())
}
