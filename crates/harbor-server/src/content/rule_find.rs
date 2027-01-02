//! The rules of a club as a list, with what each says in columns of its own.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use harbor_core::content::Values;
use harbor_core::money;
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use super::read::says;
use super::{by_code, drafts, ids_in, kind_of, names};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};

/// Every rule with the words that count today, or that will once its day or its first publication comes.
const RULES_FROM: &str = "(WITH item AS MATERIALIZED (SELECT id, kind FROM catalog.item WHERE kind IN ('freeze_policy', 'cancel_policy', 'plan_change', 'exception_rule', 'freeze_kind', 'reason')),
          version AS MATERIALIZED (SELECT v.* FROM catalog.standing_version v JOIN item i ON i.id = v.item_id WHERE NOT EXISTS (SELECT 1 FROM catalog.not_applied n WHERE n.version_id = v.id)),
          now AS (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on IS NULL OR starts_on <= {today} ORDER BY item_id, starts_on DESC NULLS LAST, number DESC),
          coming AS (SELECT DISTINCT ON (item_id) * FROM version WHERE starts_on > {today} ORDER BY item_id, starts_on, number DESC),
          latest AS (SELECT DISTINCT ON (g.item_id) g.*, EXISTS (SELECT 1 FROM catalog.not_applied n WHERE n.version_id = g.id) AS not_applied
            FROM catalog.version g JOIN item i ON i.id = g.item_id ORDER BY g.item_id, g.number DESC),
          rule AS (
            SELECT i.id, i.kind, b.body, coalesce(b.body ->> 'name', '') AS name,
              ARRAY(SELECT c::uuid FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(b.body -> 'clubs') = 'array' THEN b.body -> 'clubs' ELSE '[]' END) c) AS clubs,
              ARRAY(SELECT p::uuid FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(b.body -> 'products') = 'array' THEN b.body -> 'products' ELSE '[]' END) p) AS products,
              CASE WHEN NOT l.retires THEN 'live' WHEN g.not_applied THEN 'not_applied' WHEN NOT f.retires THEN 'later' WHEN d.item_id IS NOT NULL THEN 'draft' ELSE 'gone' END AS state,
              CASE WHEN d.item_id IS NULL THEN NULL WHEN a.approved THEN 'approved' WHEN NOT a.approved THEN 'sent_back' WHEN d.asked ->> 'draft_version' = d.version::text THEN 'asked' ELSE 'writing' END AS draft,
              (d.asked ->> 'at')::timestamptz AS asked_at,
              greatest(d.updated_at, g.published_at) AS changed_at, CASE WHEN d.item_id IS NOT NULL THEN d.writers -> -1 ->> 'name' ELSE g.published_by ->> 'name' END AS changed_by
            FROM item i LEFT JOIN now l ON l.item_id = i.id LEFT JOIN coming f ON f.item_id = i.id LEFT JOIN latest g ON g.item_id = i.id LEFT JOIN catalog.draft d ON d.item_id = i.id
              LEFT JOIN LATERAL (SELECT x.approved FROM catalog.approval x WHERE x.item_id = d.item_id AND x.draft_version = d.version AND x.created_at >= d.created_at ORDER BY x.created_at DESC LIMIT 1) a ON true
              CROSS JOIN LATERAL (SELECT CASE WHEN NOT l.retires THEN l.body ELSE coalesce(d.body, f.body, g.body) END AS body) b
            WHERE b.body IS NOT NULL)
        SELECT t.id, t.kind, t.body, t.name, t.clubs, t.products, t.state, t.draft, CASE WHEN t.draft = 'asked' THEN t.asked_at END AS asked_at, t.changed_at, t.changed_by,
          CASE cardinality(t.clubs) WHEN 0 THEN 'All clubs' WHEN 1 THEN coalesce(c.name, 'No club') ELSE cardinality(t.clubs) || ' clubs' END AS place,
          CASE WHEN t.kind IN ('freeze_policy', 'cancel_policy', 'plan_change') THEN CASE cardinality(t.products) WHEN 0 THEN 'All plans'
            WHEN 1 THEN (SELECT p.name FROM catalog.plan p WHERE p.id = t.products[1]) ELSE cardinality(t.products) || ' plans' END END AS on_plans,
          (SELECT string_agg(lower(p.name), ', ' ORDER BY lower(p.name)) FROM catalog.plan p WHERE p.id = ANY (t.products)) AS plans,
          t.body ->> 'freeze_kind' AS freeze_kind, coalesce(k.name, '') AS freeze_kind_name,
          (t.body ->> 'days_a_year')::bigint AS days_a_year, (t.body ->> 'max_days')::bigint AS max_days, (t.body ->> 'times_a_year')::bigint AS times_a_year,
          (t.body ->> 'cooling_days')::bigint AS cooling_days, (t.body ->> 'second_days')::bigint AS second_days,
          (m.money ->> 'amount_minor')::bigint AS amount_minor, m.money ->> 'currency' AS currency
        FROM rule t LEFT JOIN platform.club c ON cardinality(t.clubs) = 1 AND c.id = t.clubs[1] LEFT JOIN memberships.freeze_kind k ON k.item_id::text = t.body ->> 'freeze_kind'
          CROSS JOIN LATERAL (SELECT CASE t.kind WHEN 'freeze_policy' THEN t.body -> 'monthly_fee' WHEN 'exception_rule' THEN t.body -> 'second_amount' END AS money) m) r";

const AT: &str = "cardinality(r.clubs) = 0 OR r.clubs && {}";
const OF: &str = "CASE WHEN r.amount_minor IS NOT NULL THEN r.currency END";

const RULES: List = List {
    name: "rules",
    from: RULES_FROM,
    mine: AT,
    at: AT,
    many: None,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("kind", Holds::OneOf(&["freeze_policy", "cancel_policy", "plan_change", "exception_rule", "freeze_kind", "reason"]))
            .is("r.kind = ANY({})")
            .sort(&["r.kind"]),
        Field::new("state", Holds::OneOf(&["live", "later", "draft", "not_applied", "gone"])).is("r.state = ANY({})").sort(&["r.state"]),
        Field::new("draft", Holds::OneOf(&["writing", "asked", "sent_back", "approved"])).is("r.draft = ANY({})").empty("r.draft IS NULL"),
        Field::new("asked_at", Holds::Moment).is("r.asked_at").empty("r.asked_at IS NULL").sort(&["coalesce(r.asked_at, '-infinity')"]),
        Field::new("club_id", Holds::Id).is(AT),
        // What is for all of them stands above what is for some.
        Field::new("club", Holds::Text).sort(&["CASE WHEN cardinality(r.clubs) = 0 THEN '' ELSE lower(r.place) END"]),
        Field::new("plan_id", Holds::Id).is("cardinality(r.products) = 0 OR r.products && {}"),
        Field::new("plans", Holds::Text).sort(&["coalesce(r.plans, '')"]),
        Field::new("freeze_kind", Holds::Text).sort(&["lower(r.freeze_kind_name)"]),
        // Nothing written is no limit, and more than any number.
        Field::new("days_a_year", Holds::Number).is("r.days_a_year").empty("r.days_a_year IS NULL").sort(&["coalesce(r.days_a_year, 1000000)"]),
        Field::new("max_days", Holds::Number).is("r.max_days").empty("r.max_days IS NULL").sort(&["coalesce(r.max_days, 1000000)"]),
        Field::new("times_a_year", Holds::Number).is("r.times_a_year").empty("r.times_a_year IS NULL").sort(&["coalesce(r.times_a_year, 1000000)"]),
        Field::new("cooling_days", Holds::Number).is("r.cooling_days").sort(&["coalesce(r.cooling_days, 0)"]),
        Field::new("second_days", Holds::Number).is("r.second_days").empty("r.second_days IS NULL").sort(&["coalesce(r.second_days, 1000000)"]),
        Field::new("amount", Holds::Money).is("r.amount_minor").empty("r.amount_minor IS NULL").of(OF).sort(&["coalesce(r.amount_minor, -1)"]),
        Field::new("changed_at", Holds::Moment).is("r.changed_at").sort(&["r.changed_at"]),
        Field::new("changed_by", Holds::Text).sort(&["lower(coalesce(r.changed_by, ''))"]),
    ],
    usual: "name",
    sums: &[],
};

#[derive(FromRow)]
struct Found {
    id: Uuid,
    kind: String,
    name: String,
    #[sqlx(json)]
    body: Values,
    place: String,
    on_plans: Option<String>,
    state: String,
    draft: Option<String>,
    asked_at: Option<DateTime<Utc>>,
    changed_at: DateTime<Utc>,
    changed_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct RuleRow {
    pub id: Uuid,
    /// `freeze_policy`, `cancel_policy`, `plan_change`, `exception_rule`, `freeze_kind` or `reason`.
    pub kind: String,
    pub name: String,
    /// What it says in each of its fields, in words, by the name of the field. `early` is what leaving early costs.
    pub says: BTreeMap<String, String>,
    /// The club it is for, or how many there are.
    #[serde(rename = "where")]
    pub place: String,
    /// The plan it is for, or how many there are. Null for a kind that is not about plans.
    pub plans: Option<String>,
    /// `live`, `later` when its day has not come, `draft` when it was never published, `not_applied` when it was
    /// published before rules like it were followed, or `gone`.
    pub state: String,
    /// How far its draft is: `writing`, `asked`, `sent_back` or `approved`. Null without one.
    pub draft: Option<String>,
    /// Since when it waits for a second person. Null when it does not.
    pub asked_at: Option<DateTime<Utc>>,
    pub changed_at: DateTime<Utc>,
    pub changed_by: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct RulePage {
    pub rows: Vec<RuleRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// What leaving before the shortest stay is over costs, in a few words.
pub(super) fn early(v: &Values) -> String {
    let number = |f: &str| v.get(f).and_then(Value::as_i64).unwrap_or(0);
    match v.get("early_is").and_then(Value::as_str) {
        Some("months") if number("early_months") == 1 => "1 month".into(),
        Some("months") => format!("{} months", number("early_months")),
        Some("amount") => {
            super::sentence::amount(v, "early_amount").map_or_else(String::new, |(minor, currency)| format!("{} {currency}", money::format(minor, currency)))
        }
        _ => match v.get("early_percent").map_or(100, |p| p.as_i64().unwrap_or(0)) {
            0 => "Nothing".into(),
            n => format!("{n}% of what is left"),
        },
    }
}

/// A page of the rules for freezes, for leaving, for changing plan and for exceptions, and of the kinds of freeze and the reasons they name.
#[utoipa::path(get, path = "/v1/rules/page", operation_id = "pageRules", tag = "Content", params(Ask),
    responses((status = 200, body = RulePage), (status = 422, body = Problem)))]
pub async fn page_rules(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<RulePage>> {
    let asked = RULES.read(&mut *app.pool.acquire().await?, &question, drafts(&caller)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let found: Vec<Found> = asked.read(&app.pool, "r.*", &ids).await?;
    let mut db = app.pool.acquire().await?;
    let kinds = by_code(&mut db).await?;
    let known = names(&mut db, &found.iter().flat_map(|r| ids_in(&r.body)).collect::<Vec<_>>()).await?;
    let rows = found
        .into_iter()
        .map(|r| {
            let mut says = says(kind_of(&kinds, &r.kind)?, &r.body, &known);
            if r.kind == "cancel_policy" {
                says.insert("early".into(), early(&r.body));
            }
            Ok(RuleRow {
                id: r.id,
                kind: r.kind,
                name: r.name,
                says,
                place: r.place,
                plans: r.on_plans,
                state: r.state,
                draft: r.draft,
                asked_at: r.asked_at,
                changed_at: r.changed_at,
                changed_by: r.changed_by,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Json(RulePage { rows, place }))
}

/// Places spread over the list of rules, for moving through it quickly.
#[utoipa::path(get, path = "/v1/rules/marks", operation_id = "markRules", tag = "Content", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn mark_rules(State(app): State<App>, caller: Caller, question: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(RULES.read(&mut *app.pool.acquire().await?, &question, drafts(&caller)?).await?.marks(&app.pool).await?))
}
