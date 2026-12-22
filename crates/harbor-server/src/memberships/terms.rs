//! What a plan's terms say. The only place memberships ask the catalog anything, so a
//! change in how plans and policies are kept is a change to this file alone.

use chrono::{Months, NaiveDate};
use harbor_core::membership::Cadence;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::{Error, Result};

#[derive(Clone, Debug, sqlx::FromRow)]
struct Row {
    name: String,
    billing_cadence: String,
    commitment_months: Option<i32>,
    notice_days: Option<i32>,
    people_covered: i32,
    currency: String,
    cool_off_days: i32,
    buy_out_percent: i32,
    freeze_fee_minor: i64,
    freeze_most_days: Option<i32>,
    price_minor: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Terms {
    pub plan: String,
    pub cadence: Cadence,
    pub covers: u32,
    pub commitment_months: u32,
    pub notice_days: u32,
    /// How many days after buying it can be taken back.
    pub cool_off_days: i64,
    /// The part of what is left of the commitment that is paid to leave early.
    pub buy_out_percent: i64,
    pub freeze_fee_minor: i64,
    /// In any twelve months.
    pub freeze_most_days: Option<i64>,
    /// What it costs someone who joins on that day. None when nobody has set a price yet.
    pub price_minor: Option<i64>,
    pub currency: String,
}

impl Terms {
    /// The last day of the commitment for someone who begins on this day.
    pub fn commitment_from(&self, day: NaiveDate) -> Option<NaiveDate> {
        (self.commitment_months > 0).then(|| (day + Months::new(self.commitment_months)).pred_opt().unwrap_or(day))
    }
}

/// The terms of a plan at a club on a day.
///
/// Until plans have published prices, the price is the one the last increase set, and before any
/// increase the one most live members on the plan pay.
pub async fn of(db: &mut PgConnection, plan: Uuid, club: Uuid, day: NaiveDate) -> Result<Terms> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT p.name, p.billing_cadence, p.commitment_months, p.notice_days, p.people_covered, c.currency::text AS currency,
           o.cool_off_days, o.buy_out_percent, o.freeze_fee_minor, o.freeze_most_days,
           coalesce(
             (SELECT i.to_minor FROM memberships.price_increase r JOIN memberships.price_increase_item i ON i.increase_id = r.id
              WHERE r.plan_id = p.id AND r.state IN ('scheduling', 'done') AND r.effective_on <= $3 AND (r.club_id = c.id OR r.club_id IS NULL)
                AND i.state <> 'left_out' AND i.currency = c.currency
              GROUP BY r.id, i.to_minor ORDER BY r.effective_on DESC, r.id DESC, count(*) DESC, i.to_minor LIMIT 1),
             (SELECT l.amount_minor FROM memberships.membership m JOIN memberships.membership_price_line l ON l.membership_id = m.id
              WHERE m.plan_id = p.id AND m.state IN ('active', 'frozen', 'pending') AND NOT l.for_a_while AND l.currency = c.currency
                AND (l.ends_on IS NULL OR l.ends_on >= $3) AND l.reason IN ('imported', 'list_price', 'scheduled_increase')
              GROUP BY l.amount_minor, (m.club_id = c.id) ORDER BY (m.club_id = c.id) DESC, count(*) DESC, l.amount_minor LIMIT 1)) AS price_minor
         FROM catalog.plan p CROSS JOIN platform.club c
         CROSS JOIN LATERAL (SELECT * FROM memberships.policy WHERE (plan_id = p.id OR plan_id IS NULL) AND (club_id = c.id OR club_id IS NULL)
           ORDER BY plan_id NULLS LAST, club_id NULLS LAST LIMIT 1) o
         WHERE p.id = $1 AND c.id = $2",
    )
    .bind(plan)
    .bind(club)
    .bind(day)
    .fetch_optional(db)
    .await?;
    let r = row.ok_or_else(|| Error::invalid("plan_id", "There is no such plan at this club."))?;
    Ok(Terms {
        plan: r.name,
        cadence: Cadence::read(&r.billing_cadence).unwrap_or(Cadence::Monthly),
        covers: r.people_covered.max(1) as u32,
        commitment_months: r.commitment_months.unwrap_or(0) as u32,
        notice_days: r.notice_days.unwrap_or(0) as u32,
        cool_off_days: r.cool_off_days.into(),
        buy_out_percent: r.buy_out_percent.into(),
        freeze_fee_minor: r.freeze_fee_minor,
        freeze_most_days: r.freeze_most_days.map(Into::into),
        price_minor: r.price_minor,
        currency: r.currency,
    })
}
