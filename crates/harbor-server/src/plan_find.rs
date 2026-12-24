//! Finding plans among hundreds, with what they cost and how much hangs on them.

use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::companies::SEEN_BY;
use crate::error::{Error, Problem, Result};
use crate::lists::{Ask, Asked, Choice, ChoiceList, Field, Holds, List, ListMarks, ListPlace, Seek};

/// Every plan that is not gone. Its price is the one of the club when one club is asked for, and else the one that counts at
/// most clubs. A price with dates goes before the standing one.
const PLANS_FROM: &str = "(WITH version AS MATERIALIZED (SELECT * FROM catalog.standing_version WHERE kind IN ('plan', 'price')),
          now AS (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on IS NULL OR starts_on <= {today} ORDER BY item_id, starts_on DESC NULLS LAST, number DESC),
          coming AS (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on > {today} ORDER BY item_id, starts_on, number DESC),
          asked AS MATERIALIZED (SELECT v.item_id, v.clubs, b.* FROM now v CROSS JOIN LATERAL jsonb_to_record(v.body) AS b (product jsonb, amount jsonb, starts_on date, ends_on date)
            WHERE v.kind = 'price' AND NOT v.retires),
          price AS (
            SELECT DISTINCT ON (x) x::uuid AS plan_id, v.item_id, (v.amount ->> 'amount_minor')::bigint AS amount_minor, v.amount ->> 'currency' AS currency
            FROM asked v CROSS JOIN LATERAL jsonb_array_elements_text(CASE jsonb_typeof(v.product) WHEN 'array' THEN v.product ELSE jsonb_build_array(v.product) END) x
            WHERE coalesce(v.starts_on <= {today}, true) AND coalesce(v.ends_on >= {today}, true)
              AND ({currency}::text IS NULL OR v.amount ->> 'currency' = {currency}) AND ({at}::uuid[] IS NULL OR cardinality(v.clubs) = 0 OR v.clubs && {at})
            ORDER BY x, (v.starts_on IS NOT NULL OR v.ends_on IS NOT NULL) DESC,
              CASE WHEN cardinality({at}::uuid[]) = 1 THEN cardinality(v.clubs) > 0 ELSE cardinality(v.clubs) = 0 END DESC, cardinality(v.clubs) DESC, 3, v.item_id),
          counted AS MATERIALIZED (SELECT plan_id, currency::text AS currency, sum(members)::bigint AS members, sum(month_minor)::bigint AS billed FROM catalog.plan_counts({today})
            WHERE ({at}::uuid[] IS NULL OR club_id = ANY({at})) AND ({currency}::text IS NULL OR currency = {currency}) GROUP BY plan_id, 2)
        SELECT i.id, coalesce(b.body ->> 'name', '') AS name, coalesce(b.body ->> 'billing_cadence', 'monthly') AS every, b.clubs, b.state,
          coalesce(p.currency, m.currency) AS currency, p.amount_minor, coalesce(m.members, 0) AS members, coalesce(t.billed, 0) AS billed, n.starts_on AS changes_on, CASE WHEN NOT n.retires THEN (n.body -> 'amount' ->> 'amount_minor')::bigint END AS next_minor
        FROM catalog.item i LEFT JOIN now l ON l.item_id = i.id AND NOT l.retires LEFT JOIN coming f ON f.item_id = i.id AND NOT f.retires LEFT JOIN catalog.draft d ON d.item_id = i.id
          CROSS JOIN LATERAL (SELECT coalesce(l.body, f.body, d.body) AS body, CASE WHEN l.id IS NOT NULL THEN 'live' WHEN f.id IS NOT NULL THEN 'later' ELSE 'draft' END AS state,
            coalesce(l.clubs, f.clubs, ARRAY(SELECT c::uuid FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(d.body -> 'clubs') = 'array' THEN d.body -> 'clubs' ELSE '[]' END) c)) AS clubs) b
          LEFT JOIN price p ON p.plan_id = i.id LEFT JOIN coming n ON n.item_id = p.item_id
          LEFT JOIN (SELECT plan_id, sum(members)::bigint AS members, (array_agg(currency ORDER BY members DESC, currency))[1] AS currency FROM counted GROUP BY plan_id) m ON m.plan_id = i.id
          LEFT JOIN counted t ON t.plan_id = i.id AND t.currency = coalesce(p.currency, m.currency)
        WHERE i.kind = 'plan' AND b.body IS NOT NULL) r";

const AT: &str = "cardinality(r.clubs) = 0 OR r.clubs && {}";
const PLANS: List = List {
    name: "plans",
    from: PLANS_FROM,
    mine: AT,
    at: AT,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("state", Holds::OneOf(&["live", "later", "draft"])).is("r.state = ANY({})"),
        Field::new("every", Holds::OneOf(&["monthly", "yearly", "once"])).is("r.every = ANY({})"),
        Field::new("club_id", Holds::Id).is(AT),
        Field::new("price", Holds::Money).is("r.amount_minor").empty("r.amount_minor IS NULL").sort(&["coalesce(r.amount_minor, -1)"]),
        Field::new("members", Holds::Number).is("r.members").sort(&["r.members"]),
        Field::new("billed", Holds::Money).is("r.billed").sort(&["r.billed"]),
        Field::new("changes_on", Holds::Day).is("r.changes_on").empty("r.changes_on IS NULL").sort(&["coalesce(r.changes_on, '-infinity')"]),
    ],
    usual: "name",
    sums: &[(
        "billed_minor",
        "SELECT currency, sum(billed)::bigint FROM (SELECT r.currency, r.billed{from}) x WHERE billed <> 0 GROUP BY currency ORDER BY currency",
    )],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct PlanRow {
    pub id: Uuid,
    pub name: String,
    /// `live`, `later` when its day has not come, or `draft` when it was never published.
    pub state: String,
    /// Its price where you look. Null when it has none there.
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
    /// `monthly`, `yearly` or `once`.
    pub every: String,
    /// The club where it is sold, or how many there are.
    #[serde(rename = "where")]
    pub place: String,
    /// Memberships on it today, frozen ones included.
    pub members: i64,
    /// What its members are billed a month, in `currency`. A yearly price counts for a twelfth. Null for whoever may not read bills.
    pub billed_minor: Option<i64>,
    /// The day its price becomes `next_minor`.
    pub changes_on: Option<NaiveDate>,
    pub next_minor: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct PlanPage {
    pub rows: Vec<PlanRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// Reads the question, and says whether the caller may know what is billed at all of these clubs.
async fn ask(app: &App, caller: &Caller, ask: &Ask) -> Result<(Asked, bool)> {
    let mine = caller.clubs("people.read")?;
    let asked = PLANS.read(&mut *app.pool.acquire().await?, ask, mine).await?;
    let bills = match (caller.clubs("billing.read"), asked.clubs()) {
        (Ok(None), _) => true,
        (Ok(Some(may)), Some(clubs)) => clubs.iter().all(|c| may.contains(c)),
        _ => false,
    };
    let about = ask.filters.iter().any(|w| w.starts_with("billed:")) || ask.sort.as_deref().is_some_and(|s| s.contains("billed"));
    if about && !bills {
        return Err(Error::invalid("where", "What is billed can be asked for by whoever may read bills at these clubs."));
    }
    Ok((asked, bills))
}

/// A page of the plans, with their price.
#[utoipa::path(get, path = "/v1/plans/page", operation_id = "pagePlans", tag = "Catalog", params(Ask),
    responses((status = 200, body = PlanPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<PlanPage>> {
    let (asked, bills) = ask(&app, &caller, &question).await?;
    let (ids, mut place) = asked.page(&app.pool).await?;
    let columns = "r.id, r.name, r.state, r.amount_minor, r.currency, r.every, r.members, r.billed AS billed_minor, r.changes_on, r.next_minor,
        CASE cardinality(r.clubs) WHEN 0 THEN 'Every club' WHEN 1 THEN coalesce((SELECT name FROM platform.club WHERE id = r.clubs[1]), 'No club') ELSE cardinality(r.clubs) || ' clubs' END AS place";
    let mut rows: Vec<PlanRow> = asked.read(&app.pool, columns, &ids).await?;
    if !bills {
        rows.iter_mut().for_each(|r| r.billed_minor = None);
        place.sums = None;
    }
    Ok(Json(PlanPage { rows, place }))
}

/// Places spread over the list of plans, for moving through it quickly.
#[utoipa::path(get, path = "/v1/plans/marks", operation_id = "markPlans", tag = "Catalog", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(ask(&app, &caller, &question).await?.0.marks(&app.pool).await?))
}

/// Find a plan to choose.
#[utoipa::path(get, path = "/v1/find/plans", operation_id = "findPlan", tag = "Catalog", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    let asked = PLANS.read(&mut *app.pool.acquire().await?, &q.ask()?, caller.clubs("people.read")?).await?;
    let ids = asked.top(&app.pool).await?;
    let columns = "r.id, r.name, NULL::text AS number, nullif(r.state, 'live') AS state, NULL::text AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason,
        CASE cardinality(r.clubs) WHEN 0 THEN 'Every club' WHEN 1 THEN (SELECT name FROM platform.club WHERE id = r.clubs[1]) ELSE cardinality(r.clubs) || ' clubs' END AS detail";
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
