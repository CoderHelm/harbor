//! Finding invoices and credit notes among millions.

use axum::Json;
use axum::extract::State;
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};
use crate::lists::{Adds, Ask, Field, Holds, List, ListMarks, ListPlace};

const STATES: &[&str] = &["open", "overdue", "paid", "credited", "credit_note"];

/// The day the next unpaid part of the invoice `s` has to be paid.
macro_rules! due {
    () => {
        "coalesce((SELECT min(t.due_on) FROM (SELECT t.due_on, p.total_minor, sum(t.amount_minor) OVER (ORDER BY t.position) AS until
            FROM billing.installment_plan p JOIN billing.installment t ON t.plan_id = p.id WHERE p.invoice_id = s.id) t WHERE t.until > t.total_minor - s.open_minor), s.due_on)"
    };
}

/// What is not paid, found through those who owe and not among everything that was ever billed.
const OPEN: &str = concat!(
    "LEFT JOIN (SELECT s.id, s.open_minor, ",
    due!(),
    " AS due FROM billing.owing w JOIN billing.invoice_standing s ON s.account_id = w.account_id
      WHERE w.open_minor > 0 AND s.open_minor > 0 AND ({at}::uuid[] IS NULL OR w.club_id = ANY({at}))) o ON o.id = r.id"
);

/// What is paid has nothing open, and there one asks what it comes to.
fn only_paid(filters: &[String]) -> bool {
    filters.iter().any(|f| f == "status:any:paid")
}

const INVOICES: List = List {
    name: "invoices",
    from: "billing.invoice r {sample}",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    // By who pays, or by the end of the number, which every club counts for itself.
    many: None,
    search: "r.id IN (
        SELECT i.id FROM people.listed p JOIN billing.account a ON a.person_id = p.id JOIN billing.invoice i ON i.account_id = a.id WHERE p.words LIKE {}
        UNION ALL SELECT i.id FROM people.company c JOIN billing.account a ON a.company_id = c.id JOIN billing.invoice i ON i.account_id = a.id WHERE lower(c.name) LIKE {}
        UNION ALL SELECT i.id FROM platform.club c CROSS JOIN unnest(ARRAY['invoice', 'credit_note']) k (kind)
          JOIN billing.invoice i ON i.club_id = c.id AND i.kind = k.kind AND i.number = left(substring({} FROM '([0-9]+)%$'), 18)::bigint
          WHERE lower(i.prefix || lpad(i.number::text, 5, '0')) LIKE {})",
    short: "",
    fields: &[
        Field::new("issued_on", Holds::Day).is("r.issued_on").sort(&["r.issued_on"]),
        Field::new("due_on", Holds::Day).join(OPEN).is("o.due").sort(&["coalesce(o.due, 'infinity')"]),
        Field::new("status", Holds::OneOf(STATES)).join(OPEN).is(
            "('open' = ANY({}) AND o.due >= {today}) OR ('overdue' = ANY({}) AND o.due < {today}) OR ('credit_note' = ANY({}) AND r.kind = 'credit_note')
              OR ('credited' = ANY({}) AND r.kind = 'invoice' AND r.total_minor = (SELECT sum(total_minor) FROM billing.invoice WHERE credits_id = r.id))
              OR ('paid' = ANY({}) AND r.kind = 'invoice' AND o.id IS NULL AND r.total_minor > (SELECT coalesce(sum(total_minor), 0) FROM billing.invoice WHERE credits_id = r.id))",
        ),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("run_id", Holds::Id).is("r.run_id = ANY({})").empty("r.run_id IS NULL"),
        Field::new("open", Holds::Money).join(OPEN).is("coalesce(o.open_minor, 0)").some("o.open_minor > 0").empty("o.open_minor IS NULL").of("CASE WHEN o.open_minor > 0 THEN r.currency END").within("r.currency = {currency}").sort(&["coalesce(o.open_minor, 0)"]),
        Field::new("total", Holds::Money).is("r.total_minor").within("r.currency = {currency}"),
    ],
    usual: "-issued_on",
    sums: &[
        Adds {
            name: "open_minor",
            when: |filters| !only_paid(filters),
            sql: "SELECT s.currency::text, sum(s.open_minor)::bigint FROM billing.owing w JOIN billing.invoice_standing s ON s.account_id = w.account_id
             WHERE w.open_minor > 0 AND s.open_minor > 0 AND s.id IN (SELECT r.id{from}) GROUP BY s.currency",
        },
        Adds {
            name: "total_minor",
            when: only_paid,
            sql: "SELECT x.currency, sum(x.total_minor)::bigint FROM (SELECT r.currency::text AS currency, r.total_minor{from}) x GROUP BY x.currency",
        },
    ],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ListedInvoice {
    pub id: Uuid,
    /// The number as it is printed.
    pub number: String,
    pub club_id: Uuid,
    pub club: String,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// Who it was made out to, as they were called that day.
    pub payer: Option<String>,
    pub issued_on: NaiveDate,
    /// When the next unpaid part has to be paid, or all of it when it is not paid in parts.
    pub due_on: NaiveDate,
    pub total_minor: i64,
    /// What is still to be paid.
    pub open_minor: i64,
    pub currency: String,
    /// For how many days it is overdue. 0 when it is not.
    pub late_days: i64,
    /// `paid`, `open`, `overdue`, `credited` or `credit_note`.
    pub status: String,
}

#[derive(Serialize, ToSchema)]
pub struct ListedInvoices {
    pub rows: Vec<ListedInvoice>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A page of the invoices and credit notes.
#[utoipa::path(get, path = "/v1/invoices/page", operation_id = "pageInvoices", tag = "Billing", params(Ask),
    responses((status = 200, body = ListedInvoices), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedInvoices>> {
    let asked = INVOICES.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("billing.read")?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = sqlx::query_as(concat!(
        "SELECT i.id, i.prefix || lpad(i.number::text, 5, '0') AS number, i.club_id, c.name AS club, i.account_id, a.person_id, a.company_id, i.bill_to ->> 'name' AS payer,
           i.issued_on, coalesce(s.due, i.due_on) AS due_on, i.total_minor, coalesce(s.open_minor, 0) AS open_minor, i.currency::text AS currency,
           CASE WHEN i.kind = 'invoice' AND s.open_minor > 0 THEN greatest(0, $2 - s.due) ELSE 0 END::bigint AS late_days,
           CASE WHEN i.kind = 'credit_note' THEN 'credit_note' WHEN s.credited_minor = i.total_minor THEN 'credited' WHEN s.open_minor = 0 THEN 'paid'
             WHEN s.due < $2 THEN 'overdue' ELSE 'open' END AS status
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN billing.invoice i ON i.id = x.id JOIN platform.club c ON c.id = i.club_id JOIN billing.account a ON a.id = i.account_id
         LEFT JOIN LATERAL (SELECT s.open_minor, s.credited_minor, ",
        due!(),
        " AS due FROM billing.invoice_standing s WHERE s.id = i.id) s ON true ORDER BY x.n"
    ))
    .bind(ids)
    .bind(asked.today())
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ListedInvoices { rows, place }))
}

/// Places spread over the list of invoices, for moving through it quickly.
#[utoipa::path(get, path = "/v1/invoices/marks", operation_id = "markInvoices", tag = "Billing", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = INVOICES.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("billing.read")?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
