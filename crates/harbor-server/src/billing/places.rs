//! What a place in a program costs, and the bill for whoever gets one.
//!
//! The price a person saw is the price that is billed: a quote has a mark, and a sale whose quote would read otherwise by now is
//! refused. A place that ends keeps its bill, and nothing more of that bill is charged by itself until somebody decides.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::paying::agree::Place;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices::{self, Invoice, Line, New, Payer, hold, issue};
use super::settings::{self, Club};
use super::{accounts, debts, payments};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{self, Answer, audit, begin_change, event};
use crate::developer::door::Member;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;
use crate::schedule::programs::{self, NewEnrolment, Offering};

/// The account the income of programs goes to, unless the price names another.
const INCOME: &str = "program_income";
const MOST: i64 = 1_000_000_000_000;

/// The price a program is sold for today.
#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct ProgramPrice {
    pub id: Uuid,
    /// As the club writes its prices, with or without tax. 0 is free.
    pub amount_minor: i64,
    pub currency: String,
    /// The club's usual tax when empty.
    pub tax_category: Option<String>,
    /// The account for programs when empty.
    pub ledger_code: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SetProgramPrice {
    /// `here` when whoever gets a place pays in Harbor, or gets it for free. `outside` when Harbor asks for no money.
    pub money: String,
    /// The price for the whole program, as the club writes its prices. 0 is free. Needed with `here`.
    pub amount_minor: Option<i64>,
    pub tax_category: Option<String>,
    pub ledger_code: Option<String>,
}

/// Set what a program costs. Whoever has a place already keeps the price they got it for. Only a person can, and needs `If-Match`.
#[utoipa::path(put, path = "/v1/programs/{id}/price", operation_id = "setProgramPrice", tag = "Programs", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = SetProgramPrice,
    responses((status = 200, body = Offering), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn set_price(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SetProgramPrice>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["schedule.write"])?;
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let price = match (body.money.as_str(), body.amount_minor) {
        ("outside", _) => None,
        ("here", Some(minor)) if (0..=MOST).contains(&minor) => Some(minor),
        ("here", Some(_)) => return Err(Error::invalid("amount_minor", "Enter a price of zero or more.")),
        ("here", None) => return Err(Error::invalid("amount_minor", "Enter the price. Enter 0 when it is free.")),
        _ => return Err(Error::invalid("money", "The money is taken here or outside.")),
    };
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/programs/{id}/price {expected}"));
    let (tx, actor) = (&mut change.tx, caller.actor());
    let before = programs::held(tx, id).await?;
    caller.need_of("schedule.write", before.club_id, "program")?;
    caller.need_at("billing.write", before.club_id)?;
    if before.version != expected {
        return Err(Error::stale());
    }
    if before.state == "cancelled" {
        return Err(Error::conflict("This program was cancelled."));
    }
    if price.is_some() {
        if let Some(category) = &body.tax_category {
            settings::tax_category(tx, before.club_id, category, "tax_category").await?;
        }
        if let Some(code) = &body.ledger_code {
            settings::income_account(tx, code).await?;
        }
    }
    let was = before.price.as_ref().map(|p| &p.0);
    let same =
        price.is_some() && was.is_some_and(|w| Some(w.amount_minor) == price && w.tax_category == body.tax_category && w.ledger_code == body.ledger_code);
    if !same {
        sqlx::query("UPDATE billing.price SET ended_at = now(), ended_by = $2 WHERE offering_id = $1 AND ended_at IS NULL")
            .bind(id)
            .bind(&actor)
            .execute(&mut **tx)
            .await?;
        if let Some(minor) = price {
            sqlx::query("INSERT INTO billing.price (id, offering_id, amount_minor, tax_category, ledger_code, actor) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(minor)
                .bind(&body.tax_category)
                .bind(&body.ledger_code)
                .bind(&actor)
                .execute(&mut **tx)
                .await?;
        }
    }
    sqlx::query("UPDATE bookings.offering SET money = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(&body.money)
        .execute(&mut **tx)
        .await?;
    let after = programs::offering(tx, id).await?;
    let says = |o: &Offering| json!({ "money": o.money, "amount_minor": o.price.as_ref().map(|p| p.amount_minor), "currency": o.price.as_ref().map(|p| p.currency.clone()) });
    let mut new = says(&after);
    new["name"] = json!(after.name);
    audit(tx, &actor, "program.price_set", ("offering", id), None, Some(says(&before)), Some(new)).await?;
    event(tx, &actor, "program.updated", ("offering", id), after.version, json!({ "season_id": after.season_id, "state": after.state })).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

/// The same price for the copy of a program in a new season.
pub async fn copy_price(tx: &mut PgConnection, from: Uuid, to: Uuid, actor: &Value) -> Result<()> {
    sqlx::query("UPDATE bookings.offering c SET money = o.money FROM bookings.offering o WHERE c.id = $2 AND o.id = $1")
        .bind(from)
        .bind(to)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO billing.price (id, offering_id, amount_minor, tax_category, ledger_code, actor) SELECT $3, $2, amount_minor, tax_category, ledger_code, $4 FROM billing.price
         WHERE offering_id = $1 AND ended_at IS NULL AND covers = 'whole' AND for_whom = 'everyone' AND NOT desk_only ORDER BY sold_to DESC NULLS FIRST LIMIT 1",
    )
    .bind(from)
    .bind(to)
    .bind(Uuid::now_v7())
    .bind(actor)
    .execute(tx)
    .await?;
    Ok(())
}

/// Somebody who may pay for this person.
#[derive(Serialize, FromRow, ToSchema, Clone)]
pub struct MayPay {
    pub person_id: Uuid,
    pub name: String,
}

/// What a place comes to for one person and one payer, before anything is billed.
#[derive(Serialize, ToSchema)]
pub struct PlaceQuote {
    /// As the club writes its prices.
    pub amount_minor: i64,
    pub tax_minor: i64,
    /// What the bill comes to.
    pub total_minor: i64,
    pub tax_included: bool,
    pub currency: String,
    /// What was paid ahead, or is there as account credit, and pays the bill at once.
    pub credit_minor: i64,
    /// What is left to pay after that.
    pub left_minor: i64,
    pub due_on: NaiveDate,
    pub payer_id: Uuid,
    pub payers: Vec<MayPay>,
    /// Why Harbor cannot bill this payer. Empty when it can.
    pub why_not: Option<String>,
    /// What the payer has to agree to. Empty when nothing is charged to them automatically.
    pub agreement: Option<String>,
    /// Send this back as `seen` to enroll at exactly this price.
    pub seen: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct QuoteFor {
    pub person_id: Uuid,
    /// Who pays. Whoever is likely to when left out.
    pub payer_id: Option<Uuid>,
}

/// What a place in a program comes to for somebody, and who may pay for it. Nothing is billed. Only a person can.
#[utoipa::path(get, path = "/v1/programs/{id}/quote", operation_id = "quoteProgram", tag = "Programs", params(("id" = Uuid, Path), QuoteFor),
    responses((status = 200, body = PlaceQuote), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn quote(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<QuoteFor>) -> Result<Json<PlaceQuote>> {
    caller.person()?;
    caller.need_any(&["bookings.write"])?;
    let mut db = app.pool.acquire().await?;
    let o = programs::offering(&mut db, id).await?;
    caller.need_of("bookings.write", o.club_id, "program")?;
    let person = people::seen(&mut db, &caller, "bookings.write", q.person_id).await?;
    let club = settings::club(&mut db, o.club_id).await?;
    Ok(Json(worked_out(&mut db, &club, &o, person, q.payer_id, false).await?.0))
}

/// What Harbor knows of a payer at this club. Whoever never had a bill has no account yet.
#[derive(FromRow)]
struct Standing {
    account_id: Option<Uuid>,
    collect: Option<String>,
    terms_days: Option<i32>,
    may_charge: bool,
    import_open: bool,
    brand: Option<String>,
    last_four: Option<String>,
}

/// The payers of somebody, the likeliest first: a child does not pay for itself while somebody else may, and a card on file is there to be used.
async fn payers(db: &mut PgConnection, club: &Club, person: Uuid) -> Result<Vec<MayPay>> {
    Ok(sqlx::query_as(
        "SELECT p.id AS person_id, p.first_name || ' ' || p.last_name AS name FROM people.person p LEFT JOIN billing.account a ON a.person_id = p.id AND a.club_id = $2 AND a.currency = $3
         WHERE p.id IN (SELECT unnest(desk.payers($1, $4))) AND p.status <> 'closed'
         ORDER BY p.id = $1 AND coalesce(p.birth_date > $4 - interval '18 years', false), p.id <> $1,
           NOT EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.account_id = a.id AND m.is_default AND m.ended_at IS NULL), p.id",
    )
    .bind(person)
    .bind(club.id)
    .bind(&club.currency)
    .bind(club.today)
    .fetch_all(db)
    .await?)
}

/// A quote, and the price it goes by. A member who buys reads the agreement in their own words.
async fn worked_out(
    db: &mut PgConnection,
    club: &Club,
    o: &Offering,
    person: Uuid,
    payer: Option<Uuid>,
    by_member: bool,
) -> Result<(PlaceQuote, ProgramPrice)> {
    let price = match &o.price {
        Some(p) if o.money == "here" => p.0.clone(),
        _ => return Err(Error::conflict(format!("{} has no price in Harbor today.", o.name))),
    };
    let payers = payers(db, club, person).await?;
    let payer = match payer {
        Some(p) if payers.iter().any(|m| m.person_id == p) => p,
        Some(_) => return Err(Error::invalid("payer_id", "This person may not pay for them. Add the right to pay on the member's page.")),
        None => payers.first().map(|m| m.person_id).ok_or_else(|| Error::invalid("payer_id", "Nobody can pay for this person."))?,
    };
    let s: Standing = sqlx::query_as(
        "SELECT a.id AS account_id, a.collect, a.terms_days, platform.may_charge($1, $2) AND NOT platform.credit_waits($1, $2, NULL) AS may_charge, platform.import_open($1) AS import_open,
           coalesce(m.kind, '') AS brand, m.last_four FROM (SELECT 1) x LEFT JOIN billing.account a ON a.person_id = $2 AND a.club_id = $1 AND a.currency = $3
         LEFT JOIN LATERAL (SELECT CASE WHEN m.kind = 'bank' THEN 'the bank account' WHEN m.label ~* '^(visa|mastercard|american express|amex|discover|diners club|jcb|maestro|unionpay)' THEN substring(m.label FROM '^[A-Za-z]+(?: Express| Club)?') ELSE 'the card' END AS kind,
             coalesce(m.last_four, substring(m.label FROM '([0-9]{4})$')) AS last_four FROM billing.payment_method m
           WHERE m.account_id = a.id AND m.is_default AND m.ended_at IS NULL AND (m.expires_on IS NULL OR m.expires_on >= $4)) m ON true",
    )
    .bind(club.id)
    .bind(payer)
    .bind(&club.currency)
    .bind(club.today)
    .fetch_one(&mut *db)
    .await?;
    let category = price.tax_category.clone().unwrap_or_else(|| club.settings.default_tax.clone());
    let rates = settings::rates(db, club.id, club.today).await?;
    let comes_to = invoices::price(&[(price.amount_minor, category.as_str())], &rates, club.settings.prices_include_tax);
    let total = comes_to.total();
    let credit = match s.account_id {
        Some(account) => {
            let (ahead, credit) = invoices::usable(db, &[account]).await?.remove(&account).unwrap_or_default().take(total);
            ahead + credit
        }
        None => 0,
    };
    let left = total - credit;
    let by_invoice = s.collect.as_deref() == Some("invoice");
    let terms = if by_invoice { s.terms_days.unwrap_or(club.settings.terms_days).max(0) as u64 } else { 0 };
    let due_on = club.today + chrono::Days::new(terms);
    let why_not = if total == 0 {
        None
    } else if !s.may_charge {
        Some("Harbor does not charge this payer yet, because another system still does. Take the payment there, and choose Paid outside Harbor.")
    } else if s.import_open {
        Some("Members are being brought over right now. Try again when that is finished.")
    } else {
        None
    };
    let money = |minor: i64| format!("{} {}", harbor_core::money::format(minor, &club.currency), club.currency);
    let (sum, rest, day) = (money(total), (left > 0).then(|| money(left)), due_on.format("%B %-d, %Y").to_string());
    let method = s.last_four.as_deref().map(|four| format!("{} ending in {four}", s.brand.as_deref().unwrap_or("the card")));
    let words = Place { club: &club.name, total: &sum, left: rest.as_deref(), due_on: &day, by_invoice, method: method.as_deref() };
    let agreement = if by_member { (total > 0).then(|| words.said_by_the_payer()) } else { words.asked_at_the_desk() };
    let mark = json!([
        price.id,
        price.amount_minor,
        comes_to.tax,
        total,
        club.currency,
        club.settings.prices_include_tax,
        category,
        credit,
        due_on,
        payer,
        agreement,
        why_not
    ]);
    let quote = PlaceQuote {
        amount_minor: price.amount_minor,
        tax_minor: comes_to.tax,
        total_minor: total,
        tax_included: club.settings.prices_include_tax,
        currency: club.currency.clone(),
        credit_minor: credit,
        left_minor: left,
        due_on,
        payer_id: payer,
        payers,
        why_not: why_not.map(Into::into),
        agreement,
        seen: auth::hash(&mark.to_string()),
    };
    Ok((quote, price))
}

/// What a member reads before they agree to pay. It is kept with what they agreed to.
pub const GIVEN_UP: &str = "If you give up the place, the club decides what you get back. Until then, nothing more is charged automatically.";
const ASK_THE_CLUB: &str = "This can't be paid online. Please see the front desk.";

/// Who sells a place: staff, or a member who takes it for themselves or for a child.
#[derive(Clone, Copy)]
pub enum Seller<'a> {
    Staff(&'a Caller),
    Member(&'a Member),
}

impl Seller<'_> {
    pub fn actor(&self) -> Value {
        match self {
            Self::Staff(caller) => caller.actor(),
            Self::Member(me) => me.actor(),
        }
    }
    pub fn is_member(&self) -> bool {
        matches!(self, Self::Member(_))
    }
}

/// Whether tax comes on top of what the club writes as the price.
pub async fn adds_tax(db: &mut PgConnection, club: &Club, price: &ProgramPrice) -> Result<bool> {
    if club.settings.prices_include_tax {
        return Ok(false);
    }
    let category = price.tax_category.as_deref().unwrap_or(&club.settings.default_tax);
    let rates = settings::rates(db, club.id, club.today).await?;
    Ok(invoices::price(&[(price.amount_minor, category)], &rates, false).tax > 0)
}

/// The same for the member who would pay. Who else may pay is not told.
pub async fn quote_for(db: &mut PgConnection, o: &Offering, person: Uuid, me: &Member) -> Result<PlaceQuote> {
    let club = settings::club(db, o.club_id).await?;
    let mut quote = worked_out(db, &club, o, person, Some(me.id), true).await?.0;
    quote.payers.clear();
    quote.why_not = quote.why_not.map(|_| ASK_THE_CLUB.into());
    Ok(quote)
}

/// How somebody gets a place in a program with a price, held in the order everybody holds things in: the payer, then the program.
pub struct Selling {
    club: Club,
    payer: Option<Payer>,
}

/// Holds whoever pays, before the program is held. A key never sells a place, and a member buys only what they pay themselves.
pub async fn begin_sale(app: &App, tx: &mut PgConnection, by: Seller<'_>, o: &Offering, n: &NewEnrolment) -> Result<Selling> {
    match by {
        Seller::Staff(caller) if caller.is_key() => {
            return Err(Error::forbidden(format!("{} has a price, so only a person who signed in can enroll someone. A key cannot.", o.name)));
        }
        Seller::Staff(_) => {}
        // A program cannot say yet what comes back when a place is given up. Nobody agrees to pay without knowing that, so members
        // buy in the demo only, where no money is real.
        Seller::Member(_) if app.place.is_none() => {
            return Err(Error::conflict("This program can't be bought here yet. Please ask the front desk."));
        }
        Seller::Member(me) => {
            if n.outside || n.reason.is_some() || n.booked_by_id != Some(me.id) || n.payer_id != Some(me.id) {
                return Err(Error::forbidden("A member takes a place at its price, and pays for it themselves."));
            }
        }
    }
    let club = settings::to_bill(tx, o.club_id).await?;
    let payer = match n.payer_id {
        Some(person) if !n.outside && o.price.as_ref().is_some_and(|p| p.amount_minor > 0) => {
            if !payers(tx, &club, n.person_id).await?.iter().any(|p| p.person_id == person) {
                return Err(Error::invalid("payer_id", "This person may not pay for them. Add the right to pay on the member's page."));
            }
            let account = accounts::account_for(tx, (club.id, &club.currency), Some(person), None).await?;
            Some(hold(tx, account).await?)
        }
        _ => None,
    };
    Ok(Selling { club, payer })
}

/// Bills a place that was just given, or writes down that it costs nothing here. The payer and the program are held.
pub async fn sell(
    tx: &mut PgConnection,
    by: Seller<'_>,
    s: &Selling,
    o: &Offering,
    enrolment: Uuid,
    n: &NewEnrolment,
    days: (NaiveDate, NaiveDate),
) -> Result<()> {
    let (club, actor) = (&s.club, by.actor());
    let (quote, price) = worked_out(tx, club, o, n.person_id, n.payer_id, by.is_member()).await?;
    let id = Uuid::now_v7();
    let written = |text: &Option<String>| text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let (reason, paid_how) = (written(&n.reason), written(&n.paid_how));
    let category = price.tax_category.clone().unwrap_or_else(|| club.settings.default_tax.clone());
    let code = price.ledger_code.clone().unwrap_or_else(|| INCOME.into());
    let (how, invoice) = if n.outside {
        let Seller::Staff(caller) = by else { return Err(Error::forbidden("Only staff can say that a place is paid outside Harbor.")) };
        caller
            .need_at("billing.write", club.id)
            .map_err(|_| Error::forbidden("Only someone who may bill members can say that a place is paid outside Harbor."))?;
        if paid_how.is_none() {
            return Err(Error::invalid("paid_how", "Say how it is paid."));
        }
        ("outside", None)
    } else {
        if n.seen.as_deref() != Some(quote.seen.as_str()) {
            let says = if by.is_member() {
                "What you would pay has changed. Nothing was booked. Look at it again."
            } else {
                "The price or the payer's account has changed since you looked. Nobody was enrolled. Look at the price again."
            };
            return Err(Error::because(409, "price_changed", says));
        }
        if quote.total_minor == 0 {
            ("free", None)
        } else {
            if let Some(why) = quote.why_not {
                return Err(Error::conflict(if by.is_member() { ASK_THE_CLUB } else { why.as_str() }));
            }
            if (quote.agreement.is_some() || by.is_member()) && !n.agreed {
                let says = if by.is_member() { "Tick the box to agree first." } else { "Ask the payer whether they agree, and tick it." };
                return Err(Error::invalid("agreed", says));
            }
            let payer = s.payer.as_ref().ok_or_else(|| Error::invalid("payer_id", "Choose who pays."))?;
            let line = Line {
                description: o.name.clone(),
                detail: None,
                amount_minor: price.amount_minor,
                tax_category: category.clone(),
                ledger_code: code.clone(),
                membership_id: None,
                plan_id: None,
                person_id: Some(n.person_id),
                period: Some(days),
                days: None,
                once_key: Some(format!("place:{id}")),
                fixed: None,
            };
            let made = issue(tx, club, payer, New { lines: vec![line], due_on: None, period: None, run_id: None, taxed_on: club.today, actor: &actor }).await?;
            if (made.total, made.open) != (quote.total_minor, quote.left_minor) {
                return Err(Error::Broken(anyhow::anyhow!("a place was quoted at {} and billed at {}", quote.total_minor, made.total)));
            }
            ("billed", Some((made.id, payer.id)))
        }
    };
    let billed = invoice.is_some();
    let given_up = by.is_member().then_some(GIVEN_UP);
    let agreed = (billed && (quote.agreement.is_some() || given_up.is_some())).then(|| {
        let mut agreed = json!({ "words": quote.agreement, "amount_minor": quote.left_minor, "due_on": quote.due_on, "by": actor["id"] });
        if let Some(words) = given_up {
            agreed["given_up"] = json!(words);
        }
        agreed
    });
    sqlx::query(
        "INSERT INTO billing.place (id, club_id, enrolment_id, person_id, account_id, how, invoice_id, amount_minor, tax_minor, total_minor, currency, tax_included, tax_category, ledger_code, why, reason, first_on, last_on, agreed, actor, paid_how)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)",
    )
    .bind(id)
    .bind(club.id)
    .bind(enrolment)
    .bind(n.person_id)
    .bind(invoice.map(|i| i.1))
    .bind(how)
    .bind(invoice.map(|i| i.0))
    .bind(price.amount_minor)
    .bind(if billed { quote.tax_minor } else { 0 })
    .bind(if billed { quote.total_minor } else { 0 })
    .bind(&club.currency)
    .bind(quote.tax_included)
    .bind(&category)
    .bind(&code)
    .bind(json!({ "price_id": price.id, "list_minor": price.amount_minor }))
    .bind(reason)
    .bind(days.0)
    .bind(days.1)
    .bind(agreed)
    .bind(&actor)
    .bind(&paid_how)
    .execute(&mut *tx)
    .await?;
    let about = json!({ "name": o.name, "how": how, "total_minor": if billed { quote.total_minor } else { 0 }, "currency": club.currency, "invoice_id": invoice.map(|i| i.0), "paid_how": paid_how });
    audit(tx, &actor, "place.sold", ("enrolment", enrolment), Some(n.person_id), None, Some(about)).await?;
    Ok(())
}

/// What was agreed for a place, and how its bill stands.
#[derive(Serialize, Deserialize, ToSchema, Clone, Debug)]
pub struct SoldPlace {
    /// `billed`, `free` or `outside`, when it is paid outside Harbor.
    pub how: String,
    /// How it is paid outside Harbor, as staff wrote it.
    pub paid_how: Option<String>,
    pub invoice_id: Option<Uuid>,
    /// The number of the bill as it is printed.
    pub invoice: Option<String>,
    pub account_id: Option<Uuid>,
    pub payer_id: Option<Uuid>,
    pub payer: Option<String>,
    pub total_minor: i64,
    /// What is still to be paid.
    pub open_minor: i64,
    pub currency: String,
}

/// A place as JSON, for the list of whoever is enrolled.
pub const PLACE: &str = "(SELECT jsonb_build_object('how', x.how, 'paid_how', x.paid_how, 'invoice_id', x.invoice_id, 'invoice', i.prefix || lpad(i.number::text, 5, '0'), 'account_id', x.account_id, 'payer_id', a.person_id,
     'payer', (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id), 'total_minor', coalesce(i.total_minor - i.credited_minor, 0), 'open_minor', coalesce(i.open_minor, 0), 'currency', x.currency)
   FROM billing.place x LEFT JOIN billing.invoice_standing i ON i.id = x.invoice_id LEFT JOIN billing.account a ON a.id = x.account_id WHERE x.enrolment_id = e.id)";

/// The payers of places that are about to end, held before the program is.
pub async fn hold_payers(tx: &mut PgConnection, program: Uuid, enrolment: Option<Uuid>) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM billing.account WHERE id IN (SELECT p.account_id FROM billing.place p JOIN bookings.enrolment e ON e.id = p.enrolment_id
         WHERE e.offering_id = $1 AND ($2::uuid IS NULL OR e.id = $2) AND e.state <> 'cancelled' AND p.invoice_id IS NOT NULL) ORDER BY id FOR UPDATE",
    )
    .bind(program)
    .bind(enrolment)
    .fetch_all(tx)
    .await?)
}

/// After places ended or their money was decided: what these payers are asked for by itself is looked at again.
pub async fn look_again(tx: &mut PgConnection, club: Uuid, accounts: &[Uuid]) -> Result<()> {
    if accounts.is_empty() {
        return Ok(());
    }
    let club = settings::club(tx, club).await?;
    for account in accounts {
        debts::look(tx, &club, *account).await?;
    }
    Ok(())
}

/// Says what became of the money of places that ended on this bill. Gives back how many waited.
pub async fn decide(tx: &mut PgConnection, invoice: Uuid, how: &str, actor: &Value) -> Result<u64> {
    let done = sqlx::query("UPDATE billing.place_end SET decided = $2, decided_at = now(), decided_by = $3 WHERE invoice_id = $1 AND decided_at IS NULL")
        .bind(invoice)
        .bind(how)
        .bind(actor)
        .execute(tx)
        .await?;
    Ok(done.rows_affected())
}

/// The place a bill is for.
#[derive(Serialize, FromRow, ToSchema)]
pub struct BilledPlace {
    pub program_id: Uuid,
    pub program: String,
    pub enrolment_id: Uuid,
    /// Set when the place has ended and nobody has decided yet what happens to its money. Until then nothing on this bill is charged
    /// automatically and no reminder goes out for it.
    pub waits_since: Option<DateTime<Utc>>,
}

pub async fn on_bill(db: &mut PgConnection, invoice: Uuid) -> Result<Option<BilledPlace>> {
    Ok(sqlx::query_as(
        "SELECT o.id AS program_id, o.name AS program, e.id AS enrolment_id, CASE WHEN x.decided_at IS NULL THEN x.ended_at END AS waits_since FROM billing.place p
         JOIN bookings.enrolment e ON e.id = p.enrolment_id JOIN bookings.offering o ON o.id = e.offering_id LEFT JOIN billing.place_end x ON x.place_id = p.id
         WHERE p.invoice_id = $1 ORDER BY x.place_id IS NULL OR x.decided_at IS NOT NULL, p.id LIMIT 1",
    )
    .bind(invoice)
    .fetch_optional(db)
    .await?)
}

/// Keep a bill as it is although the place it is for has ended. What is not paid of it is due as before. Only a person can.
#[utoipa::path(post, path = "/v1/invoices/{id}/keep", operation_id = "keepInvoice", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = Invoice), (status = 409, body = Problem)))]
pub async fn keep(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/invoices/{id}/keep"));
    let tx = &mut change.tx;
    let account: Option<Uuid> =
        sqlx::query_scalar("SELECT account_id FROM billing.invoice WHERE id = $1 AND kind = 'invoice'").bind(id).fetch_optional(&mut **tx).await?;
    let payer = hold(tx, account.ok_or_else(|| Error::not_found("invoice"))?).await?;
    caller.need_of("billing.write", payer.club_id, "invoice")?;
    let actor = caller.actor();
    if decide(tx, id, "kept", &actor).await? == 0 {
        return Err(Error::conflict("Nothing about this bill waits for a decision."));
    }
    audit(tx, &actor, "invoice.kept", ("invoice", id), payer.person_id, None, None).await?;
    look_again(tx, payer.club_id, &[payer.id]).await?;
    let answer = Answer::new(StatusCode::OK, 2, &invoices::one(tx, id).await?)?;
    change.finish(&app, answer).await
}

/// What is open on bills whose place ended while nobody has decided about the money. A member is not asked for it.
pub async fn undecided(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.invoice_standing WHERE account_id = $1 AND open_minor > 0 AND billing.place_waits(id)",
    )
    .bind(account)
    .fetch_one(db)
    .await?)
}

/// Whether what happens to the money of this bill is still to be decided.
pub async fn is_undecided(db: &mut PgConnection, invoice: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.place_waits($1)").bind(invoice).fetch_one(db).await?)
}

/// Whether a charge that nobody pressed for would take money for a place that ended and is not decided.
pub async fn charge_waits(db: &mut PgConnection, account: Uuid, want: &payments::Want<'_>) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.charge_waits($1, $2, $3, $4)")
        .bind(account)
        .bind(want.invoice)
        .bind(want.cause)
        .bind(want.amount)
        .fetch_one(db)
        .await?)
}
