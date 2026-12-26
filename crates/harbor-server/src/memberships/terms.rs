//! What a plan's own terms say. The rules for freezes and for leaving are in [`super::rules`].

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
    price_minor: Option<i64>,
    joining_minor: Option<i64>,
    joining_tax: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Terms {
    pub plan: String,
    pub cadence: Cadence,
    pub covers: u32,
    pub commitment_months: u32,
    pub notice_days: u32,
    /// What it costs someone who joins on that day. None when nobody has set a price yet.
    pub price_minor: Option<i64>,
    pub currency: String,
    /// What is asked for once, with the first bill. None is nothing.
    pub joining_minor: Option<i64>,
    /// The tax category of that fee, when it is not taxed like the plan.
    pub joining_tax: Option<String>,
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
        "SELECT p.name, p.billing_cadence, catalog.term_at(p, c.id, 'commitment_months') AS commitment_months, catalog.term_at(p, c.id, 'notice_days') AS notice_days, p.people_covered, c.currency::text AS currency,
           coalesce(
             (SELECT i.to_minor FROM memberships.price_increase r JOIN memberships.price_increase_item i ON i.increase_id = r.id
              WHERE r.plan_id = p.id AND r.state IN ('scheduling', 'done') AND r.effective_on <= $3 AND (r.club_id = c.id OR r.club_id IS NULL)
                AND i.state <> 'left_out' AND i.currency = c.currency
              GROUP BY r.id, i.to_minor ORDER BY r.effective_on DESC, r.id DESC, count(*) DESC, i.to_minor LIMIT 1),
             (SELECT l.amount_minor FROM memberships.membership m JOIN memberships.membership_price_line l ON l.membership_id = m.id
              WHERE m.plan_id = p.id AND m.state IN ('active', 'frozen', 'pending') AND NOT l.for_a_while AND l.currency = c.currency
                AND (l.ends_on IS NULL OR l.ends_on >= $3) AND l.reason IN ('imported', 'list_price', 'scheduled_increase')
              GROUP BY l.amount_minor, (m.club_id = c.id) ORDER BY (m.club_id = c.id) DESC, count(*) DESC, l.amount_minor LIMIT 1)) AS price_minor,
           catalog.joining_fee_at(p, c.id, c.currency) AS joining_minor,
           CASE WHEN p.joining_fee_tax = 'fees' THEN (SELECT coalesce(fee_tax, default_tax) FROM billing.club_settings WHERE club_id = c.id) END AS joining_tax
         FROM catalog.plan p CROSS JOIN platform.club c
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
        price_minor: r.price_minor,
        currency: r.currency,
        joining_minor: r.joining_minor.filter(|m| *m > 0),
        joining_tax: r.joining_tax,
    })
}
