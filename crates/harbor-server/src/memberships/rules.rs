//! The published rules for freezes and for leaving, as they hold for one membership.
//!
//! What a freeze costs, whether it lengthens the shortest stay, what leaving early costs and how long a purchase
//! can be taken back go by the rule that was in force when the member signed, or by the one of the day when that is
//! better for them. Which kinds of freeze there are, how many days and how far back go by the rule of the day.

use chrono::{Datelike, Duration, Months, NaiveDate};
use harbor_core::membership::{Life, What, due};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::store::{self, Record};
use super::words::amount;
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
    /// For each month of the freeze, or for all of it with `fee_once`.
    pub fee_minor: i64,
    pub fee_once: bool,
    /// Whether it counts toward the most in a year.
    pub counts: bool,
    /// The most days in a year. Missing when there is no limit.
    pub days_a_year: Option<i64>,
    /// The most freezes in a year.
    pub times_a_year: Option<i64>,
    /// A year is counted from the day the membership began, and is any twelve months otherwise.
    pub own_year: bool,
    pub min_days: Option<i64>,
    pub max_days: Option<i64>,
    /// How many days ahead it is asked for.
    pub notice_days: i64,
    /// It begins only on the first day of a month.
    pub begins_with_month: bool,
    /// Not in this many days from when the membership began.
    pub not_first_days: i64,
    pub not_while_owing: bool,
    /// Not once somebody said they leave.
    pub not_after_notice: bool,
    /// The paper that somebody has to have seen, such as a letter from a doctor.
    pub paper: Option<String>,
    /// How many days in the past it may begin.
    pub back_days: i64,
    /// Whether the shortest stay gets longer by the same time.
    pub extends_commitment: bool,
    /// Members ask for it at the front desk and cannot do it by themselves.
    pub desk_only: bool,
    /// The rule this is from.
    pub rule_id: Uuid,
    pub rule: String,
    /// Why it is this rule and not another.
    pub why: String,
}

/// What it takes to leave early and to take a purchase back, for this membership.
#[derive(Clone, Debug, serde::Serialize, ToSchema)]
pub struct LeavingTerms {
    /// What it costs to leave before the shortest stay is over, in words.
    pub early: String,
    /// The part of what is left, where the cost is one.
    pub early_percent: Option<i64>,
    /// The last day is the end of the month in which the notice is over.
    pub ends_with_month: bool,
    /// The reasons for which leaving early costs nothing.
    pub free_for: Vec<Uuid>,
    /// What staff offer first: `freeze` and `plan`.
    pub offer: Vec<String>,
    pub cooling_days: i64,
    /// Members leave at the front desk and cannot do it by themselves.
    pub desk_only: bool,
    /// The rule this is from. Missing at a club that has none.
    pub rule_id: Option<Uuid>,
    pub rule: Option<String>,
    /// Why it is this rule and not another.
    pub why: Option<String>,
    #[serde(skip)]
    costs: Vec<Early>,
}

/// What a rule asks for leaving early.
#[derive(Clone, Debug, PartialEq)]
enum Early {
    Part(i64),
    Months(i64),
    Amount(i64),
}

impl Early {
    fn of(v: &Version, currency: &str) -> Early {
        match v.text("early_is") {
            Some("months") => Early::Months(v.number("early_months").unwrap_or(0)),
            // An amount in another currency was never signed here.
            Some("amount") => Early::Amount(v.money("early_amount").filter(|m| m.1 == currency).map_or(i64::MAX, |m| m.0)),
            _ => Early::Part(v.number("early_percent").unwrap_or(100)),
        }
    }

    fn words(&self, currency: &str) -> String {
        match self {
            Early::Part(p) => format!("{p}% of what is left"),
            Early::Months(1) => "1 month".into(),
            Early::Months(n) => format!("{n} months"),
            Early::Amount(i64::MAX) => "what is left".into(),
            Early::Amount(minor) => amount(*minor, currency),
        }
    }

    /// What it comes to for the days after the last one, and never more than they cost.
    fn cost(&self, life: &Life, last: NaiveDate, end: NaiveDate) -> i64 {
        let owed = |to: NaiveDate| due(life, last + Duration::days(1), to, 1).iter().map(|l| l.amount_minor).sum::<i64>();
        match self {
            Early::Part(p) => (owed(end) * p).div_euclid(100),
            Early::Months(n) => owed(end.min(last + Months::new(*n as u32))),
            Early::Amount(minor) => owed(end).min(*minor),
        }
    }
}

impl LeavingTerms {
    /// What leaving on a day costs, by the rule that asks the least, and that rule in words.
    pub fn cost(&self, life: &Life, last: NaiveDate, currency: &str) -> (i64, String) {
        let Some(end) = life.commitment().filter(|c| *c > last) else { return (0, String::new()) };
        let all = self.costs.iter().map(|e| (e.cost(life, last, end), e.words(currency)));
        all.min_by_key(|c| c.0).unwrap_or_default()
    }

    /// The first last day after a notice that is over on this one.
    pub fn after(&self, notice_end: NaiveDate) -> NaiveDate {
        if self.ends_with_month { notice_end.with_day(1).unwrap_or(notice_end) + Months::new(1) - Duration::days(1) } else { notice_end }
    }
}

/// When somebody may go to another plan.
pub struct ChangingTerms {
    pub rule: String,
    pub begins_with_month: bool,
    pub times_a_year: Option<i64>,
    pub no_cheaper: bool,
    pub desk_only: bool,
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
        let counts = rule.yes("counts");
        let ways = [(fee(rule), rule.yes("fee_once")), (fee(signed), signed.yes("fee_once"))];
        // A cost for each month and one for all of it are not compared, as it hangs on how long it is. Then it is as signed.
        let (fee_minor, fee_once) = match ways {
            [(Some(0), _), _] | [_, (Some(0), _)] => (0, false),
            [(Some(now), once), (Some(then), was)] if once == was => (now.min(then), once),
            [_, (Some(then), was)] => (then, was),
            [(Some(now), once), _] => (now, once),
            [(None, _), (None, _)] => (0, false),
        };
        Some(FreezeTerms {
            code: kind.code.clone(),
            name: kind.name.clone(),
            fee_minor,
            fee_once,
            counts,
            days_a_year: rule.number("days_a_year").filter(|_| counts),
            times_a_year: rule.number("times_a_year").filter(|_| counts),
            own_year: rule.text("year") == Some("own"),
            min_days: rule.number("min_days"),
            max_days: rule.number("max_days"),
            notice_days: rule.number("notice_days").unwrap_or(0),
            begins_with_month: rule.text("begins") == Some("month"),
            not_first_days: rule.number("not_first_days").unwrap_or(0),
            not_while_owing: rule.yes("not_while_owing"),
            not_after_notice: rule.yes("not_after_notice"),
            paper: rule.text("paper").map(str::trim).filter(|p| !p.is_empty()).map(Into::into),
            back_days: rule.number("back_days").unwrap_or(0),
            extends_commitment: rule.yes("extends_commitment") && signed.yes("extends_commitment"),
            desk_only: rule.yes("desk_only"),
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
        let mut costs: Vec<Early> = both.into_iter().flatten().map(|v| Early::of(v, &self.currency)).collect();
        costs.dedup();
        if costs.is_empty() {
            costs.push(Early::Part(100));
        }
        let parts: Vec<i64> = costs.iter().filter_map(|c| if let Early::Part(p) = c { Some(*p) } else { None }).collect();
        // Two parts are compared here. Of two kinds, the cheaper one is known only with the day.
        if parts.len() == costs.len() {
            costs = vec![Early::Part(parts.iter().copied().min().unwrap_or(100))];
        }
        let mut free_for: Vec<Uuid> = both.into_iter().flatten().flat_map(|v| v.ids("free_for")).collect();
        free_for.sort();
        free_for.dedup();
        LeavingTerms {
            early: costs.iter().map(|c| c.words(&self.currency)).collect::<Vec<_>>().join(", or "),
            early_percent: if let [Early::Part(p)] = costs[..] { Some(p) } else { None },
            ends_with_month: rule.is_some() && both.into_iter().flatten().all(|v| v.text("ends") == Some("month")),
            free_for,
            offer: rule.map(|v| v.words("offer").into_iter().map(Into::into).collect()).unwrap_or_default(),
            costs,
            cooling_days: of("cooling_days", 0).into_iter().max().unwrap_or(COOLING_DAYS),
            desk_only: rule.is_some_and(|v| v.yes("desk_only")),
            rule_id: rule.map(|v| v.item_id),
            rule: rule.map(|v| v.title.clone()),
            why: rule.map(|v| v.why("products").into()),
        }
    }

    pub fn changing(&self, into: Uuid) -> Option<ChangingTerms> {
        self.now.changing(self.plan, Some(into)).map(|v| ChangingTerms {
            rule: v.title.clone(),
            begins_with_month: v.text("begins") == Some("month"),
            times_a_year: v.number("times_a_year"),
            no_cheaper: v.yes("no_cheaper"),
            desk_only: v.yes("desk_only"),
        })
    }
}

/// The day they signed for the plan they have on a day: when they joined, chose it, or were moved in.
pub fn signed_on(r: &Record, day: NaiveDate) -> NaiveDate {
    let chosen = r.changes.iter().rfind(|c| c.state != "undone" && c.effective_on <= day && matches!(c.details.0, What::ChangePlan { .. }));
    let joined = r.row.began_at.filter(|_| r.row.how.as_deref() == Some("joined"));
    store::today_in(&r.row.time_zone, chosen.map(|c| c.made_at).or(joined).unwrap_or(r.row.added_at))
}
