//! Memberships over time. Every change is a dated record with a reason and who made it, and
//! what holds on any day is worked out from those. See `harbor_core::membership`.

use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::{Charge, Life, Owed, owed};
use serde::Serialize;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::Result;

pub mod changes;
pub mod effect;
pub mod exceptions;
pub mod find;
pub mod freezing;
pub mod increases;
pub mod join;
pub mod on_offer;
pub mod reading;
mod rules;
pub mod settle;
pub(crate) mod store;
pub mod terms;
pub(crate) mod words;

pub(crate) use settle::catch_up;
pub(crate) use store::{run_here, today_in};

/// What one membership owes for the dates asked about.
#[derive(Clone, Debug, Serialize)]
pub struct Due {
    pub membership_id: Uuid,
    pub version: i32,
    /// The last day that was billed before. What to do about days before it is up to billing.
    pub billed_through: Option<NaiveDate>,
    /// Each period that begins in the dates, of the plan and of each extra, line by line.
    pub periods: Vec<Owed>,
    /// Things owed once on a day in the dates, such as the price of leaving early.
    pub once: Vec<Charge>,
}

/// A membership as it stands on every day, by what is known now.
pub struct Known {
    pub membership_id: Uuid,
    pub version: i32,
    pub billed_through: Option<NaiveDate>,
    pub life: Life,
}

/// These memberships over time, with people and accounts under the ids they have now.
pub async fn known(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Known>> {
    let records = store::load(db, ids, Utc::now()).await?;
    records.iter().map(|r| Ok(r.known_as(&r.built()?.life))).collect()
}

/// A price of one period, and the day it begins.
#[derive(Clone, Debug)]
pub struct Priced {
    pub on: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
    pub plan_id: Uuid,
    /// When the last thing that led to it was written down. Empty for a price that came with the membership from
    /// another system.
    pub known_at: Option<DateTime<Utc>>,
}

/// What each of these costs now, first, and then every other price it will have. This is what billing
/// works from: a change that is still ahead stands in no price line, so the lines alone would keep it back.
pub async fn prices(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<(Uuid, Result<Vec<Priced>>)>> {
    let priced = |r: &store::Record| -> Result<Vec<Priced>> {
        let life = r.built()?.life;
        let told = |on: NaiveDate| {
            let changes = r.changes.iter().filter(|c| c.state != "undone" && c.effective_on <= on).map(|c| c.made_at);
            // One that was brought in began for Harbor with its first change, which says nothing about its prices.
            changes.chain(r.row.began_at.filter(|_| r.row.how.as_deref() != Some("brought_in"))).max()
        };
        let steps = life.prices_from(r.today).into_iter().map(|(on, amount_minor)| {
            let term = life.term_on(on);
            Priced { on, amount_minor, currency: term.currency.clone(), plan_id: term.plan_id, known_at: told(on) }
        });
        Ok(steps.collect())
    };
    Ok(store::load(db, ids, Utc::now()).await?.iter().map(|r| (r.row.id, priced(r))).collect())
}

/// The same for one.
pub async fn prices_of(db: &mut PgConnection, id: Uuid) -> Result<Vec<Priced>> {
    prices(db, &[id]).await?.pop().map_or(Ok(vec![]), |p| p.1)
}

/// Exactly what each live membership owes for periods that begin from `from` to `to`, whatever was
/// billed. Memberships come in the order of their ids, after the one given, so a caller can stop
/// and carry on. A billing run asks `billing::owed`, which leaves out what was billed. Months begin
/// on `first_day`. Nothing is written.
pub async fn due(db: &mut PgConnection, from: NaiveDate, to: NaiveDate, first_day: u32, after: Option<Uuid>, limit: i64) -> Result<Vec<Due>> {
    let ids: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM memberships.membership WHERE void_from IS NULL AND starts_on <= $2 AND (ends_on IS NULL OR ends_on >= $1) AND ($3::uuid IS NULL OR id > $3) ORDER BY id LIMIT $4",
    )
    .bind(from)
    .bind(to)
    .bind(after)
    .bind(limit)
    .fetch_all(&mut *db)
    .await?;
    let ids: Vec<Uuid> = ids.into_iter().map(|i| i.0).collect();
    let all = known(db, &ids).await?;
    let due = all.into_iter().map(|k| Due {
        membership_id: k.membership_id,
        version: k.version,
        billed_through: k.billed_through,
        periods: owed(&k.life, from, to, first_day),
        once: k.life.charges.into_iter().filter(|c| c.on >= from && c.on <= to).collect(),
    });
    Ok(due.collect())
}

/// Writes the rows of memberships again after two records of a person became one.
pub(crate) async fn people_became_one(db: &mut PgConnection, memberships: &[Uuid]) -> Result<()> {
    for id in memberships {
        let r = store::open(db, *id).await?;
        let built = r.built()?;
        changes::rewrite(db, &r, &built, &[]).await?;
    }
    Ok(())
}

/// Keeps how memberships stood, before their rows are touched.
pub(crate) async fn keep_starts(db: &mut PgConnection, memberships: &[Uuid], actor: &serde_json::Value) -> Result<()> {
    for id in memberships {
        let r = store::open(db, *id).await?;
        store::keep_start(db, &r, actor).await?;
    }
    Ok(())
}
