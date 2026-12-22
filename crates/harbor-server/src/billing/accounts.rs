//! Who pays: a person's or a company's account at a club, how it pays, who shares a bill,
//! and the credit and gift cards it can use.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::corrections;
use super::debts::{self, Debt};
use super::fees::{self, BookingFee, Which};
use super::invoices::{self, Line, New, Payer, hold, limit, put, reason};
use super::ledger::{self, PAYER, Post, post};
use super::payments::{self, ByHand, by_hand, question, send};
use super::provider::{About, Ask, Notice, StorePage, What, sign_demo_notice};
use super::{agreements, elsewhere, settings};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, Secret, audit, begin_change, event, expected_version};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::people;

#[derive(Serialize, FromRow, ToSchema)]
pub struct Method {
    pub id: Uuid,
    /// `card` or `bank`.
    pub kind: String,
    pub label: Option<String>,
    pub expires_on: Option<NaiveDate>,
    pub expired: bool,
    pub is_default: bool,
    pub provider: String,
    /// The bank says that the account has new details, so the payer has to store it again.
    pub new_details: bool,
    /// Nothing is charged to it any more, for this reason.
    pub finished: Option<String>,
}

/// A part of a membership that one account pays for another, or has paid for it.
#[derive(Serialize, FromRow, ToSchema)]
pub struct SplitRow {
    pub id: Uuid,
    pub membership_id: Uuid,
    pub plan: String,
    pub member: Option<String>,
    pub account_id: Uuid,
    /// Who pays this part.
    pub payer: Option<String>,
    /// Millionths, so 500000 is half.
    pub share_ppm: Option<i32>,
    pub amount_minor: Option<i64>,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub note: Option<String>,
}

/// One thing that changed what an account owes or holds.
#[derive(Serialize, FromRow, ToSchema)]
pub struct AccountEntry {
    /// `opening`, `invoice`, `payment`, `refund`, `credit_note` and so on.
    pub kind: String,
    pub source_id: Option<Uuid>,
    pub on: NaiveDate,
    pub memo: Option<String>,
    /// An invoice number, or how something was paid.
    pub label: Option<String>,
    /// Above zero is owed, below zero is paid.
    pub amount_minor: i64,
    /// What it did to account credit.
    pub credit_minor: i64,
    /// What was owed after it.
    pub owes_after_minor: i64,
}

#[derive(FromRow)]
struct Base {
    id: Uuid,
    club_id: Uuid,
    club: String,
    person_id: Option<Uuid>,
    company_id: Option<Uuid>,
    payer: Option<String>,
    currency: String,
    collect: String,
    terms_days: Option<i32>,
    po_number: Option<String>,
    blocked_since: Option<NaiveDate>,
    version: i32,
    provider: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct BillingAccount {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub payer: Option<String>,
    pub currency: String,
    /// `charge` takes the money at once, `invoice` sends a bill with terms.
    pub collect: String,
    pub terms_days: Option<i32>,
    pub po_number: Option<String>,
    pub blocked_since: Option<NaiveDate>,
    /// What they owe. Below zero when they have paid ahead.
    pub owes_minor: i64,
    pub credit_minor: i64,
    pub methods: Vec<Method>,
    /// `chosen` when one is charged by itself, `none_chosen` when some are stored and none of them is the usual one, or `none_stored`.
    pub way_to_pay: String,
    pub splits: Vec<SplitRow>,
    /// Fees for late cancels and no shows that come with the next bill, and billed ones that are to be given back.
    pub booking_fees: Vec<BookingFee>,
    pub debt: Option<Debt>,
    /// The latest first.
    pub entries: Vec<AccountEntry>,
    /// The provider that new ways to pay are stored with. Empty when none is switched on.
    pub provider: Option<String>,
    pub version: i32,
}

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<BillingAccount> {
    let sql = format!(
        "SELECT a.id, a.club_id, c.name AS club, a.person_id, a.company_id, {PAYER} AS payer, a.currency::text AS currency, a.collect, a.terms_days, a.po_number, a.blocked_since, a.version,
           (SELECT provider FROM billing.provider_account WHERE club_id = a.club_id AND state = 'on' ORDER BY provider = 'demo', updated_at DESC LIMIT 1) AS provider
         FROM billing.account a JOIN platform.club c ON c.id = a.club_id WHERE a.id = $1"
    );
    let b: Base = sqlx::query_as(fixed(sql)).bind(id).fetch_optional(&mut *db).await?.ok_or_else(|| Error::not_found("account"))?;
    let methods: Vec<Method> = sqlx::query_as(
        "SELECT m.id, m.kind, m.label, m.expires_on, coalesce(m.expires_on < (now() AT TIME ZONE c.time_zone)::date, false) AS expired, m.is_default, m.provider, m.new_details IS NOT NULL AS new_details, m.finished_cause AS finished
         FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN platform.club c ON c.id = a.club_id WHERE m.account_id = $1 AND m.ended_at IS NULL ORDER BY m.is_default DESC, m.created_at DESC",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let splits = format!(
        "SELECT s.id, s.membership_id, p.name AS plan, (SELECT pe.first_name || ' ' || pe.last_name FROM memberships.membership_person mp JOIN people.person pe ON pe.id = mp.person_id
             WHERE mp.membership_id = m.id ORDER BY mp.role DESC, mp.starts_on, mp.id LIMIT 1) AS member, s.account_id, {PAYER} AS payer, s.share_ppm, s.amount_minor, s.starts_on, s.ends_on, s.note
         FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id JOIN catalog.plan p ON p.id = m.plan_id JOIN billing.account a ON a.id = s.account_id
         WHERE (s.account_id = $1 OR m.account_id = $1) AND (s.ends_on IS NULL OR s.ends_on >= current_date) ORDER BY s.created_at, s.id LIMIT 200"
    );
    let splits = sqlx::query_as(fixed(splits)).bind(id).fetch_all(&mut *db).await?;
    let entries = sqlx::query_as(
        "SELECT x.kind, x.source_id, x.on, x.memo, x.amount_minor, x.credit_minor, x.owes_after_minor,
           CASE WHEN x.kind IN ('invoice', 'credit_note', 'correction') THEN (SELECT prefix || lpad(number::text, 5, '0') FROM billing.invoice WHERE id = x.source_id)
             WHEN x.kind = 'payment' THEN (SELECT coalesce(m.label, p.how) FROM billing.payment p LEFT JOIN billing.payment_method m ON m.id = p.method_id WHERE p.id = x.source_id) END AS label
         FROM (SELECT kind, source_id, entry_date AS on, min(memo) AS memo, coalesce(sum(amount_minor) FILTER (WHERE ledger_code = 'receivable'), 0)::bigint AS amount_minor,
             coalesce(-sum(amount_minor) FILTER (WHERE ledger_code = 'credit'), 0)::bigint AS credit_minor, max(created_at) AS at, txn_id,
             (sum(coalesce(sum(amount_minor) FILTER (WHERE ledger_code = 'receivable'), 0)) OVER (ORDER BY entry_date, max(created_at), txn_id))::bigint AS owes_after_minor
           FROM billing.ledger_line WHERE account_id = $1 GROUP BY kind, source_id, entry_date, txn_id) x ORDER BY x.on DESC, x.at DESC, x.txn_id DESC LIMIT 60",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let way_to_pay = match methods.first() {
        Some(m) if m.is_default => "chosen",
        Some(_) => "none_chosen",
        None => "none_stored",
    };
    Ok(BillingAccount {
        id: b.id,
        club_id: b.club_id,
        club: b.club,
        person_id: b.person_id,
        company_id: b.company_id,
        payer: b.payer,
        currency: b.currency,
        collect: b.collect,
        terms_days: b.terms_days,
        po_number: b.po_number,
        blocked_since: b.blocked_since,
        owes_minor: ledger::owes(db, id).await?,
        credit_minor: ledger::credit(db, id).await?,
        way_to_pay: way_to_pay.into(),
        methods,
        splits,
        booking_fees: fees::to_do(db, b.club_id, Which { account: Some(id), ..Which::default() }).await?,
        debt: debts::of(db, id).await?,
        entries,
        provider: b.provider,
        version: b.version,
    })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AccountFind {
    /// Whose accounts to show.
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
}

/// The accounts of a person or a company, at each club.
#[utoipa::path(get, path = "/v1/billing/accounts", operation_id = "findAccounts", tag = "Billing", params(AccountFind), responses((status = 200, body = [BillingAccount])))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<AccountFind>) -> Result<Json<Vec<BillingAccount>>> {
    let clubs = caller.clubs("billing.read")?;
    let mut db = app.pool.acquire().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM billing.account WHERE (person_id = $1 OR company_id = $2) AND ($3::uuid[] IS NULL OR club_id = ANY($3)) ORDER BY created_at, id LIMIT 20",
    )
    .bind(q.person_id)
    .bind(q.company_id)
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    let mut out = Vec::new();
    for id in ids {
        out.push(one(&mut db, id).await?);
    }
    Ok(Json(out))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewAccount {
    pub club_id: Uuid,
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
}

/// Open an account for somebody who has not paid anything here yet. Gives back the one there is.
#[utoipa::path(post, path = "/v1/billing/accounts", operation_id = "openAccount", tag = "Billing", request_body = NewAccount, responses((status = 201, body = BillingAccount), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewAccount>) -> Result<Answer> {
    caller.need_at("billing.write", body.club_id)?;
    if body.person_id.is_some() == body.company_id.is_some() {
        return Err(Error::invalid("person_id", "Choose a person or a company."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/billing/accounts");
    let tx = &mut change.tx;
    let club = settings::club(tx, body.club_id).await?;
    let person = seen(tx, &caller, body.person_id).await?;
    let id = account_for(tx, (club.id, &club.currency), person, body.company_id).await?;
    let account = one(tx, id).await?;
    let answer = Answer::new(StatusCode::CREATED, account.version, &account)?;
    change.finish(&app, answer).await
}

/// The person a request names, when the caller may know them.
async fn seen(tx: &mut PgConnection, caller: &Caller, person: Option<Uuid>) -> Result<Option<Uuid>> {
    let Some(person) = person else { return Ok(None) };
    people::seen(tx, caller, "billing.write", person).await.map(Some).map_err(people::no_such("person_id"))
}

pub(super) async fn account_for(tx: &mut PgConnection, (club, currency): (Uuid, &str), person: Option<Uuid>, company: Option<Uuid>) -> Result<Uuid> {
    let (table, field, who) =
        if let Some(p) = person { ("people.person", "person_id", p) } else { ("people.company", "company_id", company.unwrap_or_default()) };
    let known: Option<i32> = sqlx::query_scalar(fixed(format!("SELECT 1 FROM {table} WHERE id = $1"))).bind(who).fetch_optional(&mut *tx).await?;
    known.ok_or_else(|| Error::invalid(field, "There is nobody with that id."))?;
    sqlx::query("INSERT INTO billing.account (id, person_id, company_id, club_id, currency, collect) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(company)
        .bind(club)
        .bind(currency)
        .bind(if company.is_some() { "invoice" } else { "charge" })
        .execute(&mut *tx)
        .await?;
    let sql = format!("SELECT id FROM billing.account WHERE {field} = $1 AND club_id = $2 AND currency = $3");
    Ok(sqlx::query_scalar(fixed(sql)).bind(who).bind(club).bind(currency).fetch_one(tx).await?)
}

/// One account with its balance, ways to pay and history.
#[utoipa::path(get, path = "/v1/billing/accounts/{id}", operation_id = "readAccount", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = BillingAccount), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<BillingAccount>> {
    caller.need_any(&["billing.read"])?;
    let mut db = app.pool.acquire().await?;
    let account = one(&mut db, id).await?;
    caller.need_of("billing.read", account.club_id, "account")?;
    Ok(Json(account))
}

/// Every field is replaced.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct AccountChange {
    /// `charge` or `invoice`.
    pub collect: String,
    /// The club's usual days when empty.
    pub terms_days: Option<i32>,
    pub po_number: Option<String>,
}

/// Change how an account is collected. Needs `If-Match` with the version you read.
#[utoipa::path(patch, path = "/v1/billing/accounts/{id}", operation_id = "changeAccount", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = AccountChange,
    responses((status = 200, body = BillingAccount), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<AccountChange>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let expected = expected_version(&headers)?;
    if !["charge", "invoice"].contains(&body.collect.as_str()) {
        return Err(Error::invalid("collect", "Choose to charge at once or to send an invoice."));
    }
    if body.terms_days.is_some_and(|d| !(0..=365).contains(&d)) {
        return Err(Error::invalid("terms_days", "Choose between 0 and 365 days."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PATCH /v1/billing/accounts/{id} {expected}"));
    let tx = &mut change.tx;
    let payer = hold(tx, id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    let changed = sqlx::query(
        "UPDATE billing.account SET collect = $3, terms_days = $4, po_number = nullif(trim($5), ''), version = version + 1 WHERE id = $1 AND version = $2",
    )
    .bind(id)
    .bind(expected)
    .bind(&body.collect)
    .bind(body.terms_days)
    .bind(&body.po_number)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(Error::stale());
    }
    let before = json!({ "collect": payer.collect, "terms_days": payer.terms_days, "po_number": payer.po_number });
    let actor = caller.actor();
    audit(tx, &actor, "account.updated", ("account", id), payer.person_id, Some(before), Some(serde_json::to_value(&body)?)).await?;
    event(tx, &actor, "account.updated", ("account", id), expected + 1, json!({})).await?;
    let account = one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

/// A company as billing sees it. The rest of it is in `readCompany`.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PayingCompany {
    pub id: Uuid,
    pub name: String,
    pub address: Option<String>,
    pub tax_number: Option<String>,
    /// Where its bills go. Without one they go to its contact.
    pub bill_email: Option<String>,
    pub contact_email: Option<String>,
    /// Memberships it pays a part of today.
    pub members: i64,
    pub owes_minor: i64,
    pub currency: Option<String>,
    /// The company's version, as in `readCompany`.
    pub version: i32,
}

const COMPANIES: &str = "SELECT c.id, c.name, c.address, c.tax_number, c.bill_email, c.contact_email, c.version,
    (SELECT count(*) FROM (SELECT s.membership_id FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id WHERE s.company_id = c.id AND ($1::uuid[] IS NULL OR m.club_id = ANY($1)) AND s.starts_on <= current_date AND (s.ends_on IS NULL OR s.ends_on >= current_date)
       UNION SELECT s.membership_id FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE a.company_id = c.id AND ($1::uuid[] IS NULL OR a.club_id = ANY($1)) AND s.starts_on <= current_date AND (s.ends_on IS NULL OR s.ends_on >= current_date)) x) AS members,
    (SELECT coalesce(sum(e.amount_minor), 0)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.company_id = c.id AND ($1::uuid[] IS NULL OR a.club_id = ANY($1)) AND e.ledger_code = 'receivable') AS owes_minor,
    (SELECT min(currency)::text FROM billing.account WHERE company_id = c.id AND ($1::uuid[] IS NULL OR club_id = ANY($1))) AS currency
  FROM people.company c";

/// Companies with what they pay for and what they owe.
#[utoipa::path(get, path = "/v1/billing/companies", operation_id = "listPayingCompanies", tag = "Billing", responses((status = 200, body = [PayingCompany])))]
pub async fn companies(State(app): State<App>, caller: Caller) -> Result<Json<Vec<PayingCompany>>> {
    let clubs = caller.clubs("billing.read")?;
    Ok(Json(sqlx::query_as(fixed(format!("{COMPANIES} ORDER BY lower(c.name) LIMIT 500"))).bind(clubs).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CompanyBilling {
    pub address: Option<String>,
    pub tax_number: Option<String>,
    pub bill_email: Option<String>,
}

/// Change what a company's bills say and where they go. Needs `If-Match` with the company's version.
#[utoipa::path(put, path = "/v1/companies/{id}/billing", operation_id = "changeCompanyBilling", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = CompanyBilling,
    responses((status = 200, body = PayingCompany), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn company_billing(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CompanyBilling>,
) -> Result<Answer> {
    caller.need("billing.write")?;
    let kept = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    let email = kept(&body.bill_email)
        .map(|e| harbor_core::check::email(&e).ok_or_else(|| Error::invalid("bill_email", "This is not an email address.")))
        .transpose()?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/companies/{id}/billing {expected}"));
    let tx = &mut change.tx;
    let version: Option<i32> = sqlx::query_scalar("SELECT version FROM people.company WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    if version.ok_or_else(|| Error::not_found("company"))? != expected {
        return Err(Error::stale());
    }
    sqlx::query("UPDATE people.company SET address = $2, tax_number = $3, bill_email = $4, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(kept(&body.address))
        .bind(kept(&body.tax_number))
        .bind(email)
        .execute(&mut **tx)
        .await?;
    let actor = caller.actor();
    audit(tx, &actor, "company.billing_changed", ("company", id), None, None, Some(serde_json::to_value(&body)?)).await?;
    event(tx, &actor, "company.changed", ("company", id), expected + 1, json!({})).await?;
    let company: PayingCompany = sqlx::query_as(fixed(format!("{COMPANIES} WHERE c.id = $2"))).bind(None::<Vec<Uuid>>).bind(id).fetch_one(&mut **tx).await?;
    let answer = Answer::new(StatusCode::OK, company.version, &company)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSplit {
    pub membership_id: Uuid,
    /// Who pays the part: one of these.
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// A share in millionths, for a person, or a fixed amount for each bill. A company that pays a
    /// share does so by an agreement.
    pub share_ppm: Option<i32>,
    pub amount_minor: Option<i64>,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub note: Option<String>,
}

/// Let somebody else pay a part of a membership. The rest stays with its own payer.
#[utoipa::path(post, path = "/v1/billing/splits", operation_id = "splitBill", tag = "Billing", request_body = NewSplit,
    responses((status = 201, body = BillingAccount), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn split(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewSplit>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    if body.person_id.is_some() == body.company_id.is_some() {
        return Err(Error::invalid("company_id", "Choose a person or a company."));
    }
    match (body.share_ppm, body.amount_minor) {
        (Some(s), None) if (1..=1_000_000).contains(&s) => {}
        (None, Some(a)) if a > 0 => {}
        _ => return Err(Error::invalid("share_ppm", "Choose a share of up to 100 percent, or a fixed amount.")),
    }
    if body.ends_on.is_some_and(|e| e < body.starts_on) {
        return Err(Error::invalid("ends_on", "The last day is before the first one."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/billing/splits");
    let tx = &mut change.tx;
    if body.company_id.is_some() && body.share_ppm.is_some() {
        return Err(Error::invalid("share_ppm", "A company pays a share by an agreement. Here it can pay a fixed amount."));
    }
    let own: Option<(Uuid, Uuid)> = sqlx::query_as("SELECT m.club_id, m.account_id FROM memberships.membership m WHERE m.id = $1 FOR UPDATE")
        .bind(body.membership_id)
        .fetch_optional(&mut **tx)
        .await?;
    let (club, own) = own.ok_or_else(|| Error::not_found("membership"))?;
    caller.need_of("billing.write", club, "membership")?;
    let club = settings::club(tx, club).await?;
    let person = seen(tx, &caller, body.person_id).await?;
    let account = account_for(tx, (club.id, &club.currency), person, body.company_id).await?;
    let own_currency: String = sqlx::query_scalar("SELECT currency::text FROM billing.account WHERE id = $1").bind(own).fetch_one(&mut **tx).await?;
    if account == own {
        return Err(Error::invalid("person_id", "They pay for this membership already."));
    }
    if own_currency != club.currency {
        return Err(Error::conflict("This membership is billed in another currency than the club's, so it cannot be shared."));
    }
    elsewhere::refuse(tx, club.id, own, elsewhere::Payer::Account(account)).await?;
    let others: (i64, i64) = sqlx::query_as(
        "SELECT coalesce(sum(share_ppm), 0)::bigint, count(*) FILTER (WHERE account_id = $2) FROM billing.split WHERE membership_id = $1 AND daterange(starts_on, ends_on, '[]') && daterange($3, $4, '[]')",
    )
    .bind(body.membership_id)
    .bind(account)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .fetch_one(&mut **tx)
    .await?;
    if others.1 > 0 {
        return Err(Error::conflict("They pay a part of this membership in those days already. End that first."));
    }
    if others.0 + i64::from(body.share_ppm.unwrap_or(0)) > 1_000_000 {
        return Err(Error::invalid("share_ppm", "With the other parts this comes to more than the whole."));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, share_ppm, amount_minor, starts_on, ends_on, note) VALUES ($1, $2, $3, $4, $5, $6, $7, nullif(trim($8), ''))")
        .bind(id)
        .bind(body.membership_id)
        .bind(account)
        .bind(body.share_ppm)
        .bind(body.amount_minor)
        .bind(body.starts_on)
        .bind(body.ends_on)
        .bind(&body.note)
        .execute(&mut **tx)
        .await?;
    let person: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(own).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "bill.split", ("membership", body.membership_id), person, None, Some(serde_json::to_value(&body)?)).await?;
    event(tx, &actor, "bill.split", ("membership", body.membership_id), 1, json!({ "account_id": account })).await?;
    let account = one(tx, own).await?;
    let answer = Answer::new(StatusCode::CREATED, account.version, &account)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EndSplit {
    /// The last day they pay it.
    pub ends_on: NaiveDate,
}

/// End a shared bill. From the next bill after that day its own payer pays all of it.
#[utoipa::path(post, path = "/v1/billing/splits/{id}/end", operation_id = "endSplit", tag = "Billing", params(("id" = Uuid, Path)), request_body = EndSplit,
    responses((status = 200, body = BillingAccount), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn end_split(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<EndSplit>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/splits/{id}/end"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, Uuid, Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT m.club_id, m.account_id, m.id, s.starts_on FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id WHERE s.id = $1 FOR UPDATE OF s",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, own, membership, starts_on) = row.ok_or_else(|| Error::not_found("shared bill"))?;
    caller.need_of("billing.write", club, "shared bill")?;
    if body.ends_on < starts_on {
        return Err(Error::invalid("ends_on", format!("Choose {starts_on} or later, which is when it began.")));
    }
    sqlx::query("UPDATE billing.split SET ends_on = $2, version = version + 1 WHERE id = $1").bind(id).bind(body.ends_on).execute(&mut **tx).await?;
    let person: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(own).fetch_one(&mut **tx).await?;
    let actor = caller.actor();
    audit(tx, &actor, "bill.split_ended", ("membership", membership), person, None, Some(json!({ "ends_on": body.ends_on }))).await?;
    event(tx, &actor, "bill.split_ended", ("membership", membership), 1, json!({})).await?;
    let account = one(tx, own).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct StoreSetup {
    pub id: Uuid,
    pub account_id: Uuid,
    /// `asked`, `ready` once there is a page to open, `done` or `failed`.
    pub state: String,
    /// The provider's own page, where the card is typed in. Harbor never sees it.
    pub url: Option<Secret>,
    pub failure: Option<String>,
}

async fn setup_row(db: &mut PgConnection, id: Uuid) -> Result<StoreSetup> {
    sqlx::query_as("SELECT id, account_id, state, url, failure FROM billing.method_setup WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("page"))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewMethod {
    /// `card` or `bank`.
    pub kind: String,
    /// The version of the words the payer has read here and agreed to. A bank account needs it.
    #[serde(default)]
    pub agreed: Option<String>,
}

/// Ask the club's provider for a page where a card or bank account can be stored.
#[utoipa::path(post, path = "/v1/billing/accounts/{id}/methods", operation_id = "storePaymentMethod", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewMethod,
    responses((status = 201, body = StoreSetup), (status = 409, body = Problem)))]
pub async fn store(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewMethod>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    if !["card", "bank"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Choose a card or a bank account."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/accounts/{id}/methods"));
    let tx = &mut change.tx;
    let payer = hold(tx, id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    let origin = origin(&app, &headers);
    let (setup, ask) = begin_store(tx, &payer, &body.kind, |setup| format!("{origin}/billing/stored/{setup}")).await?;
    match body.agreed.as_deref() {
        Some(version) => {
            let by = agreements::Given { version, how: "desk", headers: &headers, by: caller.actor() };
            agreements::keep(tx, &payer, setup, &body.kind, by).await?;
        }
        None if body.kind == "bank" => {
            return Err(Error::invalid("agreed", "Let the payer read what they agree to first. A bank asks for the proof when a debit is disputed."));
        }
        None => {}
    }
    let row = setup_row(tx, setup).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &row)?;
    let mut answer = change.finish(&app, answer).await?;
    send(&app, ask).await?;
    let mut db = app.pool.acquire().await?;
    answer.body = serde_json::to_value(setup_row(&mut db, setup).await?)?;
    Ok(answer)
}

/// Where a page may lead back to: this Harbor's own address, or where the browser says it is
/// when Harbor was not told.
pub(crate) fn origin(app: &App, headers: &HeaderMap) -> String {
    if let Some(address) = &app.address {
        return address.to_string();
    }
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|o| o.to_str().ok())
        .filter(|o| o.starts_with("https://") || o.starts_with("http://127.0.0.1") || o.starts_with("http://localhost"));
    origin.unwrap_or("http://127.0.0.1:4600").into()
}

/// The provider a club uses for cards, or for bank accounts.
pub(super) async fn provider_for(db: &mut PgConnection, club: Uuid, kind: &str) -> Result<payments::ProviderAccount> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM billing.provider_account WHERE club_id = $1 AND state = 'on' AND $2 = ANY(kinds) ORDER BY provider = 'demo', updated_at DESC LIMIT 1",
    )
    .bind(club)
    .bind(kind)
    .fetch_optional(&mut *db)
    .await?;
    let id = id.ok_or_else(|| Error::conflict("This club has no payment provider switched on for this. Choose one in the billing settings."))?;
    payments::provider_account(db, id).await
}

/// Begins storing a way to pay, with the question for the provider's page. The payer must be held.
pub(crate) async fn begin_store(tx: &mut PgConnection, payer: &Payer, kind: &str, back: impl FnOnce(Uuid) -> String) -> Result<(Uuid, Ask)> {
    let club = settings::club(tx, payer.club_id).await?;
    let provider = provider_for(tx, club.id, kind).await?;
    let known: Option<String> = sqlx::query_scalar(
        "SELECT payer_ref FROM billing.payment_method WHERE account_id = $1 AND provider = $2 AND payer_ref IS NOT NULL ORDER BY created_at DESC LIMIT 1",
    )
    .bind(payer.id)
    .bind(&provider.provider)
    .fetch_optional(&mut *tx)
    .await?;
    let setup = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.method_setup (id, account_id, provider_account_id) VALUES ($1, $2, $3)")
        .bind(setup)
        .bind(payer.id)
        .bind(provider.id)
        .execute(&mut *tx)
        .await?;
    let page = StorePage {
        reference: setup,
        payer: known,
        account: payer.id,
        currency: payer.currency.clone(),
        country: club.country.clone(),
        kind: kind.into(),
        return_url: back(setup),
    };
    let ask = question(tx, &provider, "store_page", setup, What::StorePage(page)).await?;
    Ok((setup, ask))
}

/// How far storing a way to pay is.
#[utoipa::path(get, path = "/v1/billing/setups/{id}", operation_id = "readSetup", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = StoreSetup), (status = 404, body = Problem)))]
pub async fn setup(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<StoreSetup>> {
    caller.need_any(&["billing.read"])?;
    let mut db = app.pool.acquire().await?;
    let row = setup_row(&mut db, id).await?;
    let club: Uuid = sqlx::query_scalar("SELECT club_id FROM billing.account WHERE id = $1").bind(row.account_id).fetch_one(&mut *db).await?;
    caller.need_of("billing.read", club, "page")?;
    Ok(Json(row))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Pretend {
    /// How the pretend card behaves: `good`, `declined`, `stolen` or `timeout`.
    pub behaves: String,
}

/// Finish the demo provider's pretend page. It sends the same signed notice a real provider would.
#[utoipa::path(post, path = "/v1/billing/setups/{id}/pretend", operation_id = "pretendToStore", tag = "Billing", params(("id" = Uuid, Path)), request_body = Pretend,
    responses((status = 200, body = StoreSetup), (status = 409, body = Problem)))]
pub async fn pretend(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Json(body): Json<Pretend>) -> Result<Json<StoreSetup>> {
    caller.need_any(&["billing.write"])?;
    if !["good", "declined", "stolen", "timeout"].contains(&body.behaves.as_str()) {
        return Err(Error::invalid("behaves", "Choose good, declined, stolen or timeout."));
    }
    let row: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT a.club_id, s.provider_account_id, p.provider FROM billing.method_setup s JOIN billing.account a ON a.id = s.account_id JOIN billing.provider_account p ON p.id = s.provider_account_id WHERE s.id = $1",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let (club, provider_account, provider) = row.ok_or_else(|| Error::not_found("page"))?;
    caller.need_of("billing.write", club, "page")?;
    if provider != "demo" {
        return Err(Error::conflict("Only the demo provider has a pretend page."));
    }
    let digits = u32::from(id.as_bytes()[15]) * 39 % 10_000;
    let notice = Notice {
        id: format!("stored_{}", id.simple()),
        kind: "stored".into(),
        about: About::Stored {
            reference: id,
            token: format!("tok_demo_{}_{}", id.simple(), body.behaves),
            payer: Some(format!("payer_{}", id.simple())),
            kind: "card".into(),
            label: format!("Visa ending {digits:04}"),
            expires_on: NaiveDate::from_ymd_opt(chrono::Datelike::year(&Utc::now()) + 3, 12, 31),
            same_account: None,
        },
        seen: Default::default(),
    };
    let bytes = serde_json::to_vec(&notice)?;
    let mut headers = HeaderMap::new();
    headers.insert("x-demo-signature", sign_demo_notice(&bytes).parse().map_err(|_| Error::Broken(anyhow::anyhow!("a signature is not a header")))?);
    payments::notice(State(app.clone()), Path(provider_account), headers, bytes.into()).await?;
    let mut db = app.pool.acquire().await?;
    Ok(Json(setup_row(&mut db, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MethodAction {
    /// `use` to make it the usual one, or `remove`.
    pub action: String,
    /// With `remove`, the one to use from now on. When the usual one is removed without this, none is chosen and nothing is charged by itself.
    #[serde(default)]
    pub instead: Option<Uuid>,
}

/// Makes one the usual way to pay. The payer must be held.
async fn choose(tx: &mut PgConnection, payer: &Payer, id: Uuid, label: Option<&str>, actor: &serde_json::Value) -> Result<()> {
    sqlx::query("UPDATE billing.payment_method SET is_default = false, said_default = false, version = version + 1, updated_at = now() WHERE account_id = $1 AND (is_default OR said_default)")
        .bind(payer.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE billing.payment_method SET is_default = true, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit(tx, actor, "payment_method.chosen", ("account", payer.id), payer.person_id, None, Some(json!({ "label": label }))).await?;
    event(tx, actor, "payment_method.chosen", ("account", payer.id), 1, json!({ "payment_method_id": id })).await
}

/// Make a way to pay the usual one, or remove it. After removing the usual one, `way_to_pay` says whether another is chosen.
#[utoipa::path(post, path = "/v1/billing/methods/{id}", operation_id = "changePaymentMethod", tag = "Billing", params(("id" = Uuid, Path)), request_body = MethodAction,
    responses((status = 200, body = BillingAccount), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn method(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<MethodAction>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/methods/{id}"));
    let tx = &mut change.tx;
    let account: Option<Uuid> = sqlx::query_scalar("SELECT account_id FROM billing.payment_method WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    let account = account.ok_or_else(|| Error::not_found("way to pay"))?;
    let payer = hold(tx, account).await?;
    caller.need_of("billing.write", payer.club_id, "way to pay")?;
    // Read once the payer is held, because somebody else may just have removed it.
    let label: Option<Option<String>> =
        sqlx::query_scalar("SELECT label FROM billing.payment_method WHERE id = $1 AND ended_at IS NULL").bind(id).fetch_optional(&mut **tx).await?;
    let label = label.ok_or_else(|| Error::not_found("way to pay"))?;
    let actor = caller.actor();
    match body.action.as_str() {
        "use" => choose(tx, &payer, id, label.as_deref(), &actor).await?,
        "remove" => {
            let busy: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM billing.payment WHERE method_id = $1 AND state IN ('sent', 'unknown', 'pending') LIMIT 1")
                    .bind(id)
                    .fetch_optional(&mut **tx)
                    .await?;
            if busy.is_some() {
                return Err(Error::conflict("A payment with this is still on its way. Wait for it to finish."));
            }
            sqlx::query("UPDATE billing.payment_method SET is_default = false, ended_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
                .bind(id)
                .execute(&mut **tx)
                .await?;
            audit(tx, &actor, "payment_method.removed", ("account", account), payer.person_id, None, Some(json!({ "label": label }))).await?;
            event(tx, &actor, "payment_method.removed", ("account", account), 1, json!({ "payment_method_id": id })).await?;
            if let Some(other) = body.instead {
                let found: Option<Option<String>> =
                    sqlx::query_scalar("SELECT label FROM billing.payment_method WHERE id = $1 AND account_id = $2 AND ended_at IS NULL")
                        .bind(other)
                        .bind(account)
                        .fetch_optional(&mut **tx)
                        .await?;
                let label = found.ok_or_else(|| Error::invalid("instead", "Choose another way to pay that is stored for them."))?;
                choose(tx, &payer, other, label.as_deref(), &actor).await?;
            }
        }
        _ => return Err(Error::invalid("action", "Choose use or remove.")),
    }
    let account = one(tx, account).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct GiveCredit {
    pub amount_minor: i64,
    pub reason: String,
    /// The membership whose billed days it makes good, such as days that were frozen too late. What a correction of those days gives back
    /// is then less by this much.
    #[serde(default)]
    pub membership_id: Option<Uuid>,
    /// It is for something else than billed days. When neither is said, Harbor asks before it corrects any.
    #[serde(default)]
    pub something_else: bool,
}

/// Give somebody account credit. It pays what they owe first, and then the next bills.
#[utoipa::path(post, path = "/v1/billing/accounts/{id}/credit", operation_id = "giveCredit", tag = "Billing", params(("id" = Uuid, Path)), request_body = GiveCredit,
    responses((status = 200, body = BillingAccount), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn credit(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<GiveCredit>) -> Result<Answer> {
    caller.need_any(&[caller.gives_back()])?;
    caller.just_proved()?;
    let why = reason(&body.reason)?;
    if body.amount_minor <= 0 || body.amount_minor > 1_000_000_000_000 {
        return Err(Error::invalid("amount_minor", "Choose an amount above zero."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/accounts/{id}/credit"));
    let tx = &mut change.tx;
    let payer = hold(tx, id).await?;
    caller.need_of(caller.gives_back(), payer.club_id, "account")?;
    let club = settings::club(tx, payer.club_id).await?;
    limit(&caller, &club, body.amount_minor)?;
    let (source, actor) = (Uuid::now_v7(), caller.actor());
    if body.membership_id.is_some() || body.something_else {
        corrections::say(tx, id, source, body.membership_id, &actor).await?;
    }
    let p = Post { club: club.id, kind: "credit_given", source, on: club.today, currency: &payer.currency, memo: why, actor: &actor };
    post(tx, p, &[("goodwill", None, body.amount_minor), ("credit", Some(id), -body.amount_minor)]).await?;
    invoices::use_credit(tx, &club, &payer, &actor).await?;
    debts::look(tx, &club, payer.id).await?;
    audit(
        tx,
        &actor,
        "credit.given",
        ("account", id),
        payer.person_id,
        None,
        Some(json!({ "amount_minor": body.amount_minor, "currency": payer.currency, "reason": why })),
    )
    .await?;
    event(tx, &actor, "credit.given", ("account", id), 1, json!({})).await?;
    let account = one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewGiftCard {
    /// Who buys it.
    pub account_id: Uuid,
    pub amount_minor: i64,
    /// `cash`, `check` or `wire` when it is paid now, `bill` to put it on their bill, or `given` for a present from the club.
    pub how: String,
    pub reference: Option<String>,
    pub note: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct GiftCard {
    pub id: Uuid,
    /// The whole code, once, when it is made. After that only its end is known.
    #[sqlx(default)]
    pub code: Option<Secret>,
    pub ends_with: String,
    pub left_minor: i64,
    pub currency: String,
    /// False until the bill for it is paid.
    pub usable: bool,
    pub created_at: DateTime<Utc>,
}

const GIFT_CARDS: &str = "SELECT g.id, g.ends_with, (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.gift_card_move WHERE gift_card_id = g.id) AS left_minor, g.currency::text AS currency,
    coalesce((SELECT open_minor <= 0 FROM billing.invoice_standing WHERE id = g.invoice_id), true) AS usable, g.created_at FROM billing.gift_card g";

/// Sell or give a gift card. Its code is shown once.
#[utoipa::path(post, path = "/v1/billing/gift-cards", operation_id = "sellGiftCard", tag = "Billing", request_body = NewGiftCard,
    responses((status = 201, body = GiftCard), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn sell_gift_card(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewGiftCard>) -> Result<Answer> {
    let may = if body.how == "given" { caller.gives_back() } else { "billing.write" };
    caller.need_any(&[may])?;
    if body.how == "given" {
        caller.just_proved()?;
    }
    if body.amount_minor <= 0 || body.amount_minor > 1_000_000_000 {
        return Err(Error::invalid("amount_minor", "Choose an amount above zero."));
    }
    if !["cash", "check", "wire", "bill", "given"].contains(&body.how.as_str()) {
        return Err(Error::invalid("how", "Choose cash, check, wire, their bill, or a present from the club."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/billing/gift-cards");
    let tx = &mut change.tx;
    let payer = hold(tx, body.account_id).await?;
    caller.need_of(may, payer.club_id, "account")?;
    let club = settings::club(tx, payer.club_id).await?;
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    let mut invoice = None;
    if body.how == "given" {
        limit(&caller, &club, body.amount_minor)?;
        let p = Post { club: club.id, kind: "gift_card_given", source: id, on: club.today, currency: &payer.currency, memo: "Gift card given", actor: &actor };
        post(tx, p, &[("goodwill", None, body.amount_minor), ("gift_cards", None, -body.amount_minor)]).await?;
    } else {
        // Tax is for when it is spent, so there is none on the card itself.
        let line = Line {
            description: "Gift card".into(),
            detail: None,
            amount_minor: body.amount_minor,
            tax_category: "none".into(),
            ledger_code: "gift_cards".into(),
            membership_id: None,
            plan_id: None,
            person_id: None,
            period: None,
            days: None,
            once_key: None,
            fixed: None,
        };
        let made = invoices::issue(tx, &club, &payer, New { lines: vec![line], due_on: None, period: None, run_id: None, taxed_on: club.today, actor: &actor })
            .await?;
        if body.how != "bill" && made.open > 0 {
            by_hand(
                tx,
                &club,
                &payer,
                &ByHand { how: &body.how, amount: made.open, invoice: Some(made.id), reference: body.reference.as_deref(), received_on: None, cause: "staff" },
                &actor,
            )
            .await?;
        }
        invoice = Some(made.id);
    }
    let code = gift_code();
    sqlx::query(
        "INSERT INTO billing.gift_card (id, club_id, code_hash, ends_with, currency, note, invoice_id) VALUES ($1, $2, $3, $4, $5, nullif(trim($6), ''), $7)",
    )
    .bind(id)
    .bind(club.id)
    .bind(crate::auth::hash(&plain_code(&code)))
    .bind(&code[code.len() - 4..])
    .bind(&payer.currency)
    .bind(&body.note)
    .bind(invoice)
    .execute(&mut **tx)
    .await?;
    sqlx::query("INSERT INTO billing.gift_card_move (id, gift_card_id, amount_minor, kind, account_id, actor) VALUES ($1, $2, $3, 'sold', $4, $5)")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(body.amount_minor)
        .bind(payer.id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "gift_card.sold", ("gift_card", id), payer.person_id, None, Some(json!({ "amount_minor": body.amount_minor, "how": body.how }))).await?;
    event(tx, &actor, "gift_card.sold", ("gift_card", id), 1, json!({ "account_id": payer.id })).await?;
    let mut card: GiftCard = sqlx::query_as(fixed(format!("{GIFT_CARDS} WHERE g.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    card.code = Some(Secret(code));
    let answer = Answer::new(StatusCode::CREATED, 1, &card)?;
    change.finish(&app, answer).await
}

/// Sixteen letters and digits that cannot be mistaken for each other, in fours.
fn gift_code() -> String {
    const SIGNS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut out = String::new();
    while out.len() < 19 {
        if out.len() % 5 == 4 {
            out.push(' ');
        }
        let byte: u8 = rand::random();
        // Bytes past the last whole round would make some signs likelier.
        if usize::from(byte) < 256 / SIGNS.len() * SIGNS.len() {
            out.push(char::from(SIGNS[usize::from(byte) % SIGNS.len()]));
        }
    }
    out
}

fn plain_code(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct UseGiftCard {
    pub code: String,
    /// All that is on it when empty. What is more than they owe becomes account credit.
    pub amount_minor: Option<i64>,
    /// Use it although a card or bank payment has no answer yet, so both may be taken.
    #[serde(default)]
    pub even_if_open: bool,
}

/// Pay with a gift card.
#[utoipa::path(post, path = "/v1/billing/accounts/{id}/gift-card", operation_id = "useGiftCard", tag = "Billing", params(("id" = Uuid, Path)), request_body = UseGiftCard,
    responses((status = 200, body = BillingAccount), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn use_gift_card(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<UseGiftCard>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    payments::close_page(&app, &caller, id).await?;
    // The code is left out of what is kept for a repeat.
    let kept = json!({ "code": crate::auth::hash(&plain_code(&body.code)), "amount_minor": body.amount_minor, "even_if_open": body.even_if_open });
    let mut change = begin_change!(app, caller, headers, kept, &format!("POST /v1/billing/accounts/{id}/gift-card"));
    let tx = &mut change.tx;
    let payer = hold(tx, id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    let club = settings::club(tx, payer.club_id).await?;
    payments::none_open(tx, &payer, body.even_if_open).await?;
    let card: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.gift_card WHERE code_hash = $1 AND club_id = $2 FOR UPDATE")
        .bind(crate::auth::hash(&plain_code(&body.code)))
        .bind(club.id)
        .fetch_optional(&mut **tx)
        .await?;
    let card = card.ok_or_else(|| Error::invalid("code", "No gift card at this club has that code."))?;
    let now: GiftCard = sqlx::query_as(fixed(format!("{GIFT_CARDS} WHERE g.id = $1"))).bind(card).fetch_one(&mut **tx).await?;
    if !now.usable {
        return Err(Error::conflict("This gift card has not been paid for yet."));
    }
    if now.left_minor == 0 {
        return Err(Error::conflict("Nothing is left on this gift card."));
    }
    if now.currency != payer.currency {
        return Err(Error::conflict("This gift card is in another currency."));
    }
    let amount = body.amount_minor.unwrap_or(now.left_minor);
    if amount <= 0 || amount > now.left_minor {
        return Err(Error::invalid(
            "amount_minor",
            format!("Choose an amount above zero and up to {} {}.", harbor_core::money::format(now.left_minor, &now.currency), now.currency),
        ));
    }
    let (source, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO billing.gift_card_move (id, gift_card_id, amount_minor, kind, account_id, actor) VALUES ($1, $2, $3, 'used', $4, $5)")
        .bind(source)
        .bind(card)
        .bind(-amount)
        .bind(id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let left = put(tx, id, amount, "gift_card", source, None).await?;
    let p = Post { club: club.id, kind: "gift_card", source, on: club.today, currency: &payer.currency, memo: "Gift card", actor: &actor };
    post(tx, p, &[("gift_cards", None, amount), ("receivable", Some(id), left - amount), ("credit", Some(id), -left)]).await?;
    debts::look(tx, &club, id).await?;
    audit(tx, &actor, "gift_card.used", ("account", id), payer.person_id, None, Some(json!({ "amount_minor": amount, "gift_card": now.ends_with }))).await?;
    event(tx, &actor, "gift_card.used", ("account", id), 1, json!({ "gift_card_id": card })).await?;
    let account = one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gift_code_is_easy_to_read_and_forgiving_to_type() {
        let code = gift_code();
        assert_eq!((code.len(), code.split(' ').count()), (19, 4));
        assert_eq!(plain_code(&code), plain_code(&code.to_lowercase().replace(' ', "-")));
    }
}
