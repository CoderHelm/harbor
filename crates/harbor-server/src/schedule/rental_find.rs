//! The rentals in a list, for the page of them and for its file.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};

const NEXT: &str = "(SELECT min(starts_at) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now())";

pub(crate) static RENTALS: List = List {
    name: "rental-agreements",
    from: "rentals.agreement r",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    many: None,
    search: "lower(r.title) LIKE {} OR r.number::text LIKE {} OR EXISTS (SELECT 1 FROM people.person WHERE id = r.person_id AND lower(first_name || ' ' || last_name) LIKE {})
       OR EXISTS (SELECT 1 FROM people.company WHERE id = r.company_id AND lower(name) LIKE {})",
    short: "",
    fields: &[
        Field::new("number", Holds::Number).is("r.number").sort(&["r.number::bigint"]),
        Field::new("title", Holds::Text).sort(&["lower(r.title)"]),
        Field::new("state", Holds::OneOf(&["held", "confirmed", "cancelled", "ended"])).is("r.state = ANY({})"),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("next", Holds::Moment)
            .is(NEXT)
            .empty("NOT EXISTS (SELECT 1 FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now())")
            .sort(&["coalesce((SELECT min(starts_at) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now()), 'infinity')"]),
        Field::new("held_until", Holds::Moment).is("r.held_until").sort(&["coalesce(r.held_until, 'infinity')"]),
    ],
    usual: "next",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct RentalAgreementRow {
    pub id: Uuid,
    pub version: i32,
    /// Counted for each club, from 1.
    pub number: i32,
    pub club_id: Uuid,
    pub club: String,
    /// Who rents: a person or a company.
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub renter: String,
    pub title: String,
    pub people: Option<i32>,
    /// `held` until a day, `confirmed`, `cancelled`, or `ended` when nobody confirmed it in time.
    pub state: String,
    /// When a hold ends.
    pub held_until: Option<DateTime<Utc>>,
    /// The same on the club's clock.
    pub held_until_local: Option<String>,
    /// How it is paid. `outside` is outside Harbor, which sends no bill for it.
    pub bills: String,
    /// The next date, on the club's clock.
    pub next_local: Option<String>,
    /// Where the next date is.
    pub next_space: Option<String>,
    /// Dates still to come, and all that were not cancelled.
    pub left: i64,
    pub dates_kept: i64,
}

#[derive(Serialize, ToSchema)]
pub struct RentalAgreementPage {
    pub rows: Vec<RentalAgreementRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

pub(super) const CLOCK: &str = "YYYY-MM-DD\"T\"HH24:MI";

pub(super) async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<RentalAgreementRow>> {
    let sql = format!(
        "SELECT r.id, r.version, r.number, r.club_id, c.name AS club, r.person_id, r.company_id, coalesce(co.name, p.first_name || ' ' || p.last_name) AS renter, r.title, r.people,
           r.state, r.held_until, to_char(platform.local(r.held_until, c.zone_moments, c.zone_offsets), '{CLOCK}') AS held_until_local, r.bills,
           to_char(platform.local(n.starts_at, c.zone_moments, c.zone_offsets), '{CLOCK}') AS next_local, n.space AS next_space,
           (SELECT count(*) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now()) AS \"left\",
           (SELECT count(*) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept') AS dates_kept
         FROM rentals.agreement r JOIN unnest($1::uuid[]) WITH ORDINALITY o (id, n) ON o.id = r.id JOIN platform.club c ON c.id = r.club_id
         LEFT JOIN people.person p ON p.id = r.person_id LEFT JOIN people.company co ON co.id = r.company_id
         LEFT JOIN LATERAL (SELECT d.starts_at, s.name AS space FROM rentals.date d JOIN bookings.space s ON s.id = d.space_id
           WHERE d.agreement_id = r.id AND d.state = 'kept' AND d.ends_at > now() ORDER BY d.starts_at, d.id LIMIT 1) n ON true ORDER BY o.n"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(ids).fetch_all(db).await?)
}

/// The same for a file, where a time stands as the clock of the club shows it.
pub(crate) async fn rows_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let rows = rows(db, ids).await?.into_iter().map(|mut r| {
        for at in [&mut r.held_until_local, &mut r.next_local].into_iter().flatten() {
            *at = at.replace('T', " ");
        }
        Ok(serde_json::to_value(r)?)
    });
    rows.collect()
}

/// A page of the rentals. Only a person can read it, since it names the renters.
#[utoipa::path(get, path = "/v1/rental-agreements/page", operation_id = "pageRentalAgreements", tag = "Schedule", params(Ask),
    responses((status = 200, body = RentalAgreementPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<RentalAgreementPage>> {
    let mine = caller.clubs("schedule.read")?;
    caller.person()?;
    let asked = RENTALS.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(RentalAgreementPage { rows: rows(&mut *app.pool.acquire().await?, &ids).await?, place }))
}

/// Places spread over the list of rentals, for moving through it quickly. Only a person can read them.
#[utoipa::path(get, path = "/v1/rental-agreements/marks", operation_id = "markRentalAgreements", tag = "Schedule", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let mine = caller.clubs("schedule.read")?;
    caller.person()?;
    let asked = RENTALS.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
