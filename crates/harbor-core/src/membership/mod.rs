//! A membership told as dates. What it was at the start, plus every change made to it in
//! order, gives what holds on any day. Nothing about the past ever has to be overwritten.

mod change;
mod due;
#[cfg(test)]
mod tests;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use change::{Built, Change, Published, Refused, What, build};
pub(crate) use due::company_side;
pub use due::{Billed, Item, Line, Owed, due, next_charge, once, owed, period, unbilled};

pub type Day = NaiveDate;

/// The reason of a price that days were billed at, before a file brought another one.
pub const KEPT: &str = "Billed before the price changed";

pub(crate) fn before(day: Day) -> Day {
    day.pred_opt().unwrap_or(day)
}
pub(crate) fn after(day: Day) -> Day {
    day.succ_opt().unwrap_or(day)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cadence {
    Once,
    Monthly,
    Yearly,
}

impl Cadence {
    pub fn read(text: &str) -> Option<Self> {
        Some(match text {
            "once" => Self::Once,
            "monthly" => Self::Monthly,
            "yearly" => Self::Yearly,
            _ => return None,
        })
    }
    pub fn text(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Monthly => "monthly",
            Self::Yearly => "yearly",
        }
    }
}

/// The plan, the club and who pays, from a day until the next one of these.
/// The plan's own words are copied here, because a member keeps the terms they bought.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Term {
    pub from: Day,
    pub plan_id: Uuid,
    pub plan: String,
    pub cadence: Cadence,
    pub covers: u32,
    pub notice_days: u32,
    pub club_id: Uuid,
    /// Who pays, at this club.
    pub account_id: Uuid,
    pub currency: String,
}

/// What it costs for each period of the plan, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub from: Day,
    pub to: Option<Day>,
    pub amount_minor: i64,
    pub reason: String,
    pub note: Option<String>,
    pub approved_by: Option<Uuid>,
    /// The published versions it was taken from. Empty when nobody published it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Freeze {
    pub from: Day,
    pub to: Option<Day>,
    /// The kind of freeze, such as medical. None when it came from another system.
    pub code: Option<String>,
    /// What is charged for each month while frozen.
    pub fee_minor: i64,
    /// Whether the days are added to the end of the commitment.
    pub extends: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cover {
    pub person_id: Uuid,
    pub role: String,
    pub from: Day,
    pub to: Option<Day>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Addon {
    pub id: Uuid,
    pub name: String,
    pub from: Day,
    pub to: Option<Day>,
    pub amount_minor: i64,
    pub cadence: Cadence,
    /// A locker is kept, and paid for, during a freeze. A class pack is not.
    pub while_frozen: bool,
}

/// The part a company pays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub from: Day,
    pub to: Option<Day>,
    pub agreement_id: Uuid,
    pub company_id: Uuid,
    pub company: String,
    /// In hundredths of a percent, so 5000 is half.
    pub basis_points: u32,
}

/// Something owed once, such as the price of leaving early.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Charge {
    pub on: Day,
    pub amount_minor: i64,
    /// `joining`, `freeze` or `buy_out`.
    pub what: String,
    /// The change that led to it, or the membership itself for the fee on joining. Nothing is billed twice under one id.
    pub change_id: Uuid,
    /// The code of its tax category at the club, when it is not taxed like the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_category: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Free {
    pub from: Day,
    pub to: Day,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Active,
    Frozen,
    Ended,
}

impl State {
    pub fn text(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Frozen => "frozen",
            Self::Ended => "ended",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Life {
    pub starts_on: Day,
    /// The last day, when there is one.
    pub ends_on: Option<Day>,
    /// Called off or reversed on this day, as if it had never been sold. Nothing is owed for it.
    #[serde(default)]
    pub void_from: Option<Day>,
    /// Before the days added by freezes. See [`Life::commitment`].
    pub commitment_ends_on: Option<Day>,
    pub terms: Vec<Term>,
    pub prices: Vec<Price>,
    /// Prices for a while, kept as the difference from the price under them.
    #[serde(default)]
    pub extras: Vec<Price>,
    #[serde(default)]
    pub freezes: Vec<Freeze>,
    #[serde(default)]
    pub people: Vec<Cover>,
    #[serde(default)]
    pub addons: Vec<Addon>,
    #[serde(default)]
    pub shares: Vec<Share>,
    #[serde(default)]
    pub charges: Vec<Charge>,
    #[serde(default)]
    pub free: Vec<Free>,
}

/// Whether a day falls in a range that may have no end.
/// How many months a freeze lasts, with a begun one in full. Without a last day it counts as a year.
pub fn months_frozen(from: Day, to: Option<Day>) -> i64 {
    to.map_or(12, |to| ((to - from).num_days() + 30) / 30).max(1)
}

pub fn within(from: Day, to: Option<Day>, day: Day) -> bool {
    from <= day && to.is_none_or(|t| day <= t)
}

pub(crate) fn overlap(a: (Day, Option<Day>), b: (Day, Option<Day>)) -> bool {
    a.1.is_none_or(|t| b.0 <= t) && b.1.is_none_or(|t| a.0 <= t)
}

impl Life {
    pub fn state_on(&self, day: Day) -> State {
        if self.void_from.is_some_and(|v| day >= v) {
            State::Ended
        } else if day < self.starts_on {
            State::Pending
        } else if self.ends_on.is_some_and(|e| day > e) {
            State::Ended
        } else if self.freeze_on(day).is_some() {
            State::Frozen
        } else {
            State::Active
        }
    }

    /// The first term also answers for the days before it.
    pub fn term_on(&self, day: Day) -> &Term {
        self.terms.iter().rev().find(|t| t.from <= day).unwrap_or(&self.terms[0])
    }

    pub fn freeze_on(&self, day: Day) -> Option<&Freeze> {
        self.freezes.iter().find(|f| within(f.from, f.to, day))
    }

    pub fn base_on(&self, day: Day) -> Option<&Price> {
        self.prices.iter().find(|p| within(p.from, p.to, day))
    }

    pub fn extra_on(&self, day: Day) -> Option<&Price> {
        self.extras.iter().find(|p| within(p.from, p.to, day))
    }

    /// The whole price of one period, by what holds on this day.
    pub fn price_on(&self, day: Day) -> i64 {
        self.base_on(day).map_or(0, |p| p.amount_minor) + self.extra_on(day).map_or(0, |p| p.amount_minor)
    }

    /// The price on this day and each one after it, with the day it begins, for as long as the membership
    /// lasts. One still to begin is read from its first day, and one that has ended on its last. Empty
    /// when it has no price at all.
    pub fn prices_from(&self, day: Day) -> Vec<(Day, i64)> {
        let day = day.min(self.ends_on.unwrap_or(day)).max(self.starts_on);
        let mut days = vec![day];
        days.extend(self.turns().into_iter().filter(|d| *d > day && self.state_on(*d) != State::Ended));
        if !days.iter().any(|d| self.base_on(*d).or(self.extra_on(*d)).is_some()) {
            return vec![];
        }
        let mut out: Vec<(Day, i64)> = days.into_iter().map(|d| (d, self.price_on(d))).collect();
        out.dedup_by_key(|p| p.1);
        out
    }

    pub fn people_on(&self, day: Day) -> impl Iterator<Item = &Cover> {
        self.people.iter().filter(move |p| within(p.from, p.to, day))
    }

    pub fn addons_on(&self, day: Day) -> impl Iterator<Item = &Addon> {
        self.addons.iter().filter(move |a| within(a.from, a.to, day))
    }

    pub fn share_on(&self, day: Day) -> Option<&Share> {
        self.shares.iter().find(|s| within(s.from, s.to, day))
    }

    /// The last day of the commitment, with the days a freeze added. A freeze with no
    /// end adds its days once it is over.
    pub fn commitment(&self) -> Option<Day> {
        let mut end = self.commitment_ends_on?;
        for f in self.freezes.iter().filter(|f| f.extends) {
            if let Some(to) = f.to
                && f.from <= end
            {
                end += to - f.from + chrono::Duration::days(1);
            }
        }
        Some(end)
    }

    /// Adds prices that were set before it was moved in, as whole amounts. One without a last day
    /// is the usual price from then on, and one with a last day is for a while. One that is kept for
    /// billed days was the usual price on them.
    pub fn with_dated_prices(mut self, mut dated: Vec<Price>) -> Life {
        dated.sort_by_key(|p| p.from);
        let (kept, dated): (Vec<Price>, Vec<Price>) = dated.into_iter().partition(|p| p.reason == KEPT);
        let (usual, whiles): (Vec<Price>, Vec<Price>) = dated.into_iter().partition(|p| p.to.is_none());
        for p in usual {
            let from = p.from.max(self.starts_on);
            self.prices.retain(|x| x.from < from);
            self.prices.iter_mut().filter(|x| within(x.from, x.to, from)).for_each(|x| x.to = Some(before(from)));
            self.prices.push(Price { from, ..p });
        }
        for p in kept {
            self.keep_price(p);
        }
        for p in whiles {
            let Some(last) = p.to else { continue };
            // The usual price may change under it, and then the difference does too.
            for under in &self.prices {
                let (from, to) = (p.from.max(under.from).max(self.starts_on), under.to.map_or(last, |t| t.min(last)));
                if from <= to && under.amount_minor != p.amount_minor {
                    self.extras.push(Price { from, to: Some(to), amount_minor: p.amount_minor - under.amount_minor, ..p.clone() });
                }
            }
        }
        self.extras.sort_by_key(|p| p.from);
        self
    }

    /// Sets the usual price of some days, in place of the ones it had on them.
    fn keep_price(&mut self, p: Price) {
        let Some(last) = p.to else { return };
        let mut prices = Vec::new();
        for x in self.prices.drain(..) {
            if x.from < p.from {
                prices.push(Price { to: Some(x.to.map_or(before(p.from), |t| t.min(before(p.from)))), ..x.clone() });
            }
            if x.to.is_none_or(|t| t > last) {
                prices.push(Price { from: x.from.max(after(last)), ..x });
            }
        }
        prices.push(Price { reason: "imported".into(), ..p });
        prices.sort_by_key(|x| x.from);
        self.prices = prices;
    }

    /// Every day on which something about it is different from the day before.
    pub fn turns(&self) -> Vec<Day> {
        let mut out = vec![self.starts_on];
        out.extend(self.ends_on.map(after));
        out.extend(self.void_from);
        out.extend(self.terms.iter().map(|t| t.from));
        let mut span = |from: Day, to: Option<Day>| {
            out.push(from);
            out.extend(to.map(after));
        };
        self.prices.iter().chain(&self.extras).for_each(|p| span(p.from, p.to));
        self.freezes.iter().for_each(|f| span(f.from, f.to));
        self.people.iter().for_each(|p| span(p.from, p.to));
        self.addons.iter().for_each(|a| span(a.from, a.to));
        self.shares.iter().for_each(|s| span(s.from, s.to));
        self.free.iter().for_each(|f| span(f.from, Some(f.to)));
        out.sort();
        out.dedup();
        out
    }

    /// The next day after this one on which something changes by itself.
    pub fn next_turn(&self, day: Day) -> Option<Day> {
        self.turns().into_iter().find(|t| *t > day)
    }

    /// The same life with nothing in it after its last day.
    pub fn trimmed(&self) -> Life {
        let mut life = self.clone();
        let Some(end) = life.ends_on else { return life };
        macro_rules! cut {
            ($($track:ident),*) => { $(
                life.$track.retain(|x| x.from <= end);
                life.$track.iter_mut().for_each(|x| x.to = Some(x.to.map_or(end, |t| t.min(end))));
            )* };
        }
        cut!(prices, extras, freezes, people, addons, shares);
        life.terms.retain(|t| t.from <= end || t.from <= life.starts_on);
        life.free.retain(|f| f.from <= end);
        life.free.iter_mut().for_each(|f| f.to = f.to.min(end));
        life
    }
}
