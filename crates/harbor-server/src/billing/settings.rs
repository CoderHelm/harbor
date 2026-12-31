//! What each club decides about its billing. All of it is data.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{NaiveDate, Utc};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::provider::{PROVIDERS, STRIPE_EVENTS, refused};
use super::refusals::{self, RefusedConnection};
use super::waiting_work::{self, WaitingWork};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};

/// The steps a club starts with. It can change every one.
const STEPS: &[(i32, &str, Option<&str>)] = &[
    (0, "message", Some("payment_failed")),
    (3, "retry", None),
    (7, "retry", None),
    (8, "message", Some("still_owed")),
    (14, "block", None),
    (21, "person", None),
];

#[derive(Clone, Serialize, FromRow, ToSchema)]
pub struct Settings {
    pub legal_name: Option<String>,
    pub address: Option<String>,
    pub tax_number: Option<String>,
    /// Printed at the end of every invoice.
    pub invoice_note: Option<String>,
    pub invoice_prefix: String,
    pub credit_prefix: String,
    pub terms_days: i32,
    pub prices_include_tax: bool,
    pub default_ledger_code: String,
    pub default_tax: String,
    /// The income account for fees for late cancels and no shows.
    pub fee_ledger_code: String,
    /// How those fees are taxed. The usual tax when empty.
    pub fee_tax: Option<String>,
    pub refund_limit_minor: i64,
    /// Somebody else than the person who worked a run out has to approve it before it starts.
    pub approve_runs: bool,
    pub grace_days: i32,
    pub version: i32,
}

/// A club, its day, and what it decided.
#[derive(Clone)]
pub struct Club {
    pub id: Uuid,
    pub name: String,
    pub country: String,
    pub currency: String,
    pub today: NaiveDate,
    pub settings: Settings,
}

impl Settings {
    /// What holds for a club that has decided nothing yet, as in the table.
    fn to_begin_with() -> Self {
        Self {
            legal_name: None,
            address: None,
            tax_number: None,
            invoice_note: None,
            invoice_prefix: "INV-".into(),
            credit_prefix: "CR-".into(),
            terms_days: 0,
            prices_include_tax: false,
            default_ledger_code: "income".into(),
            default_tax: "none".into(),
            fee_ledger_code: "other_income".into(),
            fee_tax: None,
            refund_limit_minor: 10_000,
            approve_runs: false,
            grace_days: 3,
            version: 1,
        }
    }
}

/// The day it is somewhere.
pub fn today(time_zone: &str) -> NaiveDate {
    Utc::now().with_timezone(&Zone::of_club(time_zone)).date_naive()
}

/// Gives clubs that decided nothing yet the settings a club starts with.
pub async fn begin(db: &mut PgConnection, clubs: &[Uuid]) -> Result<()> {
    let made: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO billing.club_settings (club_id) SELECT id FROM platform.club WHERE id = ANY($1) ORDER BY id ON CONFLICT DO NOTHING RETURNING club_id",
    )
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    if made.is_empty() {
        return Ok(());
    }
    sqlx::query("INSERT INTO billing.tax_category (club_id, code, name) SELECT club, 'none', 'No tax' FROM unnest($1::uuid[]) club ON CONFLICT DO NOTHING")
        .bind(&made)
        .execute(&mut *db)
        .await?;
    for (after, action, message) in STEPS {
        sqlx::query("INSERT INTO billing.debt_step (id, club_id, after_days, action, message) SELECT id, club, $3, $4, $5 FROM unnest($1::uuid[], $2::uuid[]) x (id, club)")
            .bind(made.iter().map(|_| Uuid::now_v7()).collect::<Vec<_>>())
            .bind(&made)
            .bind(after)
            .bind(action)
            .bind(message)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// A club whose bills are worked on. One that decided nothing yet gets the settings a club starts with.
pub async fn club(db: &mut PgConnection, id: Uuid) -> Result<Club> {
    begin(db, &[id]).await?;
    as_it_is(db, id).await
}

/// The same for what makes a bill, which waits until the clock of the club is certain. What was paid or given back is always written down.
pub async fn to_bill(db: &mut PgConnection, id: Uuid) -> Result<Club> {
    crate::zones::certain(db, id).await?;
    club(db, id).await
}

/// The same for a read, which leaves nothing behind.
pub async fn as_it_is(db: &mut PgConnection, id: Uuid) -> Result<Club> {
    let row: Option<(String, String, String, String)> =
        sqlx::query_as("SELECT name, time_zone, currency::text, country::text FROM platform.club WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let (name, zone, currency, country) = row.ok_or_else(|| Error::not_found("club"))?;
    let settings: Option<Settings> = sqlx::query_as(
        "SELECT legal_name, address, tax_number, invoice_note, invoice_prefix, credit_prefix, terms_days, prices_include_tax, default_ledger_code, default_tax, fee_ledger_code, fee_tax,
           refund_limit_minor, approve_runs, grace_days, version FROM billing.club_settings WHERE club_id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(Club { id, name, country, currency, today: today(&zone), settings: settings.unwrap_or_else(Settings::to_begin_with) })
}

/// The rates of each tax category on a day, as (name, millionths).
pub type Rates = HashMap<String, Vec<(String, i32)>>;

pub async fn rates(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Rates> {
    let rows: Vec<(String, String, i32)> = sqlx::query_as(
        "SELECT category, name, rate_ppm FROM billing.tax_rate WHERE club_id = $1 AND starts_on <= $2 AND (ends_on IS NULL OR ends_on >= $2) ORDER BY category, rate_ppm DESC, name",
    )
    .bind(club)
    .bind(on)
    .fetch_all(db)
    .await?;
    let mut out = Rates::new();
    for (category, name, rate) in rows {
        out.entry(category).or_default().push((name, rate));
    }
    Ok(out)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LedgerAccount {
    pub code: String,
    pub name: String,
    /// `asset`, `liability`, `income`, `expense` or `equity`.
    pub kind: String,
    /// Its number in the club's accounting system.
    pub export_code: Option<String>,
    /// What it stands at now. Debits are above zero.
    pub balance_minor: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct TaxRate {
    pub id: Uuid,
    pub category: String,
    pub name: String,
    /// Millionths, so 88750 is 8.875 percent.
    pub rate_ppm: i32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct TaxCategory {
    pub code: String,
    pub name: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PlanAccounting {
    pub plan_id: Uuid,
    pub plan: String,
    pub ledger_code: String,
    pub tax_category: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct DebtStep {
    pub id: Uuid,
    pub after_days: i32,
    pub action: String,
    pub message: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ProviderAccount {
    pub id: Uuid,
    pub provider: String,
    pub name: Option<String>,
    pub kinds: Vec<String>,
    pub key_name: String,
    #[schema(value_type = HashMap<String, String>)]
    pub settings: Value,
    pub state: String,
    pub version: i32,
    /// When it last sent word.
    pub last_notice_at: Option<chrono::DateTime<Utc>>,
    /// Set while the provider refuses the club, so that nobody is charged through it. `chargeAgain` ends it.
    #[sqlx(skip)]
    pub refused: Option<RefusedConnection>,
    /// Whether nothing has arrived for three days since Harbor took a payment with it. Then its notices do not reach Harbor.
    pub silent: bool,
    /// When Harbor last read the provider's own list, or its report of disputes, for what never arrived.
    pub looked_at: Option<chrono::DateTime<Utc>>,
    /// Why that did not work the last time.
    pub look_failed: Option<String>,
    /// What Harbor found that way in the last 30 days, and that had never arrived.
    pub found: i64,
    /// All notices so far about payments that Harbor did not take. Nothing follows from them.
    pub left_out: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ProviderKind {
    pub code: String,
    pub name: String,
    pub settings: Vec<ProviderField>,
    /// What to choose for the address that takes the notices, by the provider's own names. Empty when its guide says more.
    pub events: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ProviderField {
    pub code: String,
    pub name: String,
}

#[derive(Serialize, ToSchema)]
pub struct BillingSettings {
    pub club_id: Uuid,
    pub club: String,
    pub currency: String,
    pub settings: Settings,
    pub accounts: Vec<LedgerAccount>,
    pub tax_categories: Vec<TaxCategory>,
    pub tax_rates: Vec<TaxRate>,
    pub plans: Vec<PlanAccounting>,
    pub steps: Vec<DebtStep>,
    pub providers: Vec<ProviderAccount>,
    /// Why payment work is waiting, in one line for each reason.
    pub waiting_work: Vec<WaitingWork>,
    /// The providers a club can choose from.
    pub provider_kinds: Vec<ProviderKind>,
}

pub(super) async fn all(app: &App, caller: &Caller, db: &mut PgConnection, id: Uuid) -> Result<BillingSettings> {
    let club = club(db, id).await?;
    let accounts = sqlx::query_as(
        "SELECT g.code, coalesce(c.name, g.name) AS name, g.kind, c.export_code, coalesce(s.sum, 0)::bigint AS balance_minor
         FROM billing.ledger_account g LEFT JOIN billing.club_ledger c ON c.code = g.code AND c.club_id = $1
         LEFT JOIN (SELECT ledger_code, sum(amount_minor) FROM billing.ledger_line WHERE club_id = $1 GROUP BY 1) s ON s.ledger_code = g.code
         ORDER BY array_position(ARRAY['asset', 'liability', 'equity', 'income', 'expense'], g.kind), g.code",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let tax_categories =
        sqlx::query_as("SELECT code, name FROM billing.tax_category WHERE club_id = $1 ORDER BY code = 'none' DESC, name").bind(id).fetch_all(&mut *db).await?;
    let tax_rates = sqlx::query_as(
        "SELECT id, category, name, rate_ppm, starts_on, ends_on FROM billing.tax_rate WHERE club_id = $1 ORDER BY category, starts_on DESC, name",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let plans = sqlx::query_as(
        "SELECT p.id AS plan_id, p.name AS plan, coalesce(m.ledger_code, s.default_ledger_code) AS ledger_code, coalesce(m.tax_category, s.default_tax) AS tax_category
         FROM catalog.plan p CROSS JOIN billing.club_settings s LEFT JOIN billing.accounting_map m ON m.plan_id = p.id AND m.club_id = s.club_id WHERE s.club_id = $1 ORDER BY p.name, p.id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let steps =
        sqlx::query_as("SELECT id, after_days, action, message FROM billing.debt_step WHERE club_id = $1 AND ended_at IS NULL ORDER BY after_days, place, id")
            .bind(id)
            .fetch_all(&mut *db)
            .await?;
    let mut providers: Vec<ProviderAccount> = sqlx::query_as(
        "SELECT id, provider, name, kinds, key_name, settings, state, version, (SELECT max(received_at) FROM billing.provider_notice WHERE provider_account_id = p.id AND NOT found) AS last_notice_at,
           billing.silent(p.id) AS silent, coalesce(l.worked_at, (SELECT max(r.received_at) FROM billing.provider_account b JOIN billing.provider_notice r ON r.provider_account_id = b.id
             WHERE r.kind = 'DISPUTE_REPORT' AND b.provider = p.provider AND b.key_name = p.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM p.settings ->> 'merchant_account')) AS looked_at, l.failure AS look_failed, n.found, n.left_out
         FROM billing.provider_account p LEFT JOIN billing.provider_look l USING (provider, key_name),
         LATERAL (SELECT (SELECT count(*) FROM billing.provider_notice WHERE provider_account_id = p.id AND found AND outcome <> 'left_out' AND received_at > now() - interval '30 days') AS found,
           (SELECT count(*) FROM billing.provider_notice WHERE provider_account_id = p.id AND outcome IN ('not_ours', 'left_out')) AS left_out) n
         WHERE club_id = $1 ORDER BY state DESC, provider",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    refusals::show(db, caller, &mut providers).await?;
    let waiting_work = waiting_work::at(db, id).await?;
    let provider_kinds = PROVIDERS
        .iter()
        .filter(|p| refused(app, p.0).is_none())
        .map(|(code, name, fields)| ProviderKind {
            code: (*code).into(),
            name: (*name).into(),
            settings: fields.iter().map(|(code, name)| ProviderField { code: (*code).into(), name: (*name).into() }).collect(),
            events: if *code == "stripe" { STRIPE_EVENTS.iter().map(|e| (*e).into()).collect() } else { vec![] },
        })
        .collect();
    Ok(BillingSettings {
        club_id: id,
        club: club.name,
        currency: club.currency,
        settings: club.settings,
        accounts,
        tax_categories,
        tax_rates,
        plans,
        steps,
        providers,
        waiting_work,
        provider_kinds,
    })
}

/// Everything a club decided about its billing.
#[utoipa::path(get, path = "/v1/clubs/{id}/billing", operation_id = "readBillingSettings", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = BillingSettings), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_at("billing.read", id)?;
    let mut db = app.pool.acquire().await?;
    let found = all(&app, &caller, &mut db, id).await?;
    let tag = change::etag(found.settings.version)?;
    Ok(([(axum::http::header::ETAG, tag)], Json(found)).into_response())
}

/// Only the fields you send are changed. Send an empty text to clear one.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct SettingsChange {
    pub legal_name: Option<String>,
    pub address: Option<String>,
    pub tax_number: Option<String>,
    pub invoice_note: Option<String>,
    pub invoice_prefix: Option<String>,
    pub credit_prefix: Option<String>,
    pub terms_days: Option<i32>,
    pub prices_include_tax: Option<bool>,
    pub default_ledger_code: Option<String>,
    pub default_tax: Option<String>,
    pub fee_ledger_code: Option<String>,
    pub fee_tax: Option<String>,
    pub refund_limit_minor: Option<i64>,
    pub approve_runs: Option<bool>,
    pub grace_days: Option<i32>,
}

fn days(field: &str, n: Option<i32>) -> Result<()> {
    if n.is_some_and(|n| !(0..=365).contains(&n)) {
        return Err(Error::invalid(field, "Choose between 0 and 365 days."));
    }
    Ok(())
}

/// Change a club's billing settings. Needs `If-Match` with the version you read.
#[utoipa::path(patch, path = "/v1/clubs/{id}/billing", operation_id = "changeBillingSettings", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = SettingsChange,
    responses((status = 200, body = BillingSettings), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SettingsChange>) -> Result<Answer> {
    caller.need_at("settings.manage", id)?;
    // The refund limit is here, and no key may raise its own.
    caller.person()?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    days("terms_days", body.terms_days)?;
    days("grace_days", body.grace_days)?;
    if body.refund_limit_minor.is_some_and(|n| n < 0) {
        return Err(Error::invalid("refund_limit_minor", "This cannot be below zero."));
    }
    for (field, value) in [("invoice_prefix", &body.invoice_prefix), ("credit_prefix", &body.credit_prefix)] {
        if value.as_ref().is_some_and(|v| v.chars().count() > 12) {
            return Err(Error::invalid(field, "Keep it to 12 characters."));
        }
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/clubs/{id}/billing {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let before = club(tx, id).await?.settings;
    if before.version != expected {
        return Err(Error::stale());
    }
    for code in [&body.default_ledger_code, &body.fee_ledger_code].into_iter().flatten() {
        income_account(tx, code).await?;
    }
    if let Some(code) = &body.default_tax {
        tax_category(tx, id, code, "default_tax").await?;
    }
    if let Some(code) = body.fee_tax.as_ref().filter(|c| !c.trim().is_empty()) {
        tax_category(tx, id, code, "fee_tax").await?;
    }
    let changed = sqlx::query(
        "UPDATE billing.club_settings SET legal_name = CASE WHEN $3::text IS NULL THEN legal_name ELSE nullif(trim($3), '') END,
           address = CASE WHEN $4::text IS NULL THEN address ELSE nullif(trim($4), '') END, tax_number = CASE WHEN $5::text IS NULL THEN tax_number ELSE nullif(trim($5), '') END,
           invoice_note = CASE WHEN $6::text IS NULL THEN invoice_note ELSE nullif(trim($6), '') END, invoice_prefix = coalesce($7, invoice_prefix), credit_prefix = coalesce($8, credit_prefix),
           terms_days = coalesce($9, terms_days), prices_include_tax = coalesce($10, prices_include_tax), default_ledger_code = coalesce($11, default_ledger_code),
           default_tax = coalesce($12, default_tax), refund_limit_minor = coalesce($13, refund_limit_minor), grace_days = coalesce($14, grace_days), approve_runs = coalesce($15, approve_runs),
           fee_ledger_code = coalesce($16, fee_ledger_code), fee_tax = CASE WHEN $17::text IS NULL THEN fee_tax ELSE nullif(trim($17), '') END, version = version + 1, updated_at = now()
         WHERE club_id = $1 AND version = $2",
    )
    .bind(id)
    .bind(expected)
    .bind(&body.legal_name)
    .bind(&body.address)
    .bind(&body.tax_number)
    .bind(&body.invoice_note)
    .bind(&body.invoice_prefix)
    .bind(&body.credit_prefix)
    .bind(body.terms_days)
    .bind(body.prices_include_tax)
    .bind(&body.default_ledger_code)
    .bind(&body.default_tax)
    .bind(body.refund_limit_minor)
    .bind(body.grace_days)
    .bind(body.approve_runs)
    .bind(&body.fee_ledger_code)
    .bind(&body.fee_tax)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(Error::stale());
    }
    let after = all(&app, &caller, tx, id).await?;
    let version = after.settings.version;
    let actor = caller.actor();
    audit(tx, &actor, "billing_settings.updated", ("club", id), None, Some(serde_json::to_value(&before)?), Some(serde_json::to_value(&after.settings)?))
        .await?;
    event(tx, &actor, "billing_settings.updated", ("club", id), version, json!({})).await?;
    let answer = Answer::new(StatusCode::OK, version, &after)?;
    change.finish(&app, answer).await
}

pub async fn income_account(db: &mut PgConnection, code: &str) -> Result<()> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM billing.ledger_account WHERE code = $1").bind(code).fetch_optional(db).await?;
    match kind.as_deref() {
        Some("income" | "liability") => Ok(()),
        Some(_) => Err(Error::invalid("ledger_code", "Sales go to an income account, or to a liability account when they are earned later.")),
        None => Err(Error::invalid("ledger_code", "There is no such account.")),
    }
}

pub async fn tax_category(db: &mut PgConnection, club: Uuid, code: &str, field: &str) -> Result<()> {
    let found: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM billing.tax_category WHERE club_id = $1 AND code = $2").bind(club).bind(code).fetch_optional(db).await?;
    found.map(|_| ()).ok_or_else(|| Error::invalid(field, "There is no such tax category at this club."))
}

/// One part of a club's billing settings to add or replace. Send exactly one.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SettingsPart {
    /// Name an account, give it the number it has in the accounting system, or add a new income account.
    Account {
        code: String,
        name: String,
        export_code: Option<String>,
    },
    TaxCategory {
        code: String,
        name: String,
    },
    /// A new rate from a day on. An open one with the same name ends the day before.
    TaxRate {
        category: String,
        name: String,
        rate_ppm: i32,
        starts_on: NaiveDate,
    },
    EndTaxRate {
        id: Uuid,
        ends_on: NaiveDate,
    },
    /// Where a plan's income goes and how it is taxed.
    Plan {
        plan_id: Uuid,
        ledger_code: String,
        tax_category: String,
    },
    /// Every debt step, in place of the ones there are. What was done about a debt is not done again.
    Steps(Vec<NewStep>),
    /// A payment provider account. A club can have one for cards and another for bank debits.
    Provider {
        /// The account to change. A new one is added when left out.
        id: Option<Uuid>,
        provider: String,
        name: Option<String>,
        /// `card`, `bank` or both, which is what it is when left out.
        kinds: Option<Vec<String>>,
        key_name: String,
        #[schema(value_type = HashMap<String, String>)]
        settings: Value,
        on: bool,
    },
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewStep {
    pub after_days: i32,
    /// `retry`, `message`, `block` or `person`.
    pub action: String,
    pub message: Option<String>,
}

fn named(field: &str, value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 120 {
        return Err(Error::invalid(field, "Write a name of up to 120 characters."));
    }
    Ok(value.into())
}

fn code(field: &str, value: &str) -> Result<()> {
    let fine = value.len() <= 40
        && value.starts_with(|c: char| c.is_ascii_lowercase())
        && value.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if fine { Ok(()) } else { Err(Error::invalid(field, "Use lower case letters, digits and underscores, starting with a letter.")) }
}

/// Add or replace one part of a club's billing settings. Only a person can.
#[utoipa::path(post, path = "/v1/clubs/{id}/billing", operation_id = "setBillingPart", tag = "Billing", params(("id" = Uuid, Path)), request_body = SettingsPart,
    responses((status = 200, body = BillingSettings), (status = 422, body = Problem)))]
pub async fn set_part(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SettingsPart>) -> Result<Answer> {
    caller.person()?;
    caller.need_at("settings.manage", id)?;
    let Json(body) = body?;
    if matches!(body, SettingsPart::Provider { .. } | SettingsPart::Steps(_)) {
        caller.proved_person()?;
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/clubs/{id}/billing")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    club(tx, id).await?;
    match &body {
        SettingsPart::Account { code: c, name, export_code } => {
            code("code", c)?;
            let name = named("name", name)?;
            sqlx::query("INSERT INTO billing.ledger_account VALUES ($1, $2, 'income') ON CONFLICT DO NOTHING").bind(c).bind(&name).execute(&mut **tx).await?;
            sqlx::query(
                "INSERT INTO billing.club_ledger AS l (club_id, code, name, export_code) VALUES ($1, $2, $3, nullif(trim($4), ''))
                 ON CONFLICT (club_id, code) DO UPDATE SET name = excluded.name, export_code = excluded.export_code, version = l.version + 1",
            )
            .bind(id)
            .bind(c)
            .bind(&name)
            .bind(export_code)
            .execute(&mut **tx)
            .await?;
        }
        SettingsPart::TaxCategory { code: c, name } => {
            code("code", c)?;
            sqlx::query("INSERT INTO billing.tax_category AS t (club_id, code, name) VALUES ($1, $2, $3) ON CONFLICT (club_id, code) DO UPDATE SET name = excluded.name, version = t.version + 1")
                .bind(id)
                .bind(c)
                .bind(named("name", name)?)
                .execute(&mut **tx)
                .await?;
        }
        SettingsPart::TaxRate { category, name, rate_ppm, starts_on } => {
            let name = named("name", name)?;
            tax_category(tx, id, category, "category").await?;
            if category == "none" {
                return Err(Error::invalid("category", "This category is for what is not taxed. Add another one."));
            }
            if !(0..=1_000_000).contains(rate_ppm) {
                return Err(Error::invalid("rate_ppm", "A rate is between 0 and 100 percent."));
            }
            let later: Option<i32> = sqlx::query_scalar("SELECT 1 FROM billing.tax_rate WHERE club_id = $1 AND category = $2 AND name = $3 AND (starts_on >= $4 OR (ends_on >= $4 AND ends_on IS NOT NULL)) LIMIT 1")
                .bind(id)
                .bind(category)
                .bind(&name)
                .bind(starts_on)
                .fetch_optional(&mut **tx)
                .await?;
            if later.is_some() {
                return Err(Error::invalid("starts_on", "A rate with this name already covers that day. Choose a later one."));
            }
            sqlx::query("UPDATE billing.tax_rate SET ends_on = $4::date - 1 WHERE club_id = $1 AND category = $2 AND name = $3 AND ends_on IS NULL")
                .bind(id)
                .bind(category)
                .bind(&name)
                .bind(starts_on)
                .execute(&mut **tx)
                .await?;
            sqlx::query("INSERT INTO billing.tax_rate (id, club_id, category, name, rate_ppm, starts_on) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(category)
                .bind(&name)
                .bind(rate_ppm)
                .bind(starts_on)
                .execute(&mut **tx)
                .await?;
        }
        SettingsPart::EndTaxRate { id: rate, ends_on } => {
            let ended = sqlx::query(
                "UPDATE billing.tax_rate SET ends_on = $3 WHERE id = $1 AND club_id = $2 AND starts_on <= $3 AND (ends_on IS NULL OR ends_on >= $3)",
            )
            .bind(rate)
            .bind(id)
            .bind(ends_on)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            if ended == 0 {
                return Err(Error::invalid("ends_on", "Choose a day on or after the rate's first one."));
            }
        }
        SettingsPart::Plan { plan_id, ledger_code, tax_category: tax } => {
            income_account(tx, ledger_code).await?;
            tax_category(tx, id, tax, "tax_category").await?;
            let plan: Option<Uuid> = sqlx::query_scalar("SELECT id FROM catalog.plan WHERE id = $1").bind(plan_id).fetch_optional(&mut **tx).await?;
            plan.ok_or_else(|| Error::invalid("plan_id", "There is no such plan."))?;
            sqlx::query(
                "INSERT INTO billing.accounting_map AS m (club_id, plan_id, ledger_code, tax_category) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (club_id, plan_id) DO UPDATE SET ledger_code = excluded.ledger_code, tax_category = excluded.tax_category, version = m.version + 1",
            )
            .bind(id)
            .bind(plan_id)
            .bind(ledger_code)
            .bind(tax)
            .execute(&mut **tx)
            .await?;
        }
        SettingsPart::Steps(steps) => {
            if steps.len() > 30 {
                return Err(Error::invalid("steps", "That is more than 30 steps."));
            }
            let (mut on, mut actions, mut messages) = (vec![], vec![], vec![]);
            for s in steps {
                days("after_days", Some(s.after_days))?;
                if !["retry", "message", "block", "person"].contains(&s.action.as_str()) {
                    return Err(Error::invalid("action", "That is not something a step can do."));
                }
                let message = s.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
                if (s.action == "message") != message.is_some() {
                    return Err(Error::invalid("message", "A step that sends a message needs to say which one, and no other step does."));
                }
                on.push(s.after_days);
                actions.push(s.action.as_str());
                messages.push(message);
            }
            sqlx::query("SELECT billing.set_steps($1, $2, $3, $4)").bind(id).bind(on).bind(actions).bind(messages).execute(&mut **tx).await?;
        }
        SettingsPart::Provider { id: account, provider, name, kinds, key_name, settings, on } => {
            let Some((_, _, fields)) = PROVIDERS.iter().find(|p| p.0 == provider) else { return Err(Error::invalid("provider", "There is no such provider.")) };
            if let Some(why) = refused(&app, provider) {
                return Err(Error::forbidden(why));
            }
            for (code, name) in *fields {
                if settings.get(code).and_then(Value::as_str).is_none_or(|v| v.trim().is_empty()) {
                    return Err(Error::invalid(code, format!("{name} is needed.")));
                }
            }
            if key_name.len() > 60 || !key_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                return Err(Error::invalid(
                    "key_name",
                    "Use letters, digits, dashes and underscores. This is the name of the keys and never the keys themselves.",
                ));
            }
            let kinds = kinds.clone().unwrap_or_else(|| vec!["card".into(), "bank".into()]);
            if kinds.is_empty() || kinds.iter().any(|k| k != "card" && k != "bank") {
                return Err(Error::invalid("kinds", "Choose cards, bank debits or both."));
            }
            let new = account.unwrap_or_else(Uuid::now_v7);
            let taken: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM billing.provider_account WHERE club_id = $1 AND provider = $2 AND state = 'on' AND kinds && $3 AND id <> $4 LIMIT 1",
            )
            .bind(id)
            .bind(provider)
            .bind(&kinds)
            .bind(new)
            .fetch_optional(&mut **tx)
            .await?;
            if *on && taken.is_some() {
                return Err(Error::conflict("Another account with this provider takes these payments already. Change that one, or switch it off first."));
            }
            let mut settings = settings.clone();
            if let Some(settings) = settings.as_object_mut() {
                settings.remove("earlier_accounts");
            }
            // An account keeps its provider, since payments that went through it refer to it. It also keeps the names of
            // the merchant accounts it had, whose notices still say what became of those payments.
            let saved = sqlx::query(
                "INSERT INTO billing.provider_account AS p (id, club_id, provider, key_name, settings, state, kinds, name) VALUES ($1, $2, $3, $4, $5, $6, $7, nullif(trim($8), ''))
                 ON CONFLICT (id) DO UPDATE SET key_name = excluded.key_name, settings = excluded.settings || CASE
                   WHEN p.settings ->> 'merchant_account' <> excluded.settings ->> 'merchant_account' THEN jsonb_build_object('earlier_accounts', concat_ws(',', p.settings ->> 'earlier_accounts', p.settings ->> 'merchant_account'))
                   WHEN p.settings ? 'earlier_accounts' THEN jsonb_build_object('earlier_accounts', p.settings ->> 'earlier_accounts') ELSE '{}' END, state = excluded.state, kinds = excluded.kinds, name = excluded.name,
                   version = p.version + 1, updated_at = now() WHERE p.club_id = excluded.club_id AND p.provider = excluded.provider",
            )
            .bind(new)
            .bind(id)
            .bind(provider)
            .bind(if key_name.is_empty() { provider } else { key_name })
            .bind(if settings.is_object() { settings } else { json!({}) })
            .bind(if *on { "on" } else { "off" })
            .bind(&kinds)
            .bind(name)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            if saved == 0 {
                return Err(Error::invalid("id", "This account belongs to another club or provider."));
            }
        }
    }
    let actor = caller.actor();
    audit(tx, &actor, "billing_settings.updated", ("club", id), None, None, Some(serde_json::to_value(&body)?)).await?;
    let after = all(&app, &caller, tx, id).await?;
    event(tx, &actor, "billing_settings.updated", ("club", id), after.settings.version, json!({})).await?;
    let answer = Answer::new(StatusCode::OK, after.settings.version, &after)?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[sqlx::test(migrator = "crate::db::MIGRATIONS")]
    async fn a_club_that_decided_nothing_is_read_as_it_will_begin(pool: sqlx::PgPool) {
        let id = Uuid::now_v7();
        let made = "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US')";
        sqlx::query(made).bind(id).execute(&pool).await.unwrap();
        let mut db = pool.acquire().await.unwrap();
        let read = as_it_is(&mut db, id).await.unwrap();
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.club_settings").fetch_one(&mut *db).await.unwrap();
        assert_eq!(kept, 0);
        let begun = club(&mut db, id).await.unwrap();
        assert_eq!(serde_json::to_value(&read.settings).unwrap(), serde_json::to_value(&begun.settings).unwrap());
        assert!(as_it_is(&mut db, Uuid::now_v7()).await.is_err() && club(&mut db, Uuid::now_v7()).await.is_err());
    }
}
