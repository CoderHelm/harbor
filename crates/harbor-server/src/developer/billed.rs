//! Joining and paying on a club's own site, with the club's own memberships and bills.
//!
//! What costs something begins when its first bill is paid, as `waiting` says, also when the first
//! day is in a later month. What costs nothing begins at once. Either way the membership and its first bill are written in one transaction, so
//! there is never one without the other. The bill is made by the functions of the monthly run and
//! saves the days it is for, so a run never bills them again. Paying goes over the same page as a
//! link that staff send. See `billing::pay_links` for why nobody pays there twice.

use std::sync::Arc;

use chrono::{Days, NaiveDate, Utc};
use harbor_core::membership::{Cadence, Life};
use harbor_core::paying::agree::{AFTER_VERSION, After, Collects};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, FromRow, PgConnection};
use uuid::Uuid;

use super::parts::{Asker, JoinAsk, JoinQuote, JoinedPlan, Later, Money, Page, Parts, PaymentPurpose, PublicPlan, Receipt, not_ready};
use super::shelf::Published;
use super::waiting::{self, Agreed, Waiting};
use super::way_back::{PurchaseLine, PurchaseTax};
use crate::auth;
use crate::billing::agreements::Wording;
use crate::billing::invoices::{self, Line, New, Payer, hold};
use crate::billing::keeping::WORKS;
use crate::billing::owed::{self, Since, month_of};
use crate::billing::settings::Club;
use crate::billing::{pay_links, payments, runs, settings, stops};
use crate::change::{Secret, audit, event};
use crate::db::fixed;
use crate::error::{Error, Result};
use crate::memberships::join::{self, NewMembership, Ready};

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

    /// Works out what somebody buys. The payer and the people are held from here on, so that two tabs cannot buy it twice.
    async fn order(&self, tx: &mut PgConnection, by: &Asker<'_>, ask: &JoinAsk) -> Result<Order> {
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
            return Err(Error::conflict("This plan does not have the same price at the desk. Ask the club before you join."));
        }
        let payer = hold(tx, ready.account_id).await?;
        let led_back = waiting::same(tx, &payer, ask).await?;
        no_other(tx, ask.plan_id, &people, starts_on).await?;
        if led_back.is_none() {
            may_pay(tx, &payer).await?;
        }
        Ok(Order { club, version_id: plan.version_id, new, ready, payer, led_back })
    }
}

/// What somebody buys, before anything is written.
struct Order {
    club: Club,
    /// The published version of the plan they saw.
    version_id: Uuid,
    new: NewMembership,
    ready: Ready,
    payer: Payer,
    /// The same purchase, begun before and not paid yet.
    led_back: Option<Waiting>,
}

/// How the first bill was worked out for whoever agreed to it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct FirstBill {
    rates: settings::Rates,
    with_tax: bool,
    /// The tax category of each line.
    taxed: Vec<String>,
    pub(super) total_minor: i64,
    /// Its lines and taxes, the way they are shown. With prices that include tax the lines do too.
    pub(super) lines: Vec<PurchaseLine>,
    pub(super) taxes: Vec<PurchaseTax>,
    /// The first day this bill is not for. None for what is paid once.
    pub(super) next_on: Option<NaiveDate>,
}

impl FirstBill {
    pub(super) fn tax_included(&self) -> bool {
        self.with_tax
    }

    /// Whether what is shown line by line comes to the total.
    pub(super) fn adds_up(&self) -> bool {
        let lines: i64 = self.lines.iter().map(|l| l.amount_minor).sum();
        let taxes: i64 = if self.with_tax { 0 } else { self.taxes.iter().map(|t| t.amount_minor).sum() };
        !self.lines.is_empty() && lines + taxes == self.total_minor
    }

    /// The first and the last day it is for.
    pub(super) fn days(&self) -> Option<(NaiveDate, NaiveDate)> {
        let from = self.lines.iter().filter_map(|l| l.from).min()?;
        let to = self.lines.iter().filter_map(|l| l.to).max()?;
        self.next_on.map(|_| (from, to))
    }

    /// What a whole period costs with tax.
    pub(super) fn of_a_period(&self, price_minor: i64) -> i64 {
        self.taxed.first().map_or(price_minor, |category| invoices::price(&[(price_minor, category.as_str())], &self.rates, self.with_tax).total())
    }
}

/// Writes the membership under this id, and its first bill. A quote does the same and undoes it, so it always says what joining
/// costs. With `agreed` the bill comes to what somebody was shown before, whatever the club has changed since. Only when it begins
/// `later` than that, because the money was on its way, is the bill for the days from then on.
#[allow(clippy::too_many_arguments)]
pub(super) async fn write(
    tx: &mut PgConnection,
    actor: &Value,
    id: Uuid,
    club: &Club,
    payer: &Payer,
    life: Life,
    new: &NewMembership,
    agreed: Option<&FirstBill>,
    later: bool,
) -> Result<Sold> {
    let (starts_on, price_minor, cadence) = (life.starts_on, life.prices[0].amount_minor, life.terms[0].cadence);
    let joined = Box::pin(join::save(tx, actor, id, life, club.today, new)).await?;
    stops::here().await;
    let month = month_of(starts_on).0;
    let (mut club, rates) = (
        club.clone(),
        match agreed {
            Some(a) if a.days().is_none_or(|d| month_of(d.0).0 == month) => a.rates.clone(),
            _ => settings::rates(tx, club.id, month).await?,
        },
    );
    club.settings.prices_include_tax = agreed.map_or(club.settings.prices_include_tax, |a| a.with_tax);
    let club = &club;
    let owed = Box::pin(owed::owed(tx, club.id, month, Since::LastBilled, Some(&[id]))).await?;
    let parts = Box::pin(runs::parts(tx, club, &owed)).await?;
    if parts.iter().any(|(account, _)| *account != payer.id) {
        return Err(Error::conflict("This plan cannot be joined online. Ask the club."));
    }
    let mut lines: Vec<Line> = parts.into_iter().map(|p| p.1).collect();
    for (line, category) in lines.iter_mut().zip(agreed.iter().flat_map(|a| &a.taxed)) {
        line.tax_category.clone_from(category);
    }
    let with_tax = club.settings.prices_include_tax;
    let mut first = FirstBill {
        taxed: lines.iter().map(|l| l.tax_category.clone()).collect(),
        with_tax,
        total_minor: 0,
        rates,
        lines: lines.iter().map(PurchaseLine::of).collect(),
        taxes: vec![],
        next_on: lines.iter().filter_map(|l| l.period).map(|p| p.1 + Days::new(1)).max().filter(|_| cadence != Cadence::Once),
    };
    let then = first.of_a_period(price_minor);
    let (mut due, mut bill) = (0, None);
    // Also for a later month. Its run finds these days billed.
    for o in &owed {
        owed::billed(tx, o, club, &first.rates).await?;
    }
    stops::here().await;
    let priced = invoices::priced(&lines, &first.rates, with_tax);
    first.total_minor = priced.total();
    first.taxes = PurchaseTax::of(&priced.taxes);
    if agreed.is_some_and(|a| !later && a.total_minor != first.total_minor) {
        return Err(Error::conflict("Its first bill would not come to what they agreed to."));
    }
    if first.total_minor != 0 {
        let days = lines.iter().filter_map(|l| l.period);
        let period = days.clone().map(|d| d.0).min().zip(days.map(|d| d.1).max());
        let new = New { lines, due_on: Some(club.today), period, run_id: None, taxed_on: month, actor };
        let made = Box::pin(invoices::issue_at(tx, club, payer, new, &first.rates)).await?;
        (due, bill) = (made.open, Some(made.id));
        stops::here().await;
    }
    Ok(Sold { state: joined.state, bill, due, then, first })
}

impl Default for Billed {
    fn default() -> Self {
        Self::new(Arc::new(Published { sells: false }))
    }
}

pub(super) struct Sold {
    state: String,
    pub(super) bill: Option<Uuid>,
    /// What is left to pay of the first bill, with tax and less the credit they had.
    due: i64,
    /// What a whole period costs, with tax.
    then: i64,
    first: FirstBill,
}

/// Staff wrote down why somebody is blocked, and that is not for the member's eyes.
async fn may_buy(db: &mut PgConnection, club: Uuid, people: &[Uuid]) -> Result<()> {
    if blocked(db, club, people).await? { Err(Error::conflict("Please talk to the club before you join.")) } else { Ok(()) }
}

pub(super) async fn blocked(db: &mut PgConnection, club: Uuid, people: &[Uuid]) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM people.block b JOIN platform.club c ON c.id = $2 WHERE b.person_id = ANY($1) AND 'buy' = ANY(b.scope) AND b.lifted_at IS NULL
           AND (b.club_id IS NULL OR b.club_id = c.id) AND b.starts_on <= (now() AT TIME ZONE c.time_zone)::date AND (b.ends_on IS NULL OR b.ends_on >= (now() AT TIME ZONE c.time_zone)::date))",
    )
    .bind(people)
    .bind(club)
    .fetch_one(db)
    .await?)
}

/// The same plan twice would be paid twice.
pub(super) async fn no_other(db: &mut PgConnection, plan: Uuid, people: &[Uuid], on: NaiveDate) -> Result<()> {
    // Held until the end, whoever pays for them.
    sqlx::query("SELECT 1 FROM people.person WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE").bind(people).execute(&mut *db).await?;
    match who_has_it(db, plan, people, on).await? {
        Some(name) => Err(Error::conflict(format!("{name} has this plan already."))),
        None => Ok(()),
    }
}

/// The first name of somebody among them who has this plan by then.
pub(super) async fn who_has_it(db: &mut PgConnection, plan: Uuid, people: &[Uuid], on: NaiveDate) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT p.first_name FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN people.person p ON p.id = mp.person_id
         WHERE mp.person_id = ANY($1) AND m.plan_id = $2 AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= $3) AND (mp.ends_on IS NULL OR mp.ends_on >= $3)
         ORDER BY p.id LIMIT 1",
    )
    .bind(people)
    .bind(plan)
    .bind(on)
    .fetch_optional(db)
    .await?)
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

/// What the page to pay takes at a club: `card`, or `bank` where cards are not taken.
async fn pays_by(db: &mut PgConnection, club: Uuid) -> Result<&'static str> {
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT unnest(kinds) FROM billing.provider_account WHERE club_id = $1 AND state = 'on'").bind(club).fetch_all(db).await?;
    let kind = ["card", "bank"].into_iter().find(|k| kinds.iter().any(|has| has == k));
    kind.ok_or_else(|| Error::conflict("The club takes no payments online yet. Ask the club how to pay."))
}

/// What the payer agrees to for the time after the first bill, and whether that is to have their card kept. None for what is paid once.
async fn after_it(db: &mut PgConnection, payer: &Payer, life: &Life, sold: &Sold) -> Result<Option<(Wording, bool)>> {
    let (Some(on), Some(term)) = (sold.first.next_on, life.terms.first()) else { return Ok(None) };
    // One that cannot be charged any more counts as none.
    let sql = format!(
        "SELECT c.name, a.collect = 'invoice', (SELECT m.label FROM billing.payment_method m WHERE m.account_id = a.id AND m.is_default AND m.ended_at IS NULL AND {WORKS})
         FROM billing.account a JOIN platform.club c ON c.id = a.club_id WHERE a.id = $1"
    );
    let (club, invoiced, stored): (String, bool, Option<String>) = sqlx::query_as(fixed(sql)).bind(payer.id).fetch_one(&mut *db).await?;
    let kind = pays_by(db, payer.club_id).await?;
    let collects = match &stored {
        _ if invoiced => Collects::Invoice,
        Some(label) => Collects::Stored(label),
        // A bank account is only stored on a page of its own, with the words a bank asks for.
        None if kind == "bank" => Collects::Nothing,
        None => Collects::Kept,
    };
    let keeps = matches!(collects, Collects::Kept);
    let after = After {
        club: &club,
        starts_on: life.starts_on,
        on,
        amount_minor: sold.then,
        currency: &payer.currency,
        cadence: term.cadence,
        collects,
        kind,
        notice_days: i32::try_from(term.notice_days).unwrap_or(i32::MAX),
        commitment_ends_on: life.commitment_ends_on,
    };
    Ok(Some((Wording { version: AFTER_VERSION.into(), text: after.words() }, keeps)))
}

/// Makes a link to Harbor's own page to pay or to store a way to pay, and remembers where the payer came from.
async fn page(tx: &mut PgConnection, by: &Asker<'_>, payer: &Payer, purpose: PaymentPurpose, return_url: &str, buys: Option<Uuid>) -> Result<Page> {
    let harbor = at_home(by.harbor)?;
    let stopped: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.pages_stopped WHERE club_id = $1 AND until > now())")
        .bind(payer.club_id)
        .fetch_one(&mut *tx)
        .await?;
    if stopped {
        return Err(Error::conflict("The club takes no payments online right now. Try again later, or ask the club."));
    }
    let kind = pays_by(tx, payer.club_id).await?;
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
    sqlx::query("INSERT INTO members.way_back (link_id, url, waiting_id) VALUES ($1, $2, $3)").bind(id).bind(return_url).bind(buys).execute(&mut *tx).await?;
    let mut after = json!({ "kind": kind });
    if purpose == PaymentPurpose::Pay {
        after["amount_minor"] = json!(pay_links::shown(tx, id, payer).await?.amount_minor);
        after["currency"] = json!(payer.currency);
    }
    audit(tx, by.actor, action, ("account", payer.id), payer.person_id, None, Some(after)).await?;
    event(tx, by.actor, action, ("account", payer.id), 1, json!({})).await?;
    Ok(Page { url: Secret(format!("{harbor}/pay#{secret}")), link: Some(id) })
}

pub(super) fn at_home(harbor: Option<&str>) -> Result<&str> {
    harbor.ok_or_else(|| Error::conflict("This Harbor was not told its own address, so it cannot send you to a page to pay on."))
}

/// Leads whoever begins the same purchase again to the page they have already.
async fn lead_back(tx: &mut PgConnection, by: &Asker<'_>, w: &Waiting, return_url: &str) -> Result<JoinedPlan> {
    let link = waiting::link_of(tx, w.id).await?;
    let url = waiting::link_again(tx, by.person, link, at_home(by.harbor)?, Some(return_url)).await?;
    Ok(JoinedPlan { membership_id: w.id, state: w.state.clone(), starts_on: w.starts_on, pay_url: Some(url), link: Some(link) })
}

/// The purchase somebody has begun already, when they ask for the same one again.
async fn begun_before(tx: &mut PgConnection, by: &Asker<'_>, ask: &JoinAsk) -> Result<Option<Waiting>> {
    let Some(account) = account_at(tx, by.person, ask.club_id).await? else { return Ok(None) };
    let payer = hold(tx, account).await?;
    waiting::same(tx, &payer, ask).await
}

/// The account somebody pays a club with, when they have one already.
async fn account_at(db: &mut PgConnection, person: Uuid, club: Uuid) -> Result<Option<Uuid>> {
    let sql =
        "SELECT a.id FROM billing.account a JOIN platform.club c ON c.id = a.club_id AND c.currency = a.currency WHERE a.person_id = $1 AND a.club_id = $2";
    Ok(sqlx::query_scalar(sql).bind(person).bind(club).fetch_optional(db).await?)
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
    // Not before classes are joined as well, and a card can be stored with the first payment.
    fn ready(&self) -> bool {
        false
    }

    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        self.shelf.on_sale(db, club, on)
    }

    fn quote<'a>(&'a self, db: &'a mut PgConnection, by: Asker<'a>, ask: &'a JoinAsk) -> Later<'a, JoinQuote> {
        Box::pin(async move {
            if let Some(w) = begun_before(db, &by, ask).await? {
                return waiting::quote(&w);
            }
            let o = self.order(db, &by, ask).await?;
            let q = o.ready.quote;
            let Sold { due, then, first, .. } = write(db, by.actor, Uuid::now_v7(), &o.club, &o.payer, o.ready.life, &o.new, None, false).await?;
            let money = |amount_minor| Money { amount_minor, currency: q.currency.clone() };
            Ok(JoinQuote {
                due_now: money(due),
                due_from: first.days().filter(|_| due > 0).map(|d| d.0),
                due_to: first.days().filter(|_| due > 0).map(|d| d.1),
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
            // Somebody who is back finds the page they have, also when the club has changed the plan since.
            if let Some(w) = begun_before(tx, &by, ask).await? {
                return lead_back(tx, &by, &w, return_url).await;
            }
            let o = self.order(tx, &by, ask).await?;
            if let Some(w) = &o.led_back {
                return lead_back(tx, &by, w, return_url).await;
            }
            let id = Uuid::now_v7();
            let mut inner = tx.begin().await?;
            let (life, quote) = (o.ready.life, o.ready.quote);
            let sold = write(&mut inner, by.actor, id, &o.club, &o.payer, life.clone(), &o.new, None, false).await?;
            if sold.due <= 0 {
                inner.commit().await?;
                stops::here().await;
                return Ok(JoinedPlan { membership_id: id, state: sold.state, starts_on: quote.starts_on, pay_url: None, link: None });
            }
            // It showed what is due. Nothing of it stays before that is paid.
            inner.rollback().await?;
            stops::here().await;
            let (words, keeps) = after_it(tx, &o.payer, &life, &sold).await?.map_or((None, false), |(words, keeps)| (Some(words), keeps));
            let w = Waiting {
                id,
                account_id: o.payer.id,
                club_id: ask.club_id,
                plan_id: ask.plan_id,
                plan: quote.plan,
                children: ask.children.clone(),
                starts_on: quote.starts_on,
                price_minor: quote.price_minor,
                due_minor: sold.due,
                currency: quote.currency,
                agreed: sqlx::types::Json(Agreed {
                    life,
                    plan_version_id: Some(o.version_id),
                    first: sold.first,
                    cool_off_until: Some(quote.cool_off_until),
                    words,
                    keeps,
                    given: None,
                }),
                state: "waiting".into(),
                payment_id: None,
                made_by: by.actor.clone(),
                expires_at: Utc::now(),
                bought_on: o.club.today,
            };
            waiting::begin(tx, &o.payer, &w).await?;
            stops::here().await;
            let page = page(tx, &by, &o.payer, PaymentPurpose::Pay, return_url, Some(id)).await?;
            stops::here().await;
            Ok(JoinedPlan { membership_id: id, state: w.state, starts_on: w.starts_on, pay_url: Some(page.url), link: page.link })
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
            let account = account_at(tx, by.person, club).await?.ok_or_else(|| Error::conflict("You pay for nothing at this club."))?;
            let payer = hold(tx, account).await?;
            if purpose == PaymentPurpose::Pay {
                if !payments::may_charge(tx, account).await? {
                    return Err(Error::conflict("The club takes no payments here yet. Ask the club how to pay."));
                }
                if pay_links::shown(tx, Uuid::nil(), &payer).await?.state == "settled" {
                    return Err(Error::conflict("Nothing is due, so there is nothing to pay."));
                }
            }
            page(tx, &by, &payer, purpose, return_url, None).await
        })
    }
}
