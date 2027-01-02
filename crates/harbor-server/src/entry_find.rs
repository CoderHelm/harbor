//! Finding who came in, and who did not.

use std::collections::HashMap;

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
use crate::error::{Problem, Result};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};

const ANSWERS: &[&str] = &["in", "anyway", "refused", "not_read", "undone"];
const REASONS: &[&str] = &[
    "ok",
    "booked",
    "photo",
    "owes",
    "unsigned",
    "frozen",
    "ended",
    "no_membership",
    "other_club",
    "not_started",
    "outside_hours",
    "blocked",
    "closed",
    "card_ended",
    "code_old",
    "not_on_list",
    "turned_away",
    "guest",
    "unknown",
    "not_read",
    "without_answer",
    "ask_desk",
    "refused_there",
    "copy_old",
    "not_here_yet",
    "two_people",
];
const HOW: &[&str] = &["code", "card", "no_card", "guest"];

/// The desks and doors, for sorting by their name.
const POINT: &str = "LEFT JOIN access.point pt ON pt.id = r.point_id";

pub(crate) static ENTRIES: List = List {
    name: "desk/entries",
    from: "access.entry r {sample}",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    many: None,
    search: "r.id IN (
        SELECT e.id FROM people.listed p JOIN access.entry e ON e.person_id = p.id WHERE p.words LIKE {}
        UNION ALL SELECT e.id FROM access.guest_pass g JOIN access.entry e ON e.guest_pass_id = g.id WHERE lower(g.name) LIKE {})",
    short: "",
    fields: &[
        Field::new("happened_at", Holds::Moment).is("r.happened_at").sort(&["r.happened_at"]),
        Field::new("answer", Holds::OneOf(ANSWERS)).is(
            "('in' = ANY({}) AND r.let_in AND NOT r.overruled AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = r.id))
              OR ('anyway' = ANY({}) AND r.let_in AND r.overruled AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = r.id))
              OR ('refused' = ANY({}) AND NOT r.let_in AND r.reason <> 'not_read') OR ('not_read' = ANY({}) AND NOT r.let_in AND r.reason = 'not_read')
              OR ('undone' = ANY({}) AND r.let_in AND EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = r.id))",
        ),
        Field::new("reason", Holds::OneOf(REASONS)).is("r.reason = ANY({})"),
        Field::new("how", Holds::OneOf(HOW)).is("r.how = ANY({})"),
        Field::new("point_id", Holds::Id).is("r.point_id = ANY({})").empty("r.point_id IS NULL"),
        Field::new("point", Holds::Text).join(POINT).sort(&["coalesce(lower(pt.name), '')"]),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("person_id", Holds::Id).is("r.person_id = ANY({})"),
        Field::new("offline", Holds::Yes).is("r.offline"),
    ],
    usual: "-happened_at",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ListedEntry {
    pub id: Uuid,
    pub happened_at: DateTime<Utc>,
    pub person_id: Option<Uuid>,
    /// The person or the guest. Empty when nobody knows who it was.
    pub name: Option<String>,
    /// The member number.
    pub number: Option<String>,
    pub club_id: Uuid,
    pub club: String,
    /// Of the club, so the time can be read as its clock shows it.
    pub time_zone: String,
    /// The desk or the door. Empty for entries that name none.
    pub point: Option<String>,
    /// `in`, `anyway` for somebody let in though Harbor said no, `refused`, `not_read`, or `undone` when it was written by mistake.
    pub answer: String,
    /// What Harbor said, such as `owes`. `ok` when they may come in.
    pub reason: String,
    /// The same in words.
    pub words: String,
    /// What the desk wrote about it.
    pub note: Option<String>,
    /// Whose card or name was at the desk, when it was another of the family.
    pub came_with: Option<String>,
    /// `code`, `card`, `no_card` or `guest`.
    pub how: String,
    /// Who was at the desk. Empty when a door decided.
    pub by: Option<String>,
    /// Decided by a door that had lost its link.
    pub offline: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ListedEntries {
    pub rows: Vec<ListedEntry>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A page of who came in and who did not.
#[utoipa::path(get, path = "/v1/desk/entries/page", operation_id = "pageEntries", tag = "Front desk", params(Ask),
    responses((status = 200, body = ListedEntries), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedEntries>> {
    let asked = ENTRIES.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("desk.use")?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = rows(&mut *app.pool.acquire().await?, &ids).await?;
    Ok(Json(ListedEntries { rows, place }))
}

pub(crate) async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<ListedEntry>> {
    Ok(sqlx::query_as(
        "SELECT e.id, e.happened_at, e.person_id, coalesce(p.first_name || ' ' || p.last_name, g.name) AS name, l.number, e.club_id, c.name AS club, c.time_zone, pt.name AS point,
           CASE WHEN u.entry_id IS NOT NULL THEN 'undone' WHEN e.overruled THEN 'anyway' WHEN e.let_in THEN 'in' WHEN e.reason = 'not_read' THEN 'not_read' ELSE 'refused' END AS answer,
           e.reason, e.words, e.note, w.first_name || ' ' || w.last_name AS came_with, e.how, CASE WHEN e.actor ->> 'kind' = 'staff' THEN e.actor ->> 'name' END AS by, e.offline
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN access.entry e ON e.id = x.id JOIN platform.club c ON c.id = e.club_id
         LEFT JOIN people.person p ON p.id = e.person_id LEFT JOIN people.person w ON w.id = e.came_with LEFT JOIN people.listed l ON l.id = e.person_id LEFT JOIN access.guest_pass g ON g.id = e.guest_pass_id
         LEFT JOIN access.point pt ON pt.id = e.point_id LEFT JOIN access.entry_undone u ON u.entry_id = e.id ORDER BY x.n",
    )
    .bind(ids)
    .fetch_all(db)
    .await?)
}

/// The same for a file, where a time stands as the clock of the club showed it.
pub(crate) async fn rows_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let at: HashMap<Uuid, String> = sqlx::query_as(
        "SELECT e.id, to_char(platform.local(e.happened_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD HH24:MI')
         FROM access.entry e JOIN platform.club c ON c.id = e.club_id WHERE e.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    let rows = rows(db, ids).await?.into_iter().map(|e| {
        let at = at.get(&e.id).cloned();
        let point = e.point.clone().unwrap_or_else(|| "Front desk".into());
        let name = e.name.clone().unwrap_or_else(|| if e.answer == "not_read" { "Card not read" } else { "Unknown card" }.into());
        let mut row = serde_json::to_value(e)?;
        row["happened_at"] = at.into();
        row["point"] = point.into();
        row["name"] = name.into();
        Ok(row)
    });
    rows.collect()
}

/// Places spread over the list of who came in, for moving through it quickly.
#[utoipa::path(get, path = "/v1/desk/entries/marks", operation_id = "markEntries", tag = "Front desk", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = ENTRIES.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("desk.use")?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
