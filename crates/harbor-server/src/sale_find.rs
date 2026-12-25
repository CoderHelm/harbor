//! Finding what was sold, given back and paid at the desks. Nothing is added up: what a club takes in is not for the desk.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};
use crate::sales::SEES;

const KINDS: &[&str] = &["sale", "return", "payment"];
const METHODS: &[&str] = &["card_terminal", "cash", "on_account", "credit", "gift_card", "check", "wire"];

const SALES: List = List {
    name: "desk/sales",
    from: "desk.sale r {sample}",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    // By the number on the receipt, the member, or what was sold.
    search: "r.id IN (
        SELECT s.id FROM desk.sale s WHERE s.number = left(substring({} FROM '^%([0-9]+)%$'), 18)::bigint
        UNION ALL SELECT s.id FROM people.listed p JOIN desk.sale s ON s.person_id = p.id WHERE p.words LIKE {}
        UNION ALL SELECT l.sale_id FROM desk.item i JOIN desk.sale_line l ON l.item_id = i.id WHERE lower(i.name) LIKE {})",
    short: "",
    fields: &[
        Field::new("created_at", Holds::Moment).is("r.created_at").sort(&["r.created_at"]),
        Field::new("number", Holds::Number).is("r.number").sort(&["r.number"]),
        Field::new("kind", Holds::OneOf(KINDS)).is("r.kind = ANY({})"),
        Field::new("method", Holds::OneOf(METHODS)).is("EXISTS (SELECT 1 FROM desk.sale_payment w WHERE w.sale_id = r.id AND w.method = ANY({}))"),
        Field::new("amount", Holds::Money)
            .is("CASE WHEN r.kind = 'return' THEN -r.total_minor ELSE r.total_minor END")
            .of("r.currency")
            .within("r.currency = {currency}")
            .sort(&["CASE WHEN r.kind = 'return' THEN -r.total_minor ELSE r.total_minor END"]),
        Field::new("by_id", Holds::Id).is("r.actor ->> 'id' = ANY({}::text[])"),
        Field::new("person_id", Holds::Id).is("r.person_id = ANY({})").empty("r.person_id IS NULL"),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
    ],
    usual: "-created_at",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ListedSale {
    pub id: Uuid,
    /// The number on the receipt.
    pub number: i64,
    pub created_at: DateTime<Utc>,
    pub club_id: Uuid,
    pub club: String,
    /// Of the club, so the time can be read as its clock shows it.
    pub time_zone: String,
    /// `sale`, `return` or `payment`.
    pub kind: String,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// The names of the first three lines.
    pub items: Vec<String>,
    /// How many lines it has.
    pub lines: i64,
    /// How it was paid, or given back.
    pub methods: Vec<String>,
    /// Below zero when money was given back.
    pub amount_minor: i64,
    pub currency: String,
    /// Who was at the desk.
    pub by: Option<String>,
    /// Why something was given back.
    pub reason: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ListedSales {
    pub rows: Vec<ListedSale>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// Whoever may not read the billing of these clubs sees what was sold and given back. What members paid toward their
/// balance is with each member.
async fn asked(app: &App, caller: &Caller, mut ask: Ask) -> Result<Asked> {
    let clubs = caller.clubs_of(SEES)?;
    let one = ask.scope.as_deref().and_then(|s| s.strip_prefix("club:")).and_then(|id| id.parse::<Uuid>().ok());
    let bills = match (one, caller.clubs_or_none("billing.read"), &clubs) {
        (_, None, _) => true,
        (Some(club), Some(at), _) => at.contains(&club),
        (None, Some(at), Some(all)) => all.iter().all(|c| at.contains(c)),
        (None, Some(_), None) => false,
    };
    if !bills {
        ask.filters.push("kind:none:payment".into());
    }
    SALES.read(&mut *app.pool.acquire().await?, &ask, clubs).await
}

/// A page of the sales and returns at the desks, and with the right to read billing the payments too.
#[utoipa::path(get, path = "/v1/desk/sales/page", operation_id = "pageSales", tag = "Desk sales", params(Ask),
    responses((status = 200, body = ListedSales), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedSales>> {
    let (ids, place) = asked(&app, &caller, ask).await?.page(&app.pool).await?;
    let rows = sqlx::query_as(
        "SELECT s.id, s.number, s.created_at, s.club_id, c.name AS club, c.time_zone, s.kind, s.person_id, p.first_name || ' ' || p.last_name AS person,
           ARRAY(SELECT l.name FROM desk.sale_line l WHERE l.sale_id = s.id ORDER BY l.id LIMIT 3) AS items,
           (SELECT count(*) FROM desk.sale_line l WHERE l.sale_id = s.id) AS lines,
           ARRAY(SELECT m.name FROM desk.pay_method m WHERE EXISTS (SELECT 1 FROM desk.sale_payment w WHERE w.sale_id = s.id AND w.method = m.code) ORDER BY m.position) AS methods,
           CASE WHEN s.kind = 'return' THEN -s.total_minor ELSE s.total_minor END AS amount_minor, s.currency::text AS currency, s.actor ->> 'name' AS by, s.reason
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN desk.sale s ON s.id = x.id JOIN platform.club c ON c.id = s.club_id
         LEFT JOIN people.person p ON p.id = s.person_id ORDER BY x.n",
    )
    .bind(ids)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ListedSales { rows, place }))
}

/// Places spread over the list of sales, for moving through it quickly.
#[utoipa::path(get, path = "/v1/desk/sales/marks", operation_id = "markSales", tag = "Desk sales", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(asked(&app, &caller, ask).await?.marks(&app.pool).await?))
}
