//! What a club sells at the desk, and how many it has. The count is always the sum of its movements.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::Club;
use crate::app::App;
use crate::auth::Caller;
use crate::billing::books::Books;
use crate::billing::settings;
use crate::catalog;
use crate::change::{Answer, and, audit, begin_change, event, expected_version, refused};
use crate::error::{Error, Problem, Result};
use crate::people::like;

/// An item as it stands at one club.
#[derive(Serialize, Deserialize, FromRow, Clone, ToSchema)]
pub struct Shelf {
    pub id: Uuid,
    pub club_id: Uuid,
    pub name: String,
    pub category: Option<String>,
    pub barcodes: Vec<String>,
    pub price_minor: i64,
    pub currency: String,
    /// The published product it is sold as at this club, which says its account and tax.
    pub product_id: Option<Uuid>,
    pub product: Option<String>,
    /// What has to be chosen before it can be sold.
    #[sqlx(default)]
    pub not_yet: Option<String>,
    /// All rates together in millionths. 88750 is 8.875 percent.
    pub tax_ppm: i64,
    /// Each rate in millionths. The tax of a line is worked out for each of them.
    #[sqlx(default)]
    pub tax_rates: Vec<i32>,
    /// The price has the tax in it. Otherwise it is added.
    #[sqlx(default)]
    pub tax_included: bool,
    /// The account its income goes to.
    #[sqlx(default)]
    #[serde(skip)]
    pub income: String,
    /// Its tax category, and the name and rate of each tax it is sold with.
    #[sqlx(skip)]
    #[serde(skip)]
    pub taxed: (Option<String>, Vec<(String, i32)>),
    /// A service is sold and never counted.
    pub counted: bool,
    pub on_hand: i32,
    pub low_at: Option<i32>,
    pub version: i32,
    /// How many were sold at this club in the last 30 days. Only in the list of what a club sells.
    #[sqlx(default)]
    #[serde(default)]
    #[schema(required = true)]
    pub sold_lately: i64,
}
/// Where the income of an item goes that is not sold as a product yet.
pub(crate) const SHOP_INCOME: &str = "desk_sales";

const SHELF: &str =
    "SELECT i.id, c.club_id, i.name, i.category, ARRAY(SELECT barcode FROM desk.item_barcode WHERE item_id = i.id ORDER BY barcode) AS barcodes,
    c.price_minor, c.currency::text AS currency, c.product_id, (SELECT title FROM catalog.version WHERE item_id = c.product_id ORDER BY number DESC LIMIT 1) AS product, c.tax_rate::bigint * 100 AS tax_ppm, i.counted, c.on_hand, c.low_at, c.version
  FROM desk.item i JOIN desk.item_club c ON c.item_id = i.id";

pub async fn shelf(db: &mut PgConnection, item: Uuid, club: Uuid) -> Result<Shelf> {
    shelves(db, &[item], club).await?.pop().ok_or_else(|| Error::not_found("item at this club"))
}

/// These items at a club, all read at once. One that the club does not have is left out.
pub async fn shelves(db: &mut PgConnection, items: &[Uuid], club: Uuid) -> Result<Vec<Shelf>> {
    let found = sqlx::query_as(crate::db::fixed(format!("{SHELF} WHERE i.id = ANY($1) AND c.club_id = $2"))).bind(items).bind(club).fetch_all(&mut *db).await?;
    booked(db, club, found).await
}

/// The account and the tax of each item, from the product it is sold as.
async fn booked(db: &mut PgConnection, club: Uuid, mut items: Vec<Shelf>) -> Result<Vec<Shelf>> {
    for i in &mut items {
        i.income = SHOP_INCOME.into();
        i.tax_rates = i32::try_from(i.tax_ppm).into_iter().filter(|r| *r > 0).collect();
        i.taxed = (None, i.tax_rates.iter().map(|r| ("Tax".into(), *r)).collect());
    }
    if items.iter().all(|i| i.product_id.is_none()) {
        return Ok(items);
    }
    let club = settings::as_it_is(&mut *db, club).await?;
    let (books, rates) = (Books::read(db, &club, club.today).await?, settings::rates(db, club.id, club.today).await?);
    for i in &mut items {
        let Some(product) = i.product_id else { continue };
        let as_sold = books.of(product);
        let taxes = rates.get(&as_sold.tax_category).cloned().unwrap_or_default();
        i.tax_rates = taxes.iter().map(|r| r.1).collect();
        i.taxed = (Some(as_sold.tax_category), taxes);
        i.tax_ppm = i.tax_rates.iter().map(|r| i64::from(*r)).sum();
        i.tax_included = club.settings.prices_include_tax;
        i.income = as_sold.ledger_code;
        i.not_yet = if books.in_shop(product) {
            as_sold.not_yet.map(|n| n.say(&club.name))
        } else {
            let product = i.product.as_deref().unwrap_or("What it was sold as");
            Some(format!("{product} is not sold at {}. Choose what it is sold as.", club.name))
        };
    }
    Ok(items)
}

pub async fn by_barcode(db: &mut PgConnection, barcode: &str, club: Uuid) -> Result<Option<Shelf>> {
    let found: Option<Shelf> = sqlx::query_as(crate::db::fixed(format!(
        "{SHELF} WHERE c.club_id = $2 AND i.retired_at IS NULL AND i.id = (SELECT item_id FROM desk.item_barcode WHERE barcode = $1)"
    )))
    .bind(barcode)
    .bind(club)
    .fetch_optional(&mut *db)
    .await?;
    Ok(booked(db, club, found.into_iter().collect()).await?.pop())
}

pub async fn matching(db: &mut PgConnection, club: Uuid, pattern: &str, limit: i64) -> Result<Vec<Shelf>> {
    let found = sqlx::query_as(crate::db::fixed(format!(
        "{SHELF} WHERE c.club_id = $1 AND i.retired_at IS NULL AND lower(i.name) LIKE $2 ORDER BY i.name, i.id LIMIT $3"
    )))
    .bind(club)
    .bind(pattern)
    .bind(limit)
    .fetch_all(&mut *db)
    .await?;
    booked(db, club, found).await
}

/// Writes one movement of an item at a club. The count follows by itself.
pub async fn move_stock(
    tx: &mut PgConnection,
    (item, club): (Uuid, Uuid),
    kind: &str,
    quantity: i32,
    why: Option<&str>,
    links: (Option<Uuid>, Option<Uuid>),
    actor: &Value,
) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO desk.stock_movement (id, item_id, club_id, kind, quantity, reason, sale_id, transfer_id, actor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(id)
        .bind(item)
        .bind(club)
        .bind(kind)
        .bind(quantity)
        .bind(why)
        .bind(links.0)
        .bind(links.1)
        .bind(actor)
        .execute(tx)
        .await?;
    Ok(id)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StockFilter {
    pub club_id: Uuid,
    pub search: Option<String>,
    /// Only what is at or under the number it should not go below.
    pub low: Option<bool>,
}

/// What a club sells and how many it has.
#[utoipa::path(get, path = "/v1/stock", operation_id = "listStock", tag = "Stock", params(StockFilter), responses((status = 200, body = Vec<Shelf>)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<StockFilter>) -> Result<Json<Vec<Shelf>>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    crate::access::Club::read(&mut db, q.club_id).await?;
    let search = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
    let found = sqlx::query_as(crate::db::fixed(format!(
            "WITH lately AS MATERIALIZED (SELECT l.item_id, sum(l.quantity) AS sold FROM desk.sale s JOIN desk.sale_line l ON l.sale_id = s.id
               WHERE s.club_id = $1 AND s.kind = 'sale' AND s.created_at > now() - interval '30 days' GROUP BY l.item_id)
             SELECT x.*, coalesce(n.sold, 0)::bigint AS sold_lately FROM ({SHELF} WHERE c.club_id = $1 AND i.retired_at IS NULL
               AND ($2::text IS NULL OR lower(i.name) LIKE $2 OR lower(i.category) LIKE $2 OR EXISTS (SELECT 1 FROM desk.item_barcode WHERE item_id = i.id AND lower(barcode) = $3))
               AND (NOT $4 OR (i.counted AND (c.on_hand < 0 OR c.on_hand <= c.low_at)))
             ORDER BY i.category NULLS LAST, i.name, i.id LIMIT 1000) x LEFT JOIN lately n ON n.item_id = x.id ORDER BY x.category NULLS LAST, x.name, x.id"
        )))
        .bind(q.club_id)
        .bind(search.as_deref().map(like))
        .bind(&search)
        .bind(q.low.unwrap_or(false))
        .fetch_all(&mut *db)
        .await?;
    Ok(Json(booked(&mut db, q.club_id, found).await?))
}

/// A published product that items can be sold as.
#[derive(Serialize, ToSchema)]
pub struct ShopProduct {
    pub id: Uuid,
    pub name: String,
    /// All rates together in millionths.
    pub tax_ppm: i64,
    /// What has to be chosen before anything can be sold as this.
    pub not_yet: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtShop {
    pub club_id: Uuid,
}

/// What the items of a club can be sold as.
#[utoipa::path(get, path = "/v1/stock/products", operation_id = "listShopProducts", tag = "Stock", params(AtShop),
    responses((status = 200, body = Vec<ShopProduct>), (status = 404, body = Problem)))]
pub async fn products(State(app): State<App>, caller: Caller, Query(q): Query<AtShop>) -> Result<Json<Vec<ShopProduct>>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = settings::as_it_is(&mut db, q.club_id).await?;
    let (books, rates) = (Books::read(&mut db, &club, club.today).await?, settings::rates(&mut db, club.id, club.today).await?);
    let shop = catalog::for_booking(&mut db, club.id, club.today).await?;
    let one = |p: &catalog::Version| {
        let booked = books.of(p.item_id);
        let tax_ppm = rates.get(&booked.tax_category).into_iter().flatten().map(|r| i64::from(r.1)).sum();
        ShopProduct { id: p.item_id, name: p.title.clone(), tax_ppm, not_yet: booked.not_yet.map(|n| n.say(&club.name)) }
    };
    Ok(Json(shop.all("retail").map(one).collect()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ItemTerms {
    pub club_id: Uuid,
    pub name: String,
    pub category: Option<String>,
    pub barcodes: Vec<String>,
    pub price_minor: i64,
    /// The published product it is sold as at this club, which says its account and tax. A new item needs one. Leave it out to keep what there is.
    pub product_id: Option<Uuid>,
    pub counted: bool,
    pub low_at: Option<i32>,
    /// How many are on the shelf now. Only for a new item.
    pub on_hand: Option<i32>,
}

fn check(terms: &ItemTerms) -> Result<(String, Option<String>, Vec<String>)> {
    let name = terms.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Give it a name."));
    }
    if terms.price_minor < 0 {
        return Err(Error::invalid("price_minor", "A price cannot be below zero."));
    }
    if terms.low_at.is_some_and(|n| n < 0) {
        return Err(Error::invalid("low_at", "This cannot be below zero."));
    }
    if terms.on_hand.is_some_and(|n| n < 0) {
        return Err(Error::invalid("on_hand", "This cannot be below zero."));
    }
    let mut barcodes: Vec<String> = terms.barcodes.iter().map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect();
    barcodes.sort();
    barcodes.dedup();
    let category = terms.category.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(String::from);
    Ok((name, category, barcodes))
}

async fn set_barcodes(tx: &mut PgConnection, item: Uuid, barcodes: &[String]) -> Result<()> {
    sqlx::query("DELETE FROM desk.item_barcode WHERE item_id = $1 AND barcode <> ALL($2)").bind(item).bind(barcodes).execute(&mut *tx).await?;
    for b in barcodes {
        let other: (Uuid,) = sqlx::query_as(
            "INSERT INTO desk.item_barcode (barcode, item_id) VALUES ($1, $2) ON CONFLICT (barcode) DO UPDATE SET barcode = excluded.barcode RETURNING item_id",
        )
        .bind(b)
        .bind(item)
        .fetch_one(&mut *tx)
        .await?;
        if other.0 != item {
            return Err(Error::invalid("barcodes", format!("Another item has the barcode {b}.")));
        }
    }
    Ok(())
}

/// Add an item to a club's shelf.
#[utoipa::path(post, path = "/v1/stock", operation_id = "addItem", tag = "Stock", request_body = ItemTerms,
    responses((status = 201, body = Shelf), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<ItemTerms>) -> Result<Answer> {
    caller.need_at("desk.use", body.club_id)?;
    let (name, category, barcodes) = check(&body)?;
    if body.product_id.is_none() {
        return Err(Error::invalid("product_id", "Choose what it is sold as."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/stock");
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO desk.item (id, name, category, counted) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(name)
        .bind(category)
        .bind(body.counted)
        .execute(&mut **tx)
        .await?;
    set_barcodes(tx, id, &barcodes).await?;
    put_on_shelf(tx, id, &club, &body, None).await?;
    if let Some(n) = body.on_hand.filter(|n| *n > 0 && body.counted) {
        move_stock(tx, (id, club.id), "delivery", n, Some("First count"), (None, None), &actor).await?;
    }
    let made = shelf(tx, id, club.id).await?;
    audit(tx, &actor, "item.added", ("item", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "item.added", ("item", id), 1, json!({ "club_id": club.id })).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, made.version, &made)?).await
}

/// `was` is what it is sold as already, which nobody has to choose again to change a price.
async fn put_on_shelf(tx: &mut PgConnection, item: Uuid, club: &Club, terms: &ItemTerms, was: Option<Uuid>) -> Result<()> {
    // The release before knows only one rate, which it adds to the price.
    let mut rate: Option<i64> = None;
    if let Some(product) = terms.product_id.filter(|p| Some(*p) != was) {
        let club = settings::as_it_is(&mut *tx, club.id).await?;
        let books = Books::read(&mut *tx, &club, club.today).await?;
        if !books.in_shop(product) {
            return Err(Error::invalid("product_id", "Choose one of the shop items that are published at this club."));
        }
        if let Some(why) = books.of(product).not_yet {
            return Err(Error::invalid("product_id", why.say(&club.name)));
        }
        let rates = settings::rates(&mut *tx, club.id, club.today).await?;
        let all: i64 = rates.get(&books.of(product).tax_category).into_iter().flatten().map(|r| i64::from(r.1)).sum();
        rate = Some(if club.settings.prices_include_tax { 0 } else { ((all + 50) / 100).min(10_000) });
    }
    sqlx::query(
        "INSERT INTO desk.item_club (item_id, club_id, price_minor, currency, product_id, low_at, tax_rate) VALUES ($1, $2, $3, $4, $5, $6, coalesce($7::bigint, 0)::int)
         ON CONFLICT (item_id, club_id) DO UPDATE SET price_minor = excluded.price_minor, product_id = coalesce(excluded.product_id, desk.item_club.product_id), low_at = excluded.low_at,
           tax_rate = coalesce($7::bigint::int, desk.item_club.tax_rate), version = desk.item_club.version + 1, updated_at = now()",
    )
    .bind(item)
    .bind(club.id)
    .bind(terms.price_minor)
    .bind(&club.currency)
    .bind(terms.product_id)
    .bind(terms.low_at)
    .bind(rate)
    .execute(tx)
    .await?;
    Ok(())
}

/// Change an item and its price at a club. Send `If-Match` with the version you read.
#[utoipa::path(put, path = "/v1/stock/{id}", operation_id = "changeItem", tag = "Stock", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ItemTerms,
    responses((status = 200, body = Shelf), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<ItemTerms>) -> Result<Answer> {
    caller.need_at("desk.use", body.club_id)?;
    let version = expected_version(&headers)?;
    let (name, category, barcodes) = check(&body)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/stock/{id} {version}"));
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    sqlx::query("SELECT 1 FROM desk.item WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let before = shelf(tx, id, club.id).await?;
    if before.version != version {
        return Err(Error::stale());
    }
    let shared = (&before.name, &before.category, before.counted, &before.barcodes) != (&name, &category, body.counted, &barcodes);
    if shared && let Some(own) = caller.clubs("desk.use")? {
        let elsewhere: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM desk.item_club WHERE item_id = $1 AND club_id <> ALL($2))")
            .bind(id)
            .bind(own)
            .fetch_one(&mut **tx)
            .await?;
        if elsewhere {
            return Err(Error::forbidden(
                "Other clubs sell this too. Only someone who works for all of them can change its name, kind or barcodes. The price here is yours to change.",
            ));
        }
    }
    sqlx::query("UPDATE desk.item SET name = $2, category = $3, counted = $4, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(name)
        .bind(category)
        .bind(body.counted)
        .execute(&mut **tx)
        .await?;
    set_barcodes(tx, id, &barcodes).await?;
    put_on_shelf(tx, id, &club, &body, before.product_id).await?;
    let after = shelf(tx, id, club.id).await?;
    let actor = caller.actor();
    let (action, price) =
        if before.price_minor == after.price_minor { ("item.edited", json!({})) } else { ("item.price_set", json!({ "amount_minor": after.price_minor })) };
    audit(tx, &actor, action, ("item", id), None, Some(serde_json::to_value(&before)?), Some(and(&after, price)?)).await?;
    event(tx, &actor, "item.changed", ("item", id), after.version, json!({ "club_id": club.id })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// Stop selling an item everywhere. Its history stays.
#[utoipa::path(post, path = "/v1/stock/{id}/retire", operation_id = "retireItem", tag = "Stock", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn retire(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("desk.use")?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/stock/{id}/retire"));
    let tx = &mut change.tx;
    let done: Option<(i32,)> =
        sqlx::query_as("UPDATE desk.item SET retired_at = now(), version = version + 1 WHERE id = $1 AND retired_at IS NULL RETURNING version")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (version,) = done.ok_or_else(|| Error::not_found("item on sale"))?;
    // Its barcodes are free for whatever replaces it.
    sqlx::query("DELETE FROM desk.item_barcode WHERE item_id = $1").bind(id).execute(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "item.retired", ("item", id), None, None, None).await?;
    event(tx, &actor, "item.retired", ("item", id), version, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Movement {
    pub id: Uuid,
    pub kind: String,
    pub quantity: i32,
    pub reason: Option<String>,
    pub sale_id: Option<Uuid>,
    /// The other club of a transfer.
    pub other_club: Option<String>,
    pub by: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Everything that changed the count of an item at a club, newest first.
#[utoipa::path(get, path = "/v1/stock/{id}/movements", operation_id = "listMovements", tag = "Stock", params(("id" = Uuid, Path), crate::access::AtClub),
    responses((status = 200, body = Vec<Movement>)))]
pub async fn movements(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<crate::access::AtClub>) -> Result<Json<Vec<Movement>>> {
    caller.need_at("desk.use", q.club_id)?;
    let here: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM desk.item_club WHERE item_id = $1 AND club_id = $2)")
        .bind(id)
        .bind(q.club_id)
        .fetch_one(&app.pool)
        .await?;
    if !here {
        return Err(Error::not_found("item"));
    }
    Ok(Json(
        sqlx::query_as(
            "SELECT m.id, m.kind, m.quantity, m.reason, m.sale_id, m.actor->>'name' AS by, m.created_at,
               (SELECT c.name FROM desk.stock_movement o JOIN platform.club c ON c.id = o.club_id WHERE o.transfer_id = m.transfer_id AND o.id <> m.id) AS other_club
             FROM desk.stock_movement m WHERE m.item_id = $1 AND m.club_id = $2 ORDER BY m.id DESC LIMIT 100",
        )
        .bind(id)
        .bind(q.club_id)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewMovement {
    pub club_id: Uuid,
    /// `delivery`, `recount`, `adjustment`, `write_off` or `transfer`.
    pub kind: String,
    /// How many came, were lost or were sent. For a recount, how many there are. For an adjustment, more or fewer.
    pub quantity: i32,
    pub reason: Option<String>,
    /// Where a transfer goes.
    pub to_club_id: Option<Uuid>,
}

/// Change how many there are. Answers with the item as it stands after.
#[utoipa::path(post, path = "/v1/stock/{id}/movements", operation_id = "moveStock", tag = "Stock", params(("id" = Uuid, Path)), request_body = NewMovement,
    responses((status = 201, body = Shelf), (status = 422, body = Problem)))]
pub async fn add_movement(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewMovement>) -> Result<Answer> {
    caller.need_at("desk.use", body.club_id)?;
    if let Some(to) = body.to_club_id {
        caller.need_at("desk.use", to)?;
    }
    let why = body.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/stock/{id}/movements"));
    let tx = &mut change.tx;
    // A recount is a difference from what is there now, so the row is held while it is worked out.
    // Both shelves of a transfer are taken in one order, so two transfers never wait for each other.
    sqlx::query("SELECT 1 FROM desk.item_club WHERE item_id = $1 AND club_id = ANY($2) ORDER BY club_id FOR UPDATE")
        .bind(id)
        .bind(vec![body.club_id, body.to_club_id.unwrap_or(body.club_id)])
        .execute(&mut **tx)
        .await?;
    let before = shelf(tx, id, body.club_id).await?;
    if !before.counted {
        return Err(Error::conflict("This item is not counted."));
    }
    let actor = caller.actor();
    let more = |n: i32| if n > 0 { Ok(n) } else { Err(Error::invalid("quantity", "This must be at least 1.")) };
    let because = || why.ok_or_else(|| Error::invalid("reason", "Give a reason."));
    let quantity = match body.kind.as_str() {
        "delivery" => more(body.quantity)?,
        "recount" if body.quantity >= 0 => body.quantity - before.on_hand,
        "recount" => return Err(Error::invalid("quantity", "A count cannot be below zero.")),
        "adjustment" if body.quantity != 0 => {
            because()?;
            body.quantity
        }
        "adjustment" => return Err(Error::invalid("quantity", "Enter how many to add or take away.")),
        "write_off" => {
            because()?;
            -more(body.quantity)?
        }
        "transfer" => -more(body.quantity)?,
        _ => return Err(Error::invalid("kind", "Use delivery, recount, adjustment, write_off or transfer.")),
    };
    let transfer = (body.kind == "transfer").then(Uuid::now_v7);
    move_stock(tx, (id, body.club_id), &body.kind, quantity, why, (None, transfer), &actor).await?;
    if transfer.is_some() {
        let to = body.to_club_id.filter(|c| *c != body.club_id).ok_or_else(|| Error::invalid("to_club_id", "Choose the club it goes to."))?;
        let to = Club::read(tx, to).await?;
        if before.on_hand < body.quantity {
            return Err(Error::invalid("quantity", format!("There are {} here.", before.on_hand)));
        }
        // The other club may never have sold it. It starts there at the same price, in the same currency.
        let known: Option<(Uuid,)> =
            sqlx::query_as("SELECT item_id FROM desk.item_club WHERE item_id = $1 AND club_id = $2").bind(id).bind(to.id).fetch_optional(&mut **tx).await?;
        if known.is_none() {
            if to.currency.trim() != before.currency.trim() {
                return Err(Error::invalid("to_club_id", format!("{} uses another currency. Add the item there with its price first.", to.name)));
            }
            sqlx::query("INSERT INTO desk.item_club (item_id, club_id, price_minor, currency, tax_rate, product_id, low_at) SELECT $1, $2, $3, $4, tax_rate, product_id, $6 FROM desk.item_club WHERE item_id = $1 AND club_id = $5")
                .bind(id)
                .bind(to.id)
                .bind(before.price_minor)
                .bind(&to.currency)
                .bind(body.club_id)
                .bind(before.low_at)
                .execute(&mut **tx)
                .await
                .map_err(refused("item_club_pkey", "The other club just added this item. Try again."))?;
        }
        move_stock(tx, (id, to.id), "transfer", body.quantity, why, (None, transfer), &actor).await?;
    }
    let after = shelf(tx, id, body.club_id).await?;
    let action = format!("stock.{}", body.kind);
    audit(
        tx,
        &actor,
        &action,
        ("item", id),
        None,
        Some(json!({ "on_hand": before.on_hand })),
        Some(json!({ "on_hand": after.on_hand, "reason": why, "club_id": body.club_id, "with_id": body.to_club_id })),
    )
    .await?;
    event(tx, &actor, &action, ("item", id), after.version, json!({ "club_id": body.club_id, "quantity": quantity })).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, after.version, &after)?).await
}
