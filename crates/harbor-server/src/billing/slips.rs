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
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::owed::{For, Owed};
use super::settings::Club;
use crate::app::App;
use crate::auth::Caller;
use crate::catalog;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result, Sent};

/// What a price has to be above, as so many times what it was or what the plan costs.
const TIMES: i64 = 5;
/// From so many members of a plan on, what the one in the middle pays says what it costs.
const ENOUGH: usize = 4;

/// The marks of a payer whom a run that starts by itself sets aside.
pub(super) const SLIPS: &str = "'{large,raised}'";
pub(super) const NOTE: &str = "This is far more than usual, so nobody is charged until a person has confirmed the amount.";

/// A price far above what the plan costs, or above what this person paid before.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RaisedPrice {
    pub membership_id: Uuid,
    pub plan: String,
    /// The price for a whole period.
    pub price_minor: i64,
    /// What they paid before, when the price was changed for them alone.
    pub was_minor: Option<i64>,
    /// What the plan costs others.
    pub plan_minor: Option<i64>,
    /// Who changed it. None when it is from the day they joined.
    pub changed_by: Option<String>,
    pub changed_at: Option<DateTime<Utc>>,
}

/// The prices of a month that are far too high and were never billed. One that changed for a whole plan is no slip of one person,
/// and counts towards the limit of the club instead.
pub(super) async fn raised(db: &mut PgConnection, club: &Club, now: &[Owed], last: NaiveDate) -> Result<HashMap<Uuid, RaisedPrice>> {
    let mut prices: HashMap<Uuid, (&Owed, i64)> = HashMap::new();
    for o in now.iter().filter(|o| o.what == For::Plan) {
        if let Some(l) = o.lines.iter().rev().find(|l| l.item == Item::Membership) {
            prices.insert(o.membership_id, (o, l.whole_minor));
        }
    }
    let mut paid: HashMap<Uuid, Vec<i64>> = HashMap::new();
    for (o, price) in prices.values() {
        paid.entry(o.plan_id).or_default().push(*price);
    }
    let shelf = catalog::prices(db, club.id, last).await?;
    let costs: HashMap<Uuid, i64> = paid
        .into_iter()
        .filter_map(|(plan, mut paid)| {
            paid.sort_unstable();
            let middle = (paid.len() >= ENOUGH).then(|| paid[(paid.len() - 1) / 2]);
            let listed = shelf.standing_price(plan).and_then(|v| v.money("amount")).filter(|(_, c)| *c == club.currency).map(|(a, _)| a);
            // A list nobody pays by says little, so the higher one counts.
            middle.max(listed).filter(|c| *c > 0).map(|c| (plan, c))
        })
        .collect();
    let far = |price: i64, from: Option<i64>| from.is_some_and(|f| f > 0 && price > f * TIMES);
    let asked: Vec<Uuid> =
        prices.iter().filter(|(_, (o, price))| far(*price, costs.get(&o.plan_id).copied()) || far(*price, o.was_minor)).map(|(m, _)| *m).collect();
    if asked.is_empty() {
        return Ok(HashMap::new());
    }
    #[allow(clippy::type_complexity)]
    let about: Vec<(Uuid, Option<String>, Option<String>, Option<DateTime<Utc>>, bool, bool, Option<i64>)> = sqlx::query_as(
        "SELECT m.id, CASE WHEN c.id IS NULL AND f.starts_on IS NOT NULL THEN 'price' ELSE c.kind END, c.made_by ->> 'name', c.made_at, coalesce(c.increase_id IS NOT NULL, false),
           (c.id IS NULL AND f.starts_on IS NULL AND m.billed_through IS NOT NULL)
             OR EXISTS (SELECT 1 FROM billing.billed_days b WHERE b.membership_id = m.id AND b.addon_id IS NULL
               AND CASE WHEN c.id IS NOT NULL THEN b.created_at > c.made_at ELSE f.starts_on IS NULL OR b.last_day >= f.starts_on END),
           k.amount_minor
         FROM memberships.membership m
         LEFT JOIN LATERAL (SELECT id, kind, made_by, made_at, increase_id FROM memberships.membership_change
           WHERE membership_id = m.id AND kind IN ('price', 'change_plan', 'transfer_club') AND state IN ('scheduled', 'done') AND effective_on <= $2 ORDER BY number DESC LIMIT 1) c ON true
         -- a price that came with the files of the system before, and was not billed there
         LEFT JOIN LATERAL (SELECT starts_on FROM memberships.brought_price
           WHERE membership_id = m.id AND starts_on <= $2 AND (ends_on IS NULL OR ends_on >= $2) AND (m.billed_through IS NULL OR starts_on > m.billed_through) ORDER BY starts_on DESC LIMIT 1) f ON true
         LEFT JOIN billing.confirmed k ON k.about = m.id
         WHERE m.id = ANY($1)",
    )
    .bind(&asked)
    .bind(last)
    .fetch_all(db)
    .await?;
    let mut out = HashMap::new();
    for (id, kind, changed_by, changed_at, with_plan, billed, confirmed) in about {
        let (o, price) = prices[&id];
        let cost = costs.get(&o.plan_id).copied();
        let was = o.was_minor.filter(|_| kind.as_deref() == Some("price") && !with_plan);
        if billed || confirmed.is_some_and(|c| price <= c) || !(far(price, cost) || far(price, was)) {
            continue;
        }
        let plan = o.plan.clone();
        out.insert(id, RaisedPrice { membership_id: id, plan, price_minor: price, was_minor: was, plan_minor: cost, changed_by, changed_at });
    }
    Ok(out)
}

/// The largest bill a person said is right, for each of these payers.
pub(super) async fn confirmed(db: &mut PgConnection, accounts: &[Uuid]) -> Result<HashMap<Uuid, i64>> {
    Ok(sqlx::query_as("SELECT about, amount_minor FROM billing.confirmed WHERE about = ANY($1)").bind(accounts).fetch_all(db).await?.into_iter().collect())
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

/// Say that an amount far above the usual one is right. Harbor then bills this payer by itself, and does not ask about the same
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
    sqlx::query(
        "INSERT INTO billing.confirmed (about, club_id, amount_minor, confirmed_by) SELECT a, $3, m, $4 FROM unnest($1::uuid[], $2::bigint[]) x(a, m)
         ON CONFLICT (about) DO UPDATE SET amount_minor = excluded.amount_minor, confirmed_by = excluded.confirmed_by, confirmed_at = now()",
    )
    .bind(about)
    .bind(amounts)
    .bind(club)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    let confirmed_at: DateTime<Utc> =
        sqlx::query_scalar("UPDATE billing.run_item SET confirmed_by = $2, confirmed_at = now(), updated_at = now() WHERE id = $1 RETURNING confirmed_at")
            .bind(item)
            .bind(&actor)
            .fetch_one(&mut **tx)
            .await?;
    audit(tx, &actor, "billing_amount.confirmed", ("account", account), None, None, Some(json!({ "total_minor": total }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &AmountConfirmed { id: item, confirmed_by: actor["name"].as_str().map(str::to_owned), confirmed_at })?;
    change.finish(&app, answer).await
}
