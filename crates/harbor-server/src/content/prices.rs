//! What everything that is sold costs: the lowest and the highest price of each product, how many clubs have none, and
//! what one product costs at each club.

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{drafts, overlaps};
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};

/// Every club where a product is sold, with the price that counts there today, as [`crate::catalog::Shelf::standing_price`]
/// finds it. One in another currency than the club's is none.
macro_rules! charged {
    () => {
        "WITH version AS MATERIALIZED (SELECT * FROM catalog.standing_version WHERE kind IN ('price', 'plan', 'pack', 'service', 'fee', 'retail')),
          now AS MATERIALIZED (SELECT * FROM (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on IS NULL OR starts_on <= {today} ORDER BY item_id, starts_on DESC NULLS LAST, number DESC) v WHERE NOT retires),
          coming AS (SELECT DISTINCT ON (item_id) * FROM version WHERE kind = 'price' AND starts_on > {today} ORDER BY item_id, starts_on, number DESC),
          sold AS MATERIALIZED (SELECT v.item_id AS product, v.kind, v.body, v.clubs, c.id AS club, c.name AS club_name, c.currency::text AS currency
            FROM now v JOIN platform.club c ON c.state <> 'closed' AND (cardinality(v.clubs) = 0 OR c.id = ANY (v.clubs)) AND ({at}::uuid[] IS NULL OR c.id = ANY ({at}))
            WHERE v.kind <> 'price'),
          asked AS MATERIALIZED (SELECT v.item_id, v.clubs, v.starts_on AS since, x::uuid AS product, (v.body -> 'amount' ->> 'amount_minor')::bigint AS amount_minor, v.body -> 'amount' ->> 'currency' AS currency,
              (v.body ->> 'starts_on')::date AS first_on, (v.body ->> 'ends_on')::date AS last_on, v.body ->> 'starts_on' IS NOT NULL OR v.body ->> 'ends_on' IS NOT NULL AS dated
            FROM now v CROSS JOIN LATERAL jsonb_array_elements_text(CASE jsonb_typeof(v.body -> 'product') WHEN 'array' THEN v.body -> 'product' ELSE jsonb_build_array(v.body -> 'product') END) x
            WHERE v.kind = 'price' AND v.body -> 'amount' ->> 'amount_minor' IS NOT NULL),
          valid AS MATERIALIZED (SELECT * FROM asked WHERE coalesce(first_on <= {today}, true) AND coalesce(last_on >= {today}, true)),
          own AS (SELECT DISTINCT ON (product, club, currency) c AS club, v.* FROM valid v CROSS JOIN LATERAL unnest(v.clubs) c ORDER BY product, club, currency, dated DESC, since DESC NULLS LAST, item_id DESC),
          general AS (SELECT DISTINCT ON (product, currency) * FROM valid WHERE cardinality(clubs) = 0 ORDER BY product, currency, dated DESC, since DESC NULLS LAST, item_id DESC),
          charged AS (SELECT s.*, p.item_id, p.amount_minor, p.first_on, p.last_on
            FROM sold s LEFT JOIN own o ON o.product = s.product AND o.club = s.club AND o.currency = s.currency LEFT JOIN general g ON g.product = s.product AND g.currency = s.currency
              CROSS JOIN LATERAL (SELECT CASE WHEN its THEN o.item_id ELSE g.item_id END AS item_id, CASE WHEN its THEN o.amount_minor ELSE g.amount_minor END AS amount_minor,
                CASE WHEN its THEN o.first_on ELSE g.first_on END AS first_on, CASE WHEN its THEN o.last_on ELSE g.last_on END AS last_on
                FROM (SELECT o.item_id IS NOT NULL AND (o.dated OR g.dated IS NOT TRUE) AS its) which) p)"
    };
}

pub(crate) static PRICED: List = List {
    name: "prices",
    from: concat!(
        "(",
        charged!(),
        ", ahead AS (SELECT product, min(day) AS day FROM (
              SELECT product, clubs, first_on AS day FROM asked WHERE first_on > {today} UNION ALL SELECT product, clubs, last_on + 1 FROM asked WHERE last_on >= {today}
              UNION ALL SELECT a.product, a.clubs, c.starts_on FROM coming c JOIN asked a ON a.item_id = c.item_id) d
            WHERE {at}::uuid[] IS NULL OR cardinality(clubs) = 0 OR clubs && {at} GROUP BY product),
          counted AS (SELECT product, count(*) AS prices FROM asked WHERE coalesce(last_on >= {today}, true) AND ({at}::uuid[] IS NULL OR cardinality(clubs) = 0 OR clubs && {at}) GROUP BY product),
          held AS (SELECT product, count(item_id) AS clubs, count(*) - count(item_id) AS missing, count(DISTINCT currency) FILTER (WHERE item_id IS NOT NULL) AS currencies, min(currency) FILTER (WHERE item_id IS NOT NULL) AS currency,
              min(amount_minor) FILTER (WHERE {currency}::text IS NULL OR currency = {currency}) AS lowest, max(amount_minor) FILTER (WHERE {currency}::text IS NULL OR currency = {currency}) AS highest
            FROM charged GROUP BY product)
        SELECT v.item_id AS id, v.kind, v.clubs, coalesce(v.body ->> 'name', '') AS name, v.body ->> 'billing_cadence' AS every,
          CASE cardinality(v.clubs) WHEN 0 THEN 'Every club' WHEN 1 THEN coalesce(c.name, 'No club') ELSE cardinality(v.clubs) || ' clubs' END AS place,
          coalesce(n.prices, 0) AS prices, coalesce(h.clubs, 0) AS priced, coalesce(h.missing, 0) AS missing, coalesce({currency}, h.currency) AS currency, coalesce(h.currencies, 0) AS currencies,
          CASE WHEN h.currencies = 1 OR {currency}::text IS NOT NULL THEN h.lowest END AS lowest, CASE WHEN h.currencies = 1 OR {currency}::text IS NOT NULL THEN h.highest END AS highest, a.day AS next_on
        FROM now v LEFT JOIN platform.club c ON cardinality(v.clubs) = 1 AND c.id = v.clubs[1] LEFT JOIN held h ON h.product = v.item_id LEFT JOIN counted n ON n.product = v.item_id LEFT JOIN ahead a ON a.product = v.item_id
        WHERE v.kind <> 'price') r"
    ),
    mine: "cardinality(r.clubs) = 0 OR r.clubs && {}",
    at: "cardinality(r.clubs) = 0 OR r.clubs && {}",
    many: None,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("kind", Holds::OneOf(&["plan", "pack", "service", "fee", "retail"])).is("r.kind = ANY({})").sort(&["r.kind"]),
        Field::new("club_id", Holds::Id).is("cardinality(r.clubs) = 0 OR r.clubs && {}"),
        Field::new("club", Holds::Text).sort(&["CASE WHEN cardinality(r.clubs) = 0 THEN '' ELSE lower(r.place) END"]),
        Field::new("lowest", Holds::Money).is("r.lowest").of("CASE WHEN r.lowest IS NOT NULL THEN r.currency END").sort(&["coalesce(r.lowest, -1)"]),
        Field::new("highest", Holds::Money).is("r.highest").of("CASE WHEN r.highest IS NOT NULL THEN r.currency END").sort(&["coalesce(r.highest, -1)"]),
        Field::new("prices", Holds::Number).is("r.prices").sort(&["r.prices"]),
        Field::new("clubs", Holds::Number).is("r.priced").sort(&["r.priced"]),
        Field::new("missing", Holds::Number).is("r.missing").sort(&["r.missing"]),
        Field::new("next_on", Holds::Day).is("r.next_on").empty("r.next_on IS NULL").sort(&["coalesce(r.next_on, 'infinity')"]),
    ],
    usual: "name",
    sums: &[],
};

/// A product, and what it costs where you look.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PricedRow {
    pub id: Uuid,
    pub kind: String,
    pub name: String,
    /// The club where it is sold, or how many there are.
    #[serde(rename = "where")]
    pub place: String,
    /// `monthly`, `yearly` or `once`, for a plan.
    pub every: Option<String>,
    /// The lowest price at any of the clubs today. Null without a price, and where the clubs have several currencies and
    /// the question names none.
    pub lowest_minor: Option<i64>,
    pub highest_minor: Option<i64>,
    pub currency: Option<String>,
    /// How many currencies its prices are in.
    pub currencies: i64,
    /// Its prices, those that begin later included.
    pub prices: i64,
    /// Clubs that sell it and have a price for it today, in their own currency.
    pub clubs: i64,
    /// Clubs that sell it and have none.
    pub missing: i64,
    /// The next day one of its prices changes, begins or ends.
    pub next_on: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct PricedPage {
    pub rows: Vec<PricedRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// These rows of the list of what is sold, in this order.
pub(crate) async fn priced_rows(db: &mut PgConnection, asked: &Asked, ids: &[Uuid]) -> Result<Vec<PricedRow>> {
    let columns = "r.id, r.kind, r.name, r.place, r.every, r.lowest AS lowest_minor, r.highest AS highest_minor, r.currency, r.currencies, r.prices, r.priced AS clubs, r.missing, r.next_on";
    asked.read(db, columns, ids).await
}

/// A page of what is sold, with what it costs.
#[utoipa::path(get, path = "/v1/prices/page", operation_id = "pagePrices", tag = "Content", params(Ask),
    responses((status = 200, body = PricedPage), (status = 422, body = Problem)))]
pub async fn page_prices(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<PricedPage>> {
    let asked = PRICED.read(&mut *app.pool.acquire().await?, &question, drafts(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(PricedPage { rows: priced_rows(&mut *app.pool.acquire().await?, &asked, &ids).await?, place }))
}

/// Places spread over the list of prices, for moving through it quickly.
#[utoipa::path(get, path = "/v1/prices/marks", operation_id = "markPrices", tag = "Content", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn mark_prices(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(PRICED.read(&mut *app.pool.acquire().await?, &question, drafts(&caller)?).await?.marks(&app.pool).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ClubPrice {
    pub club_id: Uuid,
    pub club: String,
    /// The record of the price that counts there today. Null when the club has none.
    pub price_id: Option<Uuid>,
    pub amount_minor: Option<i64>,
    /// The currency of the club.
    pub currency: String,
    /// The days it counts, for a price that is only for a while.
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
}

/// What a product costs at each club that sells it, among the clubs you may see. Those without a price come first.
#[utoipa::path(get, path = "/v1/content/{id}/prices", operation_id = "listProductPrices", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = [ClubPrice]), (status = 404, body = Problem)))]
pub async fn product_prices(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<ClubPrice>>> {
    let mine = drafts(&caller)?;
    let mut db = app.pool.acquire().await?;
    let on = super::today(&mut db, mine.as_deref().unwrap_or_default()).await?;
    let known: Option<Vec<Uuid>> = sqlx::query_scalar(
        "SELECT coalesce((SELECT v.clubs FROM catalog.standing_version v WHERE v.item_id = i.id AND (v.starts_on IS NULL OR v.starts_on <= $2) ORDER BY v.starts_on DESC NULLS LAST, v.number DESC LIMIT 1), '{}') FROM catalog.item i WHERE i.id = $1",
    )
    .bind(id)
    .bind(on)
    .fetch_optional(&mut *db)
    .await?;
    if !known.is_some_and(|clubs| overlaps(&mine, &clubs)) {
        return Err(Error::not_found("record"));
    }
    let charged = charged!().replace("{today}", "$2::date").replace("{at}", "$3");
    let sql = format!(
        "{charged} SELECT club AS club_id, club_name AS club, item_id AS price_id, amount_minor, currency, first_on AS starts_on, last_on AS ends_on FROM charged WHERE product = $1 ORDER BY item_id IS NOT NULL, lower(club_name), club"
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(id).bind(on).bind(mine).fetch_all(&mut *db).await?))
}
