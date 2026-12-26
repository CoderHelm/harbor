//! A price that was typed with a zero too many. Harbor sets its payer aside instead of charging it, until a person says that it
//! is right.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::Item;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::owed::{For, Owed};
use super::runs;
use super::settings::Club;
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::catalog;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result, Sent};

/// What a price has to be above, as so many times what it was or what the plan cost before.
const TIMES: i64 = 5;
/// From so many members of a plan on, what the one in the middle paid says what it cost.
const ENOUGH: usize = 4;

/// The marks of a payer whom a run that starts by itself sets aside.
pub(super) const SLIPS: &str = "'{large,raised}'";
pub(super) const NOTE: &str = "This is far more than usual, so nobody is charged until a person has confirmed the amount.";

pub(super) const WRONG: &str = "A person said that this price is wrong. Harbor bills them by itself once it is corrected.";

/// A price far above what the plan cost before, or above what this person paid.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RaisedPrice {
    pub membership_id: Uuid,
    pub plan_id: Uuid,
    pub plan: String,
    /// The price for a whole period.
    pub price_minor: i64,
    /// What they were last billed at.
    pub was_minor: Option<i64>,
    /// What the plan cost others before.
    pub plan_minor: Option<i64>,
    /// The first day of the price.
    pub from: Option<NaiveDate>,
    /// It is the price of the plan, so one answer holds for everybody who pays it.
    pub whole_plan: bool,
    /// Who changed it. None when it is from the day they joined.
    pub changed_by: Option<String>,
    pub changed_at: Option<DateTime<Utc>>,
}

/// The prices of a month that are far too high.
#[derive(Default)]
pub(super) struct Found {
    /// The ones nobody has said yes to.
    pub open: HashMap<Uuid, RaisedPrice>,
    /// The prices of those a person said yes to.
    pub settled: HashMap<Uuid, i64>,
}

/// What a membership was last billed at, by Harbor or by the system before.
struct Paid {
    plan_id: Uuid,
    minor: i64,
}

async fn last_paid(db: &mut PgConnection, prices: &HashMap<Uuid, (&Owed, i64)>, last: NaiveDate) -> Result<HashMap<Uuid, Paid>> {
    let all: Vec<Uuid> = prices.keys().copied().collect();
    let by_harbor: Vec<(Uuid, Uuid, i64, NaiveDate)> = sqlx::query_as(
        "SELECT DISTINCT ON (d.membership_id) d.membership_id, (x ->> 'plan_id')::uuid, (x ->> 'whole_minor')::bigint, (x ->> 'to')::date
         FROM billing.billed_days d, jsonb_array_elements(CASE WHEN jsonb_typeof(d.made_of) = 'array' THEN d.made_of ELSE '[]' END) x
         WHERE d.membership_id = ANY($1) AND d.addon_id IS NULL AND d.billed_by = 'harbor' AND d.last_day > $2::date - 800 AND x ->> 'what' = 'priced'
         ORDER BY d.membership_id, d.last_day DESC, (x ->> 'to')::date DESC",
    )
    .bind(&all)
    .bind(last)
    .fetch_all(&mut *db)
    .await?;
    let mut out: HashMap<Uuid, Paid> = HashMap::new();
    let standing = |o: &Owed, day: NaiveDate| o.prices.iter().filter(|p| p.0 <= day).max_by_key(|p| p.0).map(|p| p.1);
    for (id, plan_id, minor, day) in by_harbor {
        let o = prices[&id].0;
        // A low price for a while says nothing about the price that comes after it.
        let while_low = o.for_a_while.iter().any(|(from, to)| *from <= day && to.is_none_or(|t| t >= day));
        let minor = if while_low { minor.max(standing(o, day).unwrap_or(0)) } else { minor };
        out.insert(id, Paid { plan_id, minor });
    }
    let elsewhere: Vec<(Uuid, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT m.id, greatest(m.billed_through, (SELECT max(d.last_day) FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.billed_by <> 'harbor'))
         FROM memberships.membership m WHERE m.id = ANY($1)",
    )
    .bind(&all)
    .fetch_all(db)
    .await?;
    for (id, day) in elsewhere {
        let o = prices[&id].0;
        if let (false, Some(minor)) = (out.contains_key(&id), day.and_then(|day| standing(o, day))) {
            out.insert(id, Paid { plan_id: o.plan_id, minor });
        }
    }
    Ok(out)
}

fn middle(mut all: Vec<i64>) -> i64 {
    all.sort_unstable();
    all[(all.len() - 1) / 2]
}

/// Finds the prices of a month that are far above what the plan cost before, or above what the member was last billed at.
pub(super) async fn raised(db: &mut PgConnection, club: &Club, now: &[Owed], last: NaiveDate) -> Result<Found> {
    let mut prices: HashMap<Uuid, (&Owed, i64)> = HashMap::new();
    for o in now.iter().filter(|o| o.what == For::Plan) {
        // The highest of the month, since a price that was corrected later still counts for the days before.
        if let Some(price) = o.lines.iter().filter(|l| l.item == Item::Membership).map(|l| l.whole_minor).max() {
            prices.insert(o.membership_id, (o, price));
        }
    }
    let paid = last_paid(db, &prices, last).await?;
    let mut by_plan: HashMap<Uuid, Vec<i64>> = HashMap::new();
    for p in paid.values() {
        by_plan.entry(p.plan_id).or_default().push(p.minor);
    }
    // What the one in the middle paid is what the plan cost before.
    let before: HashMap<Uuid, i64> =
        by_plan.into_iter().filter(|(_, all)| all.len() >= ENOUGH).map(|(plan, all)| (plan, middle(all))).filter(|(_, middle)| *middle > 0).collect();
    let mut today: HashMap<Uuid, Vec<i64>> = HashMap::new();
    for (o, price) in prices.values() {
        today.entry(o.plan_id).or_default().push(*price);
    }
    let shelf = catalog::prices(db, club.id, last).await?;
    let listed = |plan: Uuid| shelf.standing_price(plan).and_then(|v| v.money("amount")).filter(|(a, c)| *c == club.currency && *a > 0).map(|(a, _)| a);
    // A plan nobody was billed for yet is held against what the others in it pay, and one with few members against its list price.
    let others = |plan: Uuid| today.get(&plan).filter(|all| all.len() >= ENOUGH).map(|all| middle(all.clone())).filter(|m| *m > 0);
    let cost_of = |plan: Uuid| before.get(&plan).copied().or_else(|| others(plan)).or_else(|| listed(plan));
    let far = |price: i64, from: Option<i64>| from.is_some_and(|f| f > 0 && price > f.saturating_mul(TIMES));
    let mut found: HashMap<Uuid, (&Owed, i64, Option<i64>, Option<i64>)> = HashMap::new();
    for (id, (o, price)) in &prices {
        let was = paid.get(id).filter(|p| p.plan_id == o.plan_id).map(|p| p.minor);
        if was.is_some_and(|w| *price <= w) {
            continue;
        }
        // Whoever comes off a low price of their own to the one the others pay is no slip.
        if far(*price, cost_of(o.plan_id)) || far(*price, was) && before.get(&o.plan_id).is_none_or(|c| price > c) {
            found.insert(*id, (*o, *price, was, cost_of(o.plan_id)));
        }
    }
    if found.is_empty() {
        return Ok(Found::default());
    }
    let ids: Vec<Uuid> = found.keys().copied().collect();
    let about: Vec<Uuid> = ids.iter().copied().chain(found.values().map(|f| f.0.plan_id)).collect();
    let said: Vec<(Uuid, i64)> = sqlx::query_as("SELECT about, amount_minor FROM billing.confirmed WHERE club_id = $1 AND about = ANY($2) AND is_right")
        .bind(club.id)
        .bind(&about)
        .fetch_all(&mut *db)
        .await?;
    let begins = |o: &Owed, price: i64| o.prices.iter().filter(|p| p.1 == price).map(|p| p.0).max();
    let days: Vec<NaiveDate> = found.values().map(|f| begins(f.0, f.1).unwrap_or(last)).collect();
    type Who = (Uuid, Option<String>, Option<DateTime<Utc>>, bool);
    let who: Vec<Who> = sqlx::query_as(
        "SELECT DISTINCT ON (c.membership_id) c.membership_id, c.made_by ->> 'name', c.made_at, c.increase_id IS NOT NULL
         FROM unnest($1::uuid[], $2::date[]) f(id, day) JOIN memberships.membership_change c ON c.membership_id = f.id
         WHERE c.kind IN ('price', 'change_plan', 'transfer_club') AND c.state IN ('scheduled', 'done') AND c.effective_on <= f.day ORDER BY c.membership_id, c.effective_on DESC, c.number DESC",
    )
    .bind(&ids)
    .bind(&days)
    .fetch_all(db)
    .await?;
    let who: HashMap<Uuid, Who> = who.into_iter().map(|w| (w.0, w)).collect();
    let mut same: HashMap<(Uuid, i64), usize> = HashMap::new();
    for (o, price, ..) in found.values() {
        *same.entry((o.plan_id, *price)).or_default() += 1;
    }
    let mut out = Found::default();
    for (id, (o, price, was, cost)) in found {
        if said.iter().any(|(about, amount)| *about == id && price <= *amount || *about == o.plan_id && price == *amount) {
            out.settled.insert(id, price);
            continue;
        }
        let (changed_by, changed_at, with_plan) = who.get(&id).map_or((None, None, false), |w| (w.1.clone(), w.2, w.3));
        let one = RaisedPrice {
            membership_id: id,
            plan_id: o.plan_id,
            plan: o.plan.clone(),
            price_minor: price,
            was_minor: was,
            plan_minor: cost,
            from: begins(o, price),
            whole_plan: with_plan || listed(o.plan_id) == Some(price) || same[&(o.plan_id, price)] > 1,
            changed_by,
            changed_at,
        };
        out.open.insert(id, one);
    }
    Ok(out)
}

/// The largest bill a person said is right, for each of these payers.
pub(super) async fn confirmed(db: &mut PgConnection, club: Uuid, accounts: &[Uuid]) -> Result<HashMap<Uuid, i64>> {
    let sql = "SELECT about, max(amount_minor) FROM billing.confirmed WHERE club_id = $1 AND about = ANY($2) AND is_right GROUP BY 1";
    Ok(sqlx::query_as(sql).bind(club).bind(accounts).fetch_all(db).await?.into_iter().collect())
}

/// A price of a plan that is far above what it cost before. One answer holds for everybody who pays it.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PriceQuestion {
    pub plan_id: Uuid,
    pub plan: String,
    pub price_minor: i64,
    /// What it cost before.
    pub was_minor: Option<i64>,
    pub first_day: Option<NaiveDate>,
    /// How many memberships of this run have it.
    pub members: i64,
    pub changed_by: Option<String>,
    pub changed_at: Option<DateTime<Utc>>,
    /// Who said that it is wrong. Its members are billed once it is corrected.
    pub wrong_by: Option<String>,
}

pub(super) async fn questions(db: &mut PgConnection, run: Uuid) -> Result<Vec<PriceQuestion>> {
    let sql = "SELECT (x ->> 'plan_id')::uuid AS plan_id, min(x ->> 'plan') AS plan, (x ->> 'price_minor')::bigint AS price_minor,
          coalesce(mode() WITHIN GROUP (ORDER BY (x ->> 'was_minor')::bigint), min((x ->> 'plan_minor')::bigint)) AS was_minor, min((x ->> 'from')::date) AS first_day,
          count(DISTINCT x ->> 'membership_id') AS members, min(x ->> 'changed_by') AS changed_by, min((x ->> 'changed_at')::timestamptz) AS changed_at, min(k.confirmed_by ->> 'name') AS wrong_by
        FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id CROSS JOIN LATERAL jsonb_array_elements(i.raised) x
        LEFT JOIN billing.confirmed k ON k.club_id = r.club_id AND k.about = (x ->> 'plan_id')::uuid AND k.amount_minor = (x ->> 'price_minor')::bigint AND NOT k.is_right
        WHERE i.run_id = $1 AND i.confirmed_at IS NULL AND i.state IN ('new', 'held') AND (x ->> 'whole_plan')::boolean
          -- Whoever a later run of the month billed is not asked about any more.
          AND NOT EXISTS (SELECT 1 FROM billing.run_item l JOIN billing.run lr ON lr.id = l.run_id WHERE l.account_id = i.account_id AND l.id > i.id AND lr.club_id = r.club_id AND lr.kind = 'bill'
            AND lr.period_start = r.period_start AND l.state NOT IN ('new', 'held', 'gone')) GROUP BY 1, 3 ORDER BY 6 DESC, 2, 3";
    Ok(sqlx::query_as(sql).bind(run).fetch_all(db).await?)
}

async fn said(tx: &mut PgConnection, club: Uuid, about: &[Uuid], amounts: &[i64], is_right: bool, actor: &Value) -> Result<()> {
    sqlx::query(
        "INSERT INTO billing.confirmed (club_id, about, amount_minor, is_right, confirmed_by) SELECT $1, a, m, $4, $5 FROM unnest($2::uuid[], $3::bigint[]) x(a, m)
         ON CONFLICT (club_id, about, amount_minor) DO UPDATE SET is_right = excluded.is_right, confirmed_by = excluded.confirmed_by, confirmed_at = now()",
    )
    .bind(club)
    .bind(about)
    .bind(amounts)
    .bind(is_right)
    .bind(actor)
    .execute(tx)
    .await?;
    Ok(())
}

/// Lets those go on in a run whose amounts a person has all said yes to. True when the run has to go on for them.
async fn go_on(tx: &mut PgConnection, club: Uuid, run: Uuid, actor: &Value) -> Result<bool> {
    sqlx::query(
        "UPDATE billing.run_item i SET confirmed_by = $3, confirmed_at = now(), updated_at = now() WHERE i.run_id = $1 AND i.confirmed_at IS NULL AND i.odd && '{large,raised}'
           AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(i.raised) x WHERE NOT EXISTS (SELECT 1 FROM billing.confirmed k WHERE k.club_id = $2 AND k.is_right
             AND (k.about = (x ->> 'plan_id')::uuid AND k.amount_minor = (x ->> 'price_minor')::bigint OR k.about = (x ->> 'membership_id')::uuid AND k.amount_minor >= (x ->> 'price_minor')::bigint)))
           AND ('large' <> ALL(i.odd) OR EXISTS (SELECT 1 FROM billing.confirmed k WHERE k.club_id = $2 AND k.is_right AND k.about = i.account_id AND k.amount_minor >= i.net_minor))",
    )
    .bind(run)
    .bind(club)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    let (state, busy): (String, bool) = sqlx::query_as(
        "SELECT state, EXISTS (SELECT 1 FROM billing.run WHERE club_id = $2 AND id <> $1 AND kind = 'bill' AND state IN ('previewing', 'ready', 'running', 'paused')) FROM billing.run WHERE id = $1 FOR UPDATE",
    )
    .bind(run)
    .bind(club)
    .fetch_one(&mut *tx)
    .await?;
    if state == "done" && busy {
        // Another run is open. The daily look bills them after it.
        sqlx::query("UPDATE billing.by_itself SET looked_at = NULL WHERE club_id = $1").bind(club).execute(tx).await?;
        return Ok(false);
    }
    // Payers who share a membership are billed together.
    let free = sqlx::query(
        "UPDATE billing.run_item SET state = 'new', note = NULL, updated_at = now() WHERE run_id = $1 AND state = 'held' AND note = ANY($2)
           AND group_no NOT IN (SELECT group_no FROM billing.run_item WHERE run_id = $1 AND odd && '{large,raised}' AND confirmed_at IS NULL)",
    )
    .bind(run)
    .bind([NOTE, WRONG].as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if free > 0 && state == "done" {
        runs::goes_to(tx, run, "running", "billing_run.resumed", actor, None).await?;
    }
    Ok(free > 0 && ["done", "running"].contains(&state.as_str()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AnswerPrice {
    pub plan_id: Uuid,
    pub price_minor: i64,
    /// False when the price is wrong. Its members are then billed once it is corrected.
    pub is_right: bool,
}

/// Say whether a price of a plan that is far above what it cost before is right. One answer holds for everybody who pays exactly
/// this price at the club. After a yes the run goes on and bills them. Only a person who signed in within the last ten minutes can do this.
#[utoipa::path(post, path = "/v1/billing/runs/{id}/prices", operation_id = "answerBillingRunPrice", tag = "Billing", params(("id" = Uuid, Path)), request_body = AnswerPrice,
    responses((status = 200, body = runs::BillingRun), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AnswerPrice>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/runs/{id}/prices"));
    let tx = &mut change.tx;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1 AND kind = 'bill'").bind(id).fetch_optional(&mut **tx).await?;
    let club = club.ok_or_else(|| Error::not_found("billing run"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "billing run")?;
    }
    let asked = questions(tx, id).await?.into_iter().find(|q| q.plan_id == body.plan_id && q.price_minor == body.price_minor);
    let asked = asked.ok_or_else(|| Error::conflict("Nobody asks about this price here any more."))?;
    let actor = caller.actor();
    said(tx, club, &[body.plan_id], &[body.price_minor], body.is_right, &actor).await?;
    let what = json!({ "plan": asked.plan, "price_minor": asked.price_minor, "was_minor": asked.was_minor, "members": asked.members });
    let done = if body.is_right { "billing_price.confirmed" } else { "billing_price.refused" };
    audit(tx, &actor, done, ("club", club), None, None, Some(what)).await?;
    let mut goes_on = false;
    if body.is_right {
        goes_on = go_on(tx, club, id, &actor).await?;
    } else {
        sqlx::query(
            "UPDATE billing.run_item SET note = $4, updated_at = now() WHERE run_id = $1 AND state = 'held' AND note = $5
               AND EXISTS (SELECT 1 FROM jsonb_array_elements(raised) x WHERE (x ->> 'plan_id')::uuid = $2 AND (x ->> 'price_minor')::bigint = $3)",
        )
        .bind(id)
        .bind(body.plan_id)
        .bind(body.price_minor)
        .bind(WRONG)
        .bind(NOTE)
        .execute(&mut **tx)
        .await?;
    }
    let run = runs::one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, run.row.version, &run)?;
    let answer = change.finish(&app, answer).await?;
    if goes_on {
        app.start(Job::Bill(id)).await?;
    }
    Ok(answer)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ConfirmAmount {
    /// The amount with tax that you saw, so nobody confirms another one.
    pub total_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct AmountConfirmed {
    pub id: Uuid,
    pub confirmed_by: Option<String>,
    pub confirmed_at: DateTime<Utc>,
}

/// Say that an amount far above the usual one is right. The run then goes on and bills this payer, and Harbor does not ask about the same
/// price again. A higher one is asked about anew. Only a person who signed in within the last ten minutes can do this.
#[utoipa::path(post, path = "/v1/billing/runs/{id}/items/{item}/confirm", operation_id = "confirmBillingRunItem", tag = "Billing", params(("id" = Uuid, Path), ("item" = Uuid, Path)), request_body = ConfirmAmount,
    responses((status = 200, body = AmountConfirmed), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn confirm(
    State(app): State<App>,
    caller: Caller,
    Path((id, item)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<ConfirmAmount>,
) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/runs/{id}/items/{item}/confirm"));
    let tx = &mut change.tx;
    type Row = (Uuid, Uuid, String, i64, i64, bool, Value, bool);
    let row: Option<Row> = sqlx::query_as(
        "SELECT r.club_id, i.account_id, i.state, i.net_minor, i.total_minor, 'large' = ANY(i.odd), i.raised, i.confirmed_at IS NOT NULL
         FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.id = $1 AND r.id = $2 AND r.kind = 'bill' FOR UPDATE OF i",
    )
    .bind(item)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, account, state, net, total, large, raised, already) = row.ok_or_else(|| Error::not_found("payer"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "payer")?;
    }
    let raised: Vec<RaisedPrice> = serde_json::from_value(raised)?;
    if already || !["new", "held"].contains(&state.as_str()) || !(large || !raised.is_empty()) {
        return Err(Error::conflict("There is no amount to confirm here any more."));
    }
    if total != body.total_minor {
        return Err(Error::stale());
    }
    let actor = caller.actor();
    let all = raised.iter().map(|r| (r.membership_id, r.price_minor)).chain(large.then_some((account, net)));
    let (about, amounts): (Vec<Uuid>, Vec<i64>) = all.unzip();
    said(tx, club, &about, &amounts, true, &actor).await?;
    let goes_on = go_on(tx, club, id, &actor).await?;
    let confirmed_at: DateTime<Utc> = sqlx::query_scalar("SELECT confirmed_at FROM billing.run_item WHERE id = $1").bind(item).fetch_one(&mut **tx).await?;
    audit(tx, &actor, "billing_amount.confirmed", ("account", account), None, None, Some(json!({ "total_minor": total }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &AmountConfirmed { id: item, confirmed_by: actor["name"].as_str().map(str::to_owned), confirmed_at })?;
    let answer = change.finish(&app, answer).await?;
    if goes_on {
        app.start(Job::Bill(id)).await?;
    }
    Ok(answer)
}
