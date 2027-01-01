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
use crate::change::{Answer, and, audit, begin_change, event, expected_version, refused};
use crate::error::{Error, Problem, Result, Sent};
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
    /// Hundredths of a percent, added to the price.
    pub tax_rate: i32,
    /// A service is sold and never counted.
    pub counted: bool,
    pub on_hand: i32,
    pub low_at: Option<i32>,
    pub version: i32,
    /// What members pay for it here, when that is less than the price.
    #[sqlx(json)]
    pub rates: Vec<ItemRate>,
    /// How many were sold at this club in the last 30 days. Only in the list of what a club sells.
    #[sqlx(default)]
    #[serde(default)]
    #[schema(required = true)]
    pub sold_lately: i64,
}

impl Shelf {
    /// What somebody pays who is a member by these plans: the lowest of what they may have, and never more than the usual price.
    pub fn price_for(&self, member_of: &[Uuid]) -> i64 {
        let theirs = |r: &&ItemRate| r.plan_id.map_or(!member_of.is_empty(), |p| member_of.contains(&p));
        self.rates.iter().filter(theirs).map(|r| r.price_minor).fold(self.price_minor, i64::min)
    }
}

/// A price for members. It goes by the person the sale is for, not by who pays.
#[derive(Serialize, Deserialize, Clone, PartialEq, ToSchema)]
pub struct ItemRate {
    /// Empty for every member.
    pub plan_id: Option<Uuid>,
    #[serde(default)]
    #[schema(read_only)]
    pub plan: Option<String>,
    pub price_minor: i64,
}

pub(crate) const SHELF: &str =
    "SELECT i.id, c.club_id, i.name, i.category, ARRAY(SELECT barcode FROM desk.item_barcode WHERE item_id = i.id ORDER BY barcode) AS barcodes,
    c.price_minor, c.currency::text AS currency, c.tax_rate, i.counted, c.on_hand, c.low_at, c.version,
    coalesce((SELECT jsonb_agg(jsonb_build_object('plan_id', r.plan_id, 'plan', p.name, 'price_minor', r.price_minor) ORDER BY p.name NULLS FIRST, r.id)
      FROM desk.item_rate r LEFT JOIN catalog.plan p ON p.id = r.plan_id WHERE r.item_id = i.id AND r.club_id = c.club_id), '[]') AS rates
  FROM desk.item i JOIN desk.item_club c ON c.item_id = i.id";

pub async fn shelf(db: &mut PgConnection, item: Uuid, club: Uuid) -> Result<Shelf> {
    let found = sqlx::query_as(crate::db::fixed(format!("{SHELF} WHERE i.id = $1 AND c.club_id = $2"))).bind(item).bind(club).fetch_optional(db).await?;
    found.ok_or_else(|| Error::not_found("item at this club"))
}

pub async fn by_barcode(db: &mut PgConnection, barcode: &str, club: Uuid) -> Result<Option<Shelf>> {
    Ok(sqlx::query_as(crate::db::fixed(format!(
        "{SHELF} WHERE c.club_id = $2 AND i.retired_at IS NULL AND i.id = (SELECT item_id FROM desk.item_barcode WHERE barcode = $1)"
    )))
    .bind(barcode)
    .bind(club)
    .fetch_optional(db)
    .await?)
}

pub async fn matching(db: &mut PgConnection, club: Uuid, pattern: &str, limit: i64) -> Result<Vec<Shelf>> {
    Ok(sqlx::query_as(crate::db::fixed(format!(
        "{SHELF} WHERE c.club_id = $1 AND i.retired_at IS NULL AND lower(i.name) LIKE $2 ORDER BY i.name, i.id LIMIT $3"
    )))
    .bind(club)
    .bind(pattern)
    .bind(limit)
    .fetch_all(db)
    .await?)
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
    crate::access::Club::read(&mut *app.pool.acquire().await?, q.club_id).await?;
    let search = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
    Ok(Json(
        sqlx::query_as(crate::db::fixed(format!(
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
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ItemTerms {
    pub club_id: Uuid,
    pub name: String,
    pub category: Option<String>,
    pub barcodes: Vec<String>,
    pub price_minor: i64,
    /// Hundredths of a percent, added to the price.
    pub tax_rate: i32,
    pub counted: bool,
    pub low_at: Option<i32>,
    /// How many are on the shelf now. Only for a new item.
    pub on_hand: Option<i32>,
    /// What members pay here instead. Left out, it stays as it is, and an empty list ends it.
    pub rates: Option<Vec<ItemRate>>,
}

fn check(terms: &ItemTerms) -> Result<(String, Option<String>, Vec<String>)> {
    let name = terms.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Give it a name."));
    }
    if terms.price_minor < 0 {
        return Err(Error::invalid("price_minor", "A price cannot be below zero."));
    }
    if !(0..=10_000).contains(&terms.tax_rate) {
        return Err(Error::invalid("tax_rate", "Use a rate from 0 to 100 percent."));
    }
    if terms.low_at.is_some_and(|n| n < 0) {
        return Err(Error::invalid("low_at", "This cannot be below zero."));
    }
    if terms.on_hand.is_some_and(|n| n < 0) {
        return Err(Error::invalid("on_hand", "This cannot be below zero."));
    }
    let rates = terms.rates.as_deref().unwrap_or_default();
    if rates.len() > 100 {
        return Err(Error::invalid("rates", "Use at most 100 prices for members."));
    }
    if rates.iter().any(|r| r.price_minor < 0 || r.price_minor >= terms.price_minor) {
        return Err(Error::invalid("rates", "A member price has to be lower than the regular price."));
    }
    if rates.iter().enumerate().any(|(n, r)| rates[..n].iter().any(|o| o.plan_id == r.plan_id)) {
        return Err(Error::invalid("rates", "Give each plan one price."));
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

async fn set_rates(tx: &mut PgConnection, item: Uuid, club: Uuid, rates: &[ItemRate]) -> Result<()> {
    sqlx::query("DELETE FROM desk.item_rate WHERE item_id = $1 AND club_id = $2").bind(item).bind(club).execute(&mut *tx).await?;
    for r in rates {
        sqlx::query("INSERT INTO desk.item_rate (item_id, club_id, plan_id, price_minor) VALUES ($1, $2, $3, $4)")
            .bind(item)
            .bind(club)
            .bind(r.plan_id)
            .bind(r.price_minor)
            .execute(&mut *tx)
            .await
            .map_err(refused("item_rate_plan_id_fkey", "Choose a membership from the list."))?;
    }
    Ok(())
}

/// Add an item to a club's shelf. Only a person can do this.
#[utoipa::path(post, path = "/v1/stock", operation_id = "addItem", tag = "Stock", request_body = ItemTerms,
    responses((status = 201, body = Shelf), (status = 422, body = Problem)))]
pub async fn add(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<ItemTerms>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("access.manage", body.club_id)?;
    let (name, category, barcodes) = check(&body)?;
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
    put_on_shelf(tx, id, &club, &body).await?;
    set_rates(tx, id, club.id, body.rates.as_deref().unwrap_or_default()).await?;
    if let Some(n) = body.on_hand.filter(|n| *n > 0 && body.counted) {
        move_stock(tx, (id, club.id), "delivery", n, Some("First count"), (None, None), &actor).await?;
    }
    let made = shelf(tx, id, club.id).await?;
    audit(tx, &actor, "item.added", ("item", id), None, None, Some(serde_json::to_value(&made)?)).await?;
    event(tx, &actor, "item.added", ("item", id), 1, json!({ "club_id": club.id })).await?;
    change.finish(&app, Answer::new(StatusCode::CREATED, made.version, &made)?).await
}

async fn put_on_shelf(tx: &mut PgConnection, item: Uuid, club: &Club, terms: &ItemTerms) -> Result<()> {
    sqlx::query(
        "INSERT INTO desk.item_club (item_id, club_id, price_minor, currency, tax_rate, low_at) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (item_id, club_id) DO UPDATE SET price_minor = excluded.price_minor, tax_rate = excluded.tax_rate, low_at = excluded.low_at,
           version = desk.item_club.version + 1, updated_at = now()",
    )
    .bind(item)
    .bind(club.id)
    .bind(terms.price_minor)
    .bind(&club.currency)
    .bind(terms.tax_rate)
    .bind(terms.low_at)
    .execute(tx)
    .await?;
    Ok(())
}

/// Change an item and its price at a club. Send `If-Match` with the version you read. Only a person can do this.
#[utoipa::path(put, path = "/v1/stock/{id}", operation_id = "changeItem", tag = "Stock", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ItemTerms,
    responses((status = 200, body = Shelf), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ItemTerms>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("access.manage", body.club_id)?;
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
    if shared && let Some(own) = caller.clubs("access.manage")? {
        let elsewhere: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM desk.item_club WHERE item_id = $1 AND club_id <> ALL($2))")
            .bind(id)
            .bind(own)
            .fetch_one(&mut **tx)
            .await?;
        if elsewhere {
            return Err(Error::forbidden(
                "Other clubs sell this too. Only someone with access to all of them can change its name, category or barcodes. You can change the price at this club.",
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
    put_on_shelf(tx, id, &club, &body).await?;
    match &body.rates {
        Some(rates) => set_rates(tx, id, club.id, rates).await?,
        // The ones that stay have to be lower than the price of now.
        None if before.rates.iter().any(|r| r.price_minor >= body.price_minor) => {
            return Err(Error::invalid("price_minor", "The member price would no longer be lower. Change it too."));
        }
        None => {}
    }
    let after = shelf(tx, id, club.id).await?;
    let actor = caller.actor();
    let (action, price) = if before.price_minor != after.price_minor {
        ("item.price_set", json!({ "amount_minor": after.price_minor }))
    } else if before.rates != after.rates {
        ("item.member_price_set", json!({}))
    } else {
        ("item.edited", json!({}))
    };
    audit(tx, &actor, action, ("item", id), None, Some(serde_json::to_value(&before)?), Some(and(&after, price)?)).await?;
    event(tx, &actor, "item.changed", ("item", id), after.version, json!({ "club_id": club.id })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}

/// Stop selling an item everywhere. Its history stays. Only a person can do this.
#[utoipa::path(post, path = "/v1/stock/{id}/retire", operation_id = "retireItem", tag = "Stock", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
pub async fn retire(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("access.manage")?;
    caller.person()?;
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
pub async fn add_movement(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewMovement>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    if let Some(to) = body.to_club_id {
        caller.need_at("desk.use", to)?;
    }
    if !["delivery", "recount"].contains(&body.kind.as_str()) {
        caller.person()?;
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
            return Err(Error::invalid("quantity", format!("Only {} in stock here.", before.on_hand)));
        }
        // The other club may never have sold it. It starts there at the same prices, in the same currency.
        let known: Option<(Uuid,)> =
            sqlx::query_as("SELECT item_id FROM desk.item_club WHERE item_id = $1 AND club_id = $2").bind(id).bind(to.id).fetch_optional(&mut **tx).await?;
        if known.is_none() {
            if to.currency.trim() != before.currency.trim() {
                return Err(Error::invalid("to_club_id", format!("{} uses another currency. Add the item there with its price first.", to.name)));
            }
            sqlx::query("INSERT INTO desk.item_club (item_id, club_id, price_minor, currency, tax_rate, low_at) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(id)
                .bind(to.id)
                .bind(before.price_minor)
                .bind(&to.currency)
                .bind(before.tax_rate)
                .bind(before.low_at)
                .execute(&mut **tx)
                .await
                .map_err(refused("item_club_pkey", "The other club just added this item. Try again."))?;
            set_rates(tx, id, to.id, &before.rates).await?;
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
