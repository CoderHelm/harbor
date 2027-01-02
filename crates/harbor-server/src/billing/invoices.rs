//! Invoices, credit notes, and what is put against them.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::tax::{part, spread, taxes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::ledger::{self, PAYER, Post, post};
use super::places::{self, BilledPlace};
use super::settings::{self, Club, Rates};
use super::{accounts, debts, stops};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

/// Who pays, at which club.
#[derive(FromRow, Clone)]
pub struct Payer {
    pub id: Uuid,
    pub club_id: Uuid,
    pub currency: String,
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub collect: String,
    pub terms_days: Option<i32>,
    pub po_number: Option<String>,
    pub name: Option<String>,
}

/// Reads a payer and holds them until the transaction ends, so what they owe cannot change meanwhile.
pub async fn hold(tx: &mut PgConnection, account: Uuid) -> Result<Payer> {
    let locked: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.account WHERE id = $1 FOR UPDATE").bind(account).fetch_optional(&mut *tx).await?;
    locked.ok_or_else(|| Error::not_found("account"))?;
    payer(tx, account).await
}

pub async fn payer(db: &mut PgConnection, account: Uuid) -> Result<Payer> {
    let sql = format!(
        "SELECT a.id, a.club_id, a.currency::text AS currency, a.person_id, a.company_id, a.collect, a.terms_days, a.po_number, {PAYER} AS name FROM billing.account a WHERE a.id = $1"
    );
    sqlx::query_as(fixed(sql)).bind(account).fetch_optional(db).await?.ok_or_else(|| Error::not_found("account"))
}

/// A line before tax is worked out. `amount_minor` is the price as the club writes prices.
#[derive(Clone, Debug)]
pub struct Line {
    pub description: String,
    pub detail: Option<String>,
    pub amount_minor: i64,
    pub tax_category: String,
    pub ledger_code: String,
    pub membership_id: Option<Uuid>,
    pub plan_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub period: Option<(NaiveDate, NaiveDate)>,
    /// The billed days this line is for.
    pub days: Option<Uuid>,
    pub once_key: Option<String>,
    /// Set on a line that corrects days billed before. Its amounts are not worked out again.
    pub fixed: Option<Fixed>,
}

#[derive(Clone, Debug)]
pub struct Fixed {
    pub correction_id: Uuid,
    pub net: i64,
    pub tax: i64,
    /// The rates the days were billed with.
    pub rates: Vec<(String, i32)>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Priced {
    /// (net, tax) of each line.
    pub lines: Vec<(i64, i64)>,
    pub taxes: Vec<TaxLine>,
    pub net: i64,
    pub tax: i64,
}

impl Priced {
    pub fn total(&self) -> i64 {
        self.net + self.tax
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, FromRow, ToSchema)]
pub struct TaxLine {
    pub category: String,
    pub name: String,
    pub rate_ppm: i32,
    pub base_minor: i64,
    pub tax_minor: i64,
}

/// Works out tax once for each category and shares it over the lines, so the lines,
/// the taxes and the total always agree to the last cent.
pub fn price(lines: &[(i64, &str)], rates: &Rates, included: bool) -> Priced {
    let mut out = Priced { lines: vec![(0, 0); lines.len()], ..Priced::default() };
    let mut categories: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (n, (_, category)) in lines.iter().enumerate() {
        categories.entry(category).or_default().push(n);
    }
    for (category, members) in categories {
        let amounts: Vec<i64> = members.iter().map(|n| lines[*n].0).collect();
        let rates = rates.get(category).map(Vec::as_slice).unwrap_or_default();
        let ppm: Vec<i32> = rates.iter().map(|r| r.1).collect();
        let (net, each) = taxes(amounts.iter().sum(), &ppm, included);
        let tax: i64 = each.iter().sum();
        for (n, (amount, share)) in members.iter().zip(amounts.iter().zip(spread(tax, &amounts))) {
            out.lines[*n] = (if included { amount - share } else { *amount }, share);
        }
        out.taxes.extend(rates.iter().zip(each).map(|((name, rate), tax)| TaxLine {
            category: category.into(),
            name: name.clone(),
            rate_ppm: *rate,
            base_minor: net,
            tax_minor: tax,
        }));
        out.net += net;
        out.tax += tax;
    }
    out
}

/// The same for whole lines. Corrections keep the amounts and the rates they came with.
pub fn priced(lines: &[Line], rates: &Rates, included: bool) -> Priced {
    let usual: Vec<(i64, &str)> = lines.iter().filter(|l| l.fixed.is_none()).map(|l| (l.amount_minor, l.tax_category.as_str())).collect();
    let mut out = price(&usual, rates, included);
    let mut worked_out = std::mem::take(&mut out.lines).into_iter();
    for l in lines {
        let Some(f) = &l.fixed else {
            out.lines.push(worked_out.next().unwrap_or_default());
            continue;
        };
        out.lines.push((f.net, f.tax));
        out.net += f.net;
        out.tax += f.tax;
        let weights: Vec<i64> = f.rates.iter().map(|r| i64::from(r.1)).collect();
        for ((name, rate), tax) in f.rates.iter().zip(spread(f.tax, &weights)) {
            match out.taxes.iter_mut().find(|t| (&t.category, &t.name, t.rate_ppm) == (&l.tax_category, name, *rate)) {
                Some(t) => {
                    t.base_minor += f.net;
                    t.tax_minor += tax;
                }
                None => out.taxes.push(TaxLine { category: l.tax_category.clone(), name: name.clone(), rate_ppm: *rate, base_minor: f.net, tax_minor: tax }),
            }
        }
    }
    out
}

pub struct New<'a> {
    pub lines: Vec<Line>,
    pub due_on: Option<NaiveDate>,
    pub period: Option<(NaiveDate, NaiveDate)>,
    pub run_id: Option<Uuid>,
    /// The day whose tax rates apply.
    pub taxed_on: NaiveDate,
    pub actor: &'a Value,
}

pub struct Made {
    pub id: Uuid,
    pub total: i64,
    /// What is left to pay after credit was used.
    pub open: i64,
}

/// What pays the next bill of a payer before anything is charged. A run and its preview both go by this, so a preview
/// promises what will be charged.
#[derive(Clone, Copy, Default)]
pub struct Usable {
    /// Paid ahead and not put against any invoice yet, such as credit brought over from an old system.
    ahead: i64,
    credit: i64,
    /// What they owe already. Credit that a correction gives pays the bill it comes with, and then this.
    owes: i64,
    /// Credit that waits for a decision. It pays nothing.
    pub waits: i64,
}

impl Usable {
    /// Takes out what pays a bill: first what was paid ahead, then credit.
    pub fn take(&mut self, total: i64) -> (i64, i64) {
        let ahead = self.ahead.min(total).max(0);
        let credit = self.credit.min(total - ahead).max(0);
        self.ahead -= ahead;
        self.credit -= credit;
        (ahead, credit)
    }
    pub fn all(&self) -> i64 {
        self.ahead + self.credit
    }
    /// What a run bills with `back` going back as credit, and how much of the bill is paid that way.
    pub fn bill(&mut self, total: i64, back: i64) -> i64 {
        self.credit += back;
        let (ahead, credit) = self.take(total);
        if back > 0 {
            let old = self.owes.min(self.credit).max(0);
            self.owes -= old;
            self.credit -= old;
        }
        ahead + credit
    }
}

/// The same for many payers. Whoever has nothing is not in it.
pub async fn usable(db: &mut PgConnection, accounts: &[Uuid]) -> Result<HashMap<Uuid, Usable>> {
    let sql = format!(
        "SELECT * FROM (SELECT a.id, greatest(o.open - l.owes, 0)::bigint AS ahead, {} AS credit, greatest(l.owes - u.open, 0)::bigint AS owes, least({}, greatest(l.credit, 0))::bigint AS waits FROM unnest($1::uuid[]) a(id)
         CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor) FILTER (WHERE ledger_code = 'receivable'), 0) AS owes, coalesce(-sum(amount_minor) FILTER (WHERE ledger_code = 'credit'), 0) AS credit
           FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code IN ('receivable', 'credit')) l
         CROSS JOIN LATERAL (SELECT coalesce(sum(open_minor), 0) AS open FROM billing.invoice_standing WHERE account_id = a.id AND open_minor > 0 AND billing.place_waits(id)) u
         CROSS JOIN LATERAL (SELECT coalesce(sum(open_minor), 0) AS open FROM billing.invoice_standing WHERE account_id = a.id) o) x
         WHERE ahead > 0 OR credit <> 0 OR owes > 0 OR waits > 0",
        ledger::free_credit_of("a.id"),
        ledger::left_over("a.id")
    );
    let rows: Vec<(Uuid, i64, i64, i64, i64)> = sqlx::query_as(crate::db::fixed(sql)).bind(accounts).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(account, ahead, credit, owes, waits)| (account, Usable { ahead, credit, owes, waits })).collect())
}

/// What one payer has paid ahead.
pub async fn paid_ahead(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    Ok(usable(db, &[account]).await?.remove(&account).unwrap_or_default().ahead)
}

/// Issues an invoice, posts it, and uses up what the payer had paid ahead. The payer must be held.
pub async fn issue(tx: &mut PgConnection, club: &Club, payer: &Payer, new: New<'_>) -> Result<Made> {
    issued(tx, club, payer, new, true).await
}

/// The same for what is paid at once in a way somebody chose. Nothing they had paid ahead is used, so all of it is open.
pub async fn issue_to_be_paid(tx: &mut PgConnection, club: &Club, payer: &Payer, new: New<'_>) -> Result<Made> {
    issued(tx, club, payer, new, false).await
}

async fn issued(tx: &mut PgConnection, club: &Club, payer: &Payer, new: New<'_>, uses_credit: bool) -> Result<Made> {
    let rates = settings::rates(tx, club.id, new.taxed_on).await?;
    let priced = priced(&new.lines, &rates, club.settings.prices_include_tax);
    let total = priced.total();
    if total <= 0 || priced.net < 0 || priced.tax < 0 {
        return Err(Error::invalid("lines", "An invoice has to come to more than zero."));
    }
    // What the payer chose to pay in another way uses nothing they have.
    let (ahead, credit) = if uses_credit { usable(tx, &[payer.id]).await?.remove(&payer.id).unwrap_or_default().take(total) } else { (0, 0) };
    let id = Uuid::now_v7();
    let terms = payer.terms_days.unwrap_or(club.settings.terms_days).max(0) as u64;
    let due_on = new.due_on.unwrap_or(if payer.collect == "invoice" { club.today + Days::new(terms) } else { club.today });
    write(
        tx,
        club,
        payer,
        Written { id, kind: "invoice", credits: None, reason: None, due_on, period: new.period, run_id: new.run_id, actor: new.actor },
        &new.lines,
        &priced,
    )
    .await?;
    let mut lines = vec![("receivable", Some(payer.id), total), ("tax", None, -priced.tax)];
    let income = by_code(&new.lines, priced.lines.iter().map(|l| l.0));
    lines.extend(income.iter().map(|(code, net)| (*code, None, -net)));
    let posted = |kind, source, memo| Post { club: club.id, kind, source, on: club.today, currency: &payer.currency, memo, actor: new.actor };
    post(tx, posted("invoice", id, "Invoice"), &lines).await?;
    if ahead > 0 {
        settle(tx, id, ahead, "balance", None).await?;
    }
    if credit > 0 {
        let source = Uuid::now_v7();
        settle(tx, id, credit, "credit", Some(source)).await?;
        post(tx, posted("credit_used", source, "Account credit used"), &[("credit", Some(payer.id), credit), ("receivable", Some(payer.id), -credit)]).await?;
    }
    audit(tx, new.actor, "invoice.issued", ("invoice", id), payer.person_id, None, Some(json!({ "total_minor": total, "currency": payer.currency }))).await?;
    event(tx, new.actor, "invoice.issued", ("invoice", id), 1, json!({ "account_id": payer.id })).await?;
    stops::here().await;
    Ok(Made { id, total, open: total - ahead - credit })
}

fn by_code(lines: &[Line], nets: impl Iterator<Item = i64>) -> Vec<(&str, i64)> {
    let mut out: BTreeMap<&str, i64> = BTreeMap::new();
    for (l, net) in lines.iter().zip(nets) {
        *out.entry(&l.ledger_code).or_default() += net;
    }
    out.into_iter().collect()
}

struct Written<'a> {
    id: Uuid,
    kind: &'a str,
    credits: Option<Uuid>,
    reason: Option<&'a str>,
    due_on: NaiveDate,
    period: Option<(NaiveDate, NaiveDate)>,
    run_id: Option<Uuid>,
    actor: &'a Value,
}

async fn write(tx: &mut PgConnection, club: &Club, payer: &Payer, w: Written<'_>, lines: &[Line], priced: &Priced) -> Result<()> {
    let s = &club.settings;
    let address: Option<(Option<String>, Option<String>)> = match (payer.person_id, payer.company_id) {
        (Some(person), _) => {
            sqlx::query_as(
                "SELECT concat_ws(E'\\n', line1, line2, concat_ws(' ', city, region, postal_code)), NULL::text FROM people.person_contact
                 WHERE person_id = $1 AND kind = 'address' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1",
            )
            .bind(person)
            .fetch_optional(&mut *tx)
            .await?
        }
        (_, company) => sqlx::query_as("SELECT address, tax_number FROM people.company WHERE id = $1").bind(company).fetch_optional(&mut *tx).await?,
    };
    let (address, tax_number) = address.unwrap_or_default();
    let bill_to = json!({ "name": payer.name, "address": address, "tax_number": tax_number, "po_number": payer.po_number });
    let bill_from = json!({ "name": s.legal_name.as_deref().unwrap_or(&club.name), "club": club.name, "address": s.address, "tax_number": s.tax_number, "note": s.invoice_note });
    let prefix = if w.kind == "invoice" { &s.invoice_prefix } else { &s.credit_prefix };
    sqlx::query(
        "INSERT INTO billing.invoice (id, club_id, account_id, kind, prefix, credits_id, currency, net_minor, tax_minor, total_minor, issued_on, due_on, period_start, period_end, reason,
           bill_to, bill_from, run_id, actor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)",
    )
    .bind(w.id)
    .bind(club.id)
    .bind(payer.id)
    .bind(w.kind)
    .bind(prefix)
    .bind(w.credits)
    .bind(&payer.currency)
    .bind(priced.net)
    .bind(priced.tax)
    .bind(priced.total())
    .bind(club.today)
    .bind(w.due_on.max(club.today))
    .bind(w.period.map(|p| p.0))
    .bind(w.period.map(|p| p.1))
    .bind(w.reason)
    .bind(bill_to)
    .bind(bill_from)
    .bind(w.run_id)
    .bind(w.actor)
    .execute(&mut *tx)
    .await?;
    stops::here().await;
    for (n, (l, (net, tax))) in lines.iter().zip(&priced.lines).enumerate() {
        sqlx::query(
            "INSERT INTO billing.invoice_line (id, invoice_id, position, description, detail, net_minor, tax_minor, tax_category, ledger_code, membership_id, plan_id, person_id, period_start, period_end, billed_days_id, once_key, correction_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
        )
        .bind(Uuid::now_v7())
        .bind(w.id)
        .bind(n as i32 + 1)
        .bind(&l.description)
        .bind(&l.detail)
        .bind(net)
        .bind(tax)
        .bind(&l.tax_category)
        .bind(&l.ledger_code)
        .bind(l.membership_id)
        .bind(l.plan_id)
        .bind(l.person_id)
        .bind(l.period.map(|p| p.0))
        .bind(l.period.map(|p| p.1))
        .bind(l.days)
        .bind(&l.once_key)
        .bind(l.fixed.as_ref().map(|f| f.correction_id))
        .execute(&mut *tx)
        .await?;
        stops::here().await;
    }
    for (n, t) in priced.taxes.iter().enumerate() {
        sqlx::query(
            "INSERT INTO billing.invoice_tax (invoice_id, position, category, name, rate_ppm, base_minor, tax_minor) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(w.id)
        .bind(n as i32 + 1)
        .bind(&t.category)
        .bind(&t.name)
        .bind(t.rate_ppm)
        .bind(t.base_minor)
        .bind(t.tax_minor)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

pub async fn settle(tx: &mut PgConnection, invoice: Uuid, amount: i64, kind: &str, source: Option<Uuid>) -> Result<i64> {
    if amount != 0 {
        sqlx::query("INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(invoice)
            .bind(amount)
            .bind(kind)
            .bind(source)
            .execute(tx)
            .await?;
        stops::here().await;
    }
    Ok(amount)
}

/// The account credit that can be spent on something else, since what is owed comes first. To spend it, hold the payer.
pub async fn credit_to_spend(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    Ok((ledger::free_credit(db, account).await? - ledger::owes(db, account).await?.max(0)).max(0))
}

/// Uses account credit for what is owed, before anything is charged. The payer must be held.
pub async fn use_credit(tx: &mut PgConnection, club: &Club, payer: &Payer, actor: &Value) -> Result<i64> {
    use_credit_as(tx, club, payer, Uuid::now_v7(), actor).await
}

/// The same under the name `source`, which leads to what it paid.
pub async fn use_credit_as(tx: &mut PgConnection, club: &Club, payer: &Payer, source: Uuid, actor: &Value) -> Result<i64> {
    // Nothing they have is put on a bill whose money waits for a decision.
    let undecided: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.invoice_standing WHERE account_id = $1 AND open_minor > 0 AND billing.place_waits(id)",
    )
    .bind(payer.id)
    .fetch_one(&mut *tx)
    .await?;
    let amount = ledger::free_credit(tx, payer.id).await?.min(ledger::owes(tx, payer.id).await? - undecided);
    if amount <= 0 {
        return Ok(0);
    }
    put(tx, payer.id, amount, "credit", source, None).await?;
    let p = Post { club: club.id, kind: "credit_used", source, on: club.today, currency: &payer.currency, memo: "Account credit used", actor };
    post(tx, p, &[("credit", Some(payer.id), amount), ("receivable", Some(payer.id), -amount)]).await?;
    Ok(amount)
}

/// The gift card an invoice was for and what is left on it. The card stays held.
pub async fn sold_card(tx: &mut PgConnection, invoice: Uuid) -> Result<Option<(Uuid, i64)>> {
    let card: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.gift_card WHERE invoice_id = $1 FOR UPDATE").bind(invoice).fetch_optional(&mut *tx).await?;
    let Some(card) = card else { return Ok(None) };
    let left = sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.gift_card_move WHERE gift_card_id = $1")
        .bind(card)
        .fetch_one(tx)
        .await?;
    Ok(Some((card, left)))
}

/// Puts money against what a payer owes: the chosen invoice, then what came over from an old
/// system, then the oldest invoices. A bill whose money waits for a decision comes last, unless it is the chosen one. Gives
/// back what is left over. Call before posting it.
pub async fn put(tx: &mut PgConnection, account: Uuid, amount: i64, kind: &str, source: Uuid, first: Option<Uuid>) -> Result<i64> {
    let owes = ledger::owes(tx, account).await?;
    let mut open: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT id, open_minor FROM billing.invoice_standing WHERE account_id = $1 AND open_minor > 0 ORDER BY billing.place_waits(id), due_on, number",
    )
    .bind(account)
    .fetch_all(&mut *tx)
    .await?;
    let mut carried = (owes - open.iter().map(|i| i.1).sum::<i64>()).max(0);
    let mut left = amount;
    if let Some(at) = first.and_then(|f| open.iter().position(|i| i.0 == f)) {
        let chosen = open.remove(at);
        left -= settle(tx, chosen.0, left.min(chosen.1), kind, Some(source)).await?;
    }
    carried = carried.min(left);
    left -= carried;
    for (invoice, due) in open {
        if left == 0 {
            break;
        }
        left -= settle(tx, invoice, left.min(due), kind, Some(source)).await?;
    }
    Ok(left)
}

/// Puts money that came after less was owed only on what it was asked for: its bill, or without one what was owed then.
pub async fn put_on_its_own(tx: &mut PgConnection, account: Uuid, amount: i64, payment: Uuid, bill: Option<Uuid>, asked_at: DateTime<Utc>) -> Result<i64> {
    let open: Vec<(Uuid, i64, bool)> = sqlx::query_as(
        "SELECT id, open_minor, CASE WHEN $2::uuid IS NULL THEN created_at <= $3 ELSE id = $2 END FROM billing.invoice_standing
         WHERE account_id = $1 AND open_minor > 0 ORDER BY billing.place_waits(id), due_on, number",
    )
    .bind(account)
    .bind(bill)
    .bind(asked_at)
    .fetch_all(&mut *tx)
    .await?;
    let mut left = amount;
    if bill.is_none() {
        // What came over from an old system has no bill.
        let carried = (ledger::owes(tx, account).await? - open.iter().map(|i| i.1).sum::<i64>()).max(0);
        left -= carried.min(left);
    }
    for (invoice, due, _) in open.into_iter().filter(|i| i.2) {
        if left == 0 {
            break;
        }
        left -= settle(tx, invoice, left.min(due), "payment", Some(payment)).await?;
    }
    Ok(left)
}

#[derive(FromRow)]
struct Held {
    account_id: Uuid,
    club_id: Uuid,
    tax_minor: i64,
    total_minor: i64,
    credited_minor: i64,
    open_minor: i64,
}

#[derive(FromRow)]
struct Billed {
    description: String,
    detail: Option<String>,
    net_minor: i64,
    tax_minor: i64,
    tax_category: String,
    ledger_code: String,
    membership_id: Option<Uuid>,
    plan_id: Option<Uuid>,
    person_id: Option<Uuid>,
    once_key: Option<String>,
}

impl Billed {
    /// The same line for a credit note.
    fn copy(self, once_key: Option<String>) -> Line {
        Line {
            description: self.description,
            detail: self.detail,
            amount_minor: 0,
            tax_category: self.tax_category,
            ledger_code: self.ledger_code,
            membership_id: self.membership_id,
            plan_id: self.plan_id,
            person_id: self.person_id,
            period: None,
            days: None,
            once_key,
            fixed: None,
        }
    }
}

const LINES: &str =
    "SELECT description, detail, net_minor, tax_minor, tax_category, ledger_code, membership_id, plan_id, person_id, once_key FROM billing.invoice_line";

/// What a credit note says and comes to.
struct Off<'a> {
    invoice: Uuid,
    open_minor: i64,
    lines: Vec<Line>,
    priced: Priced,
    reason: &'a str,
}

/// Takes an amount off an invoice with a credit note. What they had paid for it already
/// becomes account credit, and never what was written off.
pub async fn credit_note(tx: &mut PgConnection, club: &Club, payer: &Payer, invoice: Uuid, amount: i64, reason: &str, actor: &Value) -> Result<Uuid> {
    let i: Held = sqlx::query_as("SELECT account_id, club_id, tax_minor, total_minor, credited_minor, open_minor FROM billing.invoice_standing WHERE id = $1")
        .bind(invoice)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::not_found("invoice"))?;
    if i.account_id != payer.id || i.club_id != club.id {
        return Err(Error::not_found("invoice"));
    }
    if amount <= 0 || amount > i.total_minor - i.credited_minor {
        let most = harbor_core::money::format(i.total_minor - i.credited_minor, &payer.currency);
        return Err(Error::invalid("amount_minor", format!("Choose an amount above zero and up to {most} {}.", payer.currency)));
    }
    if let Some((card, left)) = sold_card(tx, invoice).await? {
        if amount > left {
            let left = harbor_core::money::format(left, &payer.currency);
            return Err(Error::conflict(format!("Only {left} {} is left on the gift card this bill is for, so no more can be taken off.", payer.currency)));
        }
        sqlx::query("INSERT INTO billing.gift_card_move (id, gift_card_id, amount_minor, kind, account_id, actor) VALUES ($1, $2, $3, 'taken_back', $4, $5)")
            .bind(Uuid::now_v7())
            .bind(card)
            .bind(-amount)
            .bind(payer.id)
            .bind(actor)
            .execute(&mut *tx)
            .await?;
    }
    let mut lines: Vec<Billed> = sqlx::query_as(fixed(format!("{LINES} WHERE invoice_id = $1 ORDER BY position"))).bind(invoice).fetch_all(&mut *tx).await?;
    let mut rates: Vec<TaxLine> =
        sqlx::query_as("SELECT category, name, rate_ppm, base_minor, tax_minor FROM billing.invoice_tax WHERE invoice_id = $1 ORDER BY position")
            .bind(invoice)
            .fetch_all(&mut *tx)
            .await?;
    // Fees that were given back by themselves are off this invoice already, so the rest is worked out without them.
    let backs: Vec<Billed> =
        sqlx::query_as(fixed(format!("{LINES} WHERE once_key LIKE 'booking-back:%' AND invoice_id IN (SELECT id FROM billing.invoice WHERE credits_id = $1)")))
            .bind(invoice)
            .fetch_all(&mut *tx)
            .await?;
    let (mut total, mut all_tax, mut before) = (i.total_minor, i.tax_minor, i.credited_minor);
    for b in &backs {
        let booking = b.once_key.as_deref().and_then(|k| k.strip_prefix("booking-back:"));
        lines.retain(|l| booking.is_none() || l.once_key.as_deref().and_then(|k| k.strip_prefix("booking:")) != booking);
        total -= b.net_minor + b.tax_minor;
        all_tax -= b.tax_minor;
        before -= b.net_minor + b.tax_minor;
        for t in tax_of(&rates, b) {
            if let Some(r) = rates.iter_mut().find(|r| (&r.category, &r.name, r.rate_ppm) == (&t.category, &t.name, t.rate_ppm)) {
                r.base_minor -= t.base_minor;
                r.tax_minor -= t.tax_minor;
            }
        }
    }
    // Worked out from everything credited so far, so that several part credits end on exactly the whole invoice.
    let after = before + amount;
    let tax_at = |credited| part(credited, all_tax, total);
    let share = |of: fn(i64, i64, i64) -> i64, weights: &[i64]| -> Vec<i64> {
        let at = |credited: i64| spread(of(credited, tax_at(credited), 0), weights);
        at(after).iter().zip(at(before)).map(|(a, b)| a - b).collect()
    };
    let nets = share(|credited, tax, _| credited - tax, &lines.iter().map(|l| l.net_minor).collect::<Vec<_>>());
    let line_taxes = share(|_, tax, _| tax, &lines.iter().map(|l| l.tax_minor).collect::<Vec<_>>());
    let taxed = share(|_, tax, _| tax, &rates.iter().map(|r| r.tax_minor).collect::<Vec<_>>());
    // A line without tax is in no base, so each base is its own part of the whole.
    let bases: Vec<i64> = rates.iter().map(|r| part(after, r.base_minor, total) - part(before, r.base_minor, total)).collect();
    let priced = Priced {
        net: nets.iter().sum(),
        tax: line_taxes.iter().sum(),
        lines: nets.iter().copied().zip(line_taxes.iter().copied()).collect(),
        taxes: rates
            .into_iter()
            .zip(taxed.into_iter().zip(bases))
            .map(|(r, (tax_minor, base_minor))| TaxLine { tax_minor, base_minor, ..r })
            .filter(|t| t.base_minor != 0 || t.tax_minor != 0)
            .collect(),
    };
    let lines = lines.into_iter().map(|l| l.copy(None)).collect();
    take_off(tx, club, payer, Off { invoice, open_minor: i.open_minor, lines, priced, reason }, actor).await
}

/// The taxes in one line of an invoice, by the rates the invoice has for its category.
fn tax_of(rates: &[TaxLine], l: &Billed) -> Vec<TaxLine> {
    let own: Vec<&TaxLine> = rates.iter().filter(|r| r.category == l.tax_category).collect();
    let weights: Vec<i64> = own.iter().map(|r| i64::from(r.rate_ppm)).collect();
    own.into_iter().zip(spread(l.tax_minor, &weights)).map(|(r, tax_minor)| TaxLine { base_minor: l.net_minor, tax_minor, ..r.clone() }).collect()
}

/// Takes the fee for one booking off the invoice it is on, to the cent, however the other lines are taxed. The database takes it once.
pub async fn fee_back(tx: &mut PgConnection, club: &Club, payer: &Payer, invoice: Uuid, booking: Uuid, reason: &str, actor: &Value) -> Result<Uuid> {
    let (open_minor, others): (i64, bool) = sqlx::query_as(
        "SELECT open_minor, EXISTS (SELECT 1 FROM billing.invoice n WHERE n.credits_id = $1 AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = n.id AND once_key LIKE 'booking-back:%'))
         FROM billing.invoice_standing WHERE id = $1",
    )
    .bind(invoice)
    .fetch_one(&mut *tx)
    .await?;
    if others {
        return Err(Error::conflict("A part of this invoice was taken off before, perhaps for this fee. Open the invoice to take off the rest."));
    }
    let line: Billed = sqlx::query_as(fixed(format!("{LINES} WHERE invoice_id = $1 AND once_key = $2")))
        .bind(invoice)
        .bind(format!("booking:{booking}"))
        .fetch_one(&mut *tx)
        .await?;
    let rates: Vec<TaxLine> =
        sqlx::query_as("SELECT category, name, rate_ppm, base_minor, tax_minor FROM billing.invoice_tax WHERE invoice_id = $1 ORDER BY position")
            .bind(invoice)
            .fetch_all(&mut *tx)
            .await?;
    let (net, tax) = (line.net_minor, line.tax_minor);
    let priced = Priced { lines: vec![(net, tax)], taxes: tax_of(&rates, &line), net, tax };
    let lines = vec![line.copy(Some(format!("booking-back:{booking}")))];
    take_off(tx, club, payer, Off { invoice, open_minor, lines, priced, reason }, actor).await
}

/// Makes the debts written off on an invoice smaller, the latest first, and says by how much. Each keeps its own id, so
/// that a correction of the same days counts only what is left of it.
async fn undo_write_off(tx: &mut PgConnection, invoice: Uuid, most: i64) -> Result<i64> {
    let written_off: Vec<(Option<Uuid>, i64)> = sqlx::query_as(
        "SELECT source_id, sum(amount_minor)::bigint FROM billing.settlement WHERE invoice_id = $1 AND kind = 'write_off'
         GROUP BY source_id HAVING sum(amount_minor) > 0 ORDER BY max(created_at) DESC, source_id",
    )
    .bind(invoice)
    .fetch_all(&mut *tx)
    .await?;
    let mut undone = 0;
    for (source, minor) in written_off {
        undone -= settle(tx, invoice, -minor.min(most - undone), "write_off", source).await?;
    }
    Ok(undone)
}

/// What stands behind an invoice now.
#[derive(FromRow)]
pub struct Behind {
    id: Uuid,
    open_minor: i64,
    pub written_off_minor: i64,
    /// Really paid, and not credit since.
    pub paid_minor: i64,
    /// The part of it that is disputed, so nobody knows yet whether it stays.
    pub disputed_minor: i64,
    /// The part of it that a refund on its way takes back.
    pub going_back_minor: i64,
}

impl Behind {
    /// What was paid and can become credit or be given back now.
    pub fn stays(&self) -> i64 {
        (self.paid_minor - self.disputed_minor - self.going_back_minor).max(0)
    }

    /// The most a credit note can take off now.
    pub fn can_come_off(&self) -> i64 {
        self.open_minor.max(0) + self.written_off_minor + self.stays()
    }

    /// Why an amount cannot come off yet, and what settles it. None when it can.
    pub fn why_not_yet(&self, amount: i64, currency: &str) -> Option<String> {
        if amount <= self.can_come_off() || self.disputed_minor + self.going_back_minor <= 0 {
            return None;
        }
        let said = |minor| format!("{} {currency}", harbor_core::money::format(minor, currency));
        let mut why = match self.can_come_off() {
            0 => "Nothing can come off this bill now.".to_string(),
            most => format!("Up to {} can come off this bill now.", said(most)),
        };
        if self.disputed_minor > 0 {
            why += &format!(" The payer disputes {} of what was paid for it. That can come off once the dispute has ended.", said(self.disputed_minor));
        }
        if self.going_back_minor > 0 {
            why += &format!(" A refund of {} is on its way. That can come off once the refund has gone out or has failed.", said(self.going_back_minor));
        }
        Some(why)
    }
}

pub async fn behind(db: &mut PgConnection, invoices: &[Uuid]) -> Result<HashMap<Uuid, Behind>> {
    let rows: Vec<Behind> = sqlx::query_as(
        "SELECT i.id, i.open_minor, o.written_off_minor, i.settled_minor - o.written_off_minor AS paid_minor, g.disputed_minor, g.going_back_minor
         FROM billing.invoice_standing i
         CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS written_off_minor FROM billing.settlement WHERE invoice_id = i.id AND kind = 'write_off') o
         CROSS JOIN LATERAL (SELECT coalesce(sum(least(x.here, x.disputed)), 0)::bigint AS disputed_minor, coalesce(sum(least(x.here - least(x.here, x.disputed), x.going)), 0)::bigint AS going_back_minor
           FROM (SELECT greatest(0, (SELECT coalesce(sum(s.amount_minor), 0) FROM billing.settlement s WHERE s.invoice_id = i.id AND s.kind <> 'to_credit' AND (s.source_id = p.id
                 OR s.source_id IN (SELECT id FROM billing.refund WHERE payment_id = p.id UNION ALL SELECT id FROM billing.dispute WHERE payment_id = p.id)))) AS here,
               (SELECT coalesce(sum(counted_minor), 0) FROM billing.dispute WHERE payment_id = p.id AND state = 'open') AS disputed,
               (SELECT coalesce(sum(amount_minor), 0) FROM billing.refund WHERE payment_id = p.id AND state IN ('sent', 'unknown')) AS going
             FROM billing.payment p WHERE p.id IN (SELECT source_id FROM billing.settlement WHERE invoice_id = i.id AND kind = 'payment')) x) g
         WHERE i.id = ANY($1)",
    )
    .bind(invoices)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|b| (b.id, b)).collect())
}

/// Writes a credit note for an invoice and posts it. What was written off was never paid, so that gets smaller first. What was
/// paid becomes account credit.
async fn take_off(tx: &mut PgConnection, club: &Club, payer: &Payer, off: Off<'_>, actor: &Value) -> Result<Uuid> {
    let Off { invoice, open_minor, lines, priced, reason } = off;
    let amount = priced.total();
    if let Some(why) = behind(tx, &[invoice]).await?.remove(&invoice).and_then(|b| b.why_not_yet(amount, &payer.currency)) {
        return Err(Error::conflict(why));
    }
    let id = Uuid::now_v7();
    write(
        tx,
        club,
        payer,
        Written { id, kind: "credit_note", credits: Some(invoice), reason: Some(reason), due_on: club.today, period: None, run_id: None, actor },
        &lines,
        &priced,
    )
    .await?;
    let income = by_code(&lines, priced.lines.iter().map(|l| l.0));
    let mut posted = vec![("receivable", Some(payer.id), -amount), ("tax", None, priced.tax)];
    posted.extend(income.iter().map(|(code, net)| (*code, None, *net)));
    let p = |kind, source, memo| Post { club: club.id, kind, source, on: club.today, currency: &payer.currency, memo, actor };
    post(tx, p("credit_note", id, "Credit note"), &posted).await?;
    let settled = (amount - open_minor).max(0);
    let undone = undo_write_off(tx, invoice, settled).await?;
    if undone > 0 {
        let p = p("write_off", id, "Written off before, and taken off the bill now");
        post(tx, p, &[("receivable", Some(payer.id), undone), ("write_offs", None, -undone)]).await?;
    }
    let over = settled - undone;
    if over > 0 {
        settle(tx, invoice, -over, "to_credit", Some(id)).await?;
        post(tx, p("overpaid", id, "Paid already, kept as account credit"), &[("receivable", Some(payer.id), over), ("credit", Some(payer.id), -over)]).await?;
    }
    audit(
        tx,
        actor,
        "invoice.credited",
        ("invoice", invoice),
        payer.person_id,
        None,
        Some(json!({ "amount_minor": amount, "currency": payer.currency, "reason": reason })),
    )
    .await?;
    event(tx, actor, "invoice.credited", ("invoice", invoice), 2, json!({ "account_id": payer.id, "credit_note_id": id })).await?;
    Ok(id)
}

/// Gives money back as account credit, with a credit note that says what for. For days that cost less now than what
/// was billed, when there is no bill it could come off. The lines count what is given back.
pub async fn give_back(tx: &mut PgConnection, club: &Club, payer: &Payer, lines: Vec<Line>, run: Uuid, actor: &Value) -> Result<Uuid> {
    let priced = priced(&lines, &Rates::new(), club.settings.prices_include_tax);
    let id = Uuid::now_v7();
    let reason = Some("These days cost less than what was billed for them.");
    write(
        tx,
        club,
        payer,
        Written { id, kind: "credit_note", credits: None, reason, due_on: club.today, period: None, run_id: Some(run), actor },
        &lines,
        &priced,
    )
    .await?;
    let income = by_code(&lines, priced.lines.iter().map(|l| l.0));
    let mut posted = vec![("credit", Some(payer.id), -priced.total()), ("tax", None, priced.tax)];
    posted.extend(income.iter().map(|(code, net)| (*code, None, *net)));
    let p = Post { club: club.id, kind: "correction", source: id, on: club.today, currency: &payer.currency, memo: "Billed days that cost less now", actor };
    post(tx, p, &posted).await?;
    let about = json!({ "amount_minor": priced.total(), "currency": payer.currency });
    audit(tx, actor, "credit_note.issued", ("invoice", id), payer.person_id, None, Some(about)).await?;
    event(tx, actor, "credit_note.issued", ("invoice", id), 1, json!({ "account_id": payer.id })).await?;
    Ok(id)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InvoiceFind {
    pub club_id: Option<Uuid>,
    pub account_id: Option<Uuid>,
    /// `open`, `overdue`, `paid`, `written_off` or `credit_notes`.
    pub state: Option<String>,
    /// A number or part of a payer's name.
    pub search: Option<String>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct InvoiceRow {
    pub id: Uuid,
    pub kind: String,
    /// The number as it is printed.
    pub number: String,
    pub club: String,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub issued_on: NaiveDate,
    pub due_on: NaiveDate,
    pub total_minor: i64,
    /// What is still to be paid.
    pub open_minor: i64,
    /// What was paid on it, also with credit or a gift card, and has not gone back. What was written off is not part of it.
    pub paid_minor: i64,
    pub currency: String,
    /// `paid`, `written_off`, `open`, `overdue`, `credited` or `credit_note`. An invoice is `written_off` when nothing is left to pay
    /// on it and at least a part of it was written off.
    pub state: String,
}

#[derive(Serialize, ToSchema)]
pub struct InvoicePage {
    pub invoices: Vec<InvoiceRow>,
    pub next: Option<Uuid>,
    pub count: i64,
    /// What is still to be paid on all of them, by currency.
    pub open: Vec<Sum>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Sum {
    pub currency: String,
    pub amount_minor: i64,
}

const ROWS: &str = "
  SELECT i.id, i.kind, i.prefix || lpad(i.number::text, 5, '0') AS number, i.number AS raw, i.club_id, c.name AS club, i.account_id, a.person_id, i.bill_to ->> 'name' AS payer,
    i.issued_on, i.due_on, i.total_minor, coalesce(s.open_minor, 0) AS open_minor, coalesce(s.settled_minor - i.written_off_minor, 0) AS paid_minor, i.currency::text AS currency,
    CASE WHEN i.kind = 'credit_note' THEN 'credit_note' WHEN s.credited_minor = i.total_minor THEN 'credited'
      WHEN s.open_minor = 0 AND i.written_off_minor > 0 THEN 'written_off' WHEN s.open_minor = 0 THEN 'paid'
      WHEN billing.late(i.id, platform.local(now(), c.zone_moments, c.zone_offsets)::date) > 0 THEN 'overdue' ELSE 'open' END AS state
  FROM billing.invoice i JOIN platform.club c ON c.id = i.club_id JOIN billing.account a ON a.id = i.account_id LEFT JOIN billing.invoice_standing s ON s.id = i.id
  WHERE ($1::uuid[] IS NULL OR i.club_id = ANY($1)) AND ($2::uuid IS NULL OR i.club_id = $2) AND ($3::uuid IS NULL OR i.account_id = $3)";

/// Find invoices and credit notes, newest first. With the account of one member it takes `accounts.read`, otherwise `billing.read`.
#[utoipa::path(get, path = "/v1/invoices", operation_id = "findInvoices", tag = "Billing", params(InvoiceFind), responses((status = 200, body = InvoicePage)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<InvoiceFind>) -> Result<Json<InvoicePage>> {
    let right = match q.account_id {
        Some(account) => accounts::shown_by(&mut *app.pool.acquire().await?, account).await?,
        None => "billing.read",
    };
    let clubs = caller.clubs(right)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let state = match q.state.as_deref() {
        None | Some("") => None,
        Some("credit_notes") => Some(vec!["credit_note"]),
        Some("open") => Some(vec!["open", "overdue"]),
        Some(s @ ("overdue" | "paid" | "written_off")) => Some(vec![s]),
        Some(_) => return Err(Error::invalid("state", "That is not something invoices can be filtered by.")),
    };
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let filter = format!(
        "WITH x AS ({ROWS}), f AS (SELECT * FROM x WHERE ($4::text[] IS NULL OR state = ANY($4)) AND ($5::text IS NULL OR lower(number) LIKE $5 OR lower(payer) LIKE $5))"
    );
    let page = format!(
        "{filter} SELECT * FROM f WHERE ($6::uuid IS NULL OR (issued_on, id) < (SELECT issued_on, id FROM billing.invoice WHERE id = $6)) ORDER BY issued_on DESC, id DESC LIMIT $7"
    );
    let mut invoices: Vec<InvoiceRow> = sqlx::query_as(fixed(page))
        .bind(&clubs)
        .bind(q.club_id)
        .bind(q.account_id)
        .bind(&state)
        .bind(&search)
        .bind(q.after)
        .bind(limit + 1)
        .fetch_all(&app.pool)
        .await?;
    let sums = format!("{filter} SELECT currency, sum(open_minor)::bigint AS amount_minor, count(*) AS n FROM f GROUP BY currency ORDER BY currency");
    let sums: Vec<(String, i64, i64)> =
        sqlx::query_as(fixed(sums)).bind(&clubs).bind(q.club_id).bind(q.account_id).bind(&state).bind(&search).fetch_all(&app.pool).await?;
    let more = invoices.len() as i64 > limit;
    invoices.truncate(limit as usize);
    let next = invoices.last().filter(|_| more).map(|i| i.id);
    let count = sums.iter().map(|s| s.2).sum();
    Ok(Json(InvoicePage { invoices, next, count, open: sums.into_iter().map(|(currency, amount_minor, _)| Sum { currency, amount_minor }).collect() }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct InvoiceLine {
    pub id: Uuid,
    pub description: String,
    pub detail: Option<String>,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub period_start: Option<NaiveDate>,
    pub period_end: Option<NaiveDate>,
    pub membership_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
}

/// Something put against an invoice.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Settlement {
    pub kind: String,
    pub source_id: Option<Uuid>,
    pub amount_minor: i64,
    pub created_at: DateTime<Utc>,
    /// How it was paid, for a payment.
    pub how: Option<String>,
    pub label: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct CreditNote {
    pub id: Uuid,
    pub number: String,
    pub issued_on: NaiveDate,
    pub total_minor: i64,
    pub reason: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Installment {
    pub due_on: NaiveDate,
    pub amount_minor: i64,
    /// How much of it is paid.
    pub paid_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Invoice {
    #[serde(flatten)]
    pub row: InvoiceRow,
    pub club_id: Uuid,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub credited_minor: i64,
    /// The most that a credit note can take off now. Less than what is left of the invoice while some of what was paid may still go.
    pub can_come_off_minor: i64,
    /// Paid, and disputed by the payer. It can come off once the dispute has ended.
    pub disputed_minor: i64,
    /// Paid, and in a refund on its way. It can come off once the refund has gone out or has failed.
    pub going_back_minor: i64,
    pub period_start: Option<NaiveDate>,
    pub period_end: Option<NaiveDate>,
    pub reason: Option<String>,
    pub credits_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    #[schema(value_type = Object)]
    pub bill_to: Value,
    #[schema(value_type = Object)]
    pub bill_from: Value,
    pub lines: Vec<InvoiceLine>,
    pub taxes: Vec<TaxLine>,
    pub settlements: Vec<Settlement>,
    pub credit_notes: Vec<CreditNote>,
    pub installments: Vec<Installment>,
    /// The place in a program this bill is for.
    pub place: Option<BilledPlace>,
}

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<Invoice> {
    #[derive(FromRow)]
    struct Rest {
        club_id: Uuid,
        net_minor: i64,
        tax_minor: i64,
        period_start: Option<NaiveDate>,
        period_end: Option<NaiveDate>,
        reason: Option<String>,
        credits_id: Option<Uuid>,
        run_id: Option<Uuid>,
        bill_to: Value,
        bill_from: Value,
        credited_minor: i64,
    }
    let sql = format!("{ROWS} AND i.id = $4");
    let row: InvoiceRow = sqlx::query_as(fixed(sql))
        .bind(None::<Vec<Uuid>>)
        .bind(None::<Uuid>)
        .bind(None::<Uuid>)
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("invoice"))?;
    let rest: Rest = sqlx::query_as(
        "SELECT club_id, net_minor, tax_minor, period_start, period_end, reason, credits_id, run_id, bill_to, bill_from,
           (SELECT coalesce(sum(total_minor), 0)::bigint FROM billing.invoice WHERE credits_id = i.id) AS credited_minor FROM billing.invoice i WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let lines = sqlx::query_as(
        "SELECT l.id, l.description, l.detail, l.net_minor, l.tax_minor, l.period_start, l.period_end, l.membership_id, l.person_id, p.first_name || ' ' || p.last_name AS person
         FROM billing.invoice_line l LEFT JOIN people.person p ON p.id = l.person_id WHERE l.invoice_id = $1 AND (l.net_minor <> 0 OR l.tax_minor <> 0 OR $2) ORDER BY l.position",
    )
    .bind(id)
    .bind(row.kind == "invoice")
    .fetch_all(&mut *db)
    .await?;
    let taxes = sqlx::query_as("SELECT category, name, rate_ppm, base_minor, tax_minor FROM billing.invoice_tax WHERE invoice_id = $1 ORDER BY position")
        .bind(id)
        .fetch_all(&mut *db)
        .await?;
    let settlements = sqlx::query_as(
        "SELECT s.kind, s.source_id, s.amount_minor, s.created_at, p.how, coalesce(m.label, p.reference) AS label FROM billing.settlement s
         LEFT JOIN billing.payment p ON p.id = s.source_id LEFT JOIN billing.payment_method m ON m.id = p.method_id WHERE s.invoice_id = $1 ORDER BY s.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let credit_notes = sqlx::query_as(
        "SELECT id, prefix || lpad(number::text, 5, '0') AS number, issued_on, total_minor, reason FROM billing.invoice WHERE credits_id = $1 ORDER BY number",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let installments: Vec<Installment> = sqlx::query_as(
        "SELECT due_on, amount_minor, greatest(0, least(amount_minor, p.total_minor - $2 - sum(amount_minor) OVER (ORDER BY position) + amount_minor))::bigint AS paid_minor
         FROM billing.installment t JOIN billing.installment_plan p ON p.id = t.plan_id WHERE p.invoice_id = $1 ORDER BY position",
    )
    .bind(id)
    .bind(row.open_minor)
    .fetch_all(&mut *db)
    .await?;
    let place = places::on_bill(db, id).await?;
    let behind = behind(db, &[id]).await?.remove(&id);
    Ok(Invoice {
        row,
        can_come_off_minor: behind.as_ref().map_or(0, Behind::can_come_off),
        disputed_minor: behind.as_ref().map_or(0, |b| b.disputed_minor),
        going_back_minor: behind.as_ref().map_or(0, |b| b.going_back_minor),
        club_id: rest.club_id,
        net_minor: rest.net_minor,
        tax_minor: rest.tax_minor,
        credited_minor: rest.credited_minor,
        period_start: rest.period_start,
        period_end: rest.period_end,
        reason: rest.reason,
        credits_id: rest.credits_id,
        run_id: rest.run_id,
        bill_to: rest.bill_to,
        bill_from: rest.bill_from,
        lines,
        taxes,
        settlements,
        credit_notes,
        installments,
        place,
    })
}

/// One invoice or credit note, with every line and everything put against it.
#[utoipa::path(get, path = "/v1/invoices/{id}", operation_id = "readInvoice", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = Invoice), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Invoice>> {
    caller.need_any(&["accounts.read"])?;
    let mut db = app.pool.acquire().await?;
    let invoice = one(&mut db, id).await?;
    caller.need_of(accounts::shown_by(&mut db, invoice.row.account_id).await?, invoice.club_id, "invoice")?;
    Ok(Json(invoice))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewInvoice {
    pub account_id: Uuid,
    pub lines: Vec<NewLine>,
    /// When it has to be paid. The payer's terms when left out.
    pub due_on: Option<NaiveDate>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewLine {
    pub description: String,
    /// Below zero for a discount.
    pub amount_minor: i64,
    /// The club's usual income account when left out.
    pub ledger_code: Option<String>,
    pub tax_category: Option<String>,
}

/// Harbor charges such an account by itself, so a bill made by a key would take money that no person asked for.
pub fn may_bill(caller: &Caller, payer: &Payer) -> Result<()> {
    if caller.is_key() && payer.collect != "invoice" {
        return Err(Error::forbidden("This account is charged automatically. A person has to make this bill."));
    }
    Ok(())
}

/// Bill somebody for something that is not a membership. A key can bill only an account that Harbor does not charge by itself.
#[utoipa::path(post, path = "/v1/invoices", operation_id = "createInvoice", tag = "Billing", request_body = NewInvoice, responses((status = 201, body = Invoice), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewInvoice>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    if body.lines.is_empty() || body.lines.len() > 100 {
        return Err(Error::invalid("lines", "Add between 1 and 100 lines."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/invoices");
    let tx = &mut change.tx;
    let payer = hold(tx, body.account_id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    may_bill(&caller, &payer)?;
    let club = settings::to_bill(tx, payer.club_id).await?;
    if body.due_on.is_some_and(|d| d < club.today) {
        return Err(Error::invalid("due_on", "This day has passed."));
    }
    let mut lines = Vec::new();
    for l in &body.lines {
        let description = l.description.trim();
        if description.is_empty() || description.chars().count() > 300 {
            return Err(Error::invalid("description", "Say what each line is for, in up to 300 characters."));
        }
        if l.amount_minor.abs() > 1_000_000_000_000 {
            return Err(Error::invalid("amount_minor", "This amount is too large."));
        }
        let category = l.tax_category.clone().unwrap_or_else(|| club.settings.default_tax.clone());
        settings::tax_category(tx, club.id, &category, "tax_category").await?;
        let code = l.ledger_code.clone().unwrap_or_else(|| club.settings.default_ledger_code.clone());
        settings::income_account(tx, &code).await?;
        lines.push(Line {
            description: description.into(),
            detail: None,
            amount_minor: l.amount_minor,
            tax_category: category,
            ledger_code: code,
            membership_id: None,
            plan_id: None,
            person_id: None,
            period: None,
            days: None,
            once_key: None,
            fixed: None,
        });
    }
    let actor = caller.actor();
    let made = issue(tx, &club, &payer, New { lines, due_on: body.due_on, period: None, run_id: None, taxed_on: club.today, actor: &actor }).await?;
    let invoice = one(tx, made.id).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &invoice)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewCredit {
    /// How much to take off, tax included. All that is left when empty.
    pub amount_minor: Option<i64>,
    pub reason: String,
}

pub fn reason(text: &str) -> Result<&str> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 500 {
        return Err(Error::invalid("reason", "Say why, in up to 500 characters."));
    }
    Ok(text)
}

/// Take an amount off an invoice with a credit note. What was already paid for it becomes account credit. What was written off was never paid, so the write off gets smaller first. Money that is disputed or on its way back does not become credit, and the answer is 409 until that has ended. Only a person can.
#[utoipa::path(post, path = "/v1/invoices/{id}/credit", operation_id = "creditInvoice", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewCredit,
    responses((status = 201, body = Invoice), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn credit(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewCredit>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    caller.just_proved()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/invoices/{id}/credit"));
    let tx = &mut change.tx;
    let account: Option<Uuid> =
        sqlx::query_scalar("SELECT account_id FROM billing.invoice WHERE id = $1 AND kind = 'invoice'").bind(id).fetch_optional(&mut **tx).await?;
    let payer = hold(tx, account.ok_or_else(|| Error::not_found("invoice"))?).await?;
    caller.need_of("billing.write", payer.club_id, "invoice")?;
    let club = settings::club(tx, payer.club_id).await?;
    let left: i64 = sqlx::query_scalar("SELECT total_minor - credited_minor FROM billing.invoice_standing WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    if left == 0 {
        return Err(Error::conflict("All of this invoice has been credited already."));
    }
    let amount = body.amount_minor.unwrap_or(left);
    limit(&caller, &club, amount)?;
    credit_note(tx, &club, &payer, id, amount, why, &caller.actor()).await?;
    places::decide(tx, id, "taken_off", &caller.actor()).await?;
    debts::look(tx, &club, payer.id).await?;
    let invoice = one(tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, 2, &invoice)?;
    change.finish(&app, answer).await
}

/// Giving money back or letting it go needs billing.refund above the club's limit.
pub fn limit(caller: &Caller, club: &Club, amount: i64) -> Result<()> {
    if amount > club.settings.refund_limit_minor && caller.need_at("billing.refund", club.id).is_err() {
        let most = harbor_core::money::format(club.settings.refund_limit_minor, &club.currency);
        return Err(Error::forbidden(format!("You can give back up to {most} {} here. Ask someone who may approve more.", club.currency)));
    }
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewInstallments {
    pub parts: Vec<NewInstallment>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewInstallment {
    pub due_on: NaiveDate,
    pub amount_minor: i64,
}

/// Let what is left on an invoice be paid in parts. Each part is charged on its day. Only a person can.
#[utoipa::path(post, path = "/v1/invoices/{id}/installments", operation_id = "payInInstallments", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewInstallments,
    responses((status = 201, body = Invoice), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn installments(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewInstallments>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/invoices/{id}/installments"));
    let tx = &mut change.tx;
    let account: Option<Uuid> =
        sqlx::query_scalar("SELECT account_id FROM billing.invoice WHERE id = $1 AND kind = 'invoice'").bind(id).fetch_optional(&mut **tx).await?;
    let payer = hold(tx, account.ok_or_else(|| Error::not_found("invoice"))?).await?;
    caller.need_of("billing.write", payer.club_id, "invoice")?;
    let club = settings::club(tx, payer.club_id).await?;
    let open: i64 = sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    let parts = &body.parts;
    if parts.len() < 2 || parts.len() > 60 {
        return Err(Error::invalid("parts", "Choose between 2 and 60 parts."));
    }
    if parts[0].due_on < club.today || parts.windows(2).any(|w| w[1].due_on <= w[0].due_on) {
        return Err(Error::invalid("parts", "Each part needs a later day than the one before, from today on."));
    }
    if parts.iter().any(|p| p.amount_minor <= 0) || parts.iter().map(|p| i128::from(p.amount_minor)).sum::<i128>() != i128::from(open) {
        return Err(Error::invalid(
            "parts",
            format!("The parts have to come to {} {}, which is what is left to pay.", harbor_core::money::format(open, &payer.currency), payer.currency),
        ));
    }
    let plan = Uuid::now_v7();
    let actor = caller.actor();
    let made =
        sqlx::query("INSERT INTO billing.installment_plan (id, invoice_id, total_minor, actor) VALUES ($1, $2, $3, $4) ON CONFLICT (invoice_id) DO NOTHING")
            .bind(plan)
            .bind(id)
            .bind(open)
            .bind(&actor)
            .execute(&mut **tx)
            .await?
            .rows_affected();
    if made == 0 {
        return Err(Error::conflict("This invoice is already being paid in parts."));
    }
    for (n, p) in parts.iter().enumerate() {
        sqlx::query("INSERT INTO billing.installment (id, plan_id, position, due_on, amount_minor) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(plan)
            .bind(n as i32 + 1)
            .bind(p.due_on)
            .bind(p.amount_minor)
            .execute(&mut **tx)
            .await?;
    }
    debts::look(tx, &club, payer.id).await?;
    audit(tx, &actor, "invoice.installments_agreed", ("invoice", id), payer.person_id, None, Some(json!({ "parts": parts.len() }))).await?;
    event(tx, &actor, "invoice.installments_agreed", ("invoice", id), 2, json!({ "account_id": payer.id })).await?;
    let invoice = one(tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, 2, &invoice)?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Whatever the lines, categories and rates, an invoice adds up in every direction.
        #[test]
        fn an_invoice_always_adds_up(
            lines in prop::collection::vec((-2_000_000i64..9_000_000, 0usize..4), 1..12),
            rates in prop::collection::vec(prop::collection::vec(0i32..300_000, 0..4), 4),
            included in any::<bool>(),
        ) {
            let names = ["a", "b", "c", "none"];
            let rates: Rates = names.iter().zip(rates).map(|(n, r)| (n.to_string(), r.into_iter().enumerate().map(|(k, r)| (format!("r{k}"), r)).collect())).collect();
            let given: Vec<(i64, &str)> = lines.iter().map(|(a, c)| (*a, names[*c])).collect();
            let p = price(&given, &rates, included);
            prop_assert_eq!(p.lines.iter().map(|l| l.0).sum::<i64>(), p.net);
            prop_assert_eq!(p.lines.iter().map(|l| l.1).sum::<i64>(), p.tax);
            prop_assert_eq!(p.taxes.iter().map(|t| t.tax_minor).sum::<i64>(), p.tax);
            let sum: i64 = given.iter().map(|l| l.0).sum();
            if included { prop_assert_eq!(p.total(), sum) } else { prop_assert_eq!(p.net, sum) }
        }
    }
}
