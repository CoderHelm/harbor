//! The published rules for freezes and for leaving, as they hold for one membership.
//!
//! What a freeze costs, whether it lengthens the shortest stay, what leaving early costs and how long a purchase
//! can be taken back go by the rule that was in force when the member signed, or by the one of the day when that is
//! better for them. Which kinds of freeze there are, how many days and how far back go by the rule of the day.

use chrono::NaiveDate;
use harbor_core::membership::What;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::store::{self, Record};
use crate::catalog::{self, Shelf, Version};
use crate::error::{Error, Result};

/// A purchase can be taken back for this long at a club that has no rule about it.
const COOLING_DAYS: i64 = 14;

#[derive(Clone, Debug, sqlx::FromRow)]
struct Kind {
    code: String,
    name: String,
    item_id: Uuid,
}

pub struct Rules {
    plan: Uuid,
    currency: String,
    now: Shelf,
    signed: Shelf,
    kinds: Vec<Kind>,
}

/// A kind of freeze, and what the rules say about it for this membership.
#[derive(Clone, Debug, serde::Serialize, ToSchema)]
pub struct FreezeTerms {
    /// Send this as `freeze_kind`.
    pub code: String,
    pub name: String,
    /// For each month of the freeze.
    pub fee_minor: i64,
    /// Whether its days count toward the most in twelve months.
    pub counts: bool,
    /// The most days in any twelve months. Missing when there is no limit.
    pub days_a_year: Option<i64>,
    /// How many days in the past it may begin.
    pub back_days: i64,
    /// Whether the shortest stay gets longer by the same time.
    pub extends_commitment: bool,
    /// The rule this is from.
    pub rule_id: Uuid,
    pub rule: String,
    /// Why it is this rule and not another.
    pub why: String,
}

/// What it takes to leave early and to take a purchase back, for this membership.
#[derive(Clone, Debug, serde::Serialize, ToSchema)]
pub struct LeavingTerms {
    /// The part of what is left of the shortest stay that is paid to leave early.
    pub early_percent: i64,
    pub cooling_days: i64,
    /// The rule this is from. Missing at a club that has none.
    pub rule_id: Option<Uuid>,
    pub rule: Option<String>,
    /// Why it is this rule and not another.
    pub why: Option<String>,
}

impl Rules {
    /// The rules for a plan at a club on a day, for somebody who signed on another.
    pub async fn load(db: &mut PgConnection, plan: Uuid, club: Uuid, currency: &str, day: NaiveDate, signed: NaiveDate) -> Result<Rules> {
        let kinds = sqlx::query_as("SELECT code, name, item_id FROM memberships.freeze_kind WHERE item_id IS NOT NULL ORDER BY position, code")
            .fetch_all(&mut *db)
            .await?;
        let now = catalog::rules(db, club, day).await?;
        let signed = catalog::rules(db, club, signed.min(day)).await?;
        Ok(Rules { plan, currency: currency.into(), now, signed, kinds })
    }

    /// The same for a membership as it is on a day. Moving to another club signs nothing, so the rules of the club
    /// they are at count, as they stood when they signed.
    pub async fn of(db: &mut PgConnection, r: &Record, plan: Uuid, club: Uuid, currency: &str, day: NaiveDate) -> Result<Rules> {
        Self::load(db, plan, club, currency, day, signed_on(r, day)).await
    }

    pub fn codes_that_count(&self) -> Vec<&str> {
        self.kinds.iter().filter(|k| self.now.freeze(k.item_id, self.plan).is_some_and(|f| f.yes("counts"))).map(|k| k.code.as_str()).collect()
    }

    pub fn name(&self, code: &str) -> Result<&str> {
        self.kinds.iter().find(|k| k.code == code).map(|k| k.name.as_str()).ok_or_else(|| Error::invalid("freeze_kind", "Choose one of the kinds of freeze."))
    }

    /// Nothing for a kind that no rule offers for this plan at this club.
    pub fn freeze(&self, code: &str) -> Option<FreezeTerms> {
        let kind = self.kinds.iter().find(|k| k.code == code)?;
        let rule = self.now.freeze(kind.item_id, self.plan)?;
        let signed = self.signed.freeze(kind.item_id, self.plan).unwrap_or(rule);
        // Who moved to a club with another currency has signed no amount in this one.
        let fee = |v: &Version| match v.money("monthly_fee") {
            None => Some(0),
            Some((minor, currency)) => (currency == self.currency).then_some(minor),
        };
        Some(FreezeTerms {
            code: kind.code.clone(),
            name: kind.name.clone(),
            fee_minor: [fee(rule), fee(signed)].into_iter().flatten().min().unwrap_or(0),
            counts: rule.yes("counts"),
            days_a_year: rule.number("days_a_year").filter(|_| rule.yes("counts")),
            back_days: rule.number("back_days").unwrap_or(0),
            extends_commitment: rule.yes("extends_commitment") && signed.yes("extends_commitment"),
            rule_id: rule.item_id,
            rule: rule.title.clone(),
            why: rule.why("products").into(),
        })
    }

    pub fn freezes(&self) -> Vec<FreezeTerms> {
        self.kinds.iter().filter_map(|k| self.freeze(&k.code)).collect()
    }

    pub fn leaving(&self) -> LeavingTerms {
        let rule = self.now.leaving(self.plan);
        let both = [rule, self.signed.leaving(self.plan)];
        let of = |field: &str, none: i64| both.into_iter().flatten().map(|v| v.number(field).unwrap_or(none)).collect::<Vec<_>>();
        LeavingTerms {
            early_percent: of("early_percent", 100).into_iter().min().unwrap_or(100),
            cooling_days: of("cooling_days", 0).into_iter().max().unwrap_or(COOLING_DAYS),
            rule_id: rule.map(|v| v.item_id),
            rule: rule.map(|v| v.title.clone()),
            why: rule.map(|v| v.why("products").into()),
        }
    }
}

/// The day they signed for the plan they have on a day: when they joined, chose it, or were moved in.
pub fn signed_on(r: &Record, day: NaiveDate) -> NaiveDate {
    let chosen = r.changes.iter().filter(|c| c.state != "undone" && c.effective_on <= day && matches!(c.details.0, What::ChangePlan { .. })).next_back();
    let joined = r.row.began_at.filter(|_| r.row.how.as_deref() == Some("joined"));
    store::today_in(&r.row.time_zone, chosen.map(|c| c.made_at).or(joined).unwrap_or(r.row.added_at))
}
