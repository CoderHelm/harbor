//! A price that was typed with a zero too many. Harbor sets its payer aside instead of charging it, until a person says that it
//! is right.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::{Cadence, Item, What};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::by_itself;
use super::fees::Fee;
use super::owed::{For, Owed, Single};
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

/// The marks of a payer whom a run sets aside when it starts.
pub(super) const SLIPS: &str = "'{large,raised}'";
pub(super) const NOTE: &str = "This is far more than usual. This payer is not charged until a person confirms the amount.";
/// For whoever shares a membership with somebody set aside. Their own amount is not what is asked about.
pub(super) const SHARES: &str =
    "Somebody who shares a membership with this payer has an amount far above the usual. This payer is not charged until a person confirms it.";

/// They were confirmed while another run was open.
const AFTER: &str = "A person confirmed the amount. Harbor bills them by itself once the run that is open now is over.";
const NEXT: &str = "A person confirmed the amount. The next billing run bills them.";
pub(super) const WRONG_FEE: &str = "A person said that this fee is wrong. Let it go or undo it on the page of the member, and Harbor bills the rest by itself.";
pub(super) const WRONG_JOINING: &str =
    "A person said that this joining fee is wrong. Let it go under Months not billed, and correct it on the plan. Harbor bills the rest by itself.";
pub(super) const WRONG: &str = "A person said that this price is wrong. Undo it on the page of the member, and Harbor bills them by itself.";

/// What an amount that is asked about is for.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Plan,
    Extra,
    /// A late cancel, a no show, a freeze or leaving early.
    Fee,
    /// The fee of a plan on joining.
    Joining,
    /// All that is billed later for days that were billed before.
    Corrected,
}

/// The price of a plan or of an extra that is far above what it cost before, or above what this person paid.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RaisedPrice {
    pub kind: Kind,
    /// For a fee of somebody without one, the person.
    pub membership_id: Uuid,
    /// The plan, or the extra by its name and how often it is paid.
    pub about_id: Uuid,
    /// The membership, its fee for a freeze or for leaving, the extra of this one membership, or the person with the fee.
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
    /// The fees for late cancels and no shows that nobody has said yes to, by their booking.
    pub fees: HashMap<Uuid, RaisedPrice>,
    /// The sum of those a person said yes to.
    pub settled: HashMap<Uuid, i64>,
}

/// What a membership was last billed at, by Harbor or by the system before. A bill by hand is a yes for that one bill, so it says
/// nothing about the next.
struct Paid {
    plan_id: Uuid,
    minor: i64,
}

async fn last_paid(db: &mut PgConnection, of: &HashMap<Uuid, &Owed>, last: NaiveDate) -> Result<HashMap<Uuid, Paid>> {
    let all: Vec<Uuid> = of.keys().copied().collect();
    let by_harbor: Vec<(Uuid, Uuid, i64, NaiveDate)> = sqlx::query_as(
        "SELECT DISTINCT ON (d.membership_id) d.membership_id, (x ->> 'plan_id')::uuid, (x ->> 'whole_minor')::bigint, (x ->> 'to')::date
         FROM billing.billed_days d, jsonb_array_elements(CASE WHEN jsonb_typeof(d.made_of) = 'array' THEN d.made_of ELSE '[]' END) x
         WHERE d.membership_id = ANY($1) AND d.addon_id IS NULL AND d.billed_by = 'harbor' AND d.last_day > $2::date - 800 AND x ->> 'what' = 'priced'
           AND NOT EXISTS (SELECT 1 FROM billing.missed_days s WHERE s.membership_id = d.membership_id AND s.addon_id IS NULL AND s.how = 'billed' AND s.first_day = d.first_day)
         ORDER BY d.membership_id, d.last_day DESC, (x ->> 'to')::date DESC",
    )
    .bind(&all)
    .bind(last)
    .fetch_all(&mut *db)
    .await?;
    let mut out: HashMap<Uuid, Paid> = HashMap::new();
    for (id, plan_id, minor, day) in by_harbor {
        let o = of[&id];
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
        let o = of[&id];
        if let (false, Some(minor)) = (out.contains_key(&id), day.and_then(|day| standing(o, day))) {
            out.insert(id, Paid { plan_id: o.plan_id, minor });
        }
    }
    Ok(out)
}

fn standing(o: &Owed, day: NaiveDate) -> Option<i64> {
    o.prices.iter().filter(|p| p.0 <= day).max_by_key(|p| p.0).map(|p| p.1)
}

/// What a year of a price comes to. A plan that is paid once has none.
fn a_year(cadence: Cadence, price: i64) -> i64 {
    match cadence {
        Cadence::Monthly => price.saturating_mul(12),
        Cadence::Yearly => price,
        Cadence::Once => 0,
    }
}

fn middle(mut all: Vec<i64>) -> i64 {
    all.sort_unstable();
    all[(all.len() - 1) / 2]
}

fn far(price: i64, from: Option<i64>) -> bool {
    from.is_some_and(|f| f > 0 && price > f.saturating_mul(TIMES))
}

/// Finds what is far too high in a month: the prices of plans and extras, also those of billed days that a bill asks more for now, all
/// that is asked later for one membership, and fees.
pub(super) async fn raised(db: &mut PgConnection, club: &Club, now: &[Owed], dearer: &[(Owed, i64)], noted: &[Fee], last: NaiveDate) -> Result<Found> {
    let all: Vec<&Owed> = now.iter().chain(dearer.iter().map(|d| &d.0)).collect();
    let mut out = plans(db, club, &all, last).await?;
    extras(db, club, &all, last, &mut out).await?;
    corrected(db, club, now, dearer, &mut out).await?;
    single_fees(db, club, &all, &mut out).await?;
    fees(db, club, now, noted, last, &mut out).await?;
    Ok(out)
}

/// A plan that some membership is to be billed for.
struct Price<'a> {
    of: &'a Owed,
    plan_id: Uuid,
    minor: i64,
    was: Option<i64>,
    usual: Option<i64>,
}

async fn plans(db: &mut PgConnection, club: &Club, all: &[&Owed], last: NaiveDate) -> Result<Found> {
    // The highest of each plan, since a price that was corrected later still counts for the days before.
    let mut prices: HashMap<(Uuid, Uuid), Price> = HashMap::new();
    let mut of: HashMap<Uuid, &Owed> = HashMap::new();
    for o in all {
        let found: Vec<(Uuid, i64)> = match o.what {
            For::Plan => o.lines.iter().filter(|l| l.item == Item::Membership).map(|l| (l.plan_id, l.whole_minor)).collect(),
            // What leaving early costs is a part of the price on that day.
            For::Once(_) => standing(o, o.from).map(|p| (o.plan_id, p)).into_iter().collect(),
            For::Extra(_) => continue,
        };
        for (plan_id, minor) in found {
            of.entry(o.membership_id).or_insert(o);
            let one = prices.entry((o.membership_id, plan_id)).or_insert(Price { of: o, plan_id, minor, was: None, usual: None });
            if minor > one.minor {
                (one.of, one.minor) = (o, minor);
            }
        }
    }
    let paid = last_paid(db, &of, last).await?;
    let mut by_plan: HashMap<Uuid, Vec<i64>> = HashMap::new();
    for p in paid.values() {
        by_plan.entry(p.plan_id).or_default().push(p.minor);
    }
    // What the one in the middle paid is what the plan cost before. A few of them count only when the list is not lower.
    let few: HashMap<Uuid, i64> = by_plan.iter().map(|(plan, all)| (*plan, middle(all.clone()))).filter(|(_, m)| *m > 0).collect();
    let before: HashMap<Uuid, i64> =
        by_plan.into_iter().filter(|(_, all)| all.len() >= ENOUGH).map(|(plan, all)| (plan, middle(all))).filter(|(_, middle)| *middle > 0).collect();
    let mut today: HashMap<Uuid, Vec<i64>> = HashMap::new();
    for p in prices.values() {
        today.entry(p.plan_id).or_default().push(p.minor);
    }
    let shelf = catalog::prices(db, club.id, last).await?;
    let listed = |plan: Uuid| shelf.standing_price(plan).and_then(|v| v.money("amount")).filter(|(a, c)| *c == club.currency && *a > 0).map(|(a, _)| a);
    // A plan nobody was billed for yet is held against what the others in it pay, and one with few members against its list price.
    let others = |plan: Uuid| today.get(&plan).filter(|all| all.len() >= ENOUGH).map(|all| middle(all.clone())).filter(|m| *m > 0);
    let of_few = |plan: Uuid| few.get(&plan).map(|m| listed(plan).map_or(*m, |l| l.min(*m)));
    let cost_of = |plan: Uuid| before.get(&plan).copied().or_else(|| of_few(plan)).or_else(|| others(plan)).or_else(|| listed(plan));
    let mut found: Vec<Price> = Vec::new();
    for ((id, plan), mut p) in prices {
        p.was = paid.get(&id).filter(|p| p.plan_id == plan).map(|p| p.minor);
        if p.was.is_some_and(|w| p.minor <= w) {
            continue;
        }
        p.usual = cost_of(plan);
        // Whoever comes off a low price of their own to the one the others pay is no slip.
        if far(p.minor, p.usual) || far(p.minor, p.was) && before.get(&plan).is_none_or(|c| p.minor > *c) {
            found.push(p);
        }
    }
    if found.is_empty() {
        return Ok(Found::default());
    }
    let ids: Vec<Uuid> = found.iter().map(|p| p.of.membership_id).collect();
    let about: Vec<Uuid> = found.iter().flat_map(|p| [p.of.membership_id, p.plan_id]).collect();
    let said = right(db, club.id, &about).await?;
    let begins = |p: &Price| p.of.prices.iter().filter(|x| x.1 == p.minor).map(|x| x.0).max();
    let days: Vec<NaiveDate> = found.iter().map(|p| begins(p).unwrap_or(last)).collect();
    type Who = (i64, Option<String>, Option<DateTime<Utc>>, bool);
    let who: Vec<Who> = sqlx::query_as(
        "SELECT DISTINCT ON (f.n) f.n - 1, c.made_by ->> 'name', c.made_at, c.increase_id IS NOT NULL
         FROM unnest($1::uuid[], $2::date[]) WITH ORDINALITY f(id, day, n) JOIN memberships.membership_change c ON c.membership_id = f.id
         WHERE c.kind IN ('price', 'change_plan', 'transfer_club') AND c.state IN ('scheduled', 'done') AND c.effective_on <= f.day ORDER BY f.n, c.effective_on DESC, c.number DESC",
    )
    .bind(&ids)
    .bind(&days)
    .fetch_all(db)
    .await?;
    let who: HashMap<usize, Who> = who.into_iter().map(|w| (w.0 as usize, w)).collect();
    let mut same: HashMap<(Uuid, i64), usize> = HashMap::new();
    for p in &found {
        *same.entry((p.plan_id, p.minor)).or_default() += 1;
    }
    let mut out = Found::default();
    for (n, p) in found.iter().enumerate() {
        let id = p.of.membership_id;
        if said.iter().any(|(about, amount)| *about == id && p.minor <= *amount || *about == p.plan_id && p.minor == *amount) {
            *out.settled.entry(id).or_default() += p.minor;
            continue;
        }
        let (changed_by, changed_at, with_plan) = who.get(&n).map_or((None, None, false), |w| (w.1.clone(), w.2, w.3));
        let one = RaisedPrice {
            kind: Kind::Plan,
            membership_id: id,
            about_id: p.plan_id,
            own_id: id,
            name: p.of.plans.iter().rev().find(|x| x.0 == p.plan_id).map_or_else(|| p.of.plan.clone(), |x| x.1.clone()),
            price_minor: p.minor,
            was_minor: p.was,
            usual_minor: p.usual,
            from: begins(p),
            for_all: with_plan || listed(p.plan_id) == Some(p.minor) || same[&(p.plan_id, p.minor)] > 1,
            changed_by,
            changed_at,
        };
        out.open.entry(id).or_default().push(one);
    }
    Ok(out)
}

/// The amounts that a person said are right, for these ids.
async fn right(db: &mut PgConnection, club: Uuid, about: &[Uuid]) -> Result<Vec<(Uuid, i64)>> {
    let sql = "SELECT about, amount_minor FROM billing.confirmed WHERE club_id = $1 AND about = ANY($2) AND is_right";
    Ok(sqlx::query_as(sql).bind(club).bind(about).fetch_all(db).await?)
}

/// An id that is the same for the same words, for something that has none of its own.
fn id_for(words: &str) -> Uuid {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(words.as_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    Uuid::new_v8(id)
}

/// All that is billed later for one membership, when it comes to more than five of its months. Each price in it can be right.
async fn corrected(db: &mut PgConnection, club: &Club, now: &[Owed], dearer: &[(Owed, i64)], out: &mut Found) -> Result<()> {
    let mut sums: HashMap<Uuid, (&Owed, i64)> = HashMap::new();
    for (o, more) in dearer {
        sums.entry(o.membership_id).or_insert((o, 0)).1 += more;
    }
    // The highest price it had, since that one is asked about by itself when it is too high.
    let mut years: HashMap<Uuid, i64> = HashMap::new();
    for o in now.iter().chain(dearer.iter().map(|d| &d.0)).filter(|o| sums.contains_key(&o.membership_id)) {
        let year = a_year(o.plan_cadence, o.prices.iter().map(|p| p.1).max().unwrap_or(0));
        let most = years.entry(o.membership_id).or_default();
        *most = year.max(*most);
    }
    sums.retain(|id, (o, sum)| match (years.get(id).copied().unwrap_or(0), o.plan_cadence) {
        (year, _) if year <= 0 => false,
        (year, Cadence::Monthly) => sum.saturating_mul(12) > year.saturating_mul(TIMES),
        (year, _) => *sum > year,
    });
    let id_of = |membership: &Uuid| id_for(&format!("corrected {membership}"));
    let said = right(db, club.id, &sums.keys().map(id_of).collect::<Vec<_>>()).await?;
    for (id, (o, sum)) in sums {
        let own_id = id_of(&id);
        if said.iter().any(|(about, amount)| *about == own_id && sum <= *amount) {
            *out.settled.entry(id).or_default() += sum;
            continue;
        }
        out.open.entry(id).or_default().push(RaisedPrice {
            kind: Kind::Corrected,
            membership_id: id,
            about_id: own_id,
            own_id,
            name: o.plan.clone(),
            price_minor: sum,
            was_minor: None,
            usual_minor: standing(o, o.to),
            from: Some(o.from),
            for_all: false,
            changed_by: None,
            changed_at: None,
        });
    }
    Ok(())
}

const FREEZE: &str = "freeze fee";
const FREEZE_ONCE: &str = "freeze fee once";
const LEAVING: &str = "leaving early";
const JOINING: &str = "joining fee";

/// The fee of this one membership.
fn own_fee(membership: Uuid, what: &str) -> Uuid {
    id_for(&format!("{what} {membership}"))
}

/// Somebody who may make exceptions typed this fee against the terms, with a reason. That is an answer for this membership.
pub(crate) async fn decided(tx: &mut PgConnection, club: Uuid, membership: Uuid, what: &What, actor: &Value) -> Result<()> {
    let (about, fee) = match what {
        What::Freeze { fee_minor, once_on, .. } => (if once_on.is_some() { FREEZE_ONCE } else { FREEZE }, *fee_minor),
        What::BuyOut { fee_minor, .. } => (LEAVING, *fee_minor),
        _ => return Ok(()),
    };
    if fee <= 0 {
        return Ok(());
    }
    said(tx, club, &[own_fee(membership, about)], &[fee], true, actor).await
}

/// Freezes that cost more than the months they are for, leaving early for more than what was left, and joining for more than five months.
/// A freeze and leaving are refused when they are typed, so those are from before that, or a person went above it.
async fn single_fees(db: &mut PgConnection, club: &Club, all: &[&Owed], out: &mut Found) -> Result<()> {
    let mut found: HashMap<(Uuid, &'static str), (&Owed, i64)> = HashMap::new();
    for &o in all {
        let month = |day| (a_year(o.plan_cadence, standing(o, day).unwrap_or(0)) + 11) / 12;
        let above = |most: i64| o.lines.iter().map(|l| l.whole_minor).max().filter(|fee| *fee > most);
        let (about, most) = match (o.what, o.fee) {
            (For::Plan, _) => (FREEZE, o.lines.iter().filter(|l| l.item == Item::Frozen && l.whole_minor > month(l.from)).map(|l| l.whole_minor).max()),
            (For::Once(_), Some(Single::Leaving(left))) => (LEAVING, above(left)),
            (For::Once(_), Some(Single::Freeze(months))) => (FREEZE_ONCE, above(month(o.from).saturating_mul(months))),
            (For::Once(_), Some(Single::Joining)) => {
                // A plan that is paid once has no month. Joining it cannot cost more than the plan.
                let most = if o.plan_cadence == Cadence::Once { standing(o, o.from).unwrap_or(0) } else { month(o.from).saturating_mul(TIMES) };
                (JOINING, above(most))
            }
            _ => continue,
        };
        if let Some(fee) = most.filter(|fee| *fee > 0) {
            let one = found.entry((o.membership_id, about)).or_insert((o, fee));
            one.1 = one.1.max(fee);
        }
    }
    let about: Vec<Uuid> = found.keys().flat_map(|k| [own_fee(k.0, k.1), id_for(k.1)]).collect();
    let said = right(db, club.id, &about).await?;
    for ((id, what), (o, fee)) in found {
        let (own_id, about_id) = (own_fee(id, what), id_for(what));
        if said.iter().any(|(about, amount)| *about == about_id && fee == *amount || *about == own_id && fee <= *amount) {
            *out.settled.entry(id).or_default() += fee;
            continue;
        }
        out.open.entry(id).or_default().push(RaisedPrice {
            kind: if what == JOINING { Kind::Joining } else { Kind::Fee },
            membership_id: id,
            about_id,
            own_id,
            name: match what {
                FREEZE => "A month of a freeze",
                FREEZE_ONCE => "A freeze",
                JOINING => "The joining fee",
                _ => "Leaving early",
            }
            .into(),
            price_minor: fee,
            was_minor: None,
            usual_minor: None,
            from: Some(o.from),
            for_all: true,
            changed_by: None,
            changed_at: None,
        });
    }
    Ok(())
}

/// Fees for late cancels and no shows. They come from a rule, so a slip in it is at everybody who gets one.
async fn fees(db: &mut PgConnection, club: &Club, now: &[Owed], noted: &[Fee], last: NaiveDate, out: &mut Found) -> Result<()> {
    if noted.is_empty() {
        return Ok(());
    }
    let billed: Vec<i64> = sqlx::query_scalar(
        "SELECT CASE WHEN $3 THEN l.net_minor + l.tax_minor ELSE l.net_minor END FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
         WHERE i.club_id = $1 AND l.once_key LIKE 'booking:%' AND i.kind = 'invoice' AND i.issued_on > $2::date - 800",
    )
    .bind(club.id)
    .bind(last)
    .bind(club.settings.prices_include_tax)
    .fetch_all(&mut *db)
    .await?;
    let usual = (!billed.is_empty()).then(|| middle(billed)).filter(|m| *m > 0);
    // The very first ones have only the plans to be held against.
    let years: Vec<i64> =
        now.iter().filter(|o| o.what == For::Plan).map(|o| a_year(o.plan_cadence, standing(o, o.to).unwrap_or(0))).filter(|y| *y > 0).collect();
    let year = if years.is_empty() { 0 } else { middle(years) };
    let about_id = id_for("booking fee");
    let about: Vec<Uuid> = noted.iter().map(|f| f.person_id).chain([about_id]).collect();
    let said = right(db, club.id, &about).await?;
    for f in noted {
        let slip = if usual.is_some() { far(f.amount_minor, usual) } else { f.amount_minor.saturating_mul(12) > year };
        if !slip || said.iter().any(|(about, amount)| *about == about_id && f.amount_minor == *amount || *about == f.person_id && f.amount_minor <= *amount) {
            continue;
        }
        let one = RaisedPrice {
            kind: Kind::Fee,
            membership_id: f.membership_id.unwrap_or(f.person_id),
            about_id,
            own_id: f.person_id,
            name: "A late cancel or no show".into(),
            price_minor: f.amount_minor,
            was_minor: None,
            usual_minor: usual,
            from: None,
            for_all: true,
            changed_by: None,
            changed_at: None,
        };
        out.fees.insert(f.booking_id, one);
    }
    Ok(())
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
    id_for(&format!("extra {cadence} {name}"))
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
             AND NOT EXISTS (SELECT 1 FROM billing.missed_days s WHERE s.membership_id = d.membership_id AND s.addon_id = d.addon_id AND s.how = 'billed' AND s.first_day = d.first_day)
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
    let year = a_year(o.plan_cadence, standing(o, o.to).unwrap_or(0));
    match o.cadence {
        _ if year <= 0 => price > 0,
        Cadence::Yearly => price > year,
        _ => price.saturating_mul(12) > year.saturating_mul(TIMES),
    }
}

async fn extras(db: &mut PgConnection, club: &Club, now: &[&Owed], last: NaiveDate, out: &mut Found) -> Result<()> {
    let extra = |o: &'_ Owed| -> Option<(Uuid, i64)> {
        let For::Extra(id) = o.what else { return None };
        Some((id, o.lines.iter().map(|l| l.whole_minor).max()?))
    };
    let mut all: Vec<Extra> = Vec::new();
    for &o in now {
        let Some((id, price)) = extra(o) else { continue };
        let name = o.lines.iter().find_map(|l| if let Item::Addon { name, .. } = &l.item { Some(name.as_str()) } else { None });
        if let Some(name) = name {
            all.push(Extra { of: o, id, name, key: named(name, o.cadence), price });
        }
    }
    // The same one can have days of this month and billed ones that cost more now.
    all.sort_by_key(|e| (e.id, -e.price));
    all.dedup_by_key(|e| e.id);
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
    let said = right(db, club.id, &about).await?;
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
            kind: Kind::Extra,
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
    pub kind: String,
    /// The plan, or the extra by its name and how often it is paid.
    pub about_id: Uuid,
    pub name: String,
    pub price_minor: i64,
    /// What it cost before. The least of it, when these members paid different prices.
    pub was_minor: Option<i64>,
    /// The most any of them paid before.
    pub was_most_minor: Option<i64>,
    /// How many different prices they paid before.
    pub was_prices: i64,
    pub first_day: Option<NaiveDate>,
    /// How many memberships of this run have it.
    pub members: i64,
    /// How many other payers wait because of it. They share a membership with one of these members, and are billed together with them.
    pub waits_with: i64,
    pub changed_by: Option<String>,
    pub changed_at: Option<DateTime<Utc>>,
    /// Who said that it is wrong. Its members are billed once it is corrected.
    pub wrong_by: Option<String>,
}

pub(super) async fn questions(db: &mut PgConnection, run: Uuid) -> Result<Vec<PriceQuestion>> {
    let sql = "SELECT q.*, (SELECT count(*) FROM billing.run_item o WHERE o.run_id = $1 AND o.group_no > 0 AND o.group_no = ANY(q.groups) AND o.state IN ('new', 'held') AND o.total_minor > 0
          AND NOT EXISTS (SELECT 1 FROM memberships.membership m WHERE m.id = ANY(q.asked) AND m.account_id = o.account_id)
          -- Whoever has a question of their own is named with that one.
          AND NOT (o.confirmed_at IS NULL AND ('large' = ANY(o.odd) OR EXISTS (SELECT 1 FROM jsonb_array_elements(o.raised) y WHERE (y ->> 'about_id')::uuid <> q.about_id OR (y ->> 'price_minor')::bigint <> q.price_minor)))) AS waits_with FROM (SELECT x ->> 'kind' AS kind, (x ->> 'about_id')::uuid AS about_id, min(x ->> 'name') AS name, (x ->> 'price_minor')::bigint AS price_minor,
          coalesce(min((x ->> 'was_minor')::bigint), min((x ->> 'usual_minor')::bigint)) AS was_minor, coalesce(max((x ->> 'was_minor')::bigint), min((x ->> 'usual_minor')::bigint)) AS was_most_minor,
          count(DISTINCT x ->> 'was_minor') AS was_prices, array_agg(DISTINCT i.group_no) AS groups, array_agg(DISTINCT (x ->> 'membership_id')::uuid) AS asked, min((x ->> 'from')::date) AS first_day,
          count(DISTINCT x ->> 'membership_id') AS members, min(x ->> 'changed_by') AS changed_by, min((x ->> 'changed_at')::timestamptz) AS changed_at, min(k.confirmed_by ->> 'name') AS wrong_by
        FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id CROSS JOIN LATERAL jsonb_array_elements(i.raised) x
        LEFT JOIN billing.confirmed k ON k.club_id = r.club_id AND k.about = (x ->> 'about_id')::uuid AND k.amount_minor = (x ->> 'price_minor')::bigint AND NOT k.is_right
        WHERE i.run_id = $1 AND i.confirmed_at IS NULL AND i.state IN ('new', 'held') AND (x ->> 'for_all')::boolean
          -- Whoever a later run of the month billed is not asked about any more.
          AND NOT EXISTS (SELECT 1 FROM billing.run_item l JOIN billing.run lr ON lr.id = l.run_id WHERE l.account_id = i.account_id AND l.id > i.id AND lr.club_id = r.club_id AND lr.kind = 'bill'
            AND lr.period_start = r.period_start AND l.state NOT IN ('new', 'held', 'gone')) GROUP BY 1, 2, 4) q ORDER BY members DESC, name, price_minor";
    Ok(sqlx::query_as(sql).bind(run).fetch_all(db).await?)
}

/// What a month of a membership still waits for in the newest run that set it aside: its own prices nobody said yes to, and whether the
/// whole bill of its payer is asked about.
pub(super) async fn waits(db: &mut PgConnection, club: Uuid, months: &[(Uuid, NaiveDate)]) -> Result<HashMap<(Uuid, NaiveDate), (Vec<RaisedPrice>, bool)>> {
    let (ids, days): (Vec<Uuid>, Vec<NaiveDate>) = months.iter().copied().unzip();
    let rows: Vec<(Uuid, NaiveDate, Value, bool)> = sqlx::query_as(
        "SELECT DISTINCT ON (a.id, a.month) a.id, a.month,
           (SELECT coalesce(jsonb_agg(x), '[]') FROM jsonb_array_elements(i.raised) x WHERE (x ->> 'membership_id')::uuid = a.id AND NOT EXISTS (SELECT 1 FROM billing.confirmed k WHERE k.club_id = $1 AND k.is_right
             AND (k.about = (x ->> 'about_id')::uuid AND k.amount_minor = (x ->> 'price_minor')::bigint OR k.about = (x ->> 'own_id')::uuid AND k.amount_minor >= (x ->> 'price_minor')::bigint))),
           'large' = ANY(i.odd) AND NOT EXISTS (SELECT 1 FROM billing.confirmed k WHERE k.club_id = $1 AND k.is_right AND k.about = i.account_id AND k.amount_minor >= i.net_minor)
         FROM unnest($2::uuid[], $3::date[]) a(id, month) JOIN billing.run r ON r.club_id = $1 AND r.kind = 'bill' AND r.period_start = a.month
         JOIN billing.run_item i ON i.run_id = r.id AND i.state = 'held' AND i.confirmed_at IS NULL AND i.odd && '{large,raised}' AND a.id = ANY(i.memberships)
         ORDER BY a.id, a.month, i.id DESC",
    )
    .bind(club)
    .bind(ids)
    .bind(days)
    .fetch_all(db)
    .await?;
    rows.into_iter().map(|(id, month, raised, large)| Ok(((id, month), (serde_json::from_value(raised)?, large)))).collect()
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
        by_itself::hold(tx, &[club]).await?;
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
    .bind([NOTE, SHARES, WRONG, WRONG_FEE, WRONG_JOINING, AFTER, NEXT].as_slice())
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
        .bind(match asked.kind.as_str() {
            "fee" => WRONG_FEE,
            "joining" => WRONG_JOINING,
            _ => WRONG,
        })
        .bind(NOTE)
        .execute(&mut **tx)
        .await?;
    }
    let run = runs::one(&app, tx, id).await?;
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
