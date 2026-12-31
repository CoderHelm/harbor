//! Posting to the ledger, and reading it back: every total in billing is a sum of these lines.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::stops;
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// One thing that happened, to be posted once.
pub struct Post<'a> {
    pub club: Uuid,
    pub kind: &'a str,
    pub source: Uuid,
    pub on: NaiveDate,
    pub currency: &'a str,
    pub memo: &'a str,
    pub actor: &'a Value,
}

/// The kinds of posting that can leave a payer with less to pay. A page they have open is closed after each of these, which
/// tests/pay_links.rs goes through.
pub const LESS_TO_PAY: &[&str] =
    &["correction", "credit_given", "credit_note", "desk_return", "gift_card", "payment", "refund_forgiven", "refund_returned", "there_after_all", "write_off"];

/// Posts lines of (ledger account, payer, amount), with debits above zero and credits below.
/// The database refuses lines that do not balance, and a second posting for the same thing.
pub async fn post(tx: &mut PgConnection, p: Post<'_>, lines: &[(&str, Option<Uuid>, i64)]) -> Result<()> {
    let lines: Vec<_> = lines.iter().filter(|l| l.2 != 0).collect();
    if lines.is_empty() {
        return Ok(());
    }
    debug_assert!(
        LESS_TO_PAY.contains(&p.kind) || lines.iter().all(|l| l.1.is_none() || lines.iter().filter(|o| o.1 == l.1).map(|o| o.2).sum::<i64>() >= 0),
        "{} leaves a payer with less to pay, and is not in the list of those",
        p.kind
    );
    let txn = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.ledger_txn (id, club_id, kind, source_id) VALUES ($1, $2, $3, $4)")
        .bind(txn)
        .bind(p.club)
        .bind(p.kind)
        .bind(p.source)
        .execute(&mut *tx)
        .await?;
    stops::here().await;
    let ids: Vec<Uuid> = lines.iter().map(|_| Uuid::now_v7()).collect();
    let codes: Vec<&str> = lines.iter().map(|l| l.0).collect();
    let accounts: Vec<Option<Uuid>> = lines.iter().map(|l| l.1).collect();
    let amounts: Vec<i64> = lines.iter().map(|l| l.2).collect();
    sqlx::query(
        "INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor)
         SELECT id, $2, $3, $4, code, account, amount, $5, $6, $7 FROM unnest($1::uuid[], $8::text[], $9::uuid[], $10::bigint[]) l(id, code, account, amount)",
    )
    .bind(ids)
    .bind(txn)
    .bind(p.club)
    .bind(p.on)
    .bind(p.currency)
    .bind(p.memo)
    .bind(p.actor)
    .bind(codes)
    .bind(accounts)
    .bind(amounts)
    .execute(&mut *tx)
    .await?;
    stops::here().await;
    Ok(())
}

/// What a payer owes. Below zero when they have paid ahead.
pub async fn owes(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'receivable'")
        .bind(account)
        .fetch_one(db)
        .await?)
}

/// Who owes something, and how much. Every count and every list of who owes is made from this. It holds what is not
/// due yet, and leaves out credit, which pays what is owed as soon as it is given. For lists only: what is charged is
/// asked of the ledger itself.
pub const OWING: &str = "SELECT account_id, open_minor FROM billing.owing WHERE open_minor > 0";

/// The account credit a payer can still use.
pub async fn credit(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT coalesce(-sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'credit'")
        .bind(account)
        .fetch_one(db)
        .await?)
}

/// Credit from money that came twice, was never asked for or came late through a link. It pays nothing by itself until
/// somebody gives it back or keeps it as credit.
pub async fn held_back(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    let held: i64 = sqlx::query_scalar(crate::db::fixed(format!("SELECT {}", left_over("$1")))).bind(account).fetch_one(&mut *db).await?;
    if held == 0 { Ok(0) } else { Ok(held.min(credit(db, account).await?.max(0))) }
}

/// What such payments of an account left over.
pub(super) fn left_over(account: &str) -> String {
    format!(
        "(SELECT coalesce(sum(greatest(x.left_over - x.on_its_way, 0)), 0)::bigint FROM (
           SELECT {} AS left_over, (SELECT coalesce(sum(amount_minor), 0) FROM billing.refund WHERE payment_id = p.id AND state IN ('sent', 'unknown')) AS on_its_way
           FROM billing.payment p WHERE p.account_id = {account} AND p.state = 'paid' AND {}) x)",
        super::payments::twice(),
        super::payments::held_apart()
    )
}

/// `free_credit` in a query.
pub(super) fn free_credit_of(account: &str) -> String {
    let held = left_over(account);
    format!(
        "(SELECT CASE WHEN c.has > 0 THEN greatest(0, c.has - {held}) ELSE c.has END
          FROM (SELECT coalesce(-sum(e.amount_minor), 0)::bigint AS has FROM billing.ledger_entry e WHERE e.account_id = {account} AND e.ledger_code = 'credit') c)"
    )
}

/// The account credit that pays the next bill by itself.
pub async fn free_credit(db: &mut PgConnection, account: Uuid) -> Result<i64> {
    Ok(credit(db, account).await? - held_back(db, account).await?)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LedgerFind {
    pub club_id: Uuid,
    /// A ledger account, such as `receivable`.
    pub code: Option<String>,
    /// One payer.
    pub account_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// The id of the last line you have.
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LedgerLine {
    pub id: Uuid,
    pub entry_date: NaiveDate,
    /// What it was for, such as `invoice`, `payment` or `refund`.
    pub kind: String,
    /// The invoice, payment or other record behind it.
    pub source_id: Option<Uuid>,
    pub ledger_code: String,
    pub ledger_name: String,
    pub account_id: Option<Uuid>,
    pub payer: Option<String>,
    pub memo: Option<String>,
    /// Debits are above zero and credits below.
    pub amount_minor: i64,
    pub currency: String,
}

#[derive(Serialize, ToSchema)]
pub struct LedgerPage {
    pub lines: Vec<LedgerLine>,
    /// The sum of every matching line, not only the ones on this page.
    pub total_minor: i64,
    pub count: i64,
    pub next: Option<Uuid>,
}

/// How a payer is named: a person or a company.
pub const PAYER: &str =
    "coalesce((SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id), (SELECT name FROM people.company WHERE id = a.company_id))";

/// The lines behind any total.
#[utoipa::path(get, path = "/v1/billing/ledger", operation_id = "readLedger", tag = "Billing", params(LedgerFind), responses((status = 200, body = LedgerPage), (status = 403, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<LedgerFind>) -> Result<Json<LedgerPage>> {
    caller.need_at("billing.read", q.club_id)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let filter = "l.club_id = $1 AND ($2::text IS NULL OR l.ledger_code = $2) AND ($3::uuid IS NULL OR l.account_id = $3)
        AND ($4::date IS NULL OR l.entry_date >= $4) AND ($5::date IS NULL OR l.entry_date <= $5)";
    let sql = format!(
        "SELECT l.id, l.entry_date, l.kind, l.source_id, l.ledger_code, coalesce(c.name, g.name) AS ledger_name, l.account_id, {PAYER} AS payer, l.memo, l.amount_minor, l.currency::text AS currency
         FROM billing.ledger_line l JOIN billing.ledger_account g ON g.code = l.ledger_code LEFT JOIN billing.club_ledger c ON c.club_id = l.club_id AND c.code = l.ledger_code
         LEFT JOIN billing.account a ON a.id = l.account_id
         WHERE {filter} AND ($6::uuid IS NULL OR (l.entry_date, l.id) < (SELECT entry_date, id FROM billing.ledger_entry WHERE id = $6))
         ORDER BY l.entry_date DESC, l.id DESC LIMIT $7"
    );
    let mut lines: Vec<LedgerLine> = sqlx::query_as(crate::db::fixed(sql))
        .bind(q.club_id)
        .bind(&q.code)
        .bind(q.account_id)
        .bind(q.from)
        .bind(q.to)
        .bind(q.after)
        .bind(limit + 1)
        .fetch_all(&app.pool)
        .await?;
    let sums = format!("SELECT coalesce(sum(l.amount_minor), 0)::bigint, count(*) FROM billing.ledger_line l WHERE {filter}");
    let (total_minor, count): (i64, i64) =
        sqlx::query_as(crate::db::fixed(sums)).bind(q.club_id).bind(&q.code).bind(q.account_id).bind(q.from).bind(q.to).fetch_one(&app.pool).await?;
    let more = lines.len() as i64 > limit;
    lines.truncate(limit as usize);
    let next = lines.last().filter(|_| more).map(|l| l.id);
    Ok(Json(LedgerPage { lines, total_minor, count, next }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JournalFind {
    pub club_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct JournalRow {
    pub entry_date: NaiveDate,
    pub code: String,
    /// The account's number in the club's accounting system, when one is set.
    pub export_code: Option<String>,
    pub name: String,
    pub debit_minor: i64,
    pub credit_minor: i64,
    pub currency: String,
}

async fn journal_rows(app: &App, q: &JournalFind) -> Result<Vec<JournalRow>> {
    if q.to < q.from || (q.to - q.from).num_days() > 400 {
        return Err(Error::invalid("to", "Choose a last day after the first one, and no more than 400 days."));
    }
    Ok(sqlx::query_as(
        "SELECT l.entry_date, l.ledger_code AS code, c.export_code, coalesce(c.name, g.name) AS name,
           coalesce(sum(l.amount_minor) FILTER (WHERE l.amount_minor > 0), 0)::bigint AS debit_minor,
           coalesce(-sum(l.amount_minor) FILTER (WHERE l.amount_minor < 0), 0)::bigint AS credit_minor, l.currency::text AS currency
         FROM billing.ledger_line l JOIN billing.ledger_account g ON g.code = l.ledger_code LEFT JOIN billing.club_ledger c ON c.club_id = l.club_id AND c.code = l.ledger_code
         WHERE l.club_id = $1 AND l.entry_date BETWEEN $2 AND $3 GROUP BY 1, 2, 3, 4, 7 ORDER BY 1, 7, 2",
    )
    .bind(q.club_id)
    .bind(q.from)
    .bind(q.to)
    .fetch_all(&app.pool)
    .await?)
}

/// What was posted, by account and day.
#[utoipa::path(get, path = "/v1/billing/journal", operation_id = "readJournal", tag = "Billing", params(JournalFind), responses((status = 200, body = [JournalRow]), (status = 422, body = Problem)))]
pub async fn journal(State(app): State<App>, caller: Caller, Query(q): Query<JournalFind>) -> Result<Json<Vec<JournalRow>>> {
    caller.need_at("billing.read", q.club_id)?;
    Ok(Json(journal_rows(&app, &q).await?))
}

/// The same as a file for an accounting system.
#[utoipa::path(get, path = "/v1/billing/journal.csv", operation_id = "downloadJournal", tag = "Billing", params(JournalFind), responses((status = 200, content_type = "text/csv", body = String), (status = 422, body = Problem)))]
pub async fn journal_file(State(app): State<App>, caller: Caller, Query(q): Query<JournalFind>) -> Result<Response> {
    caller.need_at("billing.read", q.club_id)?;
    let rows = journal_rows(&app, &q).await?;
    let mut w = csv::Writer::from_writer(Vec::new());
    let wrote = |e: csv::Error| Error::Broken(e.into());
    w.write_record(["date", "account", "name", "debit", "credit", "currency"]).map_err(wrote)?;
    for r in rows {
        let money = |n| if n == 0 { String::new() } else { harbor_core::money::format(n, &r.currency) };
        // A name that starts like a formula would be run by a spreadsheet.
        let name = if r.name.starts_with(['=', '+', '-', '@']) { format!("'{}", r.name) } else { r.name.clone() };
        w.write_record([r.entry_date.to_string(), r.export_code.unwrap_or(r.code), name, money(r.debit_minor), money(r.credit_minor), r.currency.clone()])
            .map_err(wrote)?;
    }
    let bytes = w.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    let named = format!("attachment; filename=\"journal {} to {}.csv\"", q.from, q.to);
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, named)], bytes).into_response())
}
