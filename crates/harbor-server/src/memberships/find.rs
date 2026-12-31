//! The lists of what is planned: changes of single memberships, and new prices for everyone on a plan.

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use chrono::NaiveDate;
use harbor_core::money;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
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
pub(crate) const CHANGES: List = List {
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
    Ok(Json(UpcomingList { rows: changes(&mut *app.pool.acquire().await?, &ids).await?, place }))
}

async fn changes(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Upcoming>> {
    let wanted: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, membership_id FROM memberships.membership_change WHERE id = ANY($1) ORDER BY array_position($1, id)")
            .bind(ids)
            .fetch_all(&mut *db)
            .await?;
    told(db, &wanted).await
}

/// What a change is called on its page. One that is not here has a title of its own.
const CALLED: &[(&str, &str)] = &[
    ("freeze", "Freeze"),
    ("unfreeze", "End of freeze"),
    ("free_days", "Free days"),
    ("change_plan", "Plan change"),
    ("price", "Price change"),
    ("transfer_club", "Club move"),
    ("cancel", "Leaving"),
    ("buy_out", "Leaving early"),
    ("extend", "New last day"),
    ("transfer_person", "New holder"),
    ("change_payer", "New payer"),
    ("add_person", "Person joins"),
    ("remove_person", "Person leaves"),
    ("add_addon", "Extra starts"),
    ("end_addon", "Extra ends"),
    ("start_share", "Company pays"),
    ("end_share", "Company stops paying"),
];

/// The planned changes for a file.
pub(crate) async fn changes_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let rows = changes(db, ids).await?.into_iter().map(|c| {
        let e = &c.entry;
        let kind = CALLED.iter().find(|(code, _)| *code == e.kind).map_or(e.title.as_str(), |(_, name)| name);
        Ok(json!({ "person": c.person.as_deref().unwrap_or("Nobody"), "club": c.club, "kind": kind, "text": e.text.trim_end_matches('.'), "on": e.on,
            "why_not": e.why_not, "by": e.by, "reason": e.reason, "plan": e.plan }))
    });
    rows.collect()
}

/// Places spread over the list of planned changes, for moving through it quickly.
#[utoipa::path(get, path = "/v1/membership-changes/marks", operation_id = "markUpcomingChanges", tag = "Memberships", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = CHANGES.read(&mut *app.pool.acquire().await?, &ask, clubs(&caller)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

/// Where a price increase stands, given the day it is at its club. Once its day has come it is no longer only planned.
macro_rules! status {
    ($today:literal) => {
        concat!(
            "CASE WHEN r.state = 'done' THEN CASE WHEN r.effective_on <= ",
            $today,
            " THEN 'in_effect' ELSE 'planned' END
         WHEN r.state = 'scheduling' AND EXISTS (SELECT 1 FROM platform.job_try WHERE kind = 'price_increase' AND job_id = r.id AND given_up_at IS NOT NULL) THEN 'stands_still' ELSE r.state END"
        )
    };
}

pub(crate) const INCREASES: List = List {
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
        Field::new("status", Holds::OneOf(&["draft", "scheduling", "stands_still", "planned", "in_effect"]))
            // The day is worked out once for each club, not for each row.
            .join("LEFT JOIN (SELECT id, platform.today(id) AS today FROM platform.club OFFSET 0) d ON d.id = r.club_id")
            .is(concat!(status!("coalesce(d.today, (SELECT platform.today(NULL)))"), " = ANY({})")),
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
    Ok(Json(ListedIncreases { rows: increased(&mut *app.pool.acquire().await?, &ids).await?, place }))
}

async fn increased(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<ListedIncrease>> {
    let sql = format!(
        "SELECT x.*, {} AS status FROM ({ROWS} WHERE r.id = ANY($1)) x JOIN memberships.price_increase r ON r.id = x.id ORDER BY array_position($1, r.id)",
        status!("platform.today(r.club_id)")
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(ids).fetch_all(db).await?)
}

/// The price increases for a file. Each was made on the day it was at its club, and one for every club on the earliest day at any of them.
pub(crate) async fn increases_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let made: HashMap<Uuid, NaiveDate> = sqlx::query_as(
        "SELECT r.id, min(platform.local(r.created_at, c.zone_moments, c.zone_offsets)::date)
         FROM memberships.price_increase r JOIN platform.club c ON r.club_id IS NULL OR c.id = r.club_id WHERE r.id = ANY($1) GROUP BY r.id",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    let rows = increased(db, ids).await?.into_iter().map(|r| {
        let a = &r.about;
        let sum = a.currency.as_deref().map(|c| format!("{} {c}", money::format(a.amount, c)));
        let how = match (a.how.as_str(), sum) {
            ("percent", _) => format!("{}% more", a.amount as f64 / 100.0),
            ("to", Some(sum)) => format!("To {sum}"),
            (_, Some(sum)) => format!("{sum} more"),
            _ => String::new(),
        };
        Ok(json!({ "plan": a.plan, "club": a.club.as_deref().unwrap_or("Every club"), "how": how, "effective_on": a.effective_on, "status": r.status,
            "members": a.waiting + a.done, "more_minor": a.more_minor, "currency": a.currency, "cadence": a.cadence, "reason": a.reason, "by": a.by,
            "created": made.get(&a.id) }))
    });
    rows.collect()
}

/// Places spread over the list of price increases, for moving through it quickly.
#[utoipa::path(get, path = "/v1/price-increases/marks", operation_id = "markPriceIncreases", tag = "Memberships", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn increase_marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = INCREASES.read(&mut *app.pool.acquire().await?, &ask, seen(&caller)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
