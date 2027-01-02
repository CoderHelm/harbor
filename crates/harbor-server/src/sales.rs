//! Desk sales, returns, money toward a balance, and the cash drawer. Each posts a balanced ledger entry.
//! Money toward a balance is a payment like any other in billing, which settles the oldest bill with it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{AtClub, Club, at_desk, blocked, member_of};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::ledger::{Post, post};
use crate::billing::payments::{self, ByHand, Meant, by_hand};
use crate::billing::{accounts, debts, invoices, put_back, settings};
use crate::change::{self, Answer, audit, begin_change, event, refused};
use crate::error::{Error, Problem, Result, Sent};
use crate::people;
use crate::stock;
use crate::tender::{self, Posting, Tender};
use crate::till;

/// The account of a payer at a club, made when it is their first charge there. One that is there is not held by this.
async fn account(tx: &mut PgConnection, payer: Uuid, club: &Club) -> Result<Uuid> {
    let made = "INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, $4) ON CONFLICT (person_id, club_id, currency) DO NOTHING";
    sqlx::query(made).bind(Uuid::now_v7()).bind(payer).bind(club.id).bind(&club.currency).execute(&mut *tx).await?;
    Ok(sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2 AND currency = $3")
        .bind(payer)
        .bind(club.id)
        .bind(&club.currency)
        .fetch_one(tx)
        .await?)
}

/// Tax on an amount, half a unit up.
fn tax_on(net: i64, rate: i32) -> i64 {
    (net * i64::from(rate) + 5_000) / 10_000
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct PayMethod {
    pub code: String,
    pub name: String,
    /// What the clerk must write down, when there is something.
    pub asks: Option<String>,
    pub switched_on: bool,
}

/// Whether a club takes money this way.
pub async fn takes(db: &mut PgConnection, club: Uuid, method: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM desk.club_pay_method WHERE club_id = $1 AND method = $2)")
        .bind(club)
        .bind(method)
        .fetch_one(db)
        .await?)
}

async fn methods_at(db: &mut PgConnection, club: Uuid) -> Result<Vec<PayMethod>> {
    let rows: Vec<PayMethod> = sqlx::query_as(
        "SELECT m.code, m.name, m.asks, c.method IS NOT NULL AS switched_on FROM desk.pay_method m
         LEFT JOIN desk.club_pay_method c ON c.method = m.code AND c.club_id = $1 ORDER BY m.position",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().filter(|m| tender::known(&m.code)).collect())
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

/// Choose the ways to pay a club takes at its desks. Only a person can do this.
#[utoipa::path(put, path = "/v1/desk/pay-methods", operation_id = "choosePayMethods", tag = "Desk sales", request_body = PayMethodChoice,
    responses((status = 200, body = Vec<PayMethod>), (status = 422, body = Problem)))]
pub async fn choose_methods(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<PayMethodChoice>) -> Result<Answer> {
    caller.need_any(&["access.manage"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("access.manage", body.club_id)?;
    if !body.methods.iter().all(|m| tender::known(m)) {
        return Err(Error::invalid("methods", "That is not a payment method."));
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
    pub item_id: Uuid,
    pub quantity: i32,
    /// The price the clerk saw, which is the member's own for a member who has one. The sale is refused if it has changed since.
    pub unit_minor: i64,
    /// Taken off the whole line.
    #[serde(default)]
    pub off_minor: i64,
    pub off_reason: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PayWith {
    pub method: String,
    pub amount_minor: i64,
    pub reference: Option<String>,
    /// Whose account is charged or whose credit is used.
    pub payer_id: Option<Uuid>,
    /// The code on the gift card that pays. Only its last four signs are kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// On a return, the gift card this goes back to. It is one that paid for the sale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift_card_id: Option<Uuid>,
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
    pub item_id: Uuid,
    pub name: String,
    pub quantity: i32,
    pub unit_minor: i64,
    /// The usual price, when a member paid less.
    pub list_minor: Option<i64>,
    pub off_minor: i64,
    pub off_reason: Option<String>,
    pub tax_minor: i64,
    /// How many of them came back since.
    pub returned: i64,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct SalePayment {
    pub method: String,
    pub name: String,
    pub amount_minor: i64,
    /// The number of the check, the bank's reference, or the last four signs of the gift card.
    pub reference: Option<String>,
    pub payer: Option<String>,
    /// Whose account was charged, or whose credit was used.
    pub payer_id: Option<Uuid>,
    /// The gift card that paid.
    pub gift_card_id: Option<Uuid>,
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
        "SELECT l.id, l.item_id, l.name, l.quantity, l.unit_minor, l.list_minor, l.off_minor, l.off_reason, l.tax_minor,
           coalesce((SELECT sum(quantity) FROM desk.sale_line WHERE returns_line_id = l.id), 0)::bigint AS returned
         FROM desk.sale_line l WHERE l.sale_id = $1 ORDER BY l.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let mut payments: Vec<SalePayment> = sqlx::query_as(
        "SELECT sp.method, m.name, sp.amount_minor, coalesce(g.ends_with, sp.reference) AS reference, p.first_name || ' ' || p.last_name AS payer, a.person_id AS payer_id, g.id AS gift_card_id
         FROM desk.sale_payment sp JOIN desk.pay_method m ON m.code = sp.method LEFT JOIN billing.account a ON a.id = sp.account_id LEFT JOIN people.person p ON p.id = a.person_id
         LEFT JOIN billing.gift_card_move gm ON gm.id = sp.gift_card_move_id LEFT JOIN billing.gift_card g ON g.id = gm.gift_card_id
         WHERE sp.sale_id = $1 ORDER BY sp.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    if head.kind == "sale" {
        let mut back: HashMap<(String, Option<Uuid>), i64> = sqlx::query_as::<_, (String, Option<Uuid>, i64)>(
            "SELECT sp.method, coalesce(a.person_id, gm.gift_card_id), sum(sp.amount_minor)::bigint FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id LEFT JOIN billing.account a ON a.id = sp.account_id
             LEFT JOIN billing.gift_card_move gm ON gm.id = sp.gift_card_move_id WHERE s.returns_id = $1 GROUP BY 1, 2",
        )
        .bind(id)
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|(method, source, sum)| ((method, source), sum))
        .collect();
        for p in &mut payments {
            let gone = back.entry((p.method.clone(), p.source())).or_default();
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
    /// The account whose balance this pays, and whether the same amount may be taken twice in a row.
    toward: Option<(Uuid, bool)>,
}

impl SalePayment {
    /// The account or the gift card it came from, for a way that has one.
    fn source(&self) -> Option<Uuid> {
        self.payer_id.or(self.gift_card_id)
    }
}

/// The same for what is about to be paid or given back.
fn source_of(p: &PayWith) -> Option<Uuid> {
    payer_of(p).or(p.gift_card_id.filter(|_| p.method == "gift_card"))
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

/// Whether no more goes back this way than came in, over every part that names it.
fn fits(paid: &[SalePayment], back: &[PayWith], way: &PayWith) -> bool {
    let left: i64 = paid.iter().filter(|p| p.method == way.method && p.source() == source_of(way)).map(|p| p.left_minor).sum();
    left >= back.iter().filter(|p| p.method == way.method && source_of(p) == source_of(way)).map(|p| p.amount_minor).sum()
}

/// Whose account it is, for what goes on one or is paid from its credit.
fn payer_of(p: &PayWith) -> Option<Uuid> {
    p.payer_id.filter(|_| matches!(p.method.as_str(), "on_account" | "credit"))
}

/// The accounts this money goes on or comes from, held until the sale is saved. Always in one order, so two desks never
/// wait for each other.
async fn hold_accounts(tx: &mut PgConnection, sale: &NewSaleRow<'_>, payments: &[PayWith], came: Option<&[SalePayment]>) -> Result<BTreeMap<Uuid, Uuid>> {
    let payers: BTreeSet<Uuid> = payments.iter().filter_map(payer_of).collect();
    let mut accounts = BTreeMap::new();
    if payers.is_empty() {
        return Ok(accounts);
    }
    let person = sale.person.ok_or_else(|| Error::invalid("payer_id", "Choose the member first."))?;
    let may: Vec<Uuid> = sqlx::query_scalar("SELECT desk.payers($1, $2)").bind(person).bind(sale.club.today()).fetch_one(&mut *tx).await?;
    for payer in payers {
        // What was paid from it goes back to it, also when they no longer pay for this person.
        let known = came.is_some_and(|c| c.iter().any(|c| c.payer_id == Some(payer)));
        if !known && !may.contains(&payer) {
            return Err(Error::invalid("payer_id", "That account does not pay for this person."));
        }
        accounts.insert(payer, account(tx, payer, sale.club).await?);
    }
    let all: Vec<Uuid> = accounts.values().copied().collect();
    sqlx::query("SELECT id FROM billing.account WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(all).execute(tx).await?;
    Ok(accounts)
}

/// Refuses more credit than somebody can spend now. Their accounts are held.
async fn enough_credit(tx: &mut PgConnection, club: &Club, payments: &[PayWith], accounts: &BTreeMap<Uuid, Uuid>) -> Result<()> {
    let mut asked: BTreeMap<Uuid, i64> = BTreeMap::new();
    for p in payments.iter().filter(|p| p.method == "credit") {
        if let Some(account) = p.payer_id.and_then(|payer| accounts.get(&payer)) {
            *asked.entry(*account).or_default() += p.amount_minor;
        }
    }
    if asked.is_empty() {
        return Ok(());
    }
    // Who charges them stands still until this is saved.
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    for (account, amount) in asked {
        if !payments::may_charge(tx, account).await? {
            return Err(Error::conflict(payments::NOT_OURS));
        }
        let there = invoices::credit_to_spend(tx, account).await?;
        if amount > there {
            let left = harbor_core::money::format(there, &club.currency);
            return Err(Error::conflict(format!("Only {left} {} of this credit can be used now. Reload the member's page.", club.currency)));
        }
    }
    Ok(())
}

/// Takes or gives back each part of the money, and answers with the ledger's side of it. `came` is what the
/// sale was paid with, for a return.
async fn settle(
    tx: &mut PgConnection,
    sale: &NewSaleRow<'_>,
    payments: &[PayWith],
    came: Option<&[SalePayment]>,
    actor: &Value,
) -> Result<Vec<(Posting, i64)>> {
    let total: i64 = payments.iter().map(|p| p.amount_minor).sum();
    if payments.iter().any(|p| p.amount_minor <= 0) || total != sale.net + sale.tax {
        let due = harbor_core::money::format(sale.net + sale.tax, &sale.club.currency);
        return Err(Error::invalid("payments", format!("The payments must add up to {due} {}.", sale.club.currency)));
    }
    let on: Vec<String> = methods_at(tx, sale.club.id).await?.into_iter().filter(|m| m.switched_on).map(|m| m.code).collect();
    let mut out = Vec::new();
    // Accounts are held first, then gift cards, then the drawer, so two desks never wait for each other.
    let accounts = hold_accounts(tx, sale, payments, came).await?;
    let gifts: Vec<&PayWith> = payments.iter().filter(|p| p.method == "gift_card").collect();
    if !gifts.is_empty() {
        let (codes, ids): (Vec<&str>, Vec<Uuid>) =
            (gifts.iter().filter_map(|p| p.code.as_deref()).collect(), gifts.iter().filter_map(|p| p.gift_card_id.filter(|_| came.is_some())).collect());
        accounts::hold_cards(tx, &codes, &ids).await?;
    }
    if came.is_none() {
        enough_credit(tx, sale.club, payments, &accounts).await?;
    }
    for p in payments {
        // What was paid with goes back with it, also when the club has stopped taking it or they no longer pay for them.
        let known = came.is_some_and(|c| c.iter().any(|c| c.method == p.method && c.source() == source_of(p)));
        if !known && !on.contains(&p.method) {
            return Err(Error::invalid("method", "This club does not accept that payment method."));
        }
        // The code of a gift card is as good as money, so none of it is written down with the sale.
        let reference = p.reference.as_deref().map(str::trim).filter(|r| !r.is_empty() && p.method != "gift_card");
        if reference.is_some_and(harbor_core::check::holds_card_number) {
            return Err(Error::invalid("reference", "This looks like a payment card number. Never enter one here."));
        }
        let drawer = if p.method == "cash" { open_drawer(tx, sale.point).await? } else { None };
        if p.method == "credit" && came.is_some_and(|c| !fits(c, payments, p)) {
            return Err(Error::invalid("method", "Only the part paid with credit can be refunded as credit."));
        }
        let account = payer_of(p).and_then(|payer| accounts.get(&payer)).copied();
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
        let card_move = if p.method == "gift_card" { Some(use_card(tx, sale, p, payments, came, actor).await?) } else { None };
        let t = Tender {
            sale: sale.id,
            club: sale.club.id,
            method: &p.method,
            amount_minor: p.amount_minor,
            currency: &sale.club.currency,
            reference,
            account,
            drawer,
            card_move,
            untouched: hands_back.is_some(),
        };
        let posting = if came.is_some() { tender::give_back(tx, &t).await? } else { tender::take(tx, &t).await? };
        sqlx::query("INSERT INTO desk.sale_payment (id, sale_id, method, amount_minor, account_id, drawer_id, reference, hands_back, gift_card_move_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
            .bind(Uuid::now_v7())
            .bind(sale.id)
            .bind(&p.method)
            .bind(p.amount_minor)
            .bind(account)
            .bind(drawer)
            .bind(reference)
            .bind(hands_back)
            .bind(card_move)
            .execute(&mut *tx)
            .await?;
        out.push((posting, p.amount_minor));
    }
    Ok(out)
}

/// Takes a part of the sale off a gift card, or gives it back to the card that paid it.
async fn use_card(tx: &mut PgConnection, sale: &NewSaleRow<'_>, p: &PayWith, all: &[PayWith], came: Option<&[SalePayment]>, actor: &Value) -> Result<Uuid> {
    if let Some(came) = came {
        let card = p.gift_card_id.filter(|_| fits(came, all, p));
        let card = card.ok_or_else(|| Error::invalid("method", "Only the part paid with a gift card can be refunded to it."))?;
        return accounts::move_card(tx, card, p.amount_minor, "given_back", None, actor).await;
    }
    let code = p.code.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let code = code.ok_or_else(|| Error::invalid("code", "Enter the gift card code."))?;
    let card = accounts::card_to_use(tx, sale.club.id, &sale.club.currency, code).await?;
    if p.amount_minor > card.left_minor {
        let left = harbor_core::money::format(card.left_minor, &card.currency);
        return Err(Error::conflict(format!("Only {left} {} is left on this gift card.", card.currency)));
    }
    if let Some((account, false)) = sale.toward {
        accounts::not_just_used(tx, &card, account, p.amount_minor).await?;
    }
    let moved = accounts::move_card(tx, card.id, -p.amount_minor, "used", sale.toward.map(|(account, _)| account), actor).await?;
    event(tx, actor, "gift_card.used", ("sale", sale.id), 1, json!({ "gift_card_id": card.id })).await?;
    Ok(moved)
}

/// Sell what is in the cart. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/sales", operation_id = "sell", tag = "Desk sales", request_body = NewSale,
    responses((status = 201, body = Sale), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn sell(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewSale>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(mut body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    if body.lines.is_empty() || body.lines.len() > 200 {
        return Err(Error::invalid("lines", "Add something to the cart."));
    }
    // One order for every sale, so two sales never wait for each other's shelves.
    body.lines.sort_by_key(|l| l.item_id);
    if body.lines.windows(2).any(|w| w[0].item_id == w[1].item_id) {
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
        return Err(Error::conflict(format!("There is a restriction on this account. {why}")));
    }
    let member_of = match body.person_id {
        Some(person) => member_of(tx, person, &club).await?,
        None => vec![],
    };
    let mut lines = Vec::new();
    let (mut net, mut tax) = (0i64, 0i64);
    for l in &body.lines {
        let item = stock::shelf(tx, l.item_id, club.id).await?;
        if !(1..=10_000).contains(&l.quantity) {
            return Err(Error::invalid("quantity", "Sell between 1 and 10,000."));
        }
        let price = item.price_for(&member_of);
        if price != l.unit_minor {
            let now = harbor_core::money::format(price, &item.currency);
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
        let line_tax = tax_on(full - l.off_minor, item.tax_rate);
        net += full - l.off_minor;
        tax += line_tax;
        lines.push((l, item, why.map(String::from), line_tax));
    }
    let sale = NewSaleRow {
        id: Uuid::now_v7(),
        club: &club,
        point: body.point_id,
        kind: "sale",
        returns: None,
        person: body.person_id,
        net,
        tax,
        reason: None,
        toward: None,
    };
    insert_sale(tx, &sale, &actor).await?;
    for (l, item, why, line_tax) in &lines {
        sqlx::query("INSERT INTO desk.sale_line (id, sale_id, item_id, name, quantity, unit_minor, off_minor, off_reason, tax_minor, list_minor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)")
            .bind(Uuid::now_v7())
            .bind(sale.id)
            .bind(l.item_id)
            .bind(&item.name)
            .bind(l.quantity)
            .bind(l.unit_minor)
            .bind(l.off_minor)
            .bind(why)
            .bind(line_tax)
            .bind(Some(item.price_minor).filter(|usual| *usual > l.unit_minor))
            .execute(&mut **tx)
            .await?;
        if item.counted {
            stock::move_stock(tx, (l.item_id, club.id), "sale", -l.quantity, None, (Some(sale.id), None), &actor).await?;
        }
    }
    let paid = settle(tx, &sale, &body.payments, None, &actor).await?;
    let mut entries: Vec<(&str, Option<Uuid>, i64)> = paid.iter().map(|(p, n)| (p.ledger_code, p.account, *n)).collect();
    entries.extend([("desk_sales", None, -net), ("tax", None, -tax)]);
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
    /// Put back on the shelf. False when it is broken.
    pub to_shelf: bool,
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

#[derive(Deserialize, ToSchema)]
pub struct SaleAsked {
    pub club_id: Uuid,
    /// Who sent the sale. Nobody else hears how it ended.
    pub sent_by: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct SaleEnded {
    /// The sale as it was made. Null when it was not, and then it is not made later either.
    #[schema(value_type = Option<Sale>)]
    pub sale: Option<Value>,
}

/// How a sale ended whose answer was lost, asked with its `Idempotency-Key`. Asking makes no sale and takes no money. Only a person can do this, and only the one who sent it.
#[utoipa::path(post, path = "/v1/desk/sales/ended", operation_id = "askAboutSale", tag = "Desk sales", request_body = SaleAsked,
    responses((status = 200, body = SaleEnded), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn ended(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SaleAsked>) -> Result<Json<SaleEnded>> {
    caller.need_any(&["desk.use"])?;
    let person = caller.person()?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    if person != body.sent_by {
        return Err(Error::conflict("This sale was made by someone else."));
    }
    let sale = change::ended(&app, &caller, &headers).await?;
    if sale.as_ref().is_some_and(|s| s["club_id"] != json!(body.club_id)) {
        return Err(Error::not_found("sale"));
    }
    Ok(Json(SaleEnded { sale }))
}

/// Take items back and give the money back. Never more than was sold. Only a person can.
#[utoipa::path(post, path = "/v1/desk/sales/{id}/returns", operation_id = "returnSale", tag = "Desk sales", params(("id" = Uuid, Path)), request_body = NewReturn,
    responses((status = 201, body = Sale), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn take_back(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewReturn>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["desk.use"])?;
    let Json(mut body) = body?;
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
    let (mut net, mut tax, mut lines) = (0, 0, Vec::new());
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
        let part = |of| share(of, l.quantity.into(), was.quantity.into(), was.returned);
        let (off, line_tax) = (part(was.off_minor), part(was.tax_minor));
        net += was.unit_minor * i64::from(l.quantity) - off;
        tax += line_tax;
        lines.push((l, was, off, line_tax));
    }
    // What came back already leaves nothing to give back, so that is said before how it was paid.
    if !body.payments.iter().all(|p| fits(&sold.payments, &body.payments, p)) {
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
        toward: None,
    };
    insert_sale(tx, &sale, &actor).await?;
    for (l, was, off, line_tax) in &lines {
        sqlx::query(
            "INSERT INTO desk.sale_line (id, sale_id, item_id, name, quantity, unit_minor, off_minor, off_reason, tax_minor, returns_line_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(Uuid::now_v7())
        .bind(sale.id)
        .bind(was.item_id)
        .bind(&was.name)
        .bind(l.quantity)
        .bind(was.unit_minor)
        .bind(off)
        .bind(was.off_reason.as_deref().filter(|_| *off > 0))
        .bind(line_tax)
        .bind(was.id)
        .execute(&mut **tx)
        .await
        .map_err(refused("sale_line_returned", "Someone else has just returned this."))?;
        if l.to_shelf && stock::shelf(tx, was.item_id, club.id).await?.counted {
            stock::move_stock(tx, (was.item_id, club.id), "return", l.quantity, Some(&why), (Some(sale.id), None), &actor).await?;
        }
    }
    let paid = settle(tx, &sale, &body.payments, Some(&sold.payments), &actor).await?;
    let mut entries: Vec<(&str, Option<Uuid>, i64)> = paid.iter().map(|(p, n)| (p.ledger_code, p.account, -*n)).collect();
    entries.extend([("desk_sales", None, net), ("tax", None, tax)]);
    post(tx, sale.post("desk_return", "Desk return", &actor), &entries).await?;
    let credited: BTreeSet<Uuid> = paid.iter().filter(|(p, _)| p.ledger_code == "credit").filter_map(|(p, _)| p.account).collect();
    if !credited.is_empty() {
        // Credit that came back pays what is owed meanwhile, as any credit does.
        let billing = settings::club(tx, club.id).await?;
        for account in credited {
            let payer = invoices::hold(tx, account).await?;
            invoices::use_credit(tx, &billing, &payer, &actor).await?;
            debts::look(tx, &billing, account).await?;
        }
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
    /// The one bill it is for. Without it what is due first is paid first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice_id: Option<Uuid>,
    /// Take it although the database was put back to an earlier state and an earlier payment may be missing.
    #[serde(default)]
    pub despite_restore: bool,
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

/// The bill that money pays while another system bills this payer too. Without one it would go to what is owed there
/// first, and Harbor's own bill would stay open. None where nobody else bills them, and for what was put on their
/// account at the desk, which has no bill.
pub(crate) async fn bill_here(tx: &mut PgConnection, account: Uuid, amount: i64, currency: &str) -> Result<Option<Uuid>> {
    let Some(most): Option<i64> = sqlx::query_scalar("SELECT platform.owes_here($1)").bind(account).fetch_one(&mut *tx).await? else { return Ok(None) };
    let bills: Vec<(Uuid, i64)> =
        sqlx::query_as("SELECT id, open_minor FROM billing.invoice_standing WHERE account_id = $1 AND open_minor > 0 ORDER BY due_on, number")
            .bind(account)
            .fetch_all(&mut *tx)
            .await?;
    if let Some((bill, _)) = bills.iter().find(|b| b.1 >= amount) {
        return Ok(Some(*bill));
    }
    let without = most - bills.iter().map(|b| b.1).sum::<i64>();
    if amount > without {
        let bills = bills.iter().map(|b| b.1).chain((without > 0).then_some(without));
        let parts: Vec<String> = bills.map(|b| harbor_core::money::format(b, currency)).collect();
        return Err(Error::conflict(format!(
            "Their current system bills them too, so take this as one payment for each debt here: {} {currency}.",
            parts.join(", ")
        )));
    }
    sqlx::query("SELECT set_config('harbor.at_desk', 'on', true)").execute(tx).await?;
    Ok(None)
}

/// Take money toward what someone owes. Never more than they owe. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/payments", operation_id = "takeDeskPayment", tag = "Desk sales", request_body = NewDeskPayment,
    responses((status = 201, body = Sale), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn take_payment(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewDeskPayment>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    if body.payments.iter().any(|p| matches!(p.method.as_str(), "on_account" | "credit")) {
        return Err(Error::invalid("method", "A balance can't be paid from the same account."));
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
    let unchecked = put_back::warn(&app, tx, &caller, &payer, body.despite_restore, true).await?;
    payments::as_seen(tx, &payer, &Meant { bill: body.invoice_id, amount, saw_owed: body.owed_minor, again: body.again }).await?;
    payments::not_too_much(tx, &billing, &payer, body.invoice_id, amount, false, &actor).await?;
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
        toward: Some((account, body.again)),
    };
    insert_sale(tx, &sale, &actor).await?;
    settle(tx, &sale, &body.payments, None, &actor).await?;
    let parts: Vec<(Uuid, String, i64, Option<String>, Option<Uuid>)> =
        sqlx::query_as("SELECT id, method, amount_minor, reference, gift_card_move_id FROM desk.sale_payment WHERE sale_id = $1 ORDER BY id")
            .bind(sale.id)
            .fetch_all(&mut **tx)
            .await?;
    for (part, how, amount, reference, card_move) in parts {
        // A bill that staff named is the one that is paid.
        let invoice = match body.invoice_id {
            Some(bill) => Some(bill),
            None => bill_here(tx, account, amount, &club.currency).await?,
        };
        if let Some(moved) = card_move {
            accounts::card_paid(tx, &billing, &payer, (moved, amount), invoice, &actor).await?;
            continue;
        }
        let h = ByHand { how: &how, amount, invoice, reference: reference.as_deref(), received_on: None, cause: "staff" };
        let payment = by_hand(tx, &billing, &payer, &h, &actor).await?;
        if unchecked {
            put_back::unchecked(tx, &actor, &payer, payment).await?;
        }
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
    /// The one bill it is for. Without it what is due first is paid first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice_id: Option<Uuid>,
    /// Take it although the database was put back to an earlier state and an earlier payment may be missing. Only for a person.
    #[serde(default)]
    pub despite_restore: bool,
}

/// Charge the card or bank account on file for what somebody owes, while they stand at the desk. Never more than they owe,
/// and only by a person who is signed in. What holds a charge back elsewhere holds it back here.
#[utoipa::path(post, path = "/v1/desk/charges", operation_id = "chargeAtDesk", tag = "Desk sales", request_body = NewDeskCharge,
    responses((status = 201, body = payments::Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn charge(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewDeskCharge>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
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
        invoice_id: body.invoice_id,
        owed_minor: Some(body.owed_minor),
        again: body.again,
        reference: None,
        received_on: None,
        more_than_owed: false,
        even_if_open: false,
        open_reason: None,
        despite_restore: body.despite_restore,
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

/// Who may see what was sold: whoever works at the desk, and whoever follows the money of the club.
pub const SEES: &[&str] = &["desk.use", "billing.read"];

fn sees(caller: &Caller, club: Uuid, what: &str) -> Result<()> {
    caller.need_of("desk.use", club, what).or_else(|_| caller.need_of("billing.read", club, what))
}

/// Desk sales and returns, newest first. Payments toward a balance are there for one person, or with the right to read the
/// billing of the club.
#[utoipa::path(get, path = "/v1/desk/sales", operation_id = "listSales", tag = "Desk sales", params(SaleFilter), responses((status = 200, body = Vec<SaleHead>)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<SaleFilter>) -> Result<Json<Vec<SaleHead>>> {
    let clubs = caller.clubs_of(SEES)?;
    if let Some(club) = q.club_id {
        sees(&caller, club, "club")?;
        Club::read(&mut *app.pool.acquire().await?, club).await?;
    }
    Ok(Json(
        sqlx::query_as(crate::db::fixed(format!(
            "{HEAD} WHERE ($1::uuid IS NULL OR s.club_id = $1) AND ($2::uuid IS NULL OR s.person_id = $2) AND ($3::bigint IS NULL OR s.number = $3)
               AND ($4::uuid[] IS NULL OR s.club_id = ANY($4)) AND (s.kind <> 'payment' OR $2 IS NOT NULL OR $6::uuid[] IS NULL OR s.club_id = ANY($6))
             ORDER BY s.created_at DESC, s.id DESC LIMIT $5"
        )))
        .bind(q.club_id)
        .bind(q.person_id)
        .bind(q.number)
        .bind(clubs)
        .bind(q.limit.unwrap_or(30).clamp(1, 200))
        .bind(caller.clubs_or_none("billing.read"))
        .fetch_all(&app.pool)
        .await?,
    ))
}

/// One sale with its lines and payments.
#[utoipa::path(get, path = "/v1/desk/sales/{id}", operation_id = "readSale", tag = "Desk sales", params(("id" = Uuid, Path)),
    responses((status = 200, body = Sale), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Sale>> {
    caller.need_any(SEES)?;
    let sale = read_sale(&mut *app.pool.acquire().await?, id).await?;
    sees(&caller, sale.head.club_id, "sale")?;
    Ok(Json(sale))
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct Drawer {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    /// Of the club, so the time can be read as its clock shows it.
    pub time_zone: String,
    pub point_id: Uuid,
    pub point: String,
    pub currency: String,
    pub float_minor: i64,
    /// Cash taken less cash given back since it was opened. Null until it is counted, so that the count is a real one.
    pub taken_minor: Option<i64>,
    pub opened_by: Option<String>,
    pub opened_at: DateTime<Utc>,
    pub expected_minor: Option<i64>,
    pub counted_minor: Option<i64>,
    pub note: Option<String>,
    pub closed_by: Option<String>,
    pub closed_at: Option<DateTime<Utc>>,
    /// Whether its cash is in a deposit. Null when there was none to bring, and for whoever may not read the billing of the club.
    pub banked: Option<bool>,
    pub banked_on: Option<NaiveDate>,
    /// What the deposit was written down with, such as the number of its slip.
    pub banked_as: Option<String>,
}

impl Drawer {
    /// What the bank got is for whoever reads the billing of the club.
    fn seen_by(self, caller: &Caller) -> Self {
        if caller.need_at("billing.read", self.club_id).is_ok() { self } else { Self { banked: None, banked_on: None, banked_as: None, ..self } }
    }
}

/// Cash taken less cash given back since the drawer `d` was opened.
const TAKEN: &str = "(coalesce((SELECT sum(CASE s.kind WHEN 'return' THEN -sp.amount_minor ELSE sp.amount_minor END) FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id WHERE sp.drawer_id = d.id), 0)::bigint
      - coalesce((SELECT sum(amount_minor) FROM desk.drawer_refund WHERE drawer_id = d.id), 0)::bigint)";

fn drawer_where(rest: &str) -> String {
    format!(
        "SELECT d.id, d.club_id, c.name AS club, c.time_zone, d.point_id, p.name AS point, d.currency::text AS currency, d.float_minor, d.opened_by->>'name' AS opened_by, d.opened_at,
           d.expected_minor, d.counted_minor, d.note, d.closed_by->>'name' AS closed_by, d.closed_at, CASE WHEN d.closed_at IS NOT NULL THEN {TAKEN} END AS taken_minor,
           CASE WHEN d.counted_minor <> d.float_minor THEN b.id IS NOT NULL END AS banked, b.received_on AS banked_on, b.reference AS banked_as
         FROM desk.drawer d JOIN access.point p ON p.id = d.point_id JOIN platform.club c ON c.id = d.club_id
           LEFT JOIN desk.deposit_part dp ON dp.drawer_id = d.id LEFT JOIN billing.deposit b ON b.id = dp.deposit_id WHERE {rest}"
    )
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DrawerFilter {
    /// Every club you may see when it is left out.
    pub club_id: Option<Uuid>,
    /// Only those that did not hold what they should have when they were counted.
    #[serde(default)]
    pub differs: bool,
}

/// The drawers: those open now, then the last ones counted. Without the right to read billing only those you opened.
#[utoipa::path(get, path = "/v1/desk/drawers", operation_id = "listDrawers", tag = "Desk sales", params(DrawerFilter), responses((status = 200, body = Vec<Drawer>)))]
pub async fn drawers(State(app): State<App>, caller: Caller, Query(q): Query<DrawerFilter>) -> Result<Json<Vec<Drawer>>> {
    let clubs = caller.clubs_of(SEES)?;
    if let Some(club) = q.club_id {
        sees(&caller, club, "club")?;
        Club::read(&mut *app.pool.acquire().await?, club).await?;
    }
    let differs = if q.differs { "AND d.counted_minor <> d.expected_minor" } else { "" };
    let found: Vec<Drawer> =
        sqlx::query_as(crate::db::fixed(drawer_where(&format!(
            "($1::uuid IS NULL OR d.club_id = $1) AND ($2::uuid[] IS NULL OR d.club_id = ANY($2)) AND ($3::uuid[] IS NULL OR d.club_id = ANY($3) OR d.opened_by ->> 'id' = $4) {differs}
             ORDER BY d.closed_at DESC NULLS FIRST, d.id DESC LIMIT $5"
        ))))
        .bind(q.club_id)
        .bind(clubs)
        .bind(caller.clubs_or_none("billing.read"))
        .bind(caller.id().to_string())
        .bind(if q.differs { 200_i64 } else { 20 })
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(found.into_iter().map(|d| d.seen_by(&caller)).collect()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct OpenDrawer {
    pub point_id: Uuid,
    /// The cash in it to begin with.
    pub float_minor: i64,
}

/// Open the cash drawer at a desk. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/drawers", operation_id = "openDrawer", tag = "Desk sales", request_body = OpenDrawer,
    responses((status = 201, body = Drawer), (status = 409, body = Problem)))]
pub async fn open_one(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<OpenDrawer>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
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
    let by: Option<String> = sqlx::query_scalar("SELECT coalesce(opened_by ->> 'name', '') FROM desk.drawer WHERE point_id = $1 AND closed_at IS NULL")
        .bind(body.point_id)
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(name) = by.filter(|n| !n.is_empty()) {
        return Err(Error::because(
            409,
            "drawer_open",
            format!("{name} opened this drawer. {name} or a manager has to count it before it can be opened again."),
        ));
    }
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
    let made: Drawer = sqlx::query_as(crate::db::fixed(drawer_where("d.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CountDrawer {
    /// All the cash in it now.
    pub counted_minor: i64,
    /// Needed when it is not what it should be.
    pub note: Option<String>,
}

/// Count the drawer and close it. A difference is posted to the ledger with its note, and what it should be is said only after that.
/// Whoever opened it counts it, or somebody who may read the billing of the club. Only a person can do this.
#[utoipa::path(post, path = "/v1/desk/drawers/{id}/count", operation_id = "countDrawer", tag = "Desk sales", params(("id" = Uuid, Path)), request_body = CountDrawer,
    responses((status = 200, body = Drawer), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn count(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CountDrawer>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    caller.person()?;
    let Json(body) = body?;
    if body.counted_minor < 0 {
        return Err(Error::invalid("counted_minor", "This cannot be below zero."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/desk/drawers/{id}/count"));
    let tx = &mut change.tx;
    // Held first: a sale that is taking cash finishes before the drawer is added up.
    let drawer: Option<(Uuid, bool, Option<String>)> =
        sqlx::query_as("SELECT club_id, closed_at IS NOT NULL, opened_by ->> 'id' FROM desk.drawer WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, counted, opener) = drawer.ok_or_else(|| Error::not_found("drawer"))?;
    caller.need_of("desk.use", club, "drawer")?;
    if opener != Some(caller.id().to_string()) && caller.need_at("billing.read", club).is_err() {
        return Err(Error::forbidden("Someone else opened this drawer. They or a manager have to count it."));
    }
    if counted {
        return Err(Error::conflict("This drawer has already been counted."));
    }
    let club = Club::read(tx, club).await?;
    let (currency, expected): (String, i64) =
        sqlx::query_as(crate::db::fixed(format!("SELECT d.currency::text, d.float_minor + {TAKEN} FROM desk.drawer d WHERE d.id = $1")))
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    let difference = body.counted_minor - expected;
    let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if difference != 0 && note.is_none() {
        return Err(Error::invalid(
            "note",
            "This doesn't match what should be in the drawer. Count it again. If you get the same total, write down what happened.",
        ));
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
        Post { club: club.id, kind: "drawer_count", source: id, on: club.today(), currency: &currency, memo: "Drawer difference", actor: &actor },
        &[("undeposited", None, difference), ("drawer_difference", None, -difference)],
    )
    .await?;
    audit(
        tx,
        &actor,
        "drawer.closed",
        ("drawer", id),
        None,
        Some(json!({ "amount_minor": expected, "currency": currency })),
        Some(json!({ "amount_minor": body.counted_minor, "currency": currency, "reason": note, "club_id": club.id })),
    )
    .await?;
    event(tx, &actor, "drawer.closed", ("drawer", id), 2, json!({ "club_id": club.id, "difference_minor": difference })).await?;
    let now: Drawer = sqlx::query_as(crate::db::fixed(drawer_where("d.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &now.seen_by(&caller))?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_line_come_back_to_exactly_the_whole() {
        for (of, quantity) in [(100, 3), (7, 5), (0, 2), (999, 7)] {
            assert_eq!((0..quantity).map(|n| share(of, 1, quantity, n)).sum::<i64>(), of);
        }
        assert_eq!((tax_on(1000, 888), tax_on(1, 5000), tax_on(0, 888)), (89, 1, 0));
    }
}
