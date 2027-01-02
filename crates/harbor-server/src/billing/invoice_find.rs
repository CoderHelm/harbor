//! Finding invoices and credit notes among millions.

use axum::Json;
use axum::extract::State;
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};
use crate::lists::{Adds, Ask, Asked, Field, Holds, List, ListMarks, ListPlace};

const STATES: &[&str] = &["open", "overdue", "paid", "written_off", "credited", "credit_note"];

/// What is not paid by those who owe. A payer whose balance covers it owes nothing.
const OPEN: &str = "LEFT JOIN (SELECT k.id, k.open_minor, k.due_on AS due FROM billing.open_invoice k JOIN billing.owing w ON w.account_id = k.account_id
    WHERE w.open_minor > 0 AND ({at}::uuid[] IS NULL OR k.club_id = ANY({at}))) o ON o.id = r.id";

/// Of an invoice that is open, what is not kept with it.
const WHOLE: &str = "JOIN billing.invoice i ON i.id = r.id";

/// What is paid has nothing open, and there one asks what it comes to.
fn only_paid(filters: &[String]) -> bool {
    filters.iter().any(|f| f == "status:any:paid")
}

/// Whether something can still be open among what these filters find.
fn some_open(filters: &[String]) -> bool {
    !filters.iter().any(|f| ["status:any:paid", "status:any:written_off"].contains(&f.as_str()))
}

/// The columns of the list. Only how the status is found differs.
macro_rules! fields {
    ($status:expr) => {
        &[
            Field::new("issued_on", Holds::Day).is("r.issued_on").sort(&["r.issued_on"]),
            Field::new("due_on", Holds::Day).join(OPEN).is("o.due").sort(&["coalesce(o.due, 'infinity')"]),
            $status,
            Field::new("undecided", Holds::Yes).is("r.id IN (SELECT invoice_id FROM billing.place_end WHERE decided_at IS NULL)"),
            Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
            Field::new("run_id", Holds::Id).is("r.run_id = ANY({})").empty("r.run_id IS NULL"),
            Field::new("open", Holds::Money)
                .join(OPEN)
                .is("coalesce(o.open_minor, 0)")
                .some("o.open_minor > 0")
                .empty("o.open_minor IS NULL")
                .of("CASE WHEN o.open_minor > 0 THEN r.currency END")
                .within("r.currency = {currency}")
                .sort(&["coalesce(o.open_minor, 0)"]),
            Field::new("total", Holds::Money).is("r.total_minor").within("r.currency = {currency}"),
        ]
    };
}

pub(crate) const INVOICES: List = List {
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
    fields: fields!(Field::new("status", Holds::OneOf(STATES)).join(OPEN).is(
        "('open' = ANY({}) AND o.due >= {today}) OR ('overdue' = ANY({}) AND o.due < {today}) OR ('credit_note' = ANY({}) AND r.kind = 'credit_note')
          OR ('credited' = ANY({}) AND r.kind = 'invoice' AND r.total_minor = (SELECT sum(total_minor) FROM billing.invoice WHERE credits_id = r.id))
          OR (r.kind = 'invoice' AND o.id IS NULL AND r.total_minor <> (SELECT coalesce(sum(total_minor), 0) FROM billing.invoice WHERE credits_id = r.id)
            AND (('paid' = ANY({}) AND r.written_off_minor = 0) OR ('written_off' = ANY({}) AND r.written_off_minor > 0)))",
    )),
    usual: "-issued_on",
    sums: &[
        Adds {
            name: "open_minor",
            when: some_open,
            sql: "SELECT s.currency::text, sum(s.open_minor)::bigint FROM (
               SELECT k.currency, k.open_minor FROM billing.open_invoice k JOIN billing.owing w ON w.account_id = k.account_id
               WHERE w.open_minor > 0 AND k.id IN (SELECT r.id{from})) s GROUP BY s.currency",
        },
        Adds {
            name: "total_minor",
            when: only_paid,
            sql: "SELECT x.currency, sum(x.total_minor)::bigint FROM (SELECT r.currency::text AS currency, r.total_minor{from}) x GROUP BY x.currency",
        },
    ],
};

/// The same list where only what is paid is wanted. Each invoice is looked up among what is open, and no day is worked out for that.
/// The invoice is named in WHERE and not in ON, or the database guesses badly how many are found.
const PAID: List = List {
    fields: fields!(Field::new("status", Holds::OneOf(STATES)).is(
        "r.kind = 'invoice' AND r.written_off_minor = 0 AND r.total_minor <> (SELECT coalesce(sum(total_minor), 0) FROM billing.invoice WHERE credits_id = r.id)
          AND NOT EXISTS (SELECT 1 FROM billing.open_invoice k, billing.owing w WHERE k.id = r.id AND w.account_id = r.account_id AND w.open_minor > 0)",
    )),
    ..INVOICES
};

/// And where only what was written off is wanted.
const WRITTEN_OFF: List = List {
    fields: fields!(
        Field::new("status", Holds::OneOf(STATES))
            .is("r.written_off_minor > 0 AND r.total_minor <> (SELECT coalesce(sum(total_minor), 0) FROM billing.invoice WHERE credits_id = r.id)
          AND NOT EXISTS (SELECT 1 FROM billing.open_invoice k, billing.owing w WHERE k.id = r.id AND w.account_id = r.account_id AND w.open_minor > 0)")
    ),
    ..INVOICES
};

/// And where only what is not paid is wanted. Nothing but what is open is read for that, however much was ever billed.
const NOT_PAID: List = List {
    from: "billing.open_invoice r {sample} JOIN billing.owing w ON w.account_id = r.account_id AND w.open_minor > 0",
    fields: &[
        Field::new("issued_on", Holds::Day).is("r.issued_on").sort(&["r.issued_on"]),
        Field::new("due_on", Holds::Day).is("r.due_on").sort(&["r.due_on"]),
        Field::new("status", Holds::OneOf(STATES)).is("('open' = ANY({}) AND r.due_on >= {today}) OR ('overdue' = ANY({}) AND r.due_on < {today})"),
        Field::new("undecided", Holds::Yes).is("r.id IN (SELECT invoice_id FROM billing.place_end WHERE decided_at IS NULL)"),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("run_id", Holds::Id).join(WHOLE).is("i.run_id = ANY({})").empty("i.run_id IS NULL"),
        Field::new("open", Holds::Money).is("r.open_minor").empty("false").of("r.currency").within("r.currency = {currency}").sort(&["r.open_minor"]),
        Field::new("total", Holds::Money).join(WHOLE).is("i.total_minor").within("r.currency = {currency}"),
    ],
    sums: &[Adds {
        name: "open_minor",
        when: |_| true,
        sql: "SELECT x.currency, sum(x.open_minor)::bigint FROM (SELECT r.currency::text AS currency, r.open_minor{from}) x GROUP BY x.currency",
    }],
    ..INVOICES
};

/// Whether one of these filters leaves only what is open or overdue.
fn only_not_paid(filters: &[String]) -> bool {
    filters.iter().filter_map(|f| f.strip_prefix("status:any:")).any(|s| !s.is_empty() && s.split(',').all(|s| ["open", "overdue"].contains(&s.trim())))
}

/// The list that finds the rows of this question the soonest.
pub(crate) fn list(ask: &Ask) -> &'static List {
    if only_not_paid(&ask.filters) {
        return &NOT_PAID;
    }
    match ask.filters.iter().filter(|f| f.starts_with("status:")).map(String::as_str).collect::<Vec<_>>()[..] {
        ["status:any:written_off"] => &WRITTEN_OFF,
        ["status:any:paid"] => &PAID,
        _ => &INVOICES,
    }
}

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
    /// What was paid on it, also with credit or a gift card, and has not gone back. What was written off is not part of it.
    pub paid_minor: i64,
    pub currency: String,
    /// For how many days it is overdue. 0 when it is not.
    pub late_days: i64,
    /// `paid`, `written_off`, `open`, `overdue`, `credited` or `credit_note`. An invoice is `written_off` when nothing is left to pay
    /// on it and at least a part of it was written off.
    pub status: String,
    /// The day a place on it ended, while nobody has decided what happens to the money. Nothing of it is charged automatically until then.
    pub undecided_since: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct ListedInvoices {
    pub rows: Vec<ListedInvoice>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// These rows of the list, in this order.
pub(crate) async fn rows(db: &mut PgConnection, asked: &Asked, ids: &[Uuid]) -> Result<Vec<ListedInvoice>> {
    Ok(sqlx::query_as(
        "SELECT i.id, i.prefix || lpad(i.number::text, 5, '0') AS number, i.club_id, c.name AS club, i.account_id, a.person_id, a.company_id, i.bill_to ->> 'name' AS payer,
           i.issued_on, coalesce(s.due, i.due_on) AS due_on, i.total_minor, coalesce(s.open_minor, 0) AS open_minor, coalesce(s.settled_minor - i.written_off_minor, 0) AS paid_minor, i.currency::text AS currency,
           CASE WHEN i.kind = 'invoice' AND s.open_minor > 0 THEN greatest(0, $2 - s.due) ELSE 0 END::bigint AS late_days,
           CASE WHEN i.kind = 'credit_note' THEN 'credit_note' WHEN s.credited_minor = i.total_minor THEN 'credited'
             WHEN s.open_minor = 0 AND i.written_off_minor > 0 THEN 'written_off' WHEN s.open_minor = 0 THEN 'paid'
             WHEN s.due < $2 THEN 'overdue' ELSE 'open' END AS status,
           (SELECT min(platform.local(e.ended_at, c.zone_moments, c.zone_offsets))::date FROM billing.place_end e WHERE e.invoice_id = i.id AND e.decided_at IS NULL) AS undecided_since
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN billing.invoice i ON i.id = x.id JOIN platform.club c ON c.id = i.club_id JOIN billing.account a ON a.id = i.account_id
         LEFT JOIN LATERAL (SELECT s.open_minor, s.credited_minor, s.settled_minor, billing.next_due(s.id, s.open_minor, s.due_on) AS due FROM billing.invoice_standing s WHERE s.id = i.id) s ON true ORDER BY x.n",
    )
    .bind(ids)
    .bind(asked.today())
    .fetch_all(db)
    .await?)
}

/// A page of the invoices and credit notes.
#[utoipa::path(get, path = "/v1/invoices/page", operation_id = "pageInvoices", tag = "Billing", params(Ask),
    responses((status = 200, body = ListedInvoices), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedInvoices>> {
    let asked = list(&ask).read(&mut *app.pool.acquire().await?, &ask, caller.clubs("billing.read")?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = rows(&mut *app.pool.acquire().await?, &asked, &ids).await?;
    Ok(Json(ListedInvoices { rows, place }))
}

/// Places spread over the list of invoices, for moving through it quickly.
#[utoipa::path(get, path = "/v1/invoices/marks", operation_id = "markInvoices", tag = "Billing", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = list(&ask).read(&mut *app.pool.acquire().await?, &ask, caller.clubs("billing.read")?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
