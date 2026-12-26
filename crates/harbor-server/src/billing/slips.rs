//! A price that was typed with a zero too many. Harbor sets its payer aside instead of charging it, until a person says that it
//! is right.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::{Cadence, Item};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::by_itself;
use super::owed::{For, Owed};
use super::runs;
use super::settings::{self, Club};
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

/// They were confirmed while another run was open.
const AFTER: &str = "A person confirmed the amount. Harbor bills them by itself once the run that is open now is over.";
const NEXT: &str = "A person confirmed the amount. The next billing run bills them.";
pub(super) const WRONG: &str = "A person said that this price is wrong. Undo it on the page of the member, and Harbor bills them by itself.";

/// The price of a plan or of an extra that is far above what it cost before, or above what this person paid.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RaisedPrice {
    pub membership_id: Uuid,
    /// The plan, or the extra by its name and how often it is paid.
    pub about_id: Uuid,
    /// The membership, or the extra of this one membership.
    pub own_id: Uuid,
    pub name: String,
    /// The price for a whole period.
    pub price_minor: i64,
    /// What they were last billed at.
    pub was_minor: Option<i64>,
    /// What it cost others before.
    pub usual_minor: Option<i64>,
    /// The first day of the price.
    pub from: Option<NaiveDate>,
    /// One answer holds for everybody who pays this price.
    pub for_all: bool,
    /// Who changed it. None when it is from the day they joined.
    pub changed_by: Option<String>,
    pub changed_at: Option<DateTime<Utc>>,
}

/// The prices of a month that are far too high.
#[derive(Default)]
pub(super) struct Found {
    /// The ones nobody has said yes to, by their membership.
    pub open: HashMap<Uuid, Vec<RaisedPrice>>,
    /// The sum of those a person said yes to.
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

fn far(price: i64, from: Option<i64>) -> bool {
    from.is_some_and(|f| f > 0 && price > f.saturating_mul(TIMES))
}

/// Finds the prices of a month that are far above what the plan or the extra cost before, or above what the member was last billed at.
pub(super) async fn raised(db: &mut PgConnection, club: &Club, now: &[Owed], last: NaiveDate) -> Result<Found> {
    let mut out = plans(db, club, now, last).await?;
    extras(db, club, now, last, &mut out).await?;
    Ok(out)
}

async fn plans(db: &mut PgConnection, club: &Club, now: &[Owed], last: NaiveDate) -> Result<Found> {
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
    // What the one in the middle paid is what the plan cost before. A few of them count only when the list is not lower.
    let few: HashMap<Uuid, i64> = by_plan.iter().map(|(plan, all)| (*plan, middle(all.clone()))).filter(|(_, m)| *m > 0).collect();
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
    let of_few = |plan: Uuid| few.get(&plan).map(|m| listed(plan).map_or(*m, |l| l.min(*m)));
    let cost_of = |plan: Uuid| before.get(&plan).copied().or_else(|| of_few(plan)).or_else(|| others(plan)).or_else(|| listed(plan));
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
            *out.settled.entry(id).or_default() += price;
            continue;
        }
        let (changed_by, changed_at, with_plan) = who.get(&id).map_or((None, None, false), |w| (w.1.clone(), w.2, w.3));
        let one = RaisedPrice {
            membership_id: id,
            about_id: o.plan_id,
            own_id: id,
            name: o.plan.clone(),
            price_minor: price,
            was_minor: was,
            usual_minor: cost,
            from: begins(o, price),
            for_all: with_plan || listed(o.plan_id) == Some(price) || same[&(o.plan_id, price)] > 1,
            changed_by,
            changed_at,
        };
        out.open.entry(id).or_default().push(one);
    }
    Ok(out)
}

/// An extra has no price in a list, so its name and how often it is paid say what is the same one.
type Named = (String, &'static str);

fn named(name: &str, cadence: Cadence) -> Named {
    let how = match cadence {
        Cadence::Once => "once",
        Cadence::Monthly => "monthly",
        Cadence::Yearly => "yearly",
    };
    (name.trim().to_lowercase(), how)
}

fn id_of((name, cadence): &Named) -> Uuid {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("extra {cadence} {name}").as_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    Uuid::new_v8(id)
}

struct Extra<'a> {
    of: &'a Owed,
    id: Uuid,
    name: &'a str,
    key: Named,
    price: i64,
}

/// What each membership at the club was last billed for the extras with these names, and how often each is paid.
async fn paid_for_extras(db: &mut PgConnection, club: Uuid, names: &[String], last: NaiveDate) -> Result<HashMap<(Uuid, Named), i64>> {
    let rows: Vec<(Uuid, String, String, i64)> = sqlx::query_as(
        "SELECT DISTINCT ON (membership_id, lower(name), cadence) membership_id, name, cadence, minor FROM (
           SELECT d.membership_id, btrim(x ->> 'name') AS name, coalesce(a.cadence, c.details ->> 'cadence') AS cadence, (x ->> 'whole_minor')::bigint AS minor, (x ->> 'to')::date AS day
           FROM memberships.membership m JOIN billing.billed_days d ON d.membership_id = m.id AND d.addon_id IS NOT NULL AND d.billed_by = 'harbor' AND d.last_day > $3::date - 800
             CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(d.made_of) = 'array' THEN d.made_of ELSE '[]' END) x
             LEFT JOIN memberships.membership_addon a ON a.id = d.addon_id
             LEFT JOIN memberships.membership_change c ON c.membership_id = d.membership_id AND c.kind = 'add_addon' AND c.details ->> 'addon_id' = d.addon_id::text
           WHERE m.club_id = $1 AND lower(btrim(x ->> 'name')) = ANY($2) AND x ->> 'what' = 'priced' AND coalesce(a.cadence, c.details ->> 'cadence') IS NOT NULL
           UNION ALL
           SELECT a.membership_id, btrim(a.name), a.cadence, a.amount_minor, billing.harbor_from(m.id) - 1
           FROM memberships.membership_addon a JOIN memberships.membership m ON m.id = a.membership_id
           WHERE m.club_id = $1 AND lower(btrim(a.name)) = ANY($2) AND a.starts_on < billing.harbor_from(m.id)) p
         ORDER BY membership_id, lower(name), cadence, day DESC",
    )
    .bind(club)
    .bind(names)
    .bind(last)
    .fetch_all(db)
    .await?;
    let cadence = |c: &str| match c {
        "once" => Cadence::Once,
        "yearly" => Cadence::Yearly,
        _ => Cadence::Monthly,
    };
    Ok(rows.into_iter().map(|(id, name, how, minor)| ((id, named(&name, cadence(&how))), minor)).collect())
}

/// The first extra of its name, against what the plan of the member costs. Without a price of the plan nothing says whether it is right.
fn too_much(o: &Owed, price: i64) -> bool {
    let plan = o.prices.iter().max_by_key(|p| p.0).map_or(0, |p| p.1);
    let year = match o.plan_cadence {
        Cadence::Monthly => plan.saturating_mul(12),
        Cadence::Yearly => plan,
        Cadence::Once => 0,
    };
    match o.cadence {
        _ if year <= 0 => price > 0,
        Cadence::Yearly => price > year,
        _ => price.saturating_mul(12) > year.saturating_mul(TIMES),
    }
}

async fn extras(db: &mut PgConnection, club: &Club, now: &[Owed], last: NaiveDate, out: &mut Found) -> Result<()> {
    let extra = |o: &'_ Owed| -> Option<(Uuid, i64)> {
        let For::Extra(id) = o.what else { return None };
        Some((id, o.lines.iter().map(|l| l.whole_minor).max()?))
    };
    let mut all: Vec<Extra> = Vec::new();
    for o in now {
        let Some((id, price)) = extra(o) else { continue };
        let name = o.lines.iter().find_map(|l| if let Item::Addon { name, .. } = &l.item { Some(name.as_str()) } else { None });
        if let Some(name) = name {
            all.push(Extra { of: o, id, name, key: named(name, o.cadence), price });
        }
    }
    if all.is_empty() {
        return Ok(());
    }
    let mut names: Vec<String> = all.iter().map(|e| e.key.0.clone()).collect();
    names.sort_unstable();
    names.dedup();
    let paid = paid_for_extras(db, club.id, &names, last).await?;
    let mut before: HashMap<&Named, Vec<i64>> = HashMap::new();
    for ((_, key), minor) in &paid {
        before.entry(key).or_default().push(*minor);
    }
    let mut today: HashMap<&Named, Vec<i64>> = HashMap::new();
    for e in &all {
        today.entry(&e.key).or_default().push(e.price);
    }
    let mut found: Vec<(&Extra, Option<i64>, Option<i64>)> = Vec::new();
    for e in &all {
        let was = paid.get(&(e.of.membership_id, e.key.clone())).copied();
        if was.is_some_and(|w| e.price <= w) {
            continue;
        }
        let billed = before.get(&e.key);
        // One nobody was billed for yet is held against what the others with it pay, and against the plan below.
        let usual = billed.or_else(|| today.get(&e.key).filter(|all| all.len() > 1)).map(|all| middle(all.clone())).filter(|m| *m > 0);
        let few = billed.is_none_or(|all| all.len() < ENOUGH);
        let first = billed.is_none() || usual.is_none();
        if far(e.price, usual) || first && too_much(e.of, e.price) || far(e.price, was) && (few || usual.is_none_or(|u| e.price > u)) {
            found.push((e, was, usual));
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = found.iter().map(|f| f.0.id).collect();
    let about: Vec<Uuid> = found.iter().flat_map(|f| [f.0.id, id_of(&f.0.key)]).collect();
    let said: Vec<(Uuid, i64)> = sqlx::query_as("SELECT about, amount_minor FROM billing.confirmed WHERE club_id = $1 AND about = ANY($2) AND is_right")
        .bind(club.id)
        .bind(&about)
        .fetch_all(&mut *db)
        .await?;
    type Who = (Uuid, Option<String>, DateTime<Utc>, NaiveDate);
    let who: Vec<Who> = sqlx::query_as(
        "SELECT (details ->> 'addon_id')::uuid, made_by ->> 'name', made_at, effective_on FROM memberships.membership_change
         WHERE membership_id = ANY($1) AND kind = 'add_addon' AND (details ->> 'addon_id')::uuid = ANY($2)",
    )
    .bind(found.iter().map(|f| f.0.of.membership_id).collect::<Vec<_>>())
    .bind(&ids)
    .fetch_all(db)
    .await?;
    for (e, was, usual) in found {
        let about_id = id_of(&e.key);
        if said.iter().any(|(about, amount)| *about == e.id && e.price <= *amount || *about == about_id && e.price == *amount) {
            *out.settled.entry(e.of.membership_id).or_default() += e.price;
            continue;
        }
        let by = who.iter().find(|w| w.0 == e.id);
        out.open.entry(e.of.membership_id).or_default().push(RaisedPrice {
            membership_id: e.of.membership_id,
            about_id,
            own_id: e.id,
            name: e.name.trim().to_owned(),
            price_minor: e.price,
            was_minor: was,
            usual_minor: usual,
            from: by.map(|w| w.3),
            for_all: true,
            changed_by: by.and_then(|w| w.1.clone()),
            changed_at: by.map(|w| w.2),
        });
    }
    Ok(())
}

/// The largest bill a person said is right, for each of these payers.
pub(super) async fn confirmed(db: &mut PgConnection, club: Uuid, accounts: &[Uuid]) -> Result<HashMap<Uuid, i64>> {
    let sql = "SELECT about, max(amount_minor) FROM billing.confirmed WHERE club_id = $1 AND about = ANY($2) AND is_right GROUP BY 1";
    Ok(sqlx::query_as(sql).bind(club).bind(accounts).fetch_all(db).await?.into_iter().collect())
}

/// The price of a plan or of an extra that is far above what it cost before. One answer holds for everybody who pays it.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PriceQuestion {
    /// The plan, or the extra by its name and how often it is paid.
    pub about_id: Uuid,
    pub name: String,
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
    let sql = "SELECT (x ->> 'about_id')::uuid AS about_id, min(x ->> 'name') AS name, (x ->> 'price_minor')::bigint AS price_minor,
          coalesce(mode() WITHIN GROUP (ORDER BY (x ->> 'was_minor')::bigint), min((x ->> 'usual_minor')::bigint)) AS was_minor, min((x ->> 'from')::date) AS first_day,
          count(DISTINCT x ->> 'membership_id') AS members, min(x ->> 'changed_by') AS changed_by, min((x ->> 'changed_at')::timestamptz) AS changed_at, min(k.confirmed_by ->> 'name') AS wrong_by
        FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id CROSS JOIN LATERAL jsonb_array_elements(i.raised) x
        LEFT JOIN billing.confirmed k ON k.club_id = r.club_id AND k.about = (x ->> 'about_id')::uuid AND k.amount_minor = (x ->> 'price_minor')::bigint AND NOT k.is_right
        WHERE i.run_id = $1 AND i.confirmed_at IS NULL AND i.state IN ('new', 'held') AND (x ->> 'for_all')::boolean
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

/// Holds a run for an answer, in the order a new run and the work on this one take their locks. None when there is no such run.
async fn hold(tx: &mut PgConnection, run: Uuid) -> Result<Option<Uuid>> {
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1 AND kind = 'bill'").bind(run).fetch_optional(&mut *tx).await?;
    if let Some(club) = club {
        by_itself::hold(tx, club).await?;
        sqlx::query("SELECT id FROM billing.run WHERE id = $1 FOR UPDATE").bind(run).execute(tx).await?;
    }
    Ok(club)
}

/// Lets those go on in a run whose amounts a person has all said yes to. True when the run has to go on for them.
async fn go_on(tx: &mut PgConnection, club: Uuid, run: Uuid, actor: &Value) -> Result<bool> {
    sqlx::query(
        "UPDATE billing.run_item i SET confirmed_by = $3, confirmed_at = now(), updated_at = now() WHERE i.run_id = $1 AND i.confirmed_at IS NULL AND i.state IN ('new', 'held') AND i.odd && '{large,raised}'
           AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(i.raised) x WHERE NOT EXISTS (SELECT 1 FROM billing.confirmed k WHERE k.club_id = $2 AND k.is_right
             AND (k.about = (x ->> 'about_id')::uuid AND k.amount_minor = (x ->> 'price_minor')::bigint OR k.about = (x ->> 'own_id')::uuid AND k.amount_minor >= (x ->> 'price_minor')::bigint)))
           AND ('large' <> ALL(i.odd) OR EXISTS (SELECT 1 FROM billing.confirmed k WHERE k.club_id = $2 AND k.is_right AND k.about = i.account_id AND k.amount_minor >= i.net_minor))",
    )
    .bind(run)
    .bind(club)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    let (state, busy): (String, bool) = sqlx::query_as(
        "SELECT state, EXISTS (SELECT 1 FROM billing.run WHERE club_id = $2 AND id <> $1 AND kind = 'bill' AND state IN ('previewing', 'ready', 'running', 'paused')) FROM billing.run WHERE id = $1",
    )
    .bind(run)
    .bind(club)
    .fetch_one(&mut *tx)
    .await?;
    let waits = state == "done" && busy;
    let mut note = None;
    if waits {
        // Another run is open. The daily look bills them after it, at a club Harbor bills by itself.
        let today = settings::club(tx, club).await?.today;
        let looks: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM billing.by_itself b JOIN billing.run r ON r.club_id = b.club_id WHERE b.club_id = $1 AND b.bills AND r.id = $2 AND r.period_start = date_trunc('month', $3::date)::date)",
        )
        .bind(club)
        .bind(run)
        .bind(today)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE billing.by_itself SET looked_at = NULL WHERE club_id = $1").bind(club).execute(&mut *tx).await?;
        note = Some(if looks { AFTER } else { NEXT });
    }
    // Payers who share a membership are billed together.
    let free = sqlx::query(
        "UPDATE billing.run_item SET state = CASE WHEN $3::text IS NULL THEN 'new' ELSE state END, note = $3, updated_at = now() WHERE run_id = $1 AND state = 'held' AND note = ANY($2)
           AND group_no NOT IN (SELECT group_no FROM billing.run_item WHERE run_id = $1 AND odd && '{large,raised}' AND confirmed_at IS NULL)",
    )
    .bind(run)
    .bind([NOTE, WRONG, AFTER, NEXT].as_slice())
    .bind(note)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if waits {
        return Ok(false);
    }
    if free > 0 && state == "done" {
        runs::goes_to(tx, run, "running", "billing_run.resumed", actor, None).await?;
    }
    Ok(free > 0 && ["done", "running"].contains(&state.as_str()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AnswerPrice {
    /// The `about_id` of the question.
    pub about_id: Uuid,
    pub price_minor: i64,
    /// False when the price is wrong. Its members are then billed once it is corrected.
    pub is_right: bool,
}

/// Say whether a price of a plan or of an extra that is far above what it cost before is right. One answer holds for everybody who pays exactly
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
    let club = hold(tx, id).await?.ok_or_else(|| Error::not_found("billing run"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "billing run")?;
    }
    let asked = questions(tx, id).await?.into_iter().find(|q| q.about_id == body.about_id && q.price_minor == body.price_minor);
    let asked = asked.ok_or_else(|| Error::conflict("Nobody asks about this price here any more."))?;
    let actor = caller.actor();
    said(tx, club, &[body.about_id], &[body.price_minor], body.is_right, &actor).await?;
    let what = json!({ "name": asked.name, "price_minor": asked.price_minor, "was_minor": asked.was_minor, "members": asked.members });
    let done = if body.is_right { "billing_price.confirmed" } else { "billing_price.refused" };
    audit(tx, &actor, done, ("club", club), None, None, Some(what)).await?;
    let mut goes_on = false;
    if body.is_right {
        goes_on = go_on(tx, club, id, &actor).await?;
    } else {
        sqlx::query(
            "UPDATE billing.run_item SET note = $4, updated_at = now() WHERE run_id = $1 AND state = 'held' AND note = $5
               AND EXISTS (SELECT 1 FROM jsonb_array_elements(raised) x WHERE (x ->> 'about_id')::uuid = $2 AND (x ->> 'price_minor')::bigint = $3)",
        )
        .bind(id)
        .bind(body.about_id)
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
    let club = hold(tx, id).await?.ok_or_else(|| Error::not_found("payer"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "payer")?;
    }
    type Row = (Uuid, String, i64, i64, bool, Value, bool);
    let row: Option<Row> = sqlx::query_as(
        "SELECT i.account_id, i.state, i.net_minor, i.total_minor, 'large' = ANY(i.odd), i.raised, i.confirmed_at IS NOT NULL
         FROM billing.run_item i WHERE i.id = $1 AND i.run_id = $2 FOR UPDATE",
    )
    .bind(item)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (account, state, net, total, large, raised, already) = row.ok_or_else(|| Error::not_found("payer"))?;
    let raised: Vec<RaisedPrice> = serde_json::from_value(raised)?;
    if already || !["new", "held"].contains(&state.as_str()) || !(large || !raised.is_empty()) {
        return Err(Error::conflict("There is no amount to confirm here any more."));
    }
    if total != body.total_minor {
        return Err(Error::stale());
    }
    let actor = caller.actor();
    let all = raised.iter().map(|r| (r.own_id, r.price_minor)).chain(large.then_some((account, net)));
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
