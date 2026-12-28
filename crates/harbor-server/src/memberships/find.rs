//! The lists of what is planned: changes of single memberships, and new prices for everyone on a plan.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use super::increases::{IncreaseRow, ROWS, seen};
use super::reading::{Upcoming, told};
use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::companies::SEEN_BY;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};

const KINDS: &[&str] = &[
    "freeze",
    "unfreeze",
    "cancel",
    "buy_out",
    "cool_off",
    "change_plan",
    "transfer_club",
    "transfer_person",
    "change_payer",
    "extend",
    "free_days",
    "price",
    "add_person",
    "remove_person",
    "add_addon",
    "end_addon",
    "start_share",
    "end_share",
];

/// Leaving counts from the day after the last one. People think of the last day, so that is the day it stands under.
const CHANGES: List = List {
    name: "membership-changes",
    from: "(SELECT c.id, c.membership_id, c.kind, m.club_id, c.effective_on - CASE WHEN c.kind IN ('cancel', 'buy_out') AND c.effective_on > m.starts_on THEN 1 ELSE 0 END AS on_day
       FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id WHERE c.state = 'scheduled' AND m.state <> 'ended') r",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    many: None,
    search: "r.membership_id IN (SELECT mp.membership_id FROM people.listed l JOIN memberships.membership_person mp ON mp.person_id = l.id WHERE l.words LIKE {})",
    short: "",
    fields: &[
        Field::new("on", Holds::Day).is("r.on_day").sort(&["r.on_day"]),
        Field::new("kind", Holds::OneOf(KINDS)).is("r.kind = ANY({})"),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("person_id", Holds::Id).is("r.membership_id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = ANY({}))"),
        Field::new("name", Holds::Text)
            .join(
                "LEFT JOIN LATERAL (SELECT l.last_name, l.first_name FROM memberships.membership_person mp JOIN people.listed l ON l.id = mp.person_id
                   WHERE mp.membership_id = r.membership_id ORDER BY mp.role = 'holder' DESC, mp.starts_on DESC LIMIT 1) w ON true",
            )
            .sort(&["coalesce(w.last_name, '')", "coalesce(w.first_name, '')"]),
        Field::new("club", Holds::Text).join("JOIN platform.club c ON c.id = r.club_id").sort(&["lower(c.name)"]),
    ],
    usual: "on",
    sums: &[],
};

#[derive(Serialize, ToSchema)]
pub struct UpcomingList {
    pub rows: Vec<Upcoming>,
    #[serde(flatten)]
    pub place: ListPlace,
}

fn clubs(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    Ok(overlap(caller.clubs("memberships.read")?, caller.clubs_of(SEEN_BY)?))
}

/// A page of the planned changes.
#[utoipa::path(get, path = "/v1/membership-changes/page", operation_id = "pageUpcomingChanges", tag = "Memberships", params(Ask),
    responses((status = 200, body = UpcomingList), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<UpcomingList>> {
    let asked = CHANGES.read(&mut *app.pool.acquire().await?, &ask, clubs(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let mut db = app.pool.acquire().await?;
    let wanted: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, membership_id FROM memberships.membership_change WHERE id = ANY($1) ORDER BY array_position($1, id)")
            .bind(ids)
            .fetch_all(&mut *db)
            .await?;
    Ok(Json(UpcomingList { rows: told(&mut db, &wanted).await?, place }))
}

/// Places spread over the list of planned changes, for moving through it quickly.
#[utoipa::path(get, path = "/v1/membership-changes/marks", operation_id = "markUpcomingChanges", tag = "Memberships", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = CHANGES.read(&mut *app.pool.acquire().await?, &ask, clubs(&caller)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

/// Where a price increase stands. Once its day has come it is no longer only planned.
macro_rules! status {
    () => {
        "CASE WHEN r.state = 'done' THEN CASE WHEN r.effective_on <= platform.today(r.club_id) THEN 'in_effect' ELSE 'planned' END
         WHEN r.state = 'scheduling' AND EXISTS (SELECT 1 FROM platform.job_try WHERE kind = 'price_increase' AND job_id = r.id AND given_up_at IS NOT NULL) THEN 'stands_still' ELSE r.state END"
    };
}

const INCREASES: List = List {
    name: "price-increases",
    from: "(SELECT * FROM memberships.price_increase WHERE state <> 'dropped') r JOIN catalog.plan p ON p.id = r.plan_id LEFT JOIN platform.club c ON c.id = r.club_id",
    // One for every club is there only for those who look after them all.
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({}) OR r.club_id IS NULL",
    many: None,
    search: "lower(concat_ws(' ', p.name, c.name, r.reason)) LIKE {}",
    short: "",
    fields: &[
        Field::new("created", Holds::Moment).is("r.created_at").sort(&["r.created_at"]),
        Field::new("name", Holds::Text).sort(&["lower(p.name)"]),
        Field::new("club", Holds::Text).sort(&["coalesce(lower(c.name), '')"]),
        Field::new("effective_on", Holds::Day).is("r.effective_on").sort(&["r.effective_on"]),
        Field::new("status", Holds::OneOf(&["draft", "scheduling", "stands_still", "planned", "in_effect"])).is(concat!(status!(), " = ANY({})")),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})").empty("r.club_id IS NULL"),
        Field::new("plan_id", Holds::Id).is("r.plan_id = ANY({})"),
    ],
    usual: "-created",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ListedIncrease {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub about: IncreaseRow,
    /// `draft`, `scheduling`, `stands_still` until a person goes on with it, `planned`, or `in_effect` from its day on.
    pub status: String,
}

#[derive(Serialize, ToSchema)]
pub struct ListedIncreases {
    pub rows: Vec<ListedIncrease>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A page of the price increases.
#[utoipa::path(get, path = "/v1/price-increases/page", operation_id = "pagePriceIncreases", tag = "Memberships", params(Ask),
    responses((status = 200, body = ListedIncreases), (status = 422, body = Problem)))]
pub async fn increases(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedIncreases>> {
    let asked = INCREASES.read(&mut *app.pool.acquire().await?, &ask, seen(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let sql = format!(
        "SELECT x.*, {} AS status FROM ({ROWS} WHERE r.id = ANY($1)) x JOIN memberships.price_increase r ON r.id = x.id ORDER BY array_position($1, r.id)",
        status!()
    );
    Ok(Json(ListedIncreases { rows: sqlx::query_as(crate::db::fixed(sql)).bind(ids).fetch_all(&app.pool).await?, place }))
}

/// Places spread over the list of price increases, for moving through it quickly.
#[utoipa::path(get, path = "/v1/price-increases/marks", operation_id = "markPriceIncreases", tag = "Memberships", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn increase_marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = INCREASES.read(&mut *app.pool.acquire().await?, &ask, seen(&caller)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
