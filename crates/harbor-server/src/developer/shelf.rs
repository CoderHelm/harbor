//! The plans a club has published, as its website and app show them.

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use super::parts::{Later, Money, Parts, PublicPlan, Read};
use crate::catalog::Shelf;
use crate::error::Result;

/// The plans in effect at a club on a day, with what they cost somebody nothing is known about. `can_join` is what the club says
/// about each. A plan without a price has nothing to agree to, so nobody joins it alone.
pub async fn on_sale(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Vec<PublicPlan>> {
    let shelf = Shelf::load(db, club, on).await?;
    let number = |n: Option<i64>| n.and_then(|n| i32::try_from(n).ok());
    let plan = |v: &crate::catalog::Version| {
        let price = shelf.price(v.item_id, None, None).map(|p| Money { amount_minor: p.amount_minor, currency: p.currency });
        PublicPlan {
            id: v.item_id,
            version_id: v.version_id,
            name: v.text("name").unwrap_or(&v.title).into(),
            description: v.text("description").map(Into::into),
            billing_cadence: v.text("billing_cadence").unwrap_or("monthly").into(),
            people_covered: number(v.number("people_covered")).unwrap_or(1),
            commitment_months: number(v.number("commitment_months")).filter(|m| *m > 0),
            notice_days: number(v.number("notice_days")),
            includes: shelf.entitlements(v.item_id).iter().filter_map(|e| e.text("name")).map(Into::into).collect(),
            can_join: v.yes("join_online") && price.is_some(),
            price,
        }
    };
    Ok(shelf.all("plan").map(plan).collect())
}

/// When these plans were true. That is now, unless the club's current system still runs its memberships: then it is the time of
/// the last data from there that had plans in it, and the oldest one when the plans came from several systems.
pub async fn as_of(db: &mut PgConnection, club: Uuid, plans: &[PublicPlan]) -> Result<DateTime<Utc>> {
    let ids: Vec<Uuid> = plans.iter().map(|p| p.id).collect();
    let copied: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT min(taken) FROM (
           SELECT coalesce(max(coalesce(b.taken_at, b.created_at)) FILTER (WHERE b.state = 'done'), min(coalesce(b.taken_at, b.created_at))) AS taken
           FROM platform.import_batch b
           WHERE b.source IN (SELECT source FROM platform.import_record WHERE file = 'plans' AND target_id = ANY($2)) AND b.counts @> '[{\"file\": \"plans\"}]'
           GROUP BY b.source) sources
         WHERE platform.runner($1, 'memberships') = 'there'",
    )
    .bind(club)
    .bind(ids)
    .fetch_one(db)
    .await?;
    Ok(copied.unwrap_or_else(Utc::now))
}

/// Shows the club's plans. Joining them, and the rest, is not there yet.
pub struct Shown;
impl Parts for Shown {
    fn ready(&self) -> bool {
        false
    }

    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Read<Vec<PublicPlan>>> {
        Box::pin(async move {
            let mut plans = on_sale(db, club, on).await?;
            for plan in &mut plans {
                plan.can_join = false;
            }
            let as_of = as_of(db, club, &plans).await?;
            Ok(Read { data: plans, as_of })
        })
    }
}
