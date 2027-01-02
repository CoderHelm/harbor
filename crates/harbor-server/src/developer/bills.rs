//! What a member was billed, and one bill with its lines and what was paid on it.

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::door::Member;
use super::parts::{Money, Receipt};
use crate::app::App;
use crate::billing::places;
use crate::error::{Error, Problem, Result};

#[derive(FromRow)]
struct Row {
    id: Uuid,
    number: String,
    issued_on: NaiveDate,
    club_id: Uuid,
    what: Option<String>,
    total_minor: i64,
    currency: String,
    state: String,
    due_on: NaiveDate,
    paid_on: Option<NaiveDate>,
}

pub async fn receipts(db: &mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<Receipt>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.id, i.prefix || lpad(i.number::text, 5, '0') AS number, i.issued_on, i.club_id, i.total_minor, i.currency::text AS currency,
           (SELECT string_agg(l.description, ', ' ORDER BY l.position) FROM billing.invoice_line l WHERE l.invoice_id = i.id) AS what,
           CASE WHEN i.credited_minor >= i.total_minor THEN 'refunded' WHEN i.open_minor > 0 THEN 'open' WHEN i.credited_minor > 0 THEN 'part_refunded' ELSE 'paid' END AS state, i.due_on,
           CASE WHEN i.open_minor <= 0 THEN (SELECT max(platform.local(s.created_at, c.zone_moments, c.zone_offsets))::date FROM billing.settlement s WHERE s.invoice_id = i.id AND s.amount_minor > 0) END AS paid_on
         FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id JOIN platform.club c ON c.id = i.club_id
         WHERE a.person_id = $1 AND ($2::uuid IS NULL OR i.id < $2) ORDER BY i.id DESC LIMIT $3",
    )
    .bind(payer)
    .bind(after)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Receipt {
            id: r.id,
            what: r.what.unwrap_or_else(|| r.number.clone()),
            number: r.number,
            date: r.issued_on,
            club_id: r.club_id,
            total: Money { amount_minor: r.total_minor, currency: r.currency },
            state: r.state,
            due_on: r.due_on,
            paid_on: r.paid_on,
        })
        .collect())
}

/// What was billed on one line, with its tax.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberBillLine {
    what: String,
    detail: Option<String>,
    /// The first name of who it is for.
    person: Option<String>,
    amount_minor: i64,
}

/// What was put against a bill. Below zero when it went back.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberBillPart {
    /// `payment`, `credit`, `balance`, `gift_card`, `refund`, `dispute`, `to_credit`, `write_off`, or `taken_off` for a credit note.
    kind: String,
    /// How a payment was made: with a kind of card or account, or `cash`, `check` or `wire`.
    how: Option<String>,
    /// The card or account on file it was paid with.
    label: Option<String>,
    at: DateTime<Utc>,
    amount_minor: i64,
}

/// One rate of tax on a bill.
#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberBillTax {
    name: String,
    /// In millionths, so 88750 is 8.875%.
    rate_ppm: i32,
    tax_minor: i64,
}

/// One bill of the member. It is the receipt as well, once it is paid.
#[derive(Serialize, ToSchema)]
pub struct MemberBill {
    id: Uuid,
    number: String,
    date: NaiveDate,
    due_on: NaiveDate,
    club_id: Uuid,
    club: String,
    time_zone: String,
    currency: String,
    total_minor: i64,
    /// The part of the total that is tax.
    tax_minor: i64,
    /// The same for each rate.
    taxes: Vec<MemberBillTax>,
    /// What is still to be paid.
    open_minor: i64,
    /// The place it is for has ended, and the club has not said yet what is owed. Nothing is to be paid until then.
    undecided: bool,
    lines: Vec<MemberBillLine>,
    /// Oldest first.
    put: Vec<MemberBillPart>,
}

#[derive(FromRow)]
struct Head {
    number: String,
    issued_on: NaiveDate,
    due_on: NaiveDate,
    club_id: Uuid,
    club: String,
    time_zone: String,
    currency: String,
    total_minor: i64,
    tax_minor: i64,
    open_minor: i64,
}

/// One bill, for the member who pays it. What staff wrote about it stays with staff: the reason of a credit note, and a note at a payment.
#[utoipa::path(get, path = "/v1/me/receipts/{id}", operation_id = "readMyReceipt", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = MemberBill), (status = 404, body = Problem)))]
pub async fn bill(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Json<MemberBill>> {
    me.asks("billing")?;
    let mut db = app.pool.acquire().await?;
    let head: Option<Head> = sqlx::query_as(
        "SELECT i.prefix || lpad(i.number::text, 5, '0') AS number, i.issued_on, i.due_on, i.club_id, c.name AS club, c.time_zone, i.currency::text AS currency, i.total_minor, i.tax_minor, i.open_minor
         FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id JOIN platform.club c ON c.id = i.club_id WHERE i.id = $1 AND a.person_id = $2",
    )
    .bind(id)
    .bind(me.id)
    .fetch_optional(&mut *db)
    .await?;
    let h = head.ok_or_else(|| Error::not_found("bill"))?;
    let lines = sqlx::query_as(
        "SELECT l.description AS what, l.detail, p.first_name AS person, l.net_minor + l.tax_minor AS amount_minor
         FROM billing.invoice_line l LEFT JOIN people.person p ON p.id = l.person_id WHERE l.invoice_id = $1 ORDER BY l.position",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let taxes = sqlx::query_as("SELECT name, rate_ppm, tax_minor FROM billing.invoice_tax WHERE invoice_id = $1 AND tax_minor <> 0 ORDER BY position")
        .bind(id)
        .fetch_all(&mut *db)
        .await?;
    let put = sqlx::query_as(
        "SELECT * FROM (
           SELECT s.kind, p.how, m.label, s.created_at AS at, s.amount_minor FROM billing.settlement s
           LEFT JOIN billing.payment p ON p.id = s.source_id LEFT JOIN billing.payment_method m ON m.id = p.method_id WHERE s.invoice_id = $1
           UNION ALL SELECT 'taken_off', NULL, NULL, n.created_at, n.total_minor FROM billing.invoice n WHERE n.credits_id = $1) x ORDER BY x.at, x.kind",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(MemberBill {
        id,
        number: h.number,
        date: h.issued_on,
        due_on: h.due_on,
        club_id: h.club_id,
        club: h.club,
        time_zone: h.time_zone,
        currency: h.currency,
        total_minor: h.total_minor,
        tax_minor: h.tax_minor,
        taxes,
        open_minor: h.open_minor,
        undecided: places::is_undecided(&mut db, id).await?,
        lines,
        put,
    }))
}
