//! Finding what the clubs sell at their desks.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::desks_seen_by;
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};
use crate::stock::{SHELF, Shelf};

pub(crate) static STOCK: List = List {
    name: "stock",
    from: "desk.item_club r JOIN desk.item i ON i.id = r.item_id AND i.retired_at IS NULL",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    many: None,
    search: "(lower(i.name || ' ' || coalesce(i.category, '')) LIKE {} OR EXISTS (SELECT 1 FROM desk.item_barcode b WHERE b.item_id = i.id AND lower(b.barcode) LIKE {}))",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(i.name)"]),
        Field::new("category", Holds::Text).empty("i.category IS NULL").sort(&["coalesce(lower(i.category), '')"]),
        Field::new("price", Holds::Money).is("r.price_minor").of("r.currency").within("r.currency = {currency}").sort(&["r.price_minor"]),
        // What is not counted has no number, and stands after what has one.
        Field::new("on_hand", Holds::Number)
            .is("CASE WHEN i.counted THEN r.on_hand END")
            .sort(&["CASE WHEN i.counted THEN r.on_hand ELSE 2147483647 END::bigint"]),
        // How far it is below the number at which it runs low.
        Field::new("missing", Holds::Number)
            .is("CASE WHEN i.counted THEN coalesce(r.low_at, 0) - r.on_hand END")
            .sort(&["CASE WHEN i.counted THEN coalesce(r.low_at, 0) - r.on_hand ELSE -2147483648 END::bigint"]),
        Field::new("counted", Holds::Yes).is("i.counted"),
        Field::new("low", Holds::Yes).is("i.counted AND (r.on_hand < 0 OR r.on_hand <= r.low_at)"),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("item_id", Holds::Id).is("r.item_id = ANY({})"),
    ],
    usual: "name",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ListedItem {
    /// Of the item at this club.
    #[sqlx(rename = "row_id")]
    pub id: Uuid,
    pub club: String,
    /// Of the club, so a time can be read as its clock shows it.
    pub time_zone: String,
    #[sqlx(flatten)]
    pub item: Shelf,
}

#[derive(Serialize, ToSchema)]
pub struct ListedItems {
    pub rows: Vec<ListedItem>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A page of what the clubs sell and how many they have.
#[utoipa::path(get, path = "/v1/stock/page", operation_id = "pageStock", tag = "Stock", params(Ask),
    responses((status = 200, body = ListedItems), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedItems>> {
    let asked = STOCK.read(&mut *app.pool.acquire().await?, &ask, desks_seen_by(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = rows(&mut *app.pool.acquire().await?, &ids).await?;
    Ok(Json(ListedItems { rows, place }))
}

async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<ListedItem>> {
    Ok(sqlx::query_as(crate::db::fixed(format!(
        "SELECT x.id AS row_id, v.name AS club, v.time_zone, s.* FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN desk.item_club k ON k.id = x.id
           JOIN platform.club v ON v.id = k.club_id CROSS JOIN LATERAL ({SHELF} WHERE c.item_id = k.item_id AND c.club_id = k.club_id) s ORDER BY x.n"
    )))
    .bind(ids)
    .fetch_all(db)
    .await?)
}

/// The same for a file. What is not counted has no number there either.
pub(crate) async fn rows_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let rows = rows(db, ids).await?.into_iter().map(|r| {
        let (club, i) = (r.club, r.item);
        let (on_hand, missing) = if i.counted { (Some(i.on_hand), Some((i.low_at.unwrap_or(0) - i.on_hand).max(0))) } else { (None, None) };
        json!({ "name": i.name, "category": i.category, "club": club, "barcodes": i.barcodes, "price_minor": i.price_minor, "currency": i.currency,
            "on_hand": on_hand, "low_at": i.low_at, "missing": missing })
    });
    Ok(rows.collect())
}

/// Places spread over the list of items, for moving through it quickly.
#[utoipa::path(get, path = "/v1/stock/marks", operation_id = "markStock", tag = "Stock", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = STOCK.read(&mut *app.pool.acquire().await?, &ask, desks_seen_by(&caller)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
