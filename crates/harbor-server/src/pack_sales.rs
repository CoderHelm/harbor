//! Session packs at the desk: which can be sold and for how much, and what a sale or a return does to one.
//! Price, tax, account and terms come from the published product, read again when the sale is made.

use axum::Json;
use axum::extract::{Query, State};
use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{Club, at_desk};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::{invoices, settings};
use crate::catalog::{Shelf, Who};
use crate::change::{audit, event};
use crate::error::{Error, Problem, Result};
use crate::sales::{CartLine, ReturnLine, SaleLine};
use crate::schedule::packs;

/// A published pack as a club sells it today.
#[derive(Clone, Serialize, ToSchema)]
pub struct PackForSale {
    pub product_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub sessions: i32,
    /// What its sessions are for, such as `Classes`.
    pub good_for: Option<String>,
    /// The price before tax, for this person when one was given. Send it back with the sale.
    pub unit_minor: i64,
    pub tax_minor: i64,
    pub total_minor: i64,
    pub currency: String,
    /// The last day of one that is bought today. Empty has no end.
    pub ends_on: Option<NaiveDate>,
    pub every_club: bool,
    /// The household may share it.
    pub shared: bool,
    /// What has to be set before it can be sold.
    pub not_yet: Option<String>,
    #[serde(skip)]
    version_id: Uuid,
    #[serde(skip)]
    code: Option<String>,
    #[serde(skip)]
    income: Option<String>,
    #[serde(skip)]
    tax: Option<String>,
    #[serde(skip)]
    clubs: Vec<Uuid>,
}

async fn on_offer(db: &mut PgConnection, club: &Club, person: Option<Uuid>) -> Result<Vec<PackForSale>> {
    let today = club.today();
    let shelf = Shelf::load(db, club.id, today).await?;
    let packs: Vec<_> = shelf.all("pack").cloned().collect();
    if packs.is_empty() {
        return Ok(Vec::new());
    }
    let who = match person {
        Some(p) => Some(Who::of(db, p, today).await?),
        None => None,
    };
    let billing = settings::as_it_is(db, club.id).await?;
    let rates = settings::rates(db, club.id, today).await?;
    let covers: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT c.product_id, e.code, e.name FROM bookings.pack_covers c JOIN bookings.entitlement e ON e.code = c.entitlement")
            .fetch_all(&mut *db)
            .await?;
    let incomes: Vec<String> = sqlx::query_scalar(
        "SELECT g.code FROM billing.ledger_account g LEFT JOIN billing.club_ledger c ON c.code = g.code AND c.club_id = $1
         WHERE g.kind = 'income' AND (c.code IS NOT NULL OR g.code IN ('income', 'other_income'))",
    )
    .bind(club.id)
    .fetch_all(&mut *db)
    .await?;
    let taxes: Vec<String> = sqlx::query_scalar("SELECT code FROM billing.tax_category WHERE club_id = $1").bind(club.id).fetch_all(&mut *db).await?;
    let there: Option<String> = sqlx::query_scalar("SELECT platform.runner($1, 'memberships', $2)").bind(club.id).bind(person).fetch_one(db).await?;
    let mut out = Vec::new();
    for p in packs {
        let mut not_yet = Vec::new();
        let price = shelf.price(p.item_id, who.as_ref(), None);
        let (amount, currency) = price.map_or((0, club.currency.clone()), |p| (p.amount_minor, p.currency));
        if currency != club.currency || shelf.price(p.item_id, None, None).is_none() {
            not_yet.push(format!("It has no price in {} at this club.", club.currency));
        }
        let booked = shelf.account(p.item_id);
        // By code only: a name that looks alike may mean something else.
        let income = booked.as_ref().filter(|b| incomes.contains(&b.account)).map(|b| b.account.clone());
        let tax = booked.as_ref().filter(|b| taxes.contains(&b.tax)).map(|b| b.tax.clone());
        match &booked {
            None => not_yet.push("Say under Products which revenue account and tax category it belongs to.".into()),
            Some(b) => {
                if income.is_none() {
                    not_yet.push(format!("This club has no revenue account with the code {}. Add it under Billing, or change it on the product.", b.account));
                }
                if tax.is_none() {
                    not_yet.push(format!("This club has no tax category with the code {}. Add it under Billing, or change it on the product.", b.tax));
                }
            }
        }
        let cover = covers.iter().find(|c| c.0 == p.item_id);
        if cover.is_none() {
            not_yet.push("Choose in the settings of the schedule what its sessions are for.".into());
        }
        if there.as_deref() == Some("there") {
            not_yet.push("The current system still sells and counts packs at this club.".into());
        }
        let category = tax.as_deref().unwrap_or("");
        let priced = invoices::price(&[(amount, category)], &rates, billing.settings.prices_include_tax);
        let sessions = p.number("sessions").and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(1);
        let ends_on = p.number("good_for_days").and_then(|d| u64::try_from(d).ok()).and_then(|d| today.checked_add_days(Days::new(d)));
        out.push(PackForSale {
            product_id: p.item_id,
            name: p.title.clone(),
            description: p.text("description").map(Into::into),
            sessions,
            good_for: cover.map(|c| c.2.clone()),
            unit_minor: priced.net,
            tax_minor: priced.tax,
            total_minor: priced.net + priced.tax,
            currency,
            ends_on,
            every_club: p.clubs.is_empty(),
            shared: p.yes("can_share"),
            not_yet: (!not_yet.is_empty()).then(|| not_yet.join(" ")),
            version_id: p.version_id,
            code: cover.map(|c| c.1.clone()),
            income,
            tax,
            clubs: p.clubs.clone(),
        });
    }
    Ok(out)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PackShelf {
    pub club_id: Uuid,
    /// Whose price is shown, such as that of a member. Leave it out for the usual price.
    pub person_id: Option<Uuid>,
}

/// The session packs a club sells today, with the price for a person.
#[utoipa::path(get, path = "/v1/desk/packs", operation_id = "listPacksForSale", tag = "Desk sales", params(PackShelf),
    responses((status = 200, body = Vec<PackForSale>), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<PackShelf>) -> Result<Json<Vec<PackForSale>>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    let person = match q.person_id {
        Some(p) => Some(at_desk(&mut db, &caller, p).await?),
        None => None,
    };
    Ok(Json(on_offer(&mut db, &club, person).await?))
}

/// A pack in a cart, checked and priced.
pub struct InCart {
    pack: PackForSale,
    income: String,
    code: String,
    off: i64,
    why: Option<String>,
    pub net: i64,
    pub tax: i64,
}
impl InCart {
    pub fn income(&self) -> &str {
        &self.income
    }
}

/// Checks and prices the packs of a cart. Writes nothing.
pub async fn wanted(tx: &mut PgConnection, caller: &Caller, club: &Club, person: Option<Uuid>, lines: &[CartLine]) -> Result<Vec<InCart>> {
    let packs: Vec<(Uuid, &CartLine)> = lines.iter().filter_map(|l| Some((l.product_id?, l))).collect();
    if packs.is_empty() {
        return Ok(Vec::new());
    }
    caller.person()?;
    let Some(person) = person else { return Err(Error::invalid("person_id", "Choose who the pack is for.")) };
    // Who runs this club stays as it is until the sale is written.
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let offers = on_offer(tx, club, Some(person)).await?;
    let mut rates = None;
    let mut out = Vec::new();
    for (product, l) in packs {
        let pack = offers.iter().find(|o| o.product_id == product).ok_or_else(|| Error::conflict("This club does not sell that pack today."))?.clone();
        if let Some(why) = &pack.not_yet {
            return Err(Error::conflict(format!("{} cannot be sold yet. {why}", pack.name)));
        }
        if l.quantity != 1 {
            return Err(Error::invalid("quantity", "Put each pack on a line of its own."));
        }
        if l.unit_minor != pack.unit_minor {
            let now = harbor_core::money::format(pack.unit_minor, &pack.currency);
            return Err(Error::conflict(format!("{} now costs {now} {}. Check the cart and try again.", pack.name, pack.currency)));
        }
        let why = l.off_reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(String::from);
        if !(0..=pack.unit_minor).contains(&l.off_minor) {
            return Err(Error::invalid("off_minor", "This is more than the price."));
        }
        let (Some(income), Some(code), Some(category)) = (pack.income.clone(), pack.code.clone(), pack.tax.clone()) else {
            return Err(Error::conflict(format!("{} cannot be sold yet.", pack.name)));
        };
        let (net, mut tax) = (pack.unit_minor - l.off_minor, pack.tax_minor);
        if l.off_minor > 0 {
            caller.may_except(club.id)?;
            if why.is_none() {
                return Err(Error::invalid("off_reason", "Give a reason for the lower price."));
            }
            if rates.is_none() {
                rates = Some(settings::rates(tx, club.id, club.today()).await?);
            }
            tax = rates.as_ref().map_or(0, |r| invoices::price(&[(net, &category)], r, false).tax);
        }
        out.push(InCart { off: l.off_minor, why, net, tax, income, code, pack });
    }
    Ok(out)
}

/// Writes the lines of a sale that are packs, and the packs. They are there together with the sale or not at all.
pub async fn sold(tx: &mut PgConnection, club: &Club, sale: Uuid, person: Uuid, packs: &[InCart], actor: &Value) -> Result<()> {
    for p in packs {
        let (line, id) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO desk.sale_line (id, sale_id, product_id, income, name, quantity, unit_minor, off_minor, off_reason, tax_minor) VALUES ($1, $2, $3, $4, $5, 1, $6, $7, $8, $9)",
        )
        .bind(line)
        .bind(sale)
        .bind(p.pack.product_id)
        .bind(&p.income)
        .bind(&p.pack.name)
        .bind(p.pack.unit_minor)
        .bind(p.off)
        .bind(p.why.as_deref().filter(|_| p.off > 0))
        .bind(p.tax)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO bookings.pack (id, person_id, entitlement, name, sessions, expires_on, club_id, every_club, shared, bought_on, product_id, version_id, sale_line_id, source, made_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 'sale', $14)",
        )
        .bind(id)
        .bind(person)
        .bind(&p.code)
        .bind(&p.pack.name)
        .bind(p.pack.sessions)
        .bind(p.pack.ends_on)
        .bind(club.id)
        .bind(p.pack.every_club)
        .bind(p.pack.shared)
        .bind(club.today())
        .bind(p.pack.product_id)
        .bind(p.pack.version_id)
        .bind(line)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO bookings.pack_club (id, pack_id, club_id) SELECT gen_random_uuid(), $1, c FROM unnest($2::uuid[]) c WHERE c <> $3")
            .bind(id)
            .bind(&p.pack.clubs)
            .bind(club.id)
            .execute(&mut *tx)
            .await?;
        let about = json!({ "name": p.pack.name, "sessions": p.pack.sessions, "ends_on": p.pack.ends_on, "with_id": sale });
        audit(tx, actor, "pack.bought", ("pack", id), Some(person), None, Some(about)).await?;
        let data = json!({ "person_id": person, "club_id": club.id, "sale_id": sale, "product_id": p.pack.product_id, "sessions": p.pack.sessions, "ends_on": p.pack.ends_on });
        event(tx, actor, "pack.bought", ("pack", id), 1, data).await?;
    }
    Ok(())
}

/// What goes back for a pack: the price before tax that a person decided, and its share of the tax.
pub fn given_back(line: &ReturnLine, was: &SaleLine) -> Result<(i64, i64)> {
    let paid = was.unit_minor - was.off_minor;
    let Some(net) = line.amount_minor else {
        return Err(Error::invalid("amount_minor", format!("Decide how much is given back for {}.", was.name)));
    };
    if !(0..=paid).contains(&net) {
        return Err(Error::invalid("amount_minor", format!("Give back between nothing and what {} cost.", was.name)));
    }
    let tax = if paid == 0 { 0 } else { ((2 * i128::from(was.tax_minor) * i128::from(net) + i128::from(paid)) / (2 * i128::from(paid))) as i64 };
    Ok((net, tax))
}

/// Ends the pack of a line that came back. It must stand as it did when the person decided on the amount.
pub async fn returned(tx: &mut PgConnection, club: &Club, was: &SaleLine, line: &ReturnLine, back: (Uuid, Uuid), why: &str, actor: &Value) -> Result<()> {
    let (sale, back_line) = back;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM bookings.pack WHERE sale_line_id = $1 FOR UPDATE")
        .bind(was.id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::not_found("pack"))?;
    let pack = packs::one(tx, id).await?;
    if pack.runs_elsewhere {
        return Err(Error::conflict("The current system still runs this pack. Give it back there."));
    }
    if pack.ended_on.is_some() {
        return Err(Error::conflict(format!("{} has ended already.", pack.name)));
    }
    if line.used != Some(pack.used) {
        let words = format!("{} of {} sessions of {} are used now. Look at the amount again.", pack.used, pack.sessions, pack.name);
        return Err(if line.used.is_none() { Error::invalid("used", words) } else { Error::conflict(words) });
    }
    let ahead: Vec<(String, String)> = sqlx::query_as(
        "SELECT coalesce(s.title, a.name), to_char(s.starts_at AT TIME ZONE c.time_zone, 'YYYY-MM-DD HH24:MI') FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
         JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id
         WHERE b.pack_id = $1 AND b.state = 'booked' AND s.ends_at > now() AND s.state <> 'cancelled' ORDER BY s.starts_at, b.id LIMIT 5",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    if !ahead.is_empty() {
        let list = ahead.iter().map(|(name, at)| format!("{name} on {at}")).collect::<Vec<_>>().join(", ");
        return Err(Error::conflict(format!("This pack still pays for {list}. Cancel that first.")));
    }
    packs::end(tx, actor, id, club.today(), "returned", why, Some(back_line)).await?;
    let about = json!({ "name": pack.name, "sessions": pack.sessions, "used": pack.used, "reason": why, "with_id": sale });
    audit(tx, actor, "pack.returned", ("pack", id), Some(pack.person_id), None, Some(about)).await?;
    let data = json!({ "person_id": pack.person_id, "club_id": club.id, "sale_id": sale, "sessions": pack.sessions, "used": pack.used });
    event(tx, actor, "pack.returned", ("pack", id), pack.version + 1, data).await
}
