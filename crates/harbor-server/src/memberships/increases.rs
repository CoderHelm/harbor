//! A new price for everyone on a plan: counted and looked at first, then scheduled one membership at a time.

use std::collections::HashSet;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::{Built, State as Standing, What};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::changes::{Worked, place, reason, save};
use super::store::{self, Record};
use super::words::amount;
use crate::app::{App, Job};
use crate::auth::{Caller, overlap};
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::jobs::{self, Held};

/// Prices somebody set for one member. An increase leaves them alone unless it is told not to.
const OWN: &[&str] = &["staff_override", "person_category", "complimentary", "employee"];

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewIncrease {
    pub plan_id: Uuid,
    /// Leave out for every club.
    pub club_id: Option<Uuid>,
    pub effective_on: NaiveDate,
    /// `to` a new price, `by` an amount, or by a `percent`.
    pub how: String,
    /// The price or the amount in the smallest unit, or hundredths of a percent.
    pub amount: i64,
    /// Raise prices that were set for one member too.
    #[serde(default)]
    pub own_prices: bool,
    pub reason: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PriceStep {
    pub from_minor: i64,
    pub to_minor: i64,
    pub count: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LeftOut {
    pub why: String,
    pub count: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Increase {
    #[serde(flatten)]
    pub about: IncreaseRow,
    /// How many members go from each price to which.
    pub steps: Vec<PriceStep>,
    pub left_out_because: Vec<LeftOut>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct IncreaseRow {
    pub id: Uuid,
    pub version: i32,
    /// `draft` until it is committed, then `scheduling` and `done`. `dropped` when nobody wanted it.
    pub state: String,
    pub plan: String,
    pub cadence: String,
    /// Empty when it is for every club.
    pub club_id: Option<Uuid>,
    pub club: Option<String>,
    pub effective_on: NaiveDate,
    pub how: String,
    pub amount: i64,
    pub own_prices: bool,
    pub reason: String,
    pub by: String,
    pub created_at: DateTime<Utc>,
    pub currency: Option<String>,
    pub waiting: i64,
    pub left_out: i64,
    pub done: i64,
    pub refused: i64,
    /// What it adds for one period of everyone together.
    pub more_minor: i64,
    /// Why it stands still. Harbor began it three times, and a person has to go on with it.
    pub stands_still: Option<String>,
}

pub(super) const ROWS: &str = "SELECT r.id, r.version, r.state, p.name AS plan, p.billing_cadence AS cadence, r.club_id, c.name AS club, r.effective_on, r.how, r.amount, r.own_prices, r.reason,
    coalesce(r.made_by->>'name', '') AS by, r.created_at, i.currency, coalesce(i.waiting, 0) AS waiting, coalesce(i.left_out, 0) AS left_out, coalesce(i.done, 0) AS done,
    coalesce(i.refused, 0) AS refused, coalesce(i.more_minor, 0) AS more_minor, CASE WHEN r.state = 'scheduling' THEN t.reason END AS stands_still
  FROM memberships.price_increase r JOIN catalog.plan p ON p.id = r.plan_id LEFT JOIN platform.club c ON c.id = r.club_id
  LEFT JOIN platform.job_try t ON t.kind = 'price_increase' AND t.job_id = r.id AND t.given_up_at IS NOT NULL
  LEFT JOIN LATERAL (SELECT min(currency)::text AS currency, count(*) FILTER (WHERE state = 'waiting') AS waiting, count(*) FILTER (WHERE state = 'left_out') AS left_out,
      count(*) FILTER (WHERE state = 'done') AS done, count(*) FILTER (WHERE state = 'refused') AS refused,
      (sum(to_minor - from_minor) FILTER (WHERE state IN ('waiting', 'done')))::bigint AS more_minor
    FROM memberships.price_increase_item WHERE increase_id = r.id) i ON true";

async fn show(db: &mut PgConnection, id: Uuid) -> Result<Increase> {
    let about: IncreaseRow = sqlx::query_as(crate::db::fixed(format!("{ROWS} WHERE r.id = $1")))
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("price increase"))?;
    let steps = sqlx::query_as(
        "SELECT from_minor, to_minor, count(*) AS count FROM memberships.price_increase_item WHERE increase_id = $1 AND state IN ('waiting', 'done') GROUP BY 1, 2 ORDER BY count DESC, 1 LIMIT 20",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let left_out_because = sqlx::query_as(
        "SELECT coalesce(why, '') AS why, count(*) AS count FROM memberships.price_increase_item WHERE increase_id = $1 AND state IN ('left_out', 'refused') GROUP BY 1 ORDER BY count DESC, 1 LIMIT 20",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    Ok(Increase { about, steps, left_out_because })
}

struct Item {
    on: NaiveDate,
    from: i64,
    to: i64,
    left_out: Option<String>,
}

const FOLLOWED: &str = "Another system still runs this membership";
const DAY_CAME: &str = "Their day had come before Harbor got to them";
const NOTICE_SHORT: &str = "They would have had less notice than the club gives";

/// Why somebody is not raised any more on that day. A person may choose a day with less notice than the club gives, but
/// one that Harbor comes to later than on the next day does not cost a member any more of it.
fn too_late(on: NaiveDate, today: NaiveDate, committed: NaiveDate, notice: i32) -> Option<&'static str> {
    let (notice, left, asked) = (i64::from(notice), (on - today).num_days(), (on - committed).num_days());
    if left <= 0 {
        Some(DAY_CAME)
    } else if left < notice && (asked >= notice || asked - left > 1) {
        Some(NOTICE_SHORT)
    } else {
        None
    }
}

fn work_out(r: &Record, built: &Built, ask: &NewIncrease, here: bool) -> Item {
    let life = &built.life;
    let on = life.renews_on(ask.effective_on.max(r.today), 1);
    let price = life.base_on(on);
    let from = price.map_or(0, |p| p.amount_minor);
    let to = match ask.how.as_str() {
        "to" => ask.amount,
        "by" => from + ask.amount,
        // Half a cent goes up.
        _ => from + ((i128::from(from) * i128::from(ask.amount) + 5_000).div_euclid(10_000)) as i64,
    };
    let term = life.term_on(on);
    let left_out = if !here {
        Some(FOLLOWED.to_string())
    } else if life.state_on(on) == Standing::Ended {
        Some("Ends before then".into())
    } else if term.plan_id != ask.plan_id {
        Some("Moves to another plan before then".into())
    } else if ask.club_id.is_some_and(|c| c != term.club_id) {
        Some("Moves to another club before then".into())
    } else if from == 0 || (!ask.own_prices && price.is_some_and(|p| OWN.contains(&p.reason.as_str()))) {
        Some(if from == 0 { "Pays nothing" } else { "Has a price of their own" }.into())
    } else if to <= from {
        Some("Already pays that much or more".into())
    } else if on > life.starts_on && life.prices.iter().any(|p| p.from == on) {
        Some("Their price changes on that day already".into())
    } else {
        None
    };
    Item { on, from, to, left_out }
}

/// Count and look at a new price for everyone on a plan. Nothing changes until it is committed. Only a person can.
#[utoipa::path(post, path = "/v1/price-increases", operation_id = "draftPriceIncrease", tag = "Memberships", request_body = NewIncrease,
    responses((status = 201, body = Increase), (status = 422, body = Problem)))]
pub async fn draft(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewIncrease>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["memberships.write"])?;
    let Json(mut body) = body?;
    match body.club_id {
        Some(club) => caller.need_at("memberships.write", club)?,
        None => caller.need("memberships.write")?,
    }
    body.reason = reason(&body.reason)?;
    if !["to", "by", "percent"].contains(&body.how.as_str()) {
        return Err(Error::invalid("how", "Choose a new price, an amount or a percentage."));
    }
    if body.amount <= 0 || (body.how == "percent" && body.amount > 100_000) {
        return Err(Error::invalid("amount", "Enter an amount above zero."));
    }
    let (begun,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM platform.club WHERE ($1::uuid IS NULL OR id = $1) AND platform.today(id) >= $2)")
        .bind(body.club_id)
        .bind(body.effective_on)
        .fetch_one(&app.pool)
        .await?;
    if begun {
        return Err(Error::invalid("effective_on", "Choose a day that is still ahead."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/price-increases").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let shown = count(&mut change.tx, &caller.actor(), &body).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &shown)?;
    change.finish(&app, answer).await
}

pub(crate) async fn count(tx: &mut PgConnection, actor: &Value, body: &NewIncrease) -> Result<Increase> {
    let plan: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM catalog.plan WHERE id = $1").bind(body.plan_id).fetch_optional(&mut *tx).await?;
    plan.ok_or_else(|| Error::invalid("plan_id", "There is no such plan."))?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO memberships.price_increase (id, plan_id, club_id, effective_on, how, amount, own_prices, reason, made_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(id)
        .bind(body.plan_id)
        .bind(body.club_id)
        .bind(body.effective_on)
        .bind(&body.how)
        .bind(body.amount)
        .bind(body.own_prices)
        .bind(&body.reason)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    let here = store::run_here(tx).await?;
    let sql = format!(
        "SELECT m.id, {here} FROM memberships.membership m WHERE m.plan_id = $1 AND m.state <> 'ended' AND ($2::uuid IS NULL OR m.club_id = $2) ORDER BY m.id"
    );
    let found: Vec<(Uuid, bool)> = sqlx::query_as(crate::db::fixed(sql)).bind(body.plan_id).bind(body.club_id).fetch_all(&mut *tx).await?;
    let followed: HashSet<Uuid> = found.iter().filter(|f| !f.1).map(|f| f.0).collect();
    let ids: Vec<Uuid> = found.into_iter().map(|f| f.0).collect();
    for chunk in ids.chunks(500) {
        let mut items = Vec::with_capacity(chunk.len());
        for r in store::load(tx, chunk, Utc::now()).await? {
            let i = work_out(&r, &r.built()?, body, !followed.contains(&r.row.id));
            items.push(json!({ "membership_id": r.row.id, "effective_on": i.on, "from_minor": i.from, "to_minor": i.to, "currency": r.row.currency,
                "state": if i.left_out.is_some() { "left_out" } else { "waiting" }, "why": i.left_out }));
        }
        sqlx::query(
            "INSERT INTO memberships.price_increase_item (increase_id, membership_id, effective_on, from_minor, to_minor, currency, state, why)
             SELECT $1, membership_id, effective_on, from_minor, to_minor, currency, state, why
             FROM jsonb_to_recordset($2) r(membership_id uuid, effective_on date, from_minor bigint, to_minor bigint, currency text, state text, why text)",
        )
        .bind(id)
        .bind(Value::Array(items))
        .execute(&mut *tx)
        .await?;
    }
    let shown = show(tx, id).await?;
    audit(tx, actor, "price_increase.drafted", ("price_increase", id), None, None, Some(json!({ "plan": shown.about.plan, "on": body.effective_on }))).await?;
    Ok(shown)
}

#[utoipa::path(get, path = "/v1/price-increases", operation_id = "listPriceIncreases", tag = "Memberships", responses((status = 200, body = [IncreaseRow])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<IncreaseRow>>> {
    let clubs = seen(&caller)?;
    let sql = format!("{ROWS} WHERE r.state <> 'dropped' AND ($1::uuid[] IS NULL OR r.club_id = ANY($1)) ORDER BY r.created_at DESC LIMIT 100");
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(clubs).fetch_all(&app.pool).await?))
}

/// Who sees what the members of a club will pay: whoever changes prices, and whoever sees its billing.
pub(super) fn seen(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    Ok(overlap(caller.clubs("memberships.read")?, caller.clubs_of(&["memberships.write", "billing.read"])?))
}

/// An increase for every club is there only for those who look after them all.
async fn may_see(db: &mut PgConnection, clubs: Option<Vec<Uuid>>, id: Uuid) -> Result<()> {
    let club: Option<(Option<Uuid>,)> = sqlx::query_as("SELECT club_id FROM memberships.price_increase WHERE id = $1").bind(id).fetch_optional(db).await?;
    let (club,) = club.ok_or_else(|| Error::not_found("price increase"))?;
    match (clubs, club) {
        (None, _) => Ok(()),
        (Some(mine), Some(club)) if mine.contains(&club) => Ok(()),
        _ => Err(Error::not_found("price increase")),
    }
}

#[utoipa::path(get, path = "/v1/price-increases/{id}", operation_id = "readPriceIncrease", tag = "Memberships", params(("id" = Uuid, Path)),
    responses((status = 200, body = Increase), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Increase>> {
    let mut db = app.pool.acquire().await?;
    may_see(&mut db, seen(&caller)?, id).await?;
    Ok(Json(show(&mut db, id).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct IncreaseItem {
    pub membership_id: Uuid,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub club: String,
    pub effective_on: NaiveDate,
    pub from_minor: i64,
    pub to_minor: i64,
    pub currency: String,
    /// `waiting`, `left_out`, `done` or `refused`.
    pub state: String,
    pub why: Option<String>,
    /// Left out by staff, so it can be put back.
    pub by_hand: bool,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Items {
    /// `waiting`, `left_out`, `done` or `refused`.
    pub state: Option<String>,
    /// Part of a name.
    pub search: Option<String>,
    /// The last membership id you have.
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

/// The members in a price increase.
#[utoipa::path(get, path = "/v1/price-increases/{id}/members", operation_id = "listPriceIncreaseMembers", tag = "Memberships", params(("id" = Uuid, Path), Items),
    responses((status = 200, body = [IncreaseItem]), (status = 404, body = Problem)))]
pub async fn items(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<Items>) -> Result<Json<Vec<IncreaseItem>>> {
    let mut db = app.pool.acquire().await?;
    may_see(&mut db, seen(&caller)?, id).await?;
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let rows = sqlx::query_as(
        "WITH everyone AS (SELECT i.membership_id, p.id AS person_id, p.first_name || ' ' || p.last_name AS person, c.name AS club, i.effective_on, i.from_minor, i.to_minor, i.currency::text AS currency, i.state, i.why, i.by_hand,
           ROW(coalesce(lower(p.last_name), ''), coalesce(lower(p.first_name), ''), i.membership_id) AS place
         FROM memberships.price_increase_item i JOIN memberships.membership m ON m.id = i.membership_id JOIN platform.club c ON c.id = m.club_id
         LEFT JOIN LATERAL (SELECT person_id FROM memberships.membership_person WHERE membership_id = m.id ORDER BY (role = 'holder') DESC, starts_on DESC, id LIMIT 1) h ON true
         LEFT JOIN people.person p ON p.id = h.person_id
         WHERE i.increase_id = $1)
         SELECT membership_id, person_id, person, club, effective_on, from_minor, to_minor, currency, state, why, by_hand FROM everyone
         WHERE ($2::text IS NULL OR state = $2) AND ($3::uuid IS NULL OR place > (SELECT place FROM everyone WHERE membership_id = $3))
           AND ($4::text IS NULL OR strpos(lower(person), $4) > 0) ORDER BY place LIMIT $5",
    )
    .bind(id)
    .bind(&q.state)
    .bind(q.after)
    .bind(search)
    .bind(q.limit.unwrap_or(50).clamp(1, 200))
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(rows))
}

async fn drafted(tx: &mut PgConnection, caller: &Caller, id: Uuid, expected: i32) -> Result<()> {
    match at(tx, caller, id, expected).await?.as_str() {
        "draft" => Ok(()),
        _ => Err(Error::conflict(DECIDED)),
    }
}

const DECIDED: &str = "This increase was committed or dropped already.";

/// Its state, held until the end of the transaction.
async fn at(tx: &mut PgConnection, caller: &Caller, id: Uuid, expected: i32) -> Result<String> {
    may_see(tx, caller.clubs("memberships.write")?, id).await?;
    let (state, version): (String, i32) =
        sqlx::query_as("SELECT state, version FROM memberships.price_increase WHERE id = $1 FOR UPDATE").bind(id).fetch_one(tx).await?;
    if version != expected {
        return Err(Error::stale());
    }
    Ok(state)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LeaveOut {
    pub membership_id: Uuid,
    /// False puts them back in.
    pub left_out: bool,
    pub why: Option<String>,
}

/// Leave one member out of a drafted increase, or put them back. Only a person can.
#[utoipa::path(post, path = "/v1/price-increases/{id}/members", operation_id = "leaveOutOfPriceIncrease", tag = "Memberships", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = LeaveOut,
    responses((status = 200, body = Increase), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn leave_out(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<LeaveOut>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["memberships.write"])?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/price-increases/{id}/members {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    drafted(tx, &caller, id, expected).await?;
    let why = body.why.as_deref().map(str::trim).filter(|w| !w.is_empty()).unwrap_or("Left out by staff");
    let changed = sqlx::query(
        "UPDATE memberships.price_increase_item SET state = CASE WHEN $3 THEN 'left_out' ELSE 'waiting' END, why = CASE WHEN $3 THEN $4 END, by_hand = $3
         WHERE increase_id = $1 AND membership_id = $2 AND (state = 'waiting' OR by_hand)",
    )
    .bind(id)
    .bind(body.membership_id)
    .bind(body.left_out)
    .bind(why)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(Error::conflict("This member cannot be put in. The reason is beside their name."));
    }
    sqlx::query("UPDATE memberships.price_increase SET version = version + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let action = if body.left_out { "price_increase.left_out" } else { "price_increase.put_back" };
    audit(tx, &caller.actor(), action, ("price_increase", id), None, None, Some(json!({ "membership_id": body.membership_id, "why": why }))).await?;
    let answer = Answer::new(StatusCode::OK, expected + 1, &show(tx, id).await?)?;
    change.finish(&app, answer).await
}

/// Schedule a drafted increase for everyone in it, or go on with one that stands still. Only a person can.
#[utoipa::path(post, path = "/v1/price-increases/{id}/commit", operation_id = "commitPriceIncrease", tag = "Memberships", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 202, body = Increase), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn commit(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    settle_draft(&app, &caller, id, &headers, true).await
}

/// Drop a drafted increase. Nothing changes for anyone. Only a person can.
#[utoipa::path(post, path = "/v1/price-increases/{id}/drop", operation_id = "dropPriceIncrease", tag = "Memberships", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 202, body = Increase), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn drop_draft(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    settle_draft(&app, &caller, id, &headers, false).await
}

async fn settle_draft(app: &App, caller: &Caller, id: Uuid, headers: &HeaderMap, go: bool) -> Result<Answer> {
    caller.need_any(&["memberships.write"])?;
    let expected = change::expected_version(headers)?;
    let mut change = match change::begin(app, caller, headers, &json!({}), &format!("POST /v1/price-increases/{id} {go} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let again = match at(tx, caller, id, expected).await?.as_str() {
        "draft" => false,
        "scheduling" if go && jobs::anew(tx, id).await? => true,
        _ => return Err(Error::conflict(DECIDED)),
    };
    let state = if go { "scheduling" } else { "dropped" };
    sqlx::query(
        "UPDATE memberships.price_increase SET state = $2, version = version + 1, committed_at = CASE WHEN $2 = 'scheduling' THEN coalesce(committed_at, now()) END WHERE id = $1",
    )
    .bind(id)
    .bind(state)
    .execute(&mut **tx)
    .await?;
    let shown = show(tx, id).await?;
    if go && !again && shown.about.waiting == 0 {
        return Err(Error::conflict("Nobody is left in this increase."));
    }
    let actor = caller.actor();
    let action = match (go, again) {
        (true, true) => "price_increase.gone_on",
        (true, false) => "price_increase.committed",
        (false, _) => "price_increase.dropped",
    };
    let about = json!({ "plan": shown.about.plan, "on": shown.about.effective_on, "count": shown.about.waiting });
    audit(tx, &actor, action, ("price_increase", id), None, None, Some(about)).await?;
    if !again {
        event(tx, &actor, action, ("price_increase", id), expected + 1, json!({ "effective_on": shown.about.effective_on, "count": shown.about.waiting }))
            .await?;
    }
    let answer = Answer::new(StatusCode::ACCEPTED, expected + 1, &shown)?;
    let answer = change.finish(app, answer).await?;
    if go {
        app.start(Job::PriceIncrease(id)).await?;
    }
    Ok(answer)
}

/// Schedules the new price for each member in it. Returns whether it is finished. Each one is its own
/// transaction with its mark, so this can stop anywhere and two at once share the work.
pub async fn run(app: &App, id: Uuid, deadline: Option<Instant>) -> Result<bool> {
    carry(app, id, deadline, None).await
}

/// The same for whoever holds its lock. It stops before the next member once the lock is lost.
pub(crate) async fn carry(app: &App, id: Uuid, deadline: Option<Instant>, held: Option<&Held>) -> Result<bool> {
    let about: Option<(String, Uuid, Value)> =
        sqlx::query_as("SELECT reason, plan_id, made_by FROM memberships.price_increase WHERE id = $1 AND state = 'scheduling'")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?;
    let Some((reason, plan_id, actor)) = about else { return Ok(true) };
    let here = store::run_here(&mut *app.pool.acquire().await?).await?;
    loop {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        if let Some(held) = held
            && !held.still().await
        {
            return Err(anyhow::anyhow!("the connection that held it was lost").into());
        }
        let mut tx = app.pool.begin().await?;
        let next: Option<(Uuid, NaiveDate, i64, i64)> = sqlx::query_as(
            "SELECT membership_id, effective_on, from_minor, to_minor FROM memberships.price_increase_item WHERE increase_id = $1 AND state = 'waiting' ORDER BY membership_id LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((membership, on, from, to)) = next else { break };
        // A club that never set its notice gives the 30 days its settings show.
        let (here, today, committed, notice): (bool, NaiveDate, NaiveDate, i32) = sqlx::query_as(crate::db::fixed(format!(
            "SELECT {here}, platform.today(c.id), platform.local(r.committed_at, c.zone_moments, c.zone_offsets)::date, coalesce(k.price_days, 30)
             FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id JOIN memberships.price_increase r ON r.id = $2 LEFT JOIN messages.club_rule k ON k.club_id = c.id
             WHERE m.id = $1"
        )))
        .bind(membership)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let (state, why) = if let (true, Some(why)) = (here, too_late(on, today, committed, notice)) {
            ("left_out", Some(why.into()))
        } else if here {
            match one(&mut tx, membership, on, from, to, plan_id, &reason, &actor, id).await {
                Ok(()) => ("done", None),
                Err(Error::Told(p)) => ("refused", Some(p.detail)),
                Err(e) => return Err(e),
            }
        } else {
            ("left_out", Some(FOLLOWED.into()))
        };
        sqlx::query("UPDATE memberships.price_increase_item SET state = $3, why = $4 WHERE increase_id = $1 AND membership_id = $2")
            .bind(id)
            .bind(membership)
            .bind(state)
            .bind(why)
            .execute(&mut *tx)
            .await?;
        if held.is_some() {
            jobs::went_on(&mut tx, id).await?;
        }
        tx.commit().await?;
    }
    sqlx::query(
        "UPDATE memberships.price_increase r SET state = 'done', finished_at = now(), version = version + 1 WHERE id = $1 AND state = 'scheduling'
         AND NOT EXISTS (SELECT 1 FROM memberships.price_increase_item WHERE increase_id = r.id AND state = 'waiting')",
    )
    .bind(id)
    .execute(&app.pool)
    .await?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
async fn one(
    tx: &mut PgConnection,
    membership: Uuid,
    on: NaiveDate,
    from: i64,
    to: i64,
    plan_id: Uuid,
    reason: &str,
    actor: &Value,
    increase: Uuid,
) -> Result<()> {
    let r = store::open(tx, membership).await?;
    super::changes::may_touch(&r)?;
    let before = r.built()?;
    let now = before.life.base_on(on).map_or(0, |p| p.amount_minor);
    if now != from {
        return Err(Error::conflict(format!(
            "Their price was {} when this was looked at, and is {} now.",
            amount(from, &r.row.currency),
            amount(now, &r.row.currency)
        )));
    }
    let what = What::Price { plan_id, amount_minor: to, reason: "scheduled_increase".into(), note: Some(reason.into()), approved_by: None, until: None };
    let p = place(tx, r, before, Worked { on, what, says: vec![], given: Default::default(), price: None, too_much: None }, reason, actor).await?;
    save(tx, actor, &p, Some(increase)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_raised_late_or_with_less_notice_than_the_club_gives() {
        let day = |n: i64| NaiveDate::default() + chrono::Duration::days(n);
        // The day of the price, today, and what is said when it was committed on day 0 and the club gives 30 days.
        for (on, today, says) in [
            (40, 0, None),
            (40, 10, None),
            (40, 11, Some(NOTICE_SHORT)),
            (30, 0, None),
            (30, 1, Some(NOTICE_SHORT)),
            (40, 39, Some(NOTICE_SHORT)),
            (40, 40, Some(DAY_CAME)),
            (40, 90, Some(DAY_CAME)),
            // A person chose the short notice.
            (10, 0, None),
            (10, 1, None),
            (10, 2, Some(NOTICE_SHORT)),
            (1, 1, Some(DAY_CAME)),
        ] {
            assert_eq!(too_late(day(on), day(today), day(0), 30), says, "for day {on} on day {today}");
        }
    }
}
