//! What a member was billed, and one bill with its lines and what was paid on it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::zone::Zone;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::door::Member;
use super::parts::{Money, Receipt};
use crate::app::App;
use crate::documents::{self, long};
use crate::error::{Error, Problem, Result};
use crate::messages::facts::money;
use crate::pdf::{self, BillPaper, Large, Sum};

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
    /// `payment`, `credit`, `balance`, `gift_card`, `refund`, `refund_owed` for money that was given back and is to be paid again, `dispute` for a payment
    /// the bank took back, `to_credit`, `write_off`, or `taken_off` for a credit note.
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
    /// What it was worked out from.
    base_minor: i64,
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
    Ok(Json(read(&mut db, me.id, id).await?))
}

/// What the page shows of a bill, and what its paper says.
pub async fn read(db: &mut PgConnection, payer: Uuid, id: Uuid) -> Result<MemberBill> {
    let head: Option<Head> = sqlx::query_as(
        "SELECT i.prefix || lpad(i.number::text, 5, '0') AS number, i.issued_on, i.due_on, i.club_id, c.name AS club, c.time_zone, i.currency::text AS currency, i.total_minor, i.tax_minor, i.open_minor
         FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id JOIN platform.club c ON c.id = i.club_id WHERE i.id = $1 AND a.person_id = $2",
    )
    .bind(id)
    .bind(payer)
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
    let taxes =
        sqlx::query_as("SELECT name, rate_ppm, base_minor, tax_minor FROM billing.invoice_tax WHERE invoice_id = $1 AND tax_minor <> 0 ORDER BY position")
            .bind(id)
            .fetch_all(&mut *db)
            .await?;
    let put = sqlx::query_as(
        "SELECT * FROM (
           -- A refund is owed again only where staff said so. One that came out of what the bill had left as credit opens nothing.
           SELECT CASE WHEN s.kind = 'refund' AND NOT r.owes_less AND NOT EXISTS (SELECT 1 FROM billing.settlement k
               WHERE k.invoice_id = s.invoice_id AND k.source_id = s.source_id AND k.kind = 'to_credit' AND k.amount_minor = -s.amount_minor) THEN 'refund_owed' ELSE s.kind END AS kind,
             p.how, m.label, s.created_at AS at, s.amount_minor FROM billing.settlement s
           LEFT JOIN billing.refund r ON r.id = s.source_id LEFT JOIN billing.payment p ON p.id = s.source_id LEFT JOIN billing.payment_method m ON m.id = p.method_id WHERE s.invoice_id = $1
           UNION ALL SELECT 'taken_off', NULL, NULL, n.created_at, n.total_minor FROM billing.invoice n WHERE n.credits_id = $1) x ORDER BY x.at, x.kind",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    Ok(MemberBill {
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
        lines,
        put,
    })
}

/// Who sent the bill and to whom, as it was written on it that day. Only a bill without these has what is true today.
#[derive(FromRow)]
struct Names {
    from_name: String,
    from_address: Option<String>,
    from_tax: Option<String>,
    to_name: String,
    to_address: Option<String>,
    to_tax: Option<String>,
    to_order: Option<String>,
    note: Option<String>,
    period_start: Option<NaiveDate>,
    period_end: Option<NaiveDate>,
}

/// A bill to save: a receipt once it is paid, and the invoice before.
#[utoipa::path(get, path = "/v1/me/receipts/{id}/file", operation_id = "downloadMyReceipt", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "application/pdf"), (status = 404, body = Problem)))]
pub async fn file(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Response> {
    me.asks("billing")?;
    let mut db = app.pool.acquire().await?;
    let (name, bytes) = written(&mut db, me.id, id).await?;
    let mut answer = documents::download(&name, documents::FILES, bytes)?;
    answer.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(answer)
}

/// The paper of a bill and the name of its file.
pub async fn written(db: &mut PgConnection, payer: Uuid, id: Uuid) -> Result<(String, Vec<u8>)> {
    let bill = read(&mut *db, payer, id).await?;
    let names: Names = sqlx::query_as(
        "SELECT CASE WHEN w.sent THEN i.bill_from ->> 'name' ELSE coalesce(s.legal_name, c.name) END AS from_name,
           CASE WHEN w.sent THEN i.bill_from ->> 'address' ELSE s.address END AS from_address,
           CASE WHEN w.sent THEN i.bill_from ->> 'tax_number' ELSE s.tax_number END AS from_tax,
           CASE WHEN w.sent THEN i.bill_from ->> 'note' ELSE s.invoice_note END AS note,
           coalesce(i.bill_to ->> 'name', p.first_name || ' ' || p.last_name) AS to_name, i.bill_to ->> 'address' AS to_address, i.bill_to ->> 'tax_number' AS to_tax,
           i.bill_to ->> 'po_number' AS to_order, i.period_start, i.period_end
         FROM billing.invoice i JOIN platform.club c ON c.id = i.club_id JOIN billing.account a ON a.id = i.account_id JOIN people.person p ON p.id = a.person_id
         LEFT JOIN billing.club_settings s ON s.club_id = i.club_id CROSS JOIN LATERAL (SELECT i.bill_from ->> 'name' IS NOT NULL AS sent) w WHERE i.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let large = Large::read_by(db, Some(payer), Some(bill.club_id)).await?;
    Ok((format!("{}-{}.pdf", bill.title(), bill.number), paper(&bill, names, large, Utc::now())?))
}

impl MemberBill {
    /// What was ever paid on it, whatever became of it later.
    fn paid(&self) -> i64 {
        self.put.iter().filter(|p| PAYS.contains(&p.kind.as_str()) && p.amount_minor > 0).map(|p| p.amount_minor).sum()
    }
    /// What stands above what became of it. A bill that was only taken off never says that it was paid.
    fn heading(&self) -> &'static str {
        match (self.paid() > 0, self.put.iter().any(|p| OFF.contains(&p.kind.as_str()))) {
            (false, true) => "Taken off",
            (true, true) => "Paid and taken off",
            _ => "Paid",
        }
    }
    /// A receipt once something was paid and nothing is open. What is only taken off was never paid.
    fn title(&self) -> &'static str {
        if self.paid() > 0 && self.open_minor <= 0 { "Receipt" } else { "Invoice" }
    }
}

const OFF: [&str; 2] = ["write_off", "taken_off"];
const PAYS: [&str; 4] = ["payment", "credit", "balance", "gift_card"];

/// What a part is called, in the words of the page.
fn said(p: &MemberBillPart) -> String {
    let how = match p.how.as_deref() {
        Some("cash") => Some("Cash"),
        Some("check") => Some("Check"),
        Some("wire") => Some("Bank transfer"),
        _ => None,
    };
    let kind = match p.kind.as_str() {
        "payment" => return p.label.clone().unwrap_or_else(|| how.unwrap_or("Payment").into()),
        "credit" => "Your credit",
        "balance" => "Paid ahead",
        "gift_card" => "Gift card",
        "refund" => "Refund",
        "refund_owed" => "Given back, to pay again",
        "dispute" if p.amount_minor > 0 => "Payment came after all",
        "dispute" => "Payment returned",
        "to_credit" if p.amount_minor > 0 => "Taken from your credit",
        "to_credit" => "Kept as credit",
        "write_off" | "taken_off" => "Taken off by the club",
        _ => "Payment",
    };
    kind.into()
}

/// `8.875%`, from millionths.
fn percent(ppm: i32) -> String {
    let text = format!("{}.{:04}", ppm / 10_000, ppm % 10_000);
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
}

fn paper(b: &MemberBill, n: Names, large: Large, now: DateTime<Utc>) -> Result<Vec<u8>> {
    let zone = Zone::of_club(&b.time_zone);
    let day = |at: DateTime<Utc>| long(at.with_timezone(&zone).date_naive());
    let sum = |minor: i64| money(minor, &b.currency);
    let row = |what: String, small: String, minor: i64, strong: bool| Sum { what, small, sum: sum(minor), strong };
    let tax = |number: Option<String>| number.map(|t| format!("Tax number {t}"));
    let mut facts = vec![("Date".to_string(), long(b.date))];
    if let (Some(from), Some(to)) = (n.period_start, n.period_end) {
        facts.push(("For".into(), format!("{} to {}", long(from), long(to))));
    }
    if b.open_minor > 0 {
        facts.push(("Due".into(), long(b.due_on)));
    }
    let lines = b.lines.iter().map(|l| {
        let small = [l.person.as_ref().map(|p| format!("For {p}")), l.detail.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ");
        row(l.what.clone(), small, l.amount_minor, false)
    });
    let taxes =
        b.taxes.iter().map(|t| row(format!("Includes {}, {} of {}", t.name, percent(t.rate_ppm), sum(t.base_minor)), String::new(), t.tax_minor, false));
    let put = b.put.iter().map(|p| row(said(p), day(p.at), p.amount_minor, false));
    let title = b.title();
    let foot = format!("{title} {}, as it stood on {}", b.number, day(now));
    pdf::write_bill(&BillPaper {
        title,
        number: &b.number,
        from: [Some(n.from_name), n.from_address, tax(n.from_tax)].into_iter().flatten().collect(),
        to: [Some(n.to_name), n.to_address, tax(n.to_tax), n.to_order.map(|o| format!("Order {o}"))].into_iter().flatten().collect(),
        facts,
        lines: lines.collect(),
        sums: [row("Total".into(), String::new(), b.total_minor, true)].into_iter().chain(taxes).collect(),
        put: (b.heading(), put.collect()),
        stands: if b.open_minor > 0 { vec![row("Still to pay".into(), String::new(), b.open_minor, true)] } else { vec![] },
        note: n.note.as_deref().unwrap_or_default(),
        made_at: now,
        foot: &foot,
        large,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bill(total: i64, open: i64, put: &[(&str, i64)]) -> MemberBill {
        let part =
            |(kind, amount_minor): &(&str, i64)| MemberBillPart { kind: kind.to_string(), how: None, label: None, at: Utc::now(), amount_minor: *amount_minor };
        MemberBill {
            id: Uuid::nil(),
            number: "INV-00001".into(),
            date: NaiveDate::default(),
            due_on: NaiveDate::default(),
            club_id: Uuid::nil(),
            club: "Tidewater Harbour".into(),
            time_zone: "America/New_York".into(),
            currency: "USD".into(),
            total_minor: total,
            tax_minor: 0,
            taxes: vec![],
            open_minor: open,
            lines: vec![],
            put: put.iter().map(part).collect(),
        }
    }

    #[test]
    fn a_bill_is_a_receipt_only_when_somebody_paid_it() {
        for (title, heading, total, open, put) in [
            ("Invoice", "Paid", 100, 100, &[][..]),
            ("Invoice", "Paid", 100, 40, &[("payment", 60)]),
            ("Receipt", "Paid", 100, 0, &[("payment", 60), ("payment", 40)]),
            ("Receipt", "Paid", 100, 0, &[("credit", 100)]),
            ("Receipt", "Paid and taken off", 100, 0, &[("payment", 100), ("taken_off", 100), ("refund", -100)]),
            ("Invoice", "Paid", 100, 100, &[("payment", 100), ("refund_owed", -100)]),
            ("Invoice", "Paid", 100, 40, &[("payment", 100), ("refund_owed", -40)]),
            ("Receipt", "Paid and taken off", 100, 0, &[("payment", 100), ("taken_off", 30), ("to_credit", -30)]),
            ("Receipt", "Paid and taken off", 100, 0, &[("payment", 60), ("write_off", 40)]),
            ("Invoice", "Taken off", 100, 0, &[("write_off", 100)]),
            ("Invoice", "Taken off", 100, 0, &[("taken_off", 100)]),
            ("Invoice", "Paid", 100, 100, &[("payment", 100), ("dispute", -100)]),
        ] {
            let b = bill(total, open, put);
            assert_eq!((b.title(), b.heading()), (title, heading), "{put:?}");
        }
    }

    #[test]
    fn a_rate_is_written_without_needless_zeros() {
        assert_eq!([88_750, 200_000, 45_000, 1].map(percent), ["8.875%", "20%", "4.5%", "0.0001%"]);
    }
}
