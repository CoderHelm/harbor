//! The records of the catalog as lists that can be searched, sorted and filtered, and the hours of every club.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use harbor_core::content::Values;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{by_code, drafts, ids_in, kind_of, names, read::summary};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};
use crate::list_kinds::covers;
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};

/// Every record with the words it has now, or will have when its day or its first publication comes. What is sold has the
/// price of the club when one club is asked for, and else the one that counts at most clubs.
const RECORDS_FROM: &str = "(WITH version AS MATERIALIZED (SELECT * FROM catalog.standing_version),
          now AS (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on IS NULL OR starts_on <= {today} ORDER BY item_id, starts_on DESC NULLS LAST, number DESC),
          coming AS (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on > {today} ORDER BY item_id, starts_on, number DESC),
          latest AS (SELECT DISTINCT ON (item_id) * FROM catalog.version ORDER BY item_id, number DESC),
          record AS MATERIALIZED (
            SELECT i.id, i.kind, k.definition ->> 'title_from' AS title_from, b.body, b.body ->> 'name' AS called,
              ARRAY(SELECT c::uuid FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(b.body -> 'clubs') = 'array' THEN b.body -> 'clubs' ELSE '[]' END) c) AS clubs,
              CASE WHEN x.version_id IS NOT NULL THEN 'not_applied' WHEN NOT l.retires THEN 'live' WHEN NOT f.retires THEN 'later' WHEN d.item_id IS NOT NULL THEN 'draft' ELSE 'gone' END AS state,
              CASE WHEN d.item_id IS NULL THEN NULL WHEN a.approved THEN 'approved' WHEN NOT a.approved THEN 'sent_back' WHEN d.asked ->> 'draft_version' = d.version::text THEN 'asked' ELSE 'writing' END AS draft,
              greatest(d.updated_at, g.published_at) AS changed_at, CASE WHEN d.item_id IS NOT NULL THEN d.writers -> -1 ->> 'name' ELSE g.published_by ->> 'name' END AS changed_by,
              f.starts_on AS comes_on, CASE WHEN NOT f.retires THEN f.body END AS comes
            FROM catalog.item i JOIN catalog.kind k ON k.code = i.kind LEFT JOIN now l ON l.item_id = i.id LEFT JOIN coming f ON f.item_id = i.id
              LEFT JOIN latest g ON g.item_id = i.id LEFT JOIN catalog.not_applied x ON x.version_id = g.id LEFT JOIN catalog.draft d ON d.item_id = i.id
              LEFT JOIN LATERAL (SELECT x.approved FROM catalog.approval x WHERE x.item_id = d.item_id AND x.draft_version = d.version AND x.created_at >= d.created_at ORDER BY x.created_at DESC LIMIT 1) a ON true
              CROSS JOIN LATERAL (SELECT CASE WHEN NOT l.retires THEN l.body ELSE coalesce(d.body, f.body, g.body) END AS body) b
            WHERE b.body IS NOT NULL),
          titled AS (SELECT t.id, string_agg(coalesce(p.called, x.said), ', ' ORDER BY x.n) AS name
            FROM record t CROSS JOIN LATERAL jsonb_array_elements_text(CASE jsonb_typeof(t.body -> t.title_from) WHEN 'array' THEN t.body -> t.title_from WHEN 'string' THEN jsonb_build_array(t.body -> t.title_from) ELSE '[]' END)
              WITH ORDINALITY x (said, n) LEFT JOIN record p ON p.id::text = x.said GROUP BY t.id),
          asked AS MATERIALIZED (SELECT v.item_id, v.clubs, b.* FROM now v CROSS JOIN LATERAL jsonb_to_record(v.body) AS b (product jsonb, amount jsonb, starts_on date, ends_on date)
            WHERE v.kind = 'price' AND NOT v.retires),
          price AS (
            SELECT DISTINCT ON (x) x::uuid AS sold, v.item_id, v.amount
            FROM asked v CROSS JOIN LATERAL jsonb_array_elements_text(CASE jsonb_typeof(v.product) WHEN 'array' THEN v.product ELSE jsonb_build_array(v.product) END) x
            WHERE coalesce(v.starts_on <= {today}, true) AND coalesce(v.ends_on >= {today}, true)
              AND ({currency}::text IS NULL OR v.amount ->> 'currency' = {currency}) AND ({at}::uuid[] IS NULL OR cardinality(v.clubs) = 0 OR v.clubs && {at})
            ORDER BY x, (v.starts_on IS NOT NULL OR v.ends_on IS NOT NULL) DESC,
              CASE WHEN cardinality({at}::uuid[]) = 1 THEN cardinality(v.clubs) > 0 ELSE cardinality(v.clubs) = 0 END DESC, cardinality(v.clubs) DESC, (v.amount ->> 'amount_minor')::bigint, v.item_id),
          counted AS MATERIALIZED (SELECT plan_id, currency::text AS currency, sum(members)::bigint AS members, sum(month_minor)::bigint AS billed FROM catalog.plan_counts({today})
            WHERE ({at}::uuid[] IS NULL OR club_id = ANY({at})) AND ({currency}::text IS NULL OR currency = {currency}) GROUP BY plan_id, 2)
        SELECT t.id, t.kind, t.body, t.clubs, t.state, t.draft, t.changed_at, t.changed_by, coalesce(n.name, '') AS name,
          CASE cardinality(t.clubs) WHEN 0 THEN 'All clubs' WHEN 1 THEN coalesce(c.name, 'No club') ELSE cardinality(t.clubs) || ' clubs' END AS place,
          (m.amount ->> 'amount_minor')::bigint AS amount_minor, coalesce(m.amount ->> 'currency', w.currency) AS currency, CASE WHEN 'plan' IN (t.kind, o.kind) THEN coalesce(t.body ->> 'billing_cadence', o.body ->> 'billing_cadence', 'monthly') END AS every,
          CASE WHEN t.kind IN ('price', 'offer') THEN (t.body ->> 'starts_on')::date END AS starts_on, CASE WHEN t.kind IN ('price', 'offer') THEN (t.body ->> 'ends_on')::date END AS ends_on,
          coalesce(w.members, 0) AS members, coalesce(b.billed, 0) AS billed, CASE WHEN t.kind = 'price' THEN t.comes_on ELSE z.starts_on END AS changes_on,
          (CASE WHEN t.kind = 'price' THEN t.comes WHEN NOT z.retires THEN z.body END -> 'amount' ->> 'amount_minor')::bigint AS next_minor
        FROM record t LEFT JOIN titled n ON n.id = t.id LEFT JOIN platform.club c ON cardinality(t.clubs) = 1 AND c.id = t.clubs[1]
          LEFT JOIN price p ON p.sold = t.id
          LEFT JOIN record o ON t.kind = 'price' AND o.id::text = coalesce(t.body -> 'product' ->> 0, t.body ->> 'product')
          CROSS JOIN LATERAL (SELECT CASE WHEN t.kind = 'price' THEN t.body -> 'amount' ELSE p.amount END AS amount) m
          LEFT JOIN coming z ON z.item_id = p.item_id
          LEFT JOIN (SELECT plan_id, sum(members)::bigint AS members, (array_agg(currency ORDER BY members DESC, currency))[1] AS currency FROM counted GROUP BY plan_id) w ON w.plan_id = t.id
          LEFT JOIN counted b ON b.plan_id = t.id AND b.currency = coalesce(m.amount ->> 'currency', w.currency)
        WHERE {currency}::text IS NULL OR t.kind <> 'price' OR coalesce(m.amount ->> 'currency' = {currency}, true)) r";

const AT: &str = "cardinality(r.clubs) = 0 OR r.clubs && {}";
pub(crate) static RECORDS: List = List {
    name: "content",
    from: RECORDS_FROM,
    mine: AT,
    at: AT,
    many: None,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new(
            "kind",
            Holds::OneOf(&[
                "plan",
                "pack",
                "service",
                "fee",
                "retail",
                "price",
                "offer",
                "entitlement",
                "freeze_policy",
                "cancel_policy",
                "plan_change",
                "exception_rule",
                "freeze_kind",
                "reason",
                "debt_policy",
                "booking_policy",
                "account_map",
                "document",
                "form",
                "requirement",
                "message",
                "club_details",
            ]),
        )
        .is("r.kind = ANY({})")
        .sort(&["r.kind"]),
        Field::new("state", Holds::OneOf(&["live", "later", "draft", "not_applied", "gone"])).is("r.state = ANY({})").sort(&["r.state"]),
        Field::new("draft", Holds::OneOf(&["writing", "asked", "sent_back", "approved"])).is("r.draft = ANY({})").empty("r.draft IS NULL"),
        Field::new("club_id", Holds::Id).is(AT),
        // What is for every club stands above what is for some of them.
        Field::new("club", Holds::Text).sort(&["CASE WHEN cardinality(r.clubs) = 0 THEN '' ELSE lower(r.place) END"]),
        Field::new("price", Holds::Money)
            .is("r.amount_minor")
            .empty("r.amount_minor IS NULL")
            .of("CASE WHEN r.amount_minor IS NOT NULL THEN r.currency END")
            .sort(&["coalesce(r.amount_minor, -1)"]),
        Field::new("members", Holds::Number).is("r.members").sort(&["r.members"]),
        Field::new("billed", Holds::Money).is("r.billed").of("CASE WHEN r.billed > 0 THEN r.currency END").sort(&["r.billed"]),
        Field::new("starts_on", Holds::Day).is("r.starts_on").empty("r.starts_on IS NULL").sort(&["coalesce(r.starts_on, '-infinity')"]),
        Field::new("ends_on", Holds::Day).is("r.ends_on").empty("r.ends_on IS NULL").sort(&["coalesce(r.ends_on, '-infinity')"]),
        Field::new("changes_on", Holds::Day).is("r.changes_on").empty("r.changes_on IS NULL").sort(&["coalesce(r.changes_on, '-infinity')"]),
        Field::new("changed_at", Holds::Moment).is("r.changed_at").sort(&["r.changed_at"]),
    ],
    usual: "name",
    sums: &[],
};

#[derive(FromRow)]
struct Found {
    id: Uuid,
    kind: String,
    #[sqlx(json)]
    body: Values,
    name: String,
    place: String,
    state: String,
    draft: Option<String>,
    amount_minor: Option<i64>,
    currency: Option<String>,
    every: Option<String>,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
    members: i64,
    billed: i64,
    changes_on: Option<NaiveDate>,
    next_minor: Option<i64>,
    changed_at: DateTime<Utc>,
    changed_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct RecordRow {
    pub id: Uuid,
    pub kind: String,
    /// For a price or a signature rule, what it is about.
    pub name: String,
    /// What tells it from the next one, in words, beside its clubs.
    pub summary: Vec<String>,
    /// The club it is for, or how many there are.
    #[serde(rename = "where")]
    pub place: String,
    /// `live`, `later` when its day has not come, `draft` when it was never published, `not_applied` when it was
    /// published before Harbor followed it, or `gone`.
    pub state: String,
    /// How far its draft is: `writing`, `asked`, `sent_back` or `approved`. Null without one.
    pub draft: Option<String>,
    /// The amount of a price, or what a product costs where you look.
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
    /// `monthly`, `yearly` or `once`, for a plan and its prices.
    pub every: Option<String>,
    /// The first and the last day of a price or a discount.
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    /// Memberships on a plan today, frozen ones included. Null for whoever may not see members at these clubs.
    pub members: Option<i64>,
    /// What they are billed a month, in `currency`. Null for whoever may not read bills at these clubs.
    pub billed_minor: Option<i64>,
    /// The day its price becomes `next_minor`. Without an amount the price ends.
    pub changes_on: Option<NaiveDate>,
    pub next_minor: Option<i64>,
    pub changed_at: DateTime<Utc>,
    pub changed_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct RecordPage {
    pub rows: Vec<RecordRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// Reads the question. Who may not see the members or what they are billed cannot ask about it either.
async fn ask(app: &App, caller: &Caller, ask: &Ask) -> Result<Asked> {
    let asked = RECORDS.read(&mut *app.pool.acquire().await?, ask, drafts(caller)?).await?;
    let clubs = asked.clubs().map(Vec::as_slice);
    let (people, bills) = (covers(caller, "people.read", clubs), covers(caller, "billing.read", clubs));
    for (field, may, words) in [("members", people, "How many members there are"), ("billed", bills, "What is billed")] {
        let about = ask.filters.iter().any(|w| w.starts_with(&format!("{field}:")))
            || ask.sort.as_deref().is_some_and(|s| s.split(',').any(|s| s.trim().trim_start_matches('-') == field));
        if about && !may {
            return Err(Error::invalid("where", format!("{words} can be asked for by whoever may see that at these clubs.")));
        }
    }
    Ok(asked)
}

/// These rows of the list of records, in this order, with as much as the caller may know.
pub(crate) async fn record_rows(db: &mut PgConnection, caller: &Caller, asked: &Asked, ids: &[Uuid]) -> Result<Vec<RecordRow>> {
    let clubs = asked.clubs().map(Vec::as_slice);
    let (people, bills) = (covers(caller, "people.read", clubs), covers(caller, "billing.read", clubs));
    let found: Vec<Found> = asked.read(&mut *db, "r.*", ids).await?;
    let kinds = by_code(db).await?;
    let known = names(db, &found.iter().flat_map(|r| ids_in(&r.body)).collect::<Vec<_>>()).await?;
    found
        .into_iter()
        .map(|r| {
            let kind = kind_of(&kinds, &r.kind)?;
            // The clubs have a place of their own.
            let mut said = kind.clone();
            said.summary_from.retain(|f| f != "clubs");
            let summary = summary(&said, &r.body, &known);
            let plan = r.kind == "plan";
            Ok(RecordRow {
                id: r.id,
                kind: r.kind,
                name: r.name,
                summary,
                place: r.place,
                state: r.state,
                draft: r.draft,
                amount_minor: r.amount_minor,
                currency: r.currency,
                every: r.every,
                starts_on: r.starts_on,
                ends_on: r.ends_on,
                members: (plan && people).then_some(r.members),
                billed_minor: (plan && bills).then_some(r.billed),
                changes_on: r.changes_on,
                next_minor: r.next_minor,
                changed_at: r.changed_at,
                changed_by: r.changed_by,
            })
        })
        .collect()
}

/// A page of the records, each kind with what is said about it.
#[utoipa::path(get, path = "/v1/content/page", operation_id = "pageContent", tag = "Content", params(Ask),
    responses((status = 200, body = RecordPage), (status = 422, body = Problem)))]
pub async fn page_records(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<RecordPage>> {
    let asked = ask(&app, &caller, &question).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(RecordPage { rows: record_rows(&mut *app.pool.acquire().await?, &caller, &asked, &ids).await?, place }))
}

/// Places spread over the list of records, for moving through it quickly.
#[utoipa::path(get, path = "/v1/content/marks", operation_id = "markContent", tag = "Content", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn mark_records(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(ask(&app, &caller, &question).await?.marks(&app.pool).await?))
}

/// Every open club with the record that says its hours, if there is one. A record can be for several clubs.
const HOURS_FROM: &str = "(WITH now AS (SELECT DISTINCT ON (item_id) * FROM catalog.standing_version WHERE kind = 'club_details' AND (starts_on IS NULL OR starts_on <= {today}) ORDER BY item_id, starts_on DESC NULLS LAST, number DESC),
          said AS MATERIALIZED (
            SELECT i.id, v.body, d.item_id IS NOT NULL AS draft, greatest(d.updated_at, g.published_at) AS changed_at,
              CASE WHEN d.item_id IS NOT NULL THEN d.writers -> -1 ->> 'name' ELSE g.published_by ->> 'name' END AS changed_by,
              CASE WHEN v.id IS NOT NULL THEN v.clubs ELSE ARRAY(SELECT c::uuid FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(d.body -> 'clubs') = 'array' THEN d.body -> 'clubs' ELSE '[]' END) c) END AS clubs
            FROM catalog.item i LEFT JOIN now v ON v.item_id = i.id AND NOT v.retires LEFT JOIN catalog.draft d ON d.item_id = i.id
              LEFT JOIN LATERAL (SELECT x.published_at, x.published_by FROM catalog.version x WHERE x.item_id = i.id ORDER BY x.number DESC LIMIT 1) g ON true
            WHERE i.kind = 'club_details' AND (v.id IS NOT NULL OR d.item_id IS NOT NULL))
        SELECT c.id, c.name, t.day, s.id AS item_id, s.body, coalesce(s.draft, false) AS draft, s.changed_at, s.changed_by, ARRAY[c.id] AS clubs,
          (SELECT min((o ->> 'on')::date) FROM jsonb_array_elements(CASE WHEN jsonb_typeof(s.body -> 'other_days') = 'array' THEN s.body -> 'other_days' ELSE '[]' END) o WHERE (o ->> 'on')::date > t.day) AS next_on
        FROM platform.club c CROSS JOIN LATERAL (SELECT platform.local(now(), c.zone_moments, c.zone_offsets)::date AS day) t
          LEFT JOIN LATERAL (SELECT * FROM said WHERE cardinality(said.clubs) = 0 OR c.id = ANY (said.clubs) ORDER BY said.body IS NULL, said.id LIMIT 1) s ON true
        WHERE c.state <> 'closed') r";

pub(crate) static HOURS: List = List {
    name: "club-hours",
    from: HOURS_FROM,
    mine: "r.id = ANY({})",
    at: "r.id = ANY({})",
    many: None,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("club_id", Holds::Id).is("r.id = ANY({})"),
        Field::new("set", Holds::Yes).is("r.item_id IS NOT NULL"),
        Field::new("next_on", Holds::Day).is("r.next_on").empty("r.next_on IS NULL").sort(&["coalesce(r.next_on, 'infinity')"]),
        Field::new("changed_at", Holds::Moment).is("r.changed_at").sort(&["coalesce(r.changed_at, '-infinity')"]),
    ],
    usual: "name",
    sums: &[],
};

/// From when to when a club is open, such as 06:00 and 22:00.
#[derive(Serialize, ToSchema, Debug, PartialEq, Eq)]
pub struct OpenFor {
    pub opens: String,
    pub closes: String,
}

/// The days of the week on which these hours count.
#[derive(Serialize, ToSchema, Debug, PartialEq, Eq)]
pub struct WeekHours {
    /// `mon` to `sun`.
    pub days: Vec<String>,
    #[serde(flatten)]
    pub hours: OpenFor,
    /// The part of the club they are for. Null for the whole club.
    pub area: Option<String>,
}

/// A day on which other hours count, such as a holiday.
#[derive(Serialize, ToSchema)]
pub struct OtherDay {
    pub on: NaiveDate,
    /// Null when the club is closed that day.
    pub hours: Option<OpenFor>,
    pub why: Option<String>,
}

#[derive(FromRow)]
struct Kept {
    id: Uuid,
    name: String,
    day: NaiveDate,
    item_id: Option<Uuid>,
    #[sqlx(json(nullable))]
    body: Option<Values>,
    draft: bool,
    changed_at: Option<DateTime<Utc>>,
    changed_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ClubHoursRow {
    /// The club.
    pub id: Uuid,
    pub name: String,
    /// The record its hours are in. Null while nobody wrote them.
    pub item_id: Option<Uuid>,
    /// Whether they were published.
    pub live: bool,
    /// Whether there is a draft of them.
    pub draft: bool,
    /// When the whole club is open today, by its own clock. Empty when it is closed.
    pub today: Vec<OpenFor>,
    /// When it is open in an ordinary week, a part of it such as the pool included.
    pub week: Vec<WeekHours>,
    /// Every day ahead on which other hours count, the next one first.
    pub ahead: Vec<OtherDay>,
    pub phone: Option<String>,
    pub changed_at: Option<DateTime<Utc>>,
    pub changed_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ClubHoursPage {
    pub rows: Vec<ClubHoursRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

fn text(values: &Values, field: &str) -> Option<String> {
    values.get(field)?.as_str().filter(|t| !t.is_empty()).map(String::from)
}
fn lines<'a>(values: &'a Values, field: &str) -> impl Iterator<Item = &'a Values> {
    values.get(field).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_object())
}
fn open_for(line: &Values) -> Option<OpenFor> {
    Some(OpenFor { opens: text(line, "opens")?, closes: text(line, "closes")? })
}
fn other_days(body: &Values) -> impl Iterator<Item = OtherDay> {
    lines(body, "other_days").filter_map(|line| {
        let closed = line.get("closed").and_then(|c| c.as_bool()).unwrap_or(false);
        Some(OtherDay { on: text(line, "on")?.parse().ok()?, hours: open_for(line).filter(|_| !closed), why: text(line, "why") })
    })
}
fn ahead(body: &Values, today: NaiveDate) -> Vec<OtherDay> {
    let mut all: Vec<_> = other_days(body).filter(|o| o.on > today).collect();
    all.sort_by_key(|o| o.on);
    all
}
fn week(body: &Values) -> Vec<WeekHours> {
    let days = |l: &Values| l.get("days").and_then(|d| d.as_array()).into_iter().flatten().filter_map(|d| d.as_str().map(String::from)).collect();
    lines(body, "hours").filter_map(|l| Some(WeekHours { days: days(l), hours: open_for(l)?, area: text(l, "area") })).collect()
}

fn weekday(on: NaiveDate) -> &'static str {
    ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][on.weekday().num_days_from_monday() as usize]
}

/// When the whole club is open on a day. Hours of a part of it, such as the pool, are left out.
fn open_on(body: &Values, on: NaiveDate) -> Vec<OpenFor> {
    if let Some(other) = other_days(body).find(|o| o.on == on) {
        return other.hours.into_iter().collect();
    }
    let day = weekday(on);
    let mut all: Vec<OpenFor> = week(body).into_iter().filter(|w| w.area.is_none() && w.days.iter().any(|d| d == day)).map(|w| w.hours).collect();
    all.sort_by(|a, b| a.opens.cmp(&b.opens));
    all
}

/// What a club wrote about itself that counts on one day.
#[derive(Serialize, ToSchema, Debug, Default, PartialEq, Eq)]
pub struct ClubDay {
    /// Null when the club never wrote it.
    pub address: Option<String>,
    pub phone: Option<String>,
    /// The whole club is closed all day.
    pub closed: bool,
    /// Why it is closed, or has other hours than usual.
    pub why: Option<String>,
    /// Earliest first, by the club's own clock. Empty when the club never wrote its hours.
    pub hours: Vec<AreaHours>,
}

#[derive(Serialize, ToSchema, Debug, PartialEq, Eq)]
pub struct AreaHours {
    /// The part of the club they are for. Null for the whole club.
    pub area: Option<String>,
    #[serde(flatten)]
    pub hours: OpenFor,
}

/// On a day with hours of its own those of a part, such as the pool, are not known, and are left out.
fn day_of(body: &Values, on: NaiveDate) -> ClubDay {
    let mut hours: Vec<AreaHours> = open_on(body, on).into_iter().map(|hours| AreaHours { area: None, hours }).collect();
    let other = other_days(body).find(|o| o.on == on);
    let all = week(body);
    let closed = hours.is_empty() && (other.is_some() || all.iter().any(|w| w.area.is_none()));
    if other.is_none() && !closed {
        let day = weekday(on);
        let parts = all.into_iter().filter(|w| w.area.is_some() && w.days.iter().any(|d| d == day));
        hours.extend(parts.map(|w| AreaHours { area: w.area, hours: w.hours }));
    }
    ClubDay { address: text(body, "address"), phone: text(body, "phone"), closed, why: other.and_then(|o| o.why), hours }
}

/// What a club says of itself on a day. Only what was published counts, and never a draft.
pub(crate) async fn club_day(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<ClubDay> {
    let body: Option<sqlx::types::Json<Values>> = sqlx::query_scalar(
        "SELECT v.body FROM (SELECT DISTINCT ON (item_id) * FROM catalog.standing_version WHERE kind = 'club_details' AND (starts_on IS NULL OR starts_on <= $2)
           ORDER BY item_id, starts_on DESC NULLS LAST, number DESC) v
         WHERE NOT v.retires AND (cardinality(v.clubs) = 0 OR $1 = ANY (v.clubs)) ORDER BY v.item_id LIMIT 1",
    )
    .bind(club)
    .bind(on)
    .fetch_optional(db)
    .await?;
    Ok(body.map(|b| day_of(&b.0, on)).unwrap_or_default())
}

/// These clubs with their hours, in this order.
pub(crate) async fn hours_rows(db: &mut PgConnection, asked: &Asked, ids: &[Uuid]) -> Result<Vec<ClubHoursRow>> {
    let found: Vec<Kept> = asked.read(db, "r.*", ids).await?;
    Ok(found
        .into_iter()
        .map(|r| {
            let body = r.body.as_ref();
            ClubHoursRow {
                id: r.id,
                name: r.name,
                item_id: r.item_id,
                live: body.is_some(),
                draft: r.draft,
                today: body.map(|b| open_on(b, r.day)).unwrap_or_default(),
                week: body.map(week).unwrap_or_default(),
                ahead: body.map(|b| ahead(b, r.day)).unwrap_or_default(),
                phone: body.and_then(|b| text(b, "phone")),
                changed_at: r.changed_at,
                changed_by: r.changed_by,
            }
        })
        .collect())
}

/// The same in words, for a file.
pub(crate) async fn hours_in_words(db: &mut PgConnection, asked: &Asked, ids: &[Uuid]) -> Result<Vec<Value>> {
    let said = |hours: &[OpenFor]| {
        let all: Vec<_> = hours.iter().map(|h| format!("{} to {}", h.opens, h.closes)).collect();
        if all.is_empty() { "Closed".to_string() } else { all.join(", ") }
    };
    let row = |r: ClubHoursRow| {
        let today = match (&r.item_id, r.live) {
            (None, _) => "Not set".to_string(),
            (_, false) => "Not published".to_string(),
            _ => said(&r.today),
        };
        let next = r.ahead.first();
        json!({ "name": r.name, "today": today, "next_on": next.map(|o| o.on), "next": next.map(|o| said(o.hours.as_slice())), "why": next.and_then(|o| o.why.as_ref()),
            "phone": r.phone, "changed_at": r.changed_at, "changed_by": r.changed_by })
    };
    Ok(hours_rows(db, asked, ids).await?.into_iter().map(row).collect())
}

/// A page of the clubs, with when each is open.
#[utoipa::path(get, path = "/v1/club-hours/page", operation_id = "pageClubHours", tag = "Content", params(Ask),
    responses((status = 200, body = ClubHoursPage), (status = 422, body = Problem)))]
pub async fn page_hours(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<ClubHoursPage>> {
    let asked = HOURS.read(&mut *app.pool.acquire().await?, &question, drafts(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(ClubHoursPage { rows: hours_rows(&mut *app.pool.acquire().await?, &asked, &ids).await?, place }))
}

/// Places spread over the list of clubs and their hours, for moving through it quickly.
#[utoipa::path(get, path = "/v1/club-hours/marks", operation_id = "markClubHours", tag = "Content", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn mark_hours(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(HOURS.read(&mut *app.pool.acquire().await?, &question, drafts(&caller)?).await?.marks(&app.pool).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_club_is_open_by_its_week_unless_the_day_differs() {
        let body = json!({ "hours": [{ "days": ["mon", "fri"], "opens": "16:00", "closes": "21:00" }, { "days": ["mon", "fri"], "opens": "06:00", "closes": "11:00" },
            { "days": ["mon"], "opens": "07:00", "closes": "20:00", "area": "Pool" }],
            "other_days": [{ "on": "2030-01-07", "closed": true, "opens": "06:00", "closes": "07:00", "why": "Holiday" }, { "on": "2030-01-08", "opens": "08:00", "closes": "12:00" }] });
        let body = body.as_object().unwrap();
        let on = |day: &str| open_on(body, day.parse().unwrap()).into_iter().map(|o| format!("{} {}", o.opens, o.closes)).collect::<Vec<_>>().join(", ");
        // Friday, a Monday that is closed, a Tuesday that is open for once, and a Sunday.
        assert_eq!([on("2030-01-04"), on("2030-01-07"), on("2030-01-08"), on("2030-01-06")], ["06:00 11:00, 16:00 21:00", "", "08:00 12:00", ""]);
        let days = ahead(body, "2030-01-06".parse().unwrap());
        assert_eq!(
            days.iter().map(|d| (d.on.to_string(), d.hours.is_some(), d.why.as_deref())).collect::<Vec<_>>(),
            [("2030-01-07".into(), false, Some("Holiday")), ("2030-01-08".into(), true, None)]
        );
        assert_eq!((week(body).len(), week(body)[2].area.as_deref()), (3, Some("Pool")));
    }

    #[test]
    fn a_member_reads_the_hours_of_one_day() {
        let whole = json!({ "address": "12 Quay Road", "phone": "", "hours": [{ "days": ["mon", "fri"], "opens": "06:00", "closes": "21:00" },
            { "days": ["fri", "sun"], "opens": "07:00", "closes": "20:00", "area": "Pool" }], "other_days": [{ "on": "2030-01-07", "closed": true, "why": "Holiday" }, { "on": "2030-01-11", "opens": "08:00", "closes": "12:00", "why": "Race day" }] });
        let on = |body: &Value, day: &str| {
            let d = day_of(body.as_object().unwrap(), day.parse().unwrap());
            let hours: Vec<_> = d.hours.iter().map(|h| format!("{} {} {}", h.area.as_deref().unwrap_or("all"), h.hours.opens, h.hours.closes)).collect();
            (d.closed, hours.join(", "), d.why.unwrap_or_default())
        };
        // A Friday, a Monday off, a Friday with hours of its own, and a Sunday, when the club is closed and so is its pool.
        assert_eq!(on(&whole, "2030-01-04"), (false, "all 06:00 21:00, Pool 07:00 20:00".into(), String::new()));
        assert_eq!(on(&whole, "2030-01-07"), (true, String::new(), "Holiday".into()));
        assert_eq!(on(&whole, "2030-01-11"), (false, "all 08:00 12:00".into(), "Race day".into()));
        assert_eq!(on(&whole, "2030-01-06"), (true, String::new(), String::new()));
        // A club that wrote no hours is not closed.
        assert_eq!(on(&json!({ "address": "12 Quay Road" }), "2030-01-04"), (false, String::new(), String::new()));
        let d = day_of(whole.as_object().unwrap(), "2030-01-04".parse().unwrap());
        assert_eq!((d.address.as_deref(), d.phone), (Some("12 Quay Road"), None));
    }
}
