//! The list of companies, with what was agreed and for how many people.

use axum::Json;
use axum::extract::State;
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::companies::SEEN_BY;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};
use crate::people_find::looked_after_by;

/// The agreements that hold on a day or are still to begin, together for each company.
macro_rules! agreed {
    ($today:literal) => {
        concat!(
            "(SELECT company_id, bool_or(starts_on <= ",
            $today,
            ") AS now, max(coalesce(ends_on, 'infinity')) AS until, min(starts_on) AS starts_on FROM people.company_agreement WHERE ends_on IS NULL OR ends_on >= ",
            $today,
            " GROUP BY company_id)"
        )
    };
}
/// The people on the list of each company, for the clubs that are asked about.
macro_rules! people {
    ($clubs:literal) => {
        concat!(
            "(SELECT company_id, count(*) AS n FROM people.company_employee WHERE left_on IS NULL AND (",
            $clubs,
            "::uuid[] IS NULL OR person_id IN (SELECT r.id FROM people.listed r WHERE cardinality(r.company_ids) > 0 AND ",
            looked_after_by!($clubs),
            ")) GROUP BY company_id)"
        )
    };
}
/// The memberships each company helps to pay for on a day.
macro_rules! shares {
    ($clubs:literal, $today:literal) => {
        concat!(
            "(SELECT s.company_id, count(*) AS n FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id
               WHERE m.state <> 'ended' AND s.starts_on <= ",
            $today,
            " AND (s.ends_on IS NULL OR s.ends_on >= ",
            $today,
            ") AND (",
            $clubs,
            "::uuid[] IS NULL OR m.club_id = ANY(",
            $clubs,
            ")) GROUP BY s.company_id)"
        )
    };
}

const AGREED: &str = concat!("LEFT JOIN ", agreed!("{today}"), " g ON g.company_id = r.id");

pub(crate) const COMPANIES: List = List {
    name: "companies",
    from: "people.company r",
    // A company belongs to no club. Its people and memberships are counted for the clubs of whoever asks.
    mine: "true",
    at: "true",
    many: None,
    search: "lower(concat_ws(' ', r.name, r.contact_name, r.contact_email)) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("agreement", Holds::OneOf(&["current", "ends_soon", "starts", "none"]))
            .join(AGREED)
            .is("('current' = ANY({}) AND g.now AND g.until > {today} + 60) OR ('ends_soon' = ANY({}) AND g.now AND g.until <= {today} + 60)
              OR ('starts' = ANY({}) AND NOT g.now) OR ('none' = ANY({}) AND g.company_id IS NULL)"),
        Field::new("until", Holds::Day)
            .join(AGREED)
            .is("nullif(g.until, 'infinity')")
            .empty("coalesce(g.until, 'infinity') = 'infinity'")
            .sort(&["coalesce(g.until, 'infinity')"]),
        Field::new("people", Holds::Number)
            .join(concat!("LEFT JOIN ", people!("{at}"), " e ON e.company_id = r.id"))
            .is("coalesce(e.n, 0)")
            .sort(&["coalesce(e.n, 0)"]),
        Field::new("memberships", Holds::Number)
            .join(concat!("LEFT JOIN ", shares!("{at}", "{today}"), " s ON s.company_id = r.id"))
            .is("coalesce(s.n, 0)")
            .sort(&["coalesce(s.n, 0)"]),
    ],
    usual: "name",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ListedCompany {
    pub id: Uuid,
    pub name: String,
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
    /// `current`, `ends_soon` when the last agreement ends in the next 60 days, `starts` when the first is still to begin, or `none`.
    pub agreement: String,
    /// When the last agreement ends. Null when there is none, or it has no end.
    pub until: Option<NaiveDate>,
    /// When the first agreement begins, while none holds yet.
    pub starts_on: Option<NaiveDate>,
    /// People on its list now.
    pub people: i64,
    /// Memberships it helps to pay for today.
    pub memberships: i64,
}

#[derive(Serialize, ToSchema)]
pub struct CompanyPage {
    pub rows: Vec<ListedCompany>,
    #[serde(flatten)]
    pub place: ListPlace,
}

fn clubs(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    Ok(overlap(caller.clubs("people.read")?, caller.clubs_of(SEEN_BY)?))
}

/// A page of the companies.
#[utoipa::path(get, path = "/v1/companies/page", operation_id = "pageCompanies", tag = "Companies", params(Ask),
    responses((status = 200, body = CompanyPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<CompanyPage>> {
    let asked = COMPANIES.read(&mut *app.pool.acquire().await?, &ask, clubs(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = rows(&mut *app.pool.acquire().await?, &asked, &ids).await?;
    Ok(Json(CompanyPage { rows, place }))
}

pub(crate) async fn rows(db: &mut PgConnection, asked: &Asked, ids: &[Uuid]) -> Result<Vec<ListedCompany>> {
    let sql = concat!(
        "SELECT r.id, r.name, r.contact_name, r.contact_email, coalesce(e.n, 0) AS people, coalesce(s.n, 0) AS memberships, nullif(g.until, 'infinity') AS until,
           CASE WHEN g.now THEN NULL ELSE g.starts_on END AS starts_on,
           CASE WHEN g.company_id IS NULL THEN 'none' WHEN NOT g.now THEN 'starts' WHEN g.until <= $3 + 60 THEN 'ends_soon' ELSE 'current' END AS agreement
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN people.company r ON r.id = x.id LEFT JOIN ",
        agreed!("$3"),
        " g ON g.company_id = r.id LEFT JOIN ",
        people!("$2"),
        " e ON e.company_id = r.id LEFT JOIN ",
        shares!("$2", "$3"),
        " s ON s.company_id = r.id ORDER BY x.n"
    );
    Ok(sqlx::query_as(sql).bind(ids).bind(asked.clubs()).bind(asked.today()).fetch_all(db).await?)
}

/// Places spread over the list of companies, for moving through it quickly.
#[utoipa::path(get, path = "/v1/companies/marks", operation_id = "markCompanies", tag = "Companies", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = COMPANIES.read(&mut *app.pool.acquire().await?, &ask, clubs(&caller)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
