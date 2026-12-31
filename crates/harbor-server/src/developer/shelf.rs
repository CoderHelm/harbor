//! The plans a club has published, as its website and app show them.

use chrono::NaiveDate;
use harbor_core::content;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::parts::{Later, Money, Parts, PublicPlan};
use crate::catalog::{Shelf, Version};
use crate::error::Result;

/// The plans in effect at a club on a day, with what they cost somebody nothing is known about. `can_join` is what the club says
/// about each. A plan without a price has nothing to agree to, so nobody joins it alone.
pub async fn on_sale(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Vec<PublicPlan>> {
    let shelf = Shelf::load(db, club, on).await?;
    let number = |n: Option<i64>| n.and_then(|n| i32::try_from(n).ok());
    let plan = |v: &Version| {
        let own = v.rows("at_clubs").find(|line| content::clubs(line).contains(&club));
        let term = |name| number(own.and_then(|line| line.get(name)).and_then(Value::as_i64).or_else(|| v.number(name)));
        let price = shelf.price(v.item_id, None, None).map(|p| Money { amount_minor: p.amount_minor, currency: p.currency });
        PublicPlan {
            id: v.item_id,
            name: v.text("name").unwrap_or(&v.title).into(),
            description: v.text("description").map(Into::into),
            billing_cadence: v.text("billing_cadence").unwrap_or("monthly").into(),
            people_covered: number(v.number("people_covered")).unwrap_or(1),
            commitment_months: term("commitment_months").filter(|m| *m > 0),
            notice_days: term("notice_days"),
            includes: shelf.entitlements(v.item_id).iter().filter_map(|e| e.text("name")).map(Into::into).collect(),
            can_join: v.yes("join_online") && price.is_some(),
            price,
        }
    };
    Ok(shelf.all("plan").map(plan).collect())
}

/// Shows the club's plans, and nobody joins one alone here. Every other function says it is not there yet.
pub struct Shown;
impl Parts for Shown {
    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        Box::pin(async move {
            let mut plans = on_sale(db, club, on).await?;
            for plan in &mut plans {
                plan.can_join = false;
            }
            Ok(plans)
        })
    }
}
