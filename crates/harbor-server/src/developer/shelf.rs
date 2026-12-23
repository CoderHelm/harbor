//! The plans a club has published, as its website and app show them.

use chrono::NaiveDate;
use sqlx::PgConnection;
use uuid::Uuid;

use super::billed::Shelf;
use super::parts::{Later, Money, PublicPlan};
use crate::catalog;
use crate::error::Result;

/// The plans in effect at a club on a day, with what they cost somebody nothing is known about. `can_join` is what the club says
/// about each. A plan without a price has nothing to agree to, so nobody joins it alone.
pub async fn on_sale(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Vec<PublicPlan>> {
    let shelf = catalog::Shelf::load(db, club, on).await?;
    let number = |n: Option<i64>| n.and_then(|n| i32::try_from(n).ok());
    let plan = |v: &catalog::Version| {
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

/// The club's own plans. Nobody joins them alone while `sells` is off.
pub struct Published {
    pub sells: bool,
}

impl Shelf for Published {
    fn on_sale<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        Box::pin(async move {
            let mut plans = on_sale(db, club, on).await?;
            for plan in &mut plans {
                plan.can_join &= self.sells;
            }
            Ok(plans)
        })
    }
}
