//! Joining and paying on a club's own site, with the club's own memberships and bills.
//!
//! Joining writes the membership, its first bill and the link to pay it with in one transaction, so
//! there is never one without the others. The bill is made by the functions of the monthly run and
//! saves the days it is for, so a run never bills them again. Paying goes over the same page as a
//! link that staff send. See `billing::pay_links` for why nobody pays there twice.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use chrono::NaiveDate;
use serde::Serialize;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::parts::{Asker, JoinAsk, JoinQuote, JoinedPlan, Later, Money, Page, Parts, PaymentPurpose, PublicPlan, Receipt, not_ready};
use crate::app::App;
use crate::auth;
use crate::billing::invoices::{self, Line, New, Payer, hold};
use crate::billing::owed::{self, Since, month_of};
use crate::billing::{pay_links, payments, runs, settings, stops};
use crate::change::{audit, event};
use crate::error::{Error, Result};
use crate::memberships::join::{self, NewMembership, Quote};
use crate::moving_payments::links::LinkSecret;

/// What a club sells to people who are not at the desk. Only the club decides that, plan by plan.
pub trait Shelf: Send + Sync {
    /// The plans a club shows everybody, with what they cost on that day, and which of them people can join by themselves.
    #[allow(unused_variables)]
    fn on_sale<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        not_ready("plans to show")
    }
}

/// Shows and sells nothing.
pub struct Closed;
impl Shelf for Closed {}

pub struct Billed {
    shelf: Arc<dyn Shelf>,
}

impl Billed {
    pub fn new(shelf: Arc<dyn Shelf>) -> Self {
        Self { shelf }
    }

    /// Writes the membership and its first bill. A quote does the same and undoes it, so it always says what joining costs.
    async fn sell(&self, tx: &mut PgConnection, by: &Asker<'_>, ask: &JoinAsk) -> Result<Sold> {
        let club = settings::club(tx, ask.club_id).await?;
        let starts_on = ask.starts_on.unwrap_or(club.today);
        let plans = self.shelf.on_sale(tx, club.id, starts_on).await?;
        let plan =
            plans.into_iter().find(|p| p.id == ask.plan_id && p.can_join).ok_or_else(|| Error::invalid("plan_id", "This plan cannot be joined online."))?;
        let mut people = ask.children.clone();
        people.push(by.person);
        may_buy(tx, club.id, &people).await?;
        let new = NewMembership {
            plan_id: ask.plan_id,
            club_id: club.id,
            holder_id: by.person,
            covers: ask.children.clone(),
            payer_id: by.person,
            starts_on: Some(starts_on),
            price: None,
            agreement_id: None,
            reason: "Joined online".into(),
        };
        let ready = Box::pin(join::ready(tx, &new)).await?;
        let price = Money { amount_minor: ready.quote.price_minor, currency: ready.quote.currency.clone() };
        if plan.price.as_ref() != Some(&price) {
            return Err(Error::conflict("The price of this plan has just changed. Look at it again before you join."));
        }
        let payer = hold(tx, ready.account_id).await?;
        // Held until the end, so that two tabs cannot join the same person twice.
        sqlx::query("SELECT 1 FROM people.person WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE").bind(&people).execute(&mut *tx).await?;
        no_other(tx, ask.plan_id, &people, starts_on).await?;
        may_pay(tx, &payer).await?;

        let quote = ready.quote.clone();
        let joined = Box::pin(join::save(tx, by.actor, ready, &new)).await?;
        stops::here().await;
        let month = month_of(starts_on).0;
        let rates = settings::rates(tx, club.id, month).await?;
        let owed = Box::pin(owed::owed(tx, club.id, month, Since::LastBilled, Some(&[joined.id]))).await?;
        let parts = Box::pin(runs::parts(tx, &club, &owed)).await?;
        if parts.iter().any(|(account, _)| *account != payer.id) {
            return Err(Error::conflict("This plan cannot be joined online. Ask the club."));
        }
        let lines: Vec<Line> = parts.into_iter().map(|p| p.1).collect();
        let with_tax = club.settings.prices_include_tax;
        let then = lines.first().map_or(quote.price_minor, |l| invoices::price(&[(quote.price_minor, l.tax_category.as_str())], &rates, with_tax).total());
        let mut due = 0;
        // A run bills what begins in a later month.
        if month <= month_of(club.today).0 {
            for o in &owed {
                owed::billed(tx, o, &club, &rates).await?;
            }
            stops::here().await;
            if invoices::priced(&lines, &rates, with_tax).total() != 0 {
                let days = lines.iter().filter_map(|l| l.period);
                let period = days.clone().map(|d| d.0).min().zip(days.map(|d| d.1).max());
                let bill = New { lines, due_on: Some(club.today), period, run_id: None, taxed_on: month, actor: by.actor };
                due = Box::pin(invoices::issue(tx, &club, &payer, bill)).await?.open;
                stops::here().await;
            }
        }
        Ok(Sold { membership: joined.id, state: joined.state, quote, payer, due, then })
    }
}

impl Default for Billed {
    fn default() -> Self {
        Self::new(Arc::new(Closed))
    }
}

struct Sold {
    membership: Uuid,
    state: String,
    quote: Quote,
    payer: Payer,
    /// What is left to pay of the first bill, with tax and less the credit they had.
    due: i64,
    /// What a whole period costs, with tax.
    then: i64,
}

/// Staff wrote down why somebody is blocked, and that is not for the member's eyes.
async fn may_buy(db: &mut PgConnection, club: Uuid, people: &[Uuid]) -> Result<()> {
    let blocked: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM people.block b JOIN platform.club c ON c.id = $2 WHERE b.person_id = ANY($1) AND 'buy' = ANY(b.scope) AND b.lifted_at IS NULL
           AND (b.club_id IS NULL OR b.club_id = c.id) AND b.starts_on <= (now() AT TIME ZONE c.time_zone)::date AND (b.ends_on IS NULL OR b.ends_on >= (now() AT TIME ZONE c.time_zone)::date))",
    )
    .bind(people)
    .bind(club)
    .fetch_one(db)
    .await?;
    if blocked { Err(Error::conflict("Please talk to the club before you join.")) } else { Ok(()) }
}

/// The same plan twice would be paid twice.
async fn no_other(db: &mut PgConnection, plan: Uuid, people: &[Uuid], on: NaiveDate) -> Result<()> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT p.first_name FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN people.person p ON p.id = mp.person_id
         WHERE mp.person_id = ANY($1) AND m.plan_id = $2 AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= $3) AND (mp.ends_on IS NULL OR mp.ends_on >= $3)
         ORDER BY p.id LIMIT 1",
    )
    .bind(people)
    .bind(plan)
    .bind(on)
    .fetch_optional(db)
    .await?;
    match name {
        Some(name) => Err(Error::conflict(format!("{name} has this plan already."))),
        None => Ok(()),
    }
}

/// Only somebody whom Harbor may charge joins online, and only with nothing else open, so that what
/// the page asks for is what they were just told.
async fn may_pay(tx: &mut PgConnection, payer: &Payer) -> Result<()> {
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    if !payments::may_charge(tx, payer.id).await? || payments::paid_there(tx, payer.id).await? {
        return Err(Error::conflict("You cannot join this club online yet. Ask at the club."));
    }
    if pay_links::shown(tx, Uuid::nil(), payer).await?.state != "settled" {
        return Err(Error::conflict("Something you owe this club is not paid yet, or a payment is still on its way. Join when that is done."));
    }
    Ok(())
}

/// Makes a link to Harbor's own page to pay or to store a way to pay, and remembers where the payer came from.
async fn page(tx: &mut PgConnection, by: &Asker<'_>, payer: &Payer, purpose: PaymentPurpose, return_url: &str) -> Result<Page> {
    let harbor = by.harbor.ok_or_else(|| Error::conflict("This Harbor was not told its own address, so it cannot send you to a page to pay on."))?;
    let stopped: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.club_settings WHERE club_id = $1 AND pages_stopped_until > now())")
        .bind(payer.club_id)
        .fetch_one(&mut *tx)
        .await?;
    if stopped {
        return Err(Error::conflict("The club takes no payments online right now. Try again later, or ask the club."));
    }
    let kinds: Vec<String> = sqlx::query_scalar("SELECT DISTINCT unnest(kinds) FROM billing.provider_account WHERE club_id = $1 AND state = 'on'")
        .bind(payer.club_id)
        .fetch_all(&mut *tx)
        .await?;
    let kind = ["card", "bank"].into_iter().find(|k| kinds.iter().any(|has| has == k));
    let kind = kind.ok_or_else(|| Error::conflict("The club takes no payments online yet. Ask the club how to pay."))?;
    let (what, action) = match purpose {
        PaymentPurpose::Pay => ("pay", "pay_link.made"),
        PaymentPurpose::StoreMethod => ("store", "method_link.made"),
    };
    let (id, secret) = (Uuid::now_v7(), auth::secret());
    sqlx::query(
        "INSERT INTO billing.method_link (id, account_id, what, kind, secret_hash, expires_at, made_by) VALUES ($1, $2, $3, $4, $5, now() + interval '1 day', $6)",
    )
    .bind(id)
    .bind(payer.id)
    .bind(what)
    .bind(kind)
    .bind(auth::hash(&secret))
    .bind(by.actor)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO members.way_back (link_id, url) VALUES ($1, $2)").bind(id).bind(return_url).execute(&mut *tx).await?;
    let mut after = json!({ "kind": kind });
    if purpose == PaymentPurpose::Pay {
        after["amount_minor"] = json!(pay_links::shown(tx, id, payer).await?.amount_minor);
        after["currency"] = json!(payer.currency);
    }
    audit(tx, by.actor, action, ("account", payer.id), payer.person_id, None, Some(after)).await?;
    event(tx, by.actor, action, ("account", payer.id), 1, json!({})).await?;
    Ok(Page { url: format!("{harbor}/pay#{secret}") })
}

#[derive(FromRow)]
struct Bill {
    id: Uuid,
    number: String,
    issued_on: NaiveDate,
    club_id: Uuid,
    what: Option<String>,
    total_minor: i64,
    currency: String,
    state: String,
}

impl Parts for Billed {
    // Not before classes and the club's own plans are joined as well.
    fn ready(&self) -> bool {
        false
    }

    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        self.shelf.on_sale(db, club, on)
    }

    fn quote<'a>(&'a self, db: &'a mut PgConnection, by: Asker<'a>, ask: &'a JoinAsk) -> Later<'a, JoinQuote> {
        Box::pin(async move {
            let Sold { quote: q, due, then, .. } = self.sell(db, &by, ask).await?;
            let money = |amount_minor| Money { amount_minor, currency: q.currency.clone() };
            Ok(JoinQuote {
                due_now: money(due),
                then: money(then),
                plan: q.plan,
                starts_on: q.starts_on,
                billing_cadence: q.cadence,
                commitment_ends_on: q.commitment_ends_on,
                notice_days: i32::try_from(q.notice_days).unwrap_or(i32::MAX),
                cool_off_until: Some(q.cool_off_until),
            })
        })
    }

    fn join<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, ask: &'a JoinAsk, return_url: &'a str) -> Later<'a, JoinedPlan> {
        Box::pin(async move {
            let sold = self.sell(tx, &by, ask).await?;
            let pay_url = if sold.due > 0 { Some(page(tx, &by, &sold.payer, PaymentPurpose::Pay, return_url).await?.url) } else { None };
            stops::here().await;
            Ok(JoinedPlan { membership_id: sold.membership, state: sold.state, starts_on: sold.quote.starts_on, pay_url })
        })
    }

    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<Receipt>> {
        Box::pin(async move {
            let bills: Vec<Bill> = sqlx::query_as(
                "SELECT i.id, i.prefix || lpad(i.number::text, 5, '0') AS number, i.issued_on, i.club_id, i.total_minor, i.currency::text AS currency,
                   (SELECT string_agg(l.description, ', ' ORDER BY l.position) FROM billing.invoice_line l WHERE l.invoice_id = i.id) AS what,
                   CASE WHEN i.credited_minor >= i.total_minor THEN 'refunded' WHEN i.open_minor > 0 THEN 'open' WHEN i.credited_minor > 0 THEN 'part_refunded' ELSE 'paid' END AS state
                 FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id
                 WHERE a.person_id = $1 AND ($2::uuid IS NULL OR i.id < $2) ORDER BY i.id DESC LIMIT $3",
            )
            .bind(payer)
            .bind(after)
            .bind(limit)
            .fetch_all(db)
            .await?;
            let receipt = |b: Bill| Receipt {
                id: b.id,
                number: b.number,
                date: b.issued_on,
                club_id: b.club_id,
                what: b.what.unwrap_or_default(),
                total: Money { amount_minor: b.total_minor, currency: b.currency },
                state: b.state,
            };
            Ok(bills.into_iter().map(receipt).collect())
        })
    }

    fn payment_page<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, club: Uuid, purpose: PaymentPurpose, return_url: &'a str) -> Later<'a, Page> {
        Box::pin(async move {
            let account: Option<Uuid> = sqlx::query_scalar(
                "SELECT a.id FROM billing.account a JOIN platform.club c ON c.id = a.club_id AND c.currency = a.currency WHERE a.person_id = $1 AND a.club_id = $2",
            )
            .bind(by.person)
            .bind(club)
            .fetch_optional(&mut *tx)
            .await?;
            let account = account.ok_or_else(|| Error::conflict("You pay for nothing at this club."))?;
            let payer = hold(tx, account).await?;
            if purpose == PaymentPurpose::Pay {
                if !payments::may_charge(tx, account).await? {
                    return Err(Error::conflict("The club takes no payments here yet. Ask the club how to pay."));
                }
                if pay_links::shown(tx, Uuid::nil(), &payer).await?.state == "settled" {
                    return Err(Error::conflict("Nothing is due, so there is nothing to pay."));
                }
            }
            page(tx, &by, &payer, purpose, return_url).await
        })
    }
}

/// Where a payer came from.
#[derive(Serialize, ToSchema)]
pub struct WayBack {
    /// The page of the club's own site. Null for a link that staff sent, and for one that does not work.
    #[schema(example = "https://www.example.com/account")]
    pub url: Option<String>,
}

/// Read where to send a payer after the page behind a link. Whoever has the link needs no sign in.
#[utoipa::path(post, path = "/v1/method-links/way-back", operation_id = "readWayBack", tag = "Moving payments", request_body = LinkSecret, responses((status = 200, body = WayBack)))]
pub async fn way_back(State(app): State<App>, Json(body): Json<LinkSecret>) -> Result<Json<WayBack>> {
    let url = sqlx::query_scalar("SELECT w.url FROM members.way_back w JOIN billing.method_link l ON l.id = w.link_id WHERE l.secret_hash = $1")
        .bind(auth::hash(&body.secret))
        .fetch_optional(&app.pool)
        .await?;
    Ok(Json(WayBack { url }))
}
