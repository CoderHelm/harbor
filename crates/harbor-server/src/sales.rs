//! Desk sales, returns, money toward a balance, and the cash drawer. Each posts a balanced ledger entry.
//! Money toward a balance is a payment like any other in billing, which settles the oldest bill with it.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use harbor_core::tax::taxes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{AtClub, Club, at_desk, blocked};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::ledger::{Post, post};
use crate::billing::payments::{self, ByHand, Meant, by_hand};
use crate::billing::{desk_sales, invoices, settings};
use crate::change::{Answer, audit, begin_change, event, refused};
use crate::error::{Error, Problem, Result};
use crate::pack_sales;
use crate::people;
use crate::stock;
use crate::tender::{self, Posting, Tender};
use crate::till;

/// The account of a payer at a club, made when it is their first charge there.
async fn account(tx: &mut PgConnection, payer: Uuid, club: &Club) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, $4)
         ON CONFLICT (person_id, club_id, currency) DO UPDATE SET currency = excluded.currency RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(payer)
    .bind(club.id)
    .bind(&club.currency)
    .fetch_one(tx)
    .await?)
}

/// Holds every account that pays, in one order, so that sales and a billing run never wait for each other. For a return that is
/// also whoever the sale was charged to, however the money goes back.
async fn hold_payers(tx: &mut PgConnection, payments: &[PayWith], club: &Club, returns: Option<Uuid>) -> Result<()> {
    let mut payers: Vec<Uuid> = payments.iter().filter_map(payer_of).collect();
    payers.sort_unstable();
    payers.dedup();
    if payers.len() > 1 {
        sqlx::query(
            "INSERT INTO billing.account (id, person_id, club_id, currency) SELECT gen_random_uuid(), p.id, $2, $3 FROM people.person p WHERE p.id = ANY($1) ORDER BY p.id
             ON CONFLICT (person_id, club_id, currency) DO NOTHING",
        )
        .bind(&payers)
        .bind(club.id)
        .bind(&club.currency)
        .execute(&mut *tx)
        .await?;
    }
    if payers.len() > 1 || returns.is_some() {
        sqlx::query(
            "SELECT id FROM billing.account WHERE (person_id = ANY($1) AND club_id = $2 AND currency = $3) OR id IN (SELECT account_id FROM desk.sale_payment WHERE sale_id = $4 AND method = 'on_account')
             ORDER BY id FOR UPDATE",
        )
        .bind(&payers)
        .bind(club.id)
        .bind(&club.currency)
        .bind(returns)
        .execute(tx)
        .await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PayMethod {
    pub code: String,
    pub name: String,
    /// What the clerk must write down, when there is something.
    pub asks: Option<String>,
    pub switched_on: bool,
    /// Whether Harbor can take it yet.
    #[sqlx(skip)]
    pub ready: bool,
}

async fn methods_at(db: &mut PgConnection, club: Uuid) -> Result<Vec<PayMethod>> {
    let mut rows: Vec<PayMethod> = sqlx::query_as(
        "SELECT m.code, m.name, m.asks, c.method IS NOT NULL AS switched_on FROM desk.pay_method m
         LEFT JOIN desk.club_pay_method c ON c.method = m.code AND c.club_id = $1 ORDER BY m.position",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    for m in &mut rows {
        m.ready = tender::ready(&m.code);
    }
    Ok(rows)
}

/// The ways to pay, and which of them a club takes.
#[utoipa::path(get, path = "/v1/desk/pay-methods", operation_id = "listPayMethods", tag = "Desk sales", params(AtClub), responses((status = 200, body = Vec<PayMethod>)))]
pub async fn methods(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<Vec<PayMethod>>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    Club::read(&mut db, q.club_id).await?;
    Ok(Json(methods_at(&mut db, q.club_id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PayMethodChoice {
    pub club_id: Uuid,
    /// Every way this club takes.
    pub methods: Vec<String>,
}

/// Choose the ways to pay a club takes at its desks.
#[utoipa::path(put, path = "/v1/desk/pay-methods", operation_id = "choosePayMethods", tag = "Desk sales", request_body = PayMethodChoice,
    responses((status = 200, body = Vec<PayMethod>), (status = 422, body = Problem)))]
pub async fn choose_methods(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<PayMethodChoice>) -> Result<Answer> {
    caller.need_at("access.manage", body.club_id)?;
    if let Some(no) = body.methods.iter().find(|m| !tender::ready(m)) {
        return Err(Error::invalid("methods", format!("{} is not connected yet.", no.replace('_', " "))));
    }
    let mut change = begin_change!(app, caller, headers, body, "PUT /v1/desk/pay-methods");
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    let before: Vec<String> = methods_at(tx, club.id).await?.into_iter().filter(|m| m.switched_on).map(|m| m.code).collect();
    sqlx::query("DELETE FROM desk.club_pay_method WHERE club_id = $1 AND method <> ALL($2)").bind(club.id).bind(&body.methods).execute(&mut **tx).await?;
    sqlx::query("INSERT INTO desk.club_pay_method (club_id, method) SELECT $1, unnest($2::text[]) ON CONFLICT DO NOTHING")
        .bind(club.id)
        .bind(&body.methods)
        .execute(&mut **tx)
        .await?;
    let now = methods_at(tx, club.id).await?;
    let actor = caller.actor();
    audit(
        tx,
        &actor,
        "pay_methods.set",
        ("club", club.id),
        None,
        Some(json!({ "methods": before })),
        Some(json!({ "methods": body.methods, "club_id": club.id })),
    )
    .await?;
    event(tx, &actor, "pay_methods.changed", ("club", club.id), 1, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CartLine {
    /// Something from the shelf.
    pub item_id: Option<Uuid>,
    /// Or a published session pack, which needs a person.
    pub product_id: Option<Uuid>,
    pub quantity: i32,
    /// The price the clerk saw. The sale is refused if it has changed since.
    pub unit_minor: i64,
    /// Taken off the whole line.
    #[serde(default)]
    pub off_minor: i64,
    pub off_reason: Option<String>,
    /// The tax the clerk saw for the whole line. The sale is refused if it has changed since.
    pub tax_minor: Option<i64>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PayWith {
    pub method: String,
    pub amount_minor: i64,
    pub reference: Option<String>,
    /// Whose account is charged, for on account.
    pub payer_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSale {
    pub club_id: Uuid,
    pub point_id: Option<Uuid>,
    /// Empty for a walk-in.
    pub person_id: Option<Uuid>,
    pub lines: Vec<CartLine>,
    /// Together exactly the total.
    pub payments: Vec<PayWith>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SaleLine {
    pub id: Uuid,
    /// Something from the shelf.
    pub item_id: Option<Uuid>,
    /// Or a session pack.
    pub product_id: Option<Uuid>,
    /// The pack that was sold, with its sessions and how many of them are used now.
    pub pack_id: Option<Uuid>,
    pub pack_sessions: Option<i32>,
    pub pack_used: Option<i32>,
    #[serde(skip)]
    income: Option<String>,
    pub name: String,
    pub quantity: i32,
    pub unit_minor: i64,
    pub off_minor: i64,
    pub off_reason: Option<String>,
    pub tax_minor: i64,
    /// The price has the tax in it. Otherwise it is added.
    pub tax_included: bool,
    /// How many of them came back since.
    pub returned: i64,
}

impl SaleLine {
    /// The account the line was sold to, where its return goes too.
    fn income(&self) -> &str {
        self.income.as_deref().unwrap_or(stock::SHOP_INCOME)
    }
    /// What a price of this line comes to before tax.
    fn net(&self, price: i64, tax: i64) -> i64 {
        if self.tax_included { price - tax } else { price }
    }
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SalePayment {
    pub method: String,
    pub name: String,
    pub amount_minor: i64,
    pub reference: Option<String>,
    pub payer: Option<String>,
    /// Whose account was charged.
    pub payer_id: Option<Uuid>,
    /// How much of it can still go back the same way.
    #[sqlx(default)]
    pub left_minor: i64,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SaleHead {
    pub id: Uuid,
    /// The number on the receipt.
    pub number: i64,
    pub club_id: Uuid,
    pub club: String,
    /// `sale`, `return` or `payment`.
    pub kind: String,
    pub returns_id: Option<Uuid>,
    /// The receipt number of the sale it returns.
    pub returns_number: Option<i64>,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub currency: String,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub total_minor: i64,
    pub reason: Option<String>,
    pub by: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Sale {
    #[serde(flatten)]
    pub head: SaleHead,
    pub lines: Vec<SaleLine>,
    pub payments: Vec<SalePayment>,
}

const HEAD: &str = "SELECT s.id, s.number, s.club_id, c.name AS club, s.kind, s.returns_id, (SELECT number FROM desk.sale WHERE id = s.returns_id) AS returns_number, s.person_id, p.first_name || ' ' || p.last_name AS person, s.currency::text AS currency,
    s.net_minor, s.tax_minor, s.total_minor, s.reason, s.actor->>'name' AS by, s.created_at
  FROM desk.sale s JOIN platform.club c ON c.id = s.club_id LEFT JOIN people.person p ON p.id = s.person_id";

async fn read_sale(db: &mut PgConnection, id: Uuid) -> Result<Sale> {
    let head: Option<SaleHead> = sqlx::query_as(crate::db::fixed(format!("{HEAD} WHERE s.id = $1"))).bind(id).fetch_optional(&mut *db).await?;
    let head = head.ok_or_else(|| Error::not_found("sale"))?;
    let lines = sqlx::query_as(
        "SELECT l.id, CASE WHEN l.product_id IS NULL THEN l.item_id END AS item_id, l.product_id, l.income, k.id AS pack_id, k.sessions AS pack_sessions, k.used AS pack_used, l.name, l.quantity, l.unit_minor, l.off_minor, l.off_reason, l.tax_minor, l.tax_included,
           coalesce((SELECT sum(quantity) FROM desk.sale_line WHERE returns_line_id = l.id), 0)::bigint AS returned
         FROM desk.sale_line l LEFT JOIN bookings.pack k ON k.sale_line_id = coalesce(l.returns_line_id, l.id) AND l.product_id IS NOT NULL WHERE l.sale_id = $1 ORDER BY l.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let mut payments: Vec<SalePayment> = sqlx::query_as(
        "SELECT sp.method, m.name, sp.amount_minor, sp.reference, p.first_name || ' ' || p.last_name AS payer, a.person_id AS payer_id
         FROM desk.sale_payment sp JOIN desk.pay_method m ON m.code = sp.method LEFT JOIN billing.account a ON a.id = sp.account_id LEFT JOIN people.person p ON p.id = a.person_id
         WHERE sp.sale_id = $1 ORDER BY sp.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    if head.kind == "sale" {
        let mut back: HashMap<(String, Option<Uuid>), i64> = sqlx::query_as::<_, (String, Option<Uuid>, i64)>(
            "SELECT sp.method, a.person_id, sum(sp.amount_minor)::bigint FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id LEFT JOIN billing.account a ON a.id = sp.account_id
             WHERE s.returns_id = $1 GROUP BY 1, 2",
        )
        .bind(id)
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|(method, payer, sum)| ((method, payer), sum))
        .collect();
        for p in &mut payments {
            let gone = back.entry((p.method.clone(), p.payer_id)).or_default();
            let here = p.amount_minor.min(*gone);
            *gone -= here;
            p.left_minor = p.amount_minor - here;
        }
    }
    Ok(Sale { head, lines, payments })
}

/// The open drawer at a desk, held so that it cannot be counted while cash goes in or out.
async fn open_drawer(tx: &mut PgConnection, point: Option<Uuid>) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT id FROM desk.drawer WHERE point_id = $1 AND closed_at IS NULL FOR UPDATE").bind(point).fetch_optional(tx).await?)
}

struct NewSaleRow<'a> {
    id: Uuid,
    club: &'a Club,
    point: Option<Uuid>,
    kind: &'a str,
    returns: Option<Uuid>,
    person: Option<Uuid>,
    net: i64,
    tax: i64,
    reason: Option<&'a str>,
}

impl<'a> NewSaleRow<'a> {
    fn post(&self, kind: &'a str, memo: &'a str, actor: &'a Value) -> Post<'a> {
        Post { club: self.club.id, kind, source: self.id, on: self.club.today(), currency: &self.club.currency, memo, actor }
    }
}

async fn insert_sale(tx: &mut PgConnection, s: &NewSaleRow<'_>, actor: &Value) -> Result<()> {
    sqlx::query(
        "INSERT INTO desk.sale (id, club_id, point_id, kind, returns_id, person_id, currency, net_minor, tax_minor, total_minor, reason, sold_on, actor)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(s.id)
    .bind(s.club.id)
    .bind(s.point)
    .bind(s.kind)
    .bind(s.returns)
    .bind(s.person)
    .bind(&s.club.currency)
    .bind(s.net)
    .bind(s.tax)
    .bind(s.net + s.tax)
    .bind(s.reason)
    .bind(s.club.today())
    .bind(actor)
    .execute(tx)
    .await?;
    Ok(())
}

/// Whether all of it goes back the way it came, and no more of each than came in.
fn same_way(paid: &[SalePayment], back: &[PayWith]) -> bool {
    let of = |method: &str, payer: Option<Uuid>| -> (i64, i64) {
        let left = paid.iter().filter(|p| p.method == method && p.payer_id == payer).map(|p| p.left_minor).sum();
        (left, back.iter().filter(|p| p.method == method && payer_of(p) == payer).map(|p| p.amount_minor).sum())
    };
    back.iter().all(|p| {
        let (left, asked) = of(&p.method, payer_of(p));
        asked <= left
    })
}

/// Whose account it is, for what goes on one.
fn payer_of(p: &PayWith) -> Option<Uuid> {
    p.payer_id.filter(|_| p.method == "on_account")
}

/// Takes or gives back each part of the money, and answers with the ledger's side of it. `came` is what the
/// sale was paid with, for a return.
async fn settle(tx: &mut PgConnection, sale: &NewSaleRow<'_>, payments: &[PayWith], came: Option<&[SalePayment]>) -> Result<Vec<(Posting, i64)>> {
    let total: i64 = payments.iter().map(|p| p.amount_minor).sum();
    if payments.iter().any(|p| p.amount_minor <= 0) || total != sale.net + sale.tax {
        let due = harbor_core::money::format(sale.net + sale.tax, &sale.club.currency);
        return Err(Error::invalid("payments", format!("The payments must come to {due} {}.", sale.club.currency)));
    }
    let on: Vec<String> = methods_at(tx, sale.club.id).await?.into_iter().filter(|m| m.switched_on).map(|m| m.code).collect();
    if came.is_none() {
        hold_payers(tx, payments, sale.club, None).await?;
    }
    let mut out = Vec::new();
    // Accounts are held before the drawer everywhere, so two desks never wait for each other.
    let mut payments: Vec<&PayWith> = payments.iter().collect();
    payments.sort_by_key(|p| p.method == "cash");
    for p in payments {
        // What was paid with goes back with it, also when the club has stopped taking it or they no longer pay for them.
        let known = came.is_some_and(|c| c.iter().any(|c| c.method == p.method && c.payer_id == payer_of(p)));
        if !known && !on.contains(&p.method) {
            return Err(Error::invalid("method", "This club does not accept that way to pay."));
        }
        let reference = p.reference.as_deref().map(str::trim).filter(|r| !r.is_empty());
        if reference.is_some_and(harbor_core::check::holds_card_number) {
            return Err(Error::invalid("reference", "This looks like a payment card number. Never write one down."));
        }
        let drawer = if p.method == "cash" { open_drawer(tx, sale.point).await? } else { None };
        let account = match (p.method.as_str(), p.payer_id) {
            ("on_account", Some(payer)) => {
                let person = sale.person.ok_or_else(|| Error::invalid("payer_id", "Choose the member first."))?;
                let may: Vec<Uuid> = sqlx::query_scalar("SELECT desk.payers($1, $2)").bind(person).bind(sale.club.today()).fetch_one(&mut *tx).await?;
                if !known && !may.contains(&payer) {
                    return Err(Error::invalid("payer_id", "That account does not pay for this person."));
                }
                let account = account(tx, payer, sale.club).await?;
                if came.is_none() {
                    // It comes on their next bill, so Harbor has to be the one who bills them.
                    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
                    if !payments::may_charge(tx, account).await? {
                        return Err(Error::conflict(payments::NOT_OURS));
                    }
                }
                Some(account)
            }
            _ => None,
        };
        // The very check they gave, unless it went to the bank or only part of it goes back.
        let hands_back: Option<Uuid> = if came.is_some() && matches!(p.method.as_str(), "check" | "wire") {
            sqlx::query_scalar(
                "SELECT sp.id FROM desk.sale_payment sp WHERE sp.sale_id = $1 AND sp.method = $2 AND sp.amount_minor = $3 AND NOT EXISTS (SELECT 1 FROM desk.sale_payment WHERE hands_back = sp.id)
                   AND NOT EXISTS (SELECT 1 FROM desk.deposit_part WHERE sale_payment_id = sp.id) ORDER BY sp.id LIMIT 1",
            )
            .bind(sale.returns)
            .bind(&p.method)
            .bind(p.amount_minor)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            None
        };
        let t = Tender {
            sale: sale.id,
            club: sale.club.id,
            method: &p.method,
            amount_minor: p.amount_minor,
            currency: &sale.club.currency,
            reference,
            account,
            drawer,
            untouched: hands_back.is_some(),
        };
        let posting = if came.is_some() { tender::give_back(tx, &t).await? } else { tender::take(tx, &t).await? };
        sqlx::query("INSERT INTO desk.sale_payment (id, sale_id, method, amount_minor, account_id, drawer_id, reference, hands_back) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(Uuid::now_v7())
            .bind(sale.id)
            .bind(&p.method)
            .bind(p.amount_minor)
            .bind(account)
            .bind(drawer)
            .bind(reference)
            .bind(hands_back)
            .execute(&mut *tx)
            .await?;
        out.push((posting, p.amount_minor));
    }
    Ok(out)
}

/// Sell what is in the cart. Only a person can put it on an account.
#[utoipa::path(post, path = "/v1/desk/sales", operation_id = "sell", tag = "Desk sales", request_body = NewSale,
    responses((status = 201, body = Sale), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn sell(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(mut body): Json<NewSale>) -> Result<Answer> {
    caller.need_at("desk.use", body.club_id)?;
    if body.payments.iter().any(|p| p.method == "on_account") {
        caller.person()?;
    }
    if body.lines.is_empty() || body.lines.len() > 200 {
        return Err(Error::invalid("lines", "Add something to the cart."));
    }
    // One order for every sale, so two sales never wait for each other's shelves.
    body.lines.sort_by_key(|l| (l.item_id, l.product_id));
    if body.lines.iter().any(|l| l.item_id.is_some() == l.product_id.is_some()) {
        return Err(Error::invalid("lines", "Each line is an item or a pack."));
    }
    if body.lines.windows(2).any(|w| w[0].item_id.is_some() && w[0].item_id == w[1].item_id) {
        return Err(Error::invalid("lines", "Put the same item on one line."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/sales");
    let tx = &mut change.tx;
    let (club, actor) = (Club::read(tx, body.club_id).await?, caller.actor());
    if let Some(person) = body.person_id {
        body.person_id = Some(at_desk(tx, &caller, person).await.map_err(people::no_such("person_id"))?);
    }
    if let Some(person) = body.person_id
        && let Some((_, why)) = blocked(tx, club.id, &[person], "buy", club.today()).await?.into_iter().next()
    {
        return Err(Error::conflict(format!("Blocked from buying. {why}")));
    }
    let mut lines = Vec::new();
    let (mut net, mut tax) = (0i64, 0i64);
    let mut incomes: BTreeMap<String, i64> = BTreeMap::new();
    let packs = Box::pin(pack_sales::wanted(tx, &caller, &club, body.person_id, &body.lines)).await?;
    let wanted: Vec<Uuid> = body.lines.iter().filter_map(|l| l.item_id).collect();
    let mut shelves: HashMap<Uuid, stock::Shelf> = stock::shelves(tx, &wanted, club.id).await?.into_iter().map(|i| (i.id, i)).collect();
    for (l, id) in body.lines.iter().filter_map(|l| Some((l, l.item_id?))) {
        let item = shelves.remove(&id).ok_or_else(|| Error::not_found("item at this club"))?;
        if !(1..=10_000).contains(&l.quantity) {
            return Err(Error::invalid("quantity", "Sell between 1 and 10,000."));
        }
        if item.price_minor != l.unit_minor {
            let now = harbor_core::money::format(item.price_minor, &item.currency);
            return Err(Error::conflict(format!("{} now costs {now} {}. Check the cart and try again.", item.name, item.currency)));
        }
        let full = l.unit_minor * i64::from(l.quantity);
        let why = l.off_reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
        if !(0..=full).contains(&l.off_minor) {
            return Err(Error::invalid("off_minor", "This is more than the price."));
        }
        if l.off_minor > 0 && why.is_none() {
            return Err(Error::invalid("off_reason", "Give a reason for the lower price."));
        }
        if let Some(why) = &item.not_yet {
            return Err(Error::conflict(format!("{} cannot be sold yet. {why}", item.name)));
        }
        let (line_net, taxes) = taxes(full - l.off_minor, &item.tax_rates, item.tax_included);
        let line_tax: i64 = taxes.iter().sum();
        if l.tax_minor.is_some_and(|shown| shown != line_tax) {
            let now = harbor_core::money::format(line_tax, &item.currency);
            return Err(Error::conflict(format!("The tax on {} is now {now} {}. Check the cart and try again.", item.name, item.currency)));
        }
        net += line_net;
        tax += line_tax;
        *incomes.entry(item.income.clone()).or_default() += line_net;
        lines.push((l, id, item, why.map(String::from), line_tax));
    }
    net += packs.iter().map(|p| p.net).sum::<i64>();
    tax += packs.iter().map(|p| p.tax).sum::<i64>();
    let sale =
        NewSaleRow { id: Uuid::now_v7(), club: &club, point: body.point_id, kind: "sale", returns: None, person: body.person_id, net, tax, reason: None };
    insert_sale(tx, &sale, &actor).await?;
    for (l, id, item, why, line_tax) in &lines {
        sqlx::query("INSERT INTO desk.sale_line (id, sale_id, item_id, name, quantity, unit_minor, off_minor, off_reason, tax_minor, income, tax_included, tax_category, taxes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)")
            .bind(Uuid::now_v7())
            .bind(sale.id)
            .bind(id)
            .bind(&item.name)
            .bind(l.quantity)
            .bind(l.unit_minor)
            .bind(l.off_minor)
            .bind(why)
            .bind(line_tax)
            .bind(item.product_id.is_some().then_some(&item.income))
            .bind(item.tax_included)
            .bind(&item.taxed.0)
            .bind(sqlx::types::Json(&item.taxed.1))
            .execute(&mut **tx)
            .await?;
        if item.counted {
            stock::move_stock(tx, (*id, club.id), "sale", -l.quantity, None, (Some(sale.id), None), &actor).await?;
        }
    }
    if let Some(person) = body.person_id {
        Box::pin(pack_sales::sold(tx, &club, sale.id, person, &packs, &actor)).await?;
    }
    let paid = settle(tx, &sale, &body.payments, None).await?;
    let mut entries: Vec<(&str, Option<Uuid>, i64)> = paid.iter().map(|(p, n)| (p.ledger_code, p.account, *n)).collect();
    entries.extend(incomes.iter().map(|(income, amount)| (income.as_str(), None, -amount)));
    entries.extend(packs.iter().map(|p| (p.income(), None, -p.net)));
    entries.push(("tax", None, -tax));
    post(tx, sale.post("desk_sale", "Desk sale", &actor), &entries).await?;
    finish_sale(app, change, &caller, &sale, "sale.made").await
}

async fn finish_sale(app: App, mut change: crate::change::Change, caller: &Caller, sale: &NewSaleRow<'_>, what: &str) -> Result<Answer> {
    let tx = &mut change.tx;
    let actor = caller.actor();
    let made = read_sale(tx, sale.id).await?;
    let after = json!({
        "number": made.head.number, "amount_minor": made.head.total_minor, "currency": made.head.currency, "reason": sale.reason, "club_id": sale.club.id, "with_id": sale.returns,
    });
    audit(tx, &actor, what, ("sale", sale.id), sale.person, None, Some(after)).await?;
    event(tx, &actor, what, ("sale", sale.id), 1, json!({ "club_id": sale.club.id, "person_id": sale.person, "returns_id": sale.returns })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ReturnLine {
    pub line_id: Uuid,
    pub quantity: i32,
    /// Put back on the shelf. False when it is broken, and for a pack.
    #[serde(default)]
    pub to_shelf: bool,
    /// For a pack, how much of its price before tax is given back. A person decides it.
    pub amount_minor: Option<i64>,
    /// For a pack, how many of its sessions were used when that was decided. When it has changed, nothing is given back.
    pub used: Option<i32>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewReturn {
    pub point_id: Option<Uuid>,
    pub lines: Vec<ReturnLine>,
    pub reason: String,
    /// How the money goes back. Together exactly what these lines cost.
    pub payments: Vec<PayWith>,
}

/// What a part of a line is worth when it comes back. The last part takes what rounding left over.
fn share(of: i64, back: i64, quantity: i64, already: i64) -> i64 {
    of * (already + back) / quantity - of * already / quantity
}

/// Take items back and give the money back. Never more than was sold. Only a person can.
#[utoipa::path(post, path = "/v1/desk/sales/{id}/returns", operation_id = "returnSale", tag = "Desk sales", params(("id" = Uuid, Path)), request_body = NewReturn,
    responses((status = 201, body = Sale), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn take_back(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(mut body): Json<NewReturn>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["desk.use"])?;
    let why = body.reason.trim().to_string();
    if why.is_empty() {
        return Err(Error::invalid("reason", "Give a reason for the return."));
    }
    if body.lines.is_empty() || body.lines.iter().any(|l| l.quantity <= 0) {
        return Err(Error::invalid("lines", "Choose what is being returned."));
    }
    body.lines.sort_by_key(|l| l.line_id);
    if body.lines.windows(2).any(|w| w[0].line_id == w[1].line_id) {
        return Err(Error::invalid("lines", "Name each line once."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/desk/sales/{id}/returns"));
    let tx = &mut change.tx;
    // Returns of one sale are worked out one after the other, so rounding is never given back twice.
    till::hold_sale(tx, id).await?;
    let sold = read_sale(tx, id).await?;
    caller.need_of("desk.use", sold.head.club_id, "sale")?;
    if sold.head.kind != "sale" {
        return Err(Error::conflict("Only a sale can be returned."));
    }
    let (club, actor) = (Club::read(tx, sold.head.club_id).await?, caller.actor());
    hold_payers(tx, &body.payments, &club, Some(id)).await?;
    desk_sales::unclear(tx, id).await?;
    desk_sales::was_paid(tx, id, body.payments.iter().filter(|p| p.method != "on_account").map(|p| p.amount_minor).sum()).await?;
    let (mut net, mut tax, mut lines) = (0, 0, Vec::new());
    let mut incomes: BTreeMap<&str, i64> = BTreeMap::new();
    for l in &body.lines {
        let was = sold.lines.iter().find(|s| s.id == l.line_id).ok_or_else(|| Error::not_found("line in this sale"))?;
        let left = i64::from(was.quantity) - was.returned;
        if i64::from(l.quantity) > left {
            return Err(Error::conflict(if left == 0 {
                format!("{} has already been returned.", was.name)
            } else {
                format!("Only {left} of {} can still be returned.", was.name)
            }));
        }
        if was.product_id.is_some() {
            let (back, line_tax) = pack_sales::given_back(l, was)?;
            net += back;
            tax += line_tax;
            *incomes.entry(was.income()).or_default() += back;
            lines.push((l, was, was.unit_minor - back, line_tax));
            continue;
        }
        let part = |of| share(of, l.quantity.into(), was.quantity.into(), was.returned);
        let (off, line_tax) = (part(was.off_minor), part(was.tax_minor));
        let back = was.net(was.unit_minor * i64::from(l.quantity) - off, line_tax);
        net += back;
        *incomes.entry(was.income()).or_default() += back;
        tax += line_tax;
        lines.push((l, was, off, line_tax));
    }
    // What came back already leaves nothing to give back, so that is said before how it was paid.
    if !same_way(&sold.payments, &body.payments) {
        caller
            .need_at("billing.refund", sold.head.club_id)
            .map_err(|_| Error::forbidden("Refund it the way it was paid. Only someone who can issue refunds can use another way."))?;
    }
    let sale = NewSaleRow {
        id: Uuid::now_v7(),
        club: &club,
        point: body.point_id,
        kind: "return",
        returns: Some(id),
        person: sold.head.person_id,
        net,
        tax,
        reason: Some(&why),
    };
    insert_sale(tx, &sale, &actor).await?;
    for (l, was, off, line_tax) in &lines {
        let line = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO desk.sale_line (id, sale_id, item_id, name, quantity, unit_minor, off_minor, off_reason, tax_minor, returns_line_id, product_id, income, tax_included) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(line)
        .bind(sale.id)
        .bind(was.item_id)
        .bind(&was.name)
        .bind(l.quantity)
        .bind(was.unit_minor)
        .bind(off)
        .bind(if was.product_id.is_some() { Some(why.as_str()) } else { was.off_reason.as_deref() }.filter(|_| *off > 0))
        .bind(line_tax)
        .bind(was.id)
        .bind(was.product_id)
        .bind(&was.income)
        .bind(was.tax_included)
        .execute(&mut **tx)
        .await
        .map_err(refused("sale_line_returned", "Someone else has just returned this."))?;
        let Some(item) = was.item_id else {
            Box::pin(pack_sales::returned(tx, &club, was, l, (sale.id, line), &why, &actor)).await?;
            continue;
        };
        if l.to_shelf && stock::shelf(tx, item, club.id).await?.counted {
            stock::move_stock(tx, (item, club.id), "return", l.quantity, Some(&why), (Some(sale.id), None), &actor).await?;
        }
    }
    let paid = settle(tx, &sale, &body.payments, Some(&sold.payments)).await?;
    let mut entries: Vec<(&str, Option<Uuid>, i64)> = paid.iter().map(|(p, n)| (p.ledger_code, p.account, -*n)).collect();
    entries.extend(incomes.iter().map(|(income, back)| (*income, None, *back)));
    entries.push(("tax", None, tax));
    post(tx, sale.post("desk_return", "Desk return", &actor), &entries).await?;
    // What went back to an account comes off the bill it is on already.
    let worth: Vec<(Uuid, i64)> =
        lines.iter().map(|(l, was, off, tax)| (was.id, was.unit_minor * i64::from(l.quantity) - off + if was.tax_included { 0 } else { *tax })).collect();
    for (account, amount_minor) in paid.iter().filter_map(|(p, n)| Some((p.account?, *n))) {
        let back = desk_sales::Back { sale: id, returned: sale.id, account, amount_minor, lines: &worth, why: &why };
        Box::pin(desk_sales::came_back(tx, back, &actor)).await?;
    }
    finish_sale(app, change, &caller, &sale, "sale.returned").await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewDeskPayment {
    pub club_id: Uuid,
    pub point_id: Option<Uuid>,
    /// Whose balance it goes toward.
    pub person_id: Uuid,
    /// How it is paid. On account makes no sense here and is refused.
    pub payments: Vec<PayWith>,
    /// What they owed on the screen of whoever takes it. When that has changed meanwhile, nothing is taken.
    pub owed_minor: Option<i64>,
    /// Take the same amount although it was taken from them in the last ten minutes.
    #[serde(default)]
    pub again: bool,
}

/// Closes the page on which they could pay the same at home.
async fn close_page(app: &App, caller: &Caller, body: &NewDeskPayment) -> Result<()> {
    let mut db = app.pool.acquire().await?;
    let person = at_desk(&mut db, caller, body.person_id).await.map_err(people::no_such("person_id"))?;
    let account: Option<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.account a JOIN platform.club c ON c.id = a.club_id AND c.currency = a.currency WHERE a.person_id = $1 AND a.club_id = $2",
    )
    .bind(person)
    .bind(body.club_id)
    .fetch_optional(&mut *db)
    .await?;
    drop(db);
    match account {
        Some(account) => payments::close_page_for_desk(app, account).await,
        None => Ok(()),
    }
}

/// Take money toward what someone owes. Never more than they owe.
#[utoipa::path(post, path = "/v1/desk/payments", operation_id = "takeDeskPayment", tag = "Desk sales", request_body = NewDeskPayment,
    responses((status = 201, body = Sale), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn take_payment(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewDeskPayment>) -> Result<Answer> {
    caller.need_at("desk.use", body.club_id)?;
    if body.payments.iter().any(|p| matches!(p.method.as_str(), "on_account" | "credit")) {
        return Err(Error::invalid("method", "A balance is not paid from the same account."));
    }
    let amount: i64 = body.payments.iter().map(|p| p.amount_minor).sum();
    if amount <= 0 {
        return Err(Error::invalid("payments", "Enter how much they are paying."));
    }
    close_page(&app, &caller, &body).await?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/payments");
    let tx = &mut change.tx;
    let (club, actor) = (Club::read(tx, body.club_id).await?, caller.actor());
    let person = at_desk(tx, &caller, body.person_id).await.map_err(people::no_such("person_id"))?;
    let account = account(tx, person, &club).await?;
    let (payer, billing) = (invoices::hold(tx, account).await?, settings::club(tx, club.id).await?);
    payments::none_open_at_desk(tx, &payer).await?;
    payments::as_seen(tx, &payer, &Meant { bill: None, amount, saw_owed: body.owed_minor, again: body.again }).await?;
    payments::not_too_much(tx, &billing, &payer, None, amount, false, &actor).await?;
    let sale = NewSaleRow {
        id: Uuid::now_v7(),
        club: &club,
        point: body.point_id,
        kind: "payment",
        returns: None,
        person: Some(person),
        net: amount,
        tax: 0,
        reason: None,
    };
    insert_sale(tx, &sale, &actor).await?;
    settle(tx, &sale, &body.payments, None).await?;
    let parts: Vec<(Uuid, String, i64, Option<String>)> =
        sqlx::query_as("SELECT id, method, amount_minor, reference FROM desk.sale_payment WHERE sale_id = $1 ORDER BY id")
            .bind(sale.id)
            .fetch_all(&mut **tx)
            .await?;
    for (part, how, amount, reference) in parts {
        let h = ByHand { how: &how, amount, invoice: None, reference: reference.as_deref(), received_on: None, cause: "staff" };
        let payment = by_hand(tx, &billing, &payer, &h, &actor).await?;
        sqlx::query("INSERT INTO desk.balance_payment (sale_payment_id, payment_id) VALUES ($1, $2)").bind(part).bind(payment).execute(&mut **tx).await?;
    }
    finish_sale(app, change, &caller, &sale, "payment.taken").await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewDeskCharge {
    pub club_id: Uuid,
    /// Who pays. They stand at the desk, or pay for whoever does.
    pub person_id: Uuid,
    /// The card or bank account on file that was named to them.
    pub method_id: Uuid,
    pub amount_minor: i64,
    /// What they owed on the screen. When that has changed meanwhile, nothing is taken.
    pub owed_minor: i64,
    /// Take the same amount although it was taken from them in the last ten minutes.
    #[serde(default)]
    pub again: bool,
}

/// Charge the card or bank account on file for what somebody owes, while they stand at the desk. Never more than they owe,
/// and only by a person who is signed in. What holds a charge back elsewhere holds it back here.
#[utoipa::path(post, path = "/v1/desk/charges", operation_id = "chargeAtDesk", tag = "Desk sales", request_body = NewDeskCharge,
    responses((status = 201, body = payments::Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn charge(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewDeskCharge>) -> Result<Answer> {
    caller.person()?;
    caller.need_at("desk.use", body.club_id)?;
    let mut db = app.pool.acquire().await?;
    let person = at_desk(&mut db, &caller, body.person_id).await.map_err(people::no_such("person_id"))?;
    let club = Club::read(&mut db, body.club_id).await?;
    let account: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2 AND currency = $3")
        .bind(person)
        .bind(club.id)
        .bind(&club.currency)
        .fetch_optional(&mut *db)
        .await?;
    drop(db);
    let ask = payments::NewPayment {
        account_id: account.ok_or_else(|| Error::invalid("person_id", "They have no account at this club."))?,
        amount_minor: body.amount_minor,
        how: "stored".into(),
        method_id: Some(body.method_id),
        invoice_id: None,
        owed_minor: Some(body.owed_minor),
        again: body.again,
        reference: None,
        received_on: None,
        more_than_owed: false,
        even_if_open: false,
    };
    payments::take_with(app, caller, headers, ask, "desk.use", "POST /v1/desk/charges").await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SaleFilter {
    pub club_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    /// The number on a receipt.
    pub number: Option<i64>,
    pub limit: Option<i64>,
}

/// Desk sales, returns and payments, newest first.
#[utoipa::path(get, path = "/v1/desk/sales", operation_id = "listSales", tag = "Desk sales", params(SaleFilter), responses((status = 200, body = Vec<SaleHead>)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<SaleFilter>) -> Result<Json<Vec<SaleHead>>> {
    let clubs = caller.clubs("desk.use")?;
    if let Some(club) = q.club_id {
        caller.need_at("desk.use", club)?;
        Club::read(&mut *app.pool.acquire().await?, club).await?;
    }
    Ok(Json(
        sqlx::query_as(crate::db::fixed(format!(
            "{HEAD} WHERE ($1::uuid IS NULL OR s.club_id = $1) AND ($2::uuid IS NULL OR s.person_id = $2) AND ($3::bigint IS NULL OR s.number = $3)
               AND ($4::uuid[] IS NULL OR s.club_id = ANY($4)) ORDER BY s.created_at DESC, s.id DESC LIMIT $5"
        )))
        .bind(q.club_id)
        .bind(q.person_id)
        .bind(q.number)
        .bind(clubs)
        .bind(q.limit.unwrap_or(30).clamp(1, 200))
        .fetch_all(&app.pool)
        .await?,
    ))
}

/// One sale with its lines and payments.
#[utoipa::path(get, path = "/v1/desk/sales/{id}", operation_id = "readSale", tag = "Desk sales", params(("id" = Uuid, Path)),
    responses((status = 200, body = Sale), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Sale>> {
    caller.need_any(&["desk.use"])?;
    let sale = read_sale(&mut *app.pool.acquire().await?, id).await?;
    caller.need_of("desk.use", sale.head.club_id, "sale")?;
    Ok(Json(sale))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Drawer {
    pub id: Uuid,
    pub point_id: Uuid,
    pub point: String,
    pub currency: String,
    pub float_minor: i64,
    /// Cash taken less cash given back since it was opened.
    pub taken_minor: i64,
    pub opened_by: Option<String>,
    pub opened_at: DateTime<Utc>,
    pub expected_minor: Option<i64>,
    pub counted_minor: Option<i64>,
    pub note: Option<String>,
    pub closed_by: Option<String>,
    pub closed_at: Option<DateTime<Utc>>,
}
const DRAWER: &str = "SELECT d.id, d.point_id, p.name AS point, d.currency::text AS currency, d.float_minor, d.opened_by->>'name' AS opened_by, d.opened_at,
    d.expected_minor, d.counted_minor, d.note, d.closed_by->>'name' AS closed_by, d.closed_at,
    coalesce((SELECT sum(CASE s.kind WHEN 'return' THEN -sp.amount_minor ELSE sp.amount_minor END) FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id WHERE sp.drawer_id = d.id), 0)::bigint
      - coalesce((SELECT sum(amount_minor) FROM desk.drawer_refund WHERE drawer_id = d.id), 0)::bigint AS taken_minor
  FROM desk.drawer d JOIN access.point p ON p.id = d.point_id";

/// The drawers of a club: those open now, then the last ones counted.
#[utoipa::path(get, path = "/v1/desk/drawers", operation_id = "listDrawers", tag = "Desk sales", params(AtClub), responses((status = 200, body = Vec<Drawer>)))]
pub async fn drawers(State(app): State<App>, caller: Caller, Query(q): Query<AtClub>) -> Result<Json<Vec<Drawer>>> {
    caller.need_at("desk.use", q.club_id)?;
    Club::read(&mut *app.pool.acquire().await?, q.club_id).await?;
    Ok(Json(
        sqlx::query_as(crate::db::fixed(format!("{DRAWER} WHERE d.club_id = $1 ORDER BY d.closed_at DESC NULLS FIRST, d.id DESC LIMIT 20")))
            .bind(q.club_id)
            .fetch_all(&app.pool)
            .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct OpenDrawer {
    pub point_id: Uuid,
    /// The cash in it to begin with.
    pub float_minor: i64,
}

/// Open the cash drawer at a desk.
#[utoipa::path(post, path = "/v1/desk/drawers", operation_id = "openDrawer", tag = "Desk sales", request_body = OpenDrawer,
    responses((status = 201, body = Drawer), (status = 409, body = Problem)))]
pub async fn open_one(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<OpenDrawer>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    if body.float_minor < 0 {
        return Err(Error::invalid("float_minor", "This cannot be below zero."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/drawers");
    let tx = &mut change.tx;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM access.point WHERE id = $1 AND kind = 'desk' AND closed_at IS NULL")
        .bind(body.point_id)
        .fetch_optional(&mut **tx)
        .await?;
    let club = club.ok_or_else(|| Error::not_found("desk"))?;
    caller.need_of("desk.use", club, "desk")?;
    let club = Club::read(tx, club).await?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO desk.drawer (id, club_id, point_id, currency, float_minor, opened_by) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(id)
        .bind(club.id)
        .bind(body.point_id)
        .bind(&club.currency)
        .bind(body.float_minor)
        .bind(&actor)
        .execute(&mut **tx)
        .await
        .map_err(refused("drawer_open", "This drawer is already open."))?;
    audit(
        tx,
        &actor,
        "drawer.opened",
        ("drawer", id),
        None,
        None,
        Some(json!({ "amount_minor": body.float_minor, "currency": club.currency, "club_id": club.id })),
    )
    .await?;
    event(tx, &actor, "drawer.opened", ("drawer", id), 1, json!({ "club_id": club.id })).await?;
    let made: Drawer = sqlx::query_as(crate::db::fixed(format!("{DRAWER} WHERE d.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CountDrawer {
    /// All the cash in it now.
    pub counted_minor: i64,
    /// Needed when it is not what it should be.
    pub note: Option<String>,
}

/// Count the drawer and close it. A difference is posted to the ledger with its note.
#[utoipa::path(post, path = "/v1/desk/drawers/{id}/count", operation_id = "countDrawer", tag = "Desk sales", params(("id" = Uuid, Path)), request_body = CountDrawer,
    responses((status = 200, body = Drawer), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn count(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<CountDrawer>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    if body.counted_minor < 0 {
        return Err(Error::invalid("counted_minor", "This cannot be below zero."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/desk/drawers/{id}/count"));
    let tx = &mut change.tx;
    // Held first: a sale that is taking cash finishes before the drawer is added up.
    let drawer: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT club_id, closed_at IS NOT NULL FROM desk.drawer WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    let (club, counted) = drawer.ok_or_else(|| Error::not_found("drawer"))?;
    caller.need_of("desk.use", club, "drawer")?;
    if counted {
        return Err(Error::conflict("This drawer has already been counted."));
    }
    let club = Club::read(tx, club).await?;
    let sql = format!("{DRAWER} WHERE d.id = $1");
    let open: Drawer = sqlx::query_as(crate::db::fixed(sql.clone())).bind(id).fetch_one(&mut **tx).await?;
    let expected = open.float_minor + open.taken_minor;
    let difference = body.counted_minor - expected;
    let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if difference != 0 && note.is_none() {
        let by = harbor_core::money::format(difference.abs(), &open.currency);
        let words = if difference < 0 { "short" } else { "over" };
        return Err(Error::invalid("note", format!("It is {by} {} {words}. Add a note about what happened.", open.currency)));
    }
    let actor = caller.actor();
    sqlx::query(
        "UPDATE desk.drawer SET expected_minor = $2, counted_minor = $3, note = $4, closed_by = $5, closed_at = now(), version = version + 1 WHERE id = $1",
    )
    .bind(id)
    .bind(expected)
    .bind(body.counted_minor)
    .bind(note)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    post(
        tx,
        Post { club: club.id, kind: "drawer_count", source: id, on: club.today(), currency: &open.currency, memo: "Drawer difference", actor: &actor },
        &[("undeposited", None, difference), ("drawer_difference", None, -difference)],
    )
    .await?;
    audit(
        tx,
        &actor,
        "drawer.closed",
        ("drawer", id),
        None,
        Some(json!({ "amount_minor": expected, "currency": open.currency })),
        Some(json!({ "amount_minor": body.counted_minor, "currency": open.currency, "reason": note, "club_id": club.id })),
    )
    .await?;
    event(tx, &actor, "drawer.closed", ("drawer", id), 2, json!({ "club_id": club.id, "difference_minor": difference })).await?;
    let now: Drawer = sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_one(&mut **tx).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now)?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_line_come_back_to_exactly_the_whole() {
        for (of, quantity) in [(100, 3), (7, 5), (0, 2), (999, 7)] {
            assert_eq!((0..quantity).map(|n| share(of, 1, quantity, n)).sum::<i64>(), of);
        }
        let line = |price, rate, included| taxes(price, &[rate], included);
        assert_eq!((line(400, 88_750, false), line(1200, 88_750, false)), ((400, vec![36]), (1200, vec![107])));
        assert_eq!((line(400, 200_000, true), line(1200, 200_000, true)), ((333, vec![67]), (1000, vec![200])));
    }
}
