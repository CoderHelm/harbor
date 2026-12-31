use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Addon, Charge, Cover, Day, Free, Freeze, Life, Price, Share, Term, before, overlap, within};
use crate::money;

/// Where a price came from, when it is a published one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Published {
    pub versions: Vec<Uuid>,
    /// Lower prices at the beginning, each as the difference from the price that stays.
    pub at_first: Vec<Price>,
}

/// What a change does, with everything it needs already decided. It never looks anything
/// up again, so it means the same thing on the day it takes effect as on the day it was made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum What {
    Freeze {
        until: Option<Day>,
        code: String,
        /// For each month of it, or for all of it when it is paid once.
        fee_minor: i64,
        /// The day the fee is asked for, when it is paid once.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        once_on: Option<Day>,
        extends: bool,
        note: Option<String>,
    },
    Unfreeze,
    /// Takes effect on the day after the last day.
    Cancel {
        asked_on: Day,
    },
    /// The same, with a price for leaving before the commitment is over.
    BuyOut {
        asked_on: Day,
        fee_minor: i64,
    },
    /// Taken back within the days the terms allow. Nothing is owed for it.
    CoolOff,
    ChangePlan {
        from_plan: Uuid,
        term: Term,
        amount_minor: i64,
        reason: String,
        note: Option<String>,
        approved_by: Option<Uuid>,
        /// The commitment that comes with the new plan. The longer of the two holds.
        commitment_ends_on: Option<Day>,
        /// Who stays covered. None keeps everyone.
        keep: Option<Vec<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        published: Option<Published>,
    },
    TransferClub {
        from_club: Uuid,
        club_id: Uuid,
        account_id: Uuid,
        currency: String,
        amount_minor: i64,
        /// Set when they take the price of the new club.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        published: Option<Published>,
    },
    TransferPerson {
        from_person: Uuid,
        to_person: Uuid,
        account_id: Uuid,
    },
    ChangePayer {
        account_id: Uuid,
    },
    Extend {
        ends_on: Option<Day>,
    },
    FreeDays {
        until: Day,
    },
    Price {
        plan_id: Uuid,
        amount_minor: i64,
        reason: String,
        note: Option<String>,
        approved_by: Option<Uuid>,
        until: Option<Day>,
    },
    AddPerson {
        person_id: Uuid,
        role: String,
    },
    RemovePerson {
        person_id: Uuid,
    },
    AddAddon {
        addon_id: Uuid,
        name: String,
        amount_minor: i64,
        cadence: super::Cadence,
        until: Option<Day>,
        while_frozen: bool,
    },
    EndAddon {
        addon_id: Uuid,
    },
    StartShare {
        agreement_id: Uuid,
        company_id: Uuid,
        company: String,
        basis_points: u32,
        until: Option<Day>,
    },
    EndShare,
}

impl What {
    pub fn kind(&self) -> &'static str {
        match self {
            What::Freeze { .. } => "freeze",
            What::Unfreeze => "unfreeze",
            What::Cancel { .. } => "cancel",
            What::BuyOut { .. } => "buy_out",
            What::CoolOff => "cool_off",
            What::ChangePlan { .. } => "change_plan",
            What::TransferClub { .. } => "transfer_club",
            What::TransferPerson { .. } => "transfer_person",
            What::ChangePayer { .. } => "change_payer",
            What::Extend { .. } => "extend",
            What::FreeDays { .. } => "free_days",
            What::Price { .. } => "price",
            What::AddPerson { .. } => "add_person",
            What::RemovePerson { .. } => "remove_person",
            What::AddAddon { .. } => "add_addon",
            What::EndAddon { .. } => "end_addon",
            What::StartShare { .. } => "start_share",
            What::EndShare => "end_share",
        }
    }
    fn ends_it(&self) -> bool {
        matches!(self, What::Cancel { .. } | What::BuyOut { .. } | What::CoolOff)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: Uuid,
    /// The order they were made in.
    pub number: i64,
    pub on: Day,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    /// The change that no longer works.
    pub change: Uuid,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub life: Life,
    /// Changes that will not happen, because the membership ends or moves to another plan first.
    pub idle: Vec<(Uuid, String)>,
}

enum Outcome {
    Done,
    Idle(String),
}

/// Starts from the first terms and makes every change in the order it takes effect.
/// The first one that cannot be made stops it, with the reason.
pub fn build(start: &Life, changes: &[Change]) -> Result<Built, Refused> {
    let mut order: Vec<&Change> = changes.iter().collect();
    // On one day the end comes first: nothing else can happen on a day it no longer covers.
    order.sort_by_key(|c| (c.on, !c.what.ends_it(), c.number));
    let mut built = Built { life: start.clone(), idle: Vec::new() };
    for c in order {
        // A last day that was planned, and then changed before it came, never happens.
        if matches!(c.what, What::Cancel { .. }) && changes.iter().any(|e| replaces(e, c)) {
            built.idle.push((c.id, "The last day was changed after this.".into()));
            continue;
        }
        // Only the first one to move it starts from the planned day. The next starts from where that left it.
        let first = |end: &&Change| !changes.iter().any(|e| replaces(e, end) && (e.on, e.number) < (c.on, c.number));
        let planned = changes.iter().filter(|end| replaces(c, end)).filter(first).map(|end| before(end.on)).min();
        match built.life.apply(c, planned) {
            Ok(Outcome::Done) => {}
            Ok(Outcome::Idle(why)) => built.idle.push((c.id, why)),
            Err(why) => return Err(Refused { change: c.id, why }),
        }
    }
    Ok(built)
}

/// Whether this moves the last day the other one set, made after it and before it came.
fn replaces(this: &Change, other: &Change) -> bool {
    matches!(this.what, What::Extend { .. }) && matches!(other.what, What::Cancel { .. }) && this.number > other.number && this.on < other.on
}

fn range(from: Day, to: Option<Day>) -> String {
    match to {
        Some(to) if to == from => format!("on {from}"),
        Some(to) => format!("from {from} to {to}"),
        None => format!("from {from} with no end date"),
    }
}

/// Ends an open range the day before, or drops it when it would never have begun.
macro_rules! stop {
    ($track:expr, $on:expr, $which:expr) => {{
        let on = $on;
        let which = $which;
        $track.retain(|x| !(which(x) && x.from >= on));
        $track.iter_mut().filter(|x| which(x) && within(x.from, x.to, on)).for_each(|x| x.to = Some(before(on)));
    }};
}

impl Life {
    /// `planned` is the last day an earlier change set, when this one moves it.
    fn apply(&mut self, c: &Change, planned: Option<Day>) -> Result<Outcome, String> {
        let on = c.on;
        if let Some(day) = self.void_from.filter(|v| on >= *v) {
            return Ok(Outcome::Idle(format!("It was called off on {day}.")));
        }
        if let Some(end) = self.ends_on.filter(|e| on > *e) {
            return Ok(Outcome::Idle(format!("The membership ends on {end}, before this.")));
        }
        if on < self.starts_on && !c.what.ends_it() {
            return Err(format!("The membership starts on {}. Choose that day or a later one.", self.starts_on));
        }
        match &c.what {
            What::Freeze { until, code, fee_minor, once_on, extends, note } => {
                if until.is_some_and(|u| u < on) {
                    return Err("The freeze would end before it begins.".into());
                }
                if let Some(f) = self.freezes.iter().find(|f| overlap((f.from, f.to), (on, *until))) {
                    return Err(format!("It is already frozen {}.", range(f.from, f.to)));
                }
                let monthly = if let Some(day) = once_on {
                    self.charges.push(Charge { on: *day, amount_minor: *fee_minor, what: "freeze".into(), change_id: c.id, tax_category: None });
                    0
                } else {
                    *fee_minor
                };
                self.freezes.push(Freeze { from: on, to: *until, code: Some(code.clone()), fee_minor: monthly, extends: *extends, note: note.clone() });
                self.freezes.sort_by_key(|f| f.from);
            }
            What::Unfreeze => {
                if self.freeze_on(on).is_none() {
                    return Err(format!("It is not frozen on {on}."));
                }
                stop!(self.freezes, on, |f: &Freeze| within(f.from, f.to, on));
            }
            What::Cancel { .. } => self.end(on)?,
            What::BuyOut { asked_on, fee_minor } => {
                self.end(on)?;
                self.charges.push(Charge { on: *asked_on, amount_minor: *fee_minor, what: "buy_out".into(), change_id: c.id, tax_category: None });
            }
            What::CoolOff => {
                self.void_from = Some(on);
                self.ends_on = Some(on.max(self.starts_on));
            }
            What::ChangePlan { from_plan, term, amount_minor, reason, note, approved_by, commitment_ends_on, keep, published } => {
                let now = self.term_on(on);
                if now.plan_id != *from_plan {
                    return Err(format!("By {on} it is already on {}.", now.plan));
                }
                if now.from == on && on > self.starts_on {
                    return Err(format!("Another change to its plan, club or payer takes effect on {on}."));
                }
                // The payer and the club may have changed since this was made, and stay as they are.
                let term = Term { from: on, club_id: now.club_id, account_id: now.account_id, currency: now.currency.clone(), ..term.clone() };
                if let Some(keep) = keep {
                    stop!(self.people, on, |p: &Cover| within(p.from, p.to, on) && !keep.contains(&p.person_id));
                }
                self.fits(on, &term)?;
                self.set_term(term);
                self.set_price(on, *amount_minor, reason, note, *approved_by);
                stop!(self.extras, on, |_: &Price| true);
                self.take(published);
                self.settle_commitment(on);
                self.commitment_ends_on = self.commitment_ends_on.max(*commitment_ends_on);
            }
            What::TransferClub { from_club, club_id, account_id, currency, amount_minor, published } => {
                let now = self.term_on(on);
                if now.club_id != *from_club {
                    return Err(format!("By {on} it has already moved to another club."));
                }
                if now.from == on && on > self.starts_on {
                    return Err(format!("Another change to its plan, club or payer takes effect on {on}."));
                }
                if *currency != now.currency && self.charges.iter().any(|c| c.what == "joining" && c.on >= on) {
                    return Err(format!(
                        "The fee on joining is in {}. Move it after its first day, or call it off and sell it at the other club.",
                        now.currency
                    ));
                }
                let moved = Term { from: on, club_id: *club_id, account_id: *account_id, currency: currency.clone(), ..now.clone() };
                let same = published.is_none() && moved.currency == now.currency && self.base_on(on).is_some_and(|p| p.amount_minor == *amount_minor);
                self.set_term(moved);
                if !same {
                    self.set_price(on, *amount_minor, if published.is_some() { "list_price" } else { "transfer" }, &None, None);
                    stop!(self.extras, on, |_: &Price| true);
                    self.take(published);
                }
            }
            What::TransferPerson { from_person, to_person, account_id } => {
                if !self.people_on(on).any(|p| p.person_id == *from_person && p.role == "holder") {
                    return Err(format!("They do not hold it on {on}."));
                }
                stop!(self.people, on, |p: &Cover| within(p.from, p.to, on) && (p.person_id == *from_person || p.person_id == *to_person));
                self.clear_of(on, *to_person)?;
                self.people.push(Cover { person_id: *to_person, role: "holder".into(), from: on, to: None });
                self.set_payer(on, *account_id);
            }
            What::ChangePayer { account_id } => {
                if self.term_on(on).account_id == *account_id {
                    return Err("They already pay for it.".into());
                }
                self.set_payer(on, *account_id);
            }
            What::Extend { ends_on } => {
                let Some(end) = self.ends_on.into_iter().chain(planned).min() else {
                    return Err("It has no last day, so there is nothing to extend.".into());
                };
                if ends_on.is_some_and(|e| e <= end) {
                    return Err(format!("It already runs until {end}. Choose a later day."));
                }
                // What was only stopped by the old last day goes on with it.
                if let Some(old) = self.ends_on.filter(|old| ends_on.is_none_or(|e| e > *old)) {
                    self.reopen(old, *ends_on);
                }
                self.ends_on = *ends_on;
            }
            What::FreeDays { until } => {
                if *until < on {
                    return Err("The free days would end before they begin.".into());
                }
                if let Some(f) = self.free.iter().find(|f| overlap((f.from, Some(f.to)), (on, Some(*until)))) {
                    return Err(format!("It already has free days {}.", range(f.from, Some(f.to))));
                }
                self.free.push(Free { from: on, to: *until });
                self.free.sort_by_key(|f| f.from);
            }
            What::Price { plan_id, amount_minor, reason, note, approved_by, until } => {
                let now = self.term_on(on);
                if now.plan_id != *plan_id {
                    return Ok(Outcome::Idle(format!("By {on} it is on {}, which has its own price.", now.plan)));
                }
                match until {
                    None => {
                        if on > self.starts_on && self.prices.iter().any(|p| p.from == on) {
                            return Err(format!("Its price already changes on {on}."));
                        }
                        self.set_price(on, *amount_minor, reason, note, *approved_by);
                        if *amount_minor == 0 {
                            stop!(self.extras, on, |_: &Price| true);
                        }
                    }
                    Some(until) => {
                        if *until < on {
                            return Err("The price would end before it begins.".into());
                        }
                        if let Some(p) = self.extras.iter().find(|p| overlap((p.from, p.to), (on, Some(*until)))) {
                            return Err(format!("It already has a price for a while {}.", range(p.from, p.to)));
                        }
                        let under = self.base_on(on).map_or(0, |p| p.amount_minor);
                        self.extras.push(Price {
                            from: on,
                            to: Some(*until),
                            amount_minor: amount_minor - under,
                            reason: reason.clone(),
                            note: note.clone(),
                            approved_by: *approved_by,
                            versions: vec![],
                        });
                        self.extras.sort_by_key(|p| p.from);
                    }
                }
                self.not_below_zero()?;
            }
            What::AddPerson { person_id, role } => {
                self.clear_of(on, *person_id)?;
                self.people.push(Cover { person_id: *person_id, role: role.clone(), from: on, to: None });
                self.fits(on, &self.term_on(on).clone())?;
            }
            What::RemovePerson { person_id } => {
                let Some(p) = self.people_on(on).find(|p| p.person_id == *person_id) else {
                    return Err(format!("They are not covered on {on}."));
                };
                if p.role == "holder" {
                    return Err("They hold this membership. Transfer it to someone else, or cancel it.".into());
                }
                stop!(self.people, on, |p: &Cover| within(p.from, p.to, on) && p.person_id == *person_id);
            }
            What::AddAddon { addon_id, name, amount_minor, cadence, until, while_frozen } => {
                if until.is_some_and(|u| u < on) {
                    return Err("The extra would end before it begins.".into());
                }
                self.addons.push(Addon {
                    id: *addon_id,
                    name: name.clone(),
                    from: on,
                    to: *until,
                    amount_minor: *amount_minor,
                    cadence: *cadence,
                    while_frozen: *while_frozen,
                });
            }
            What::EndAddon { addon_id } => {
                if !self.addons_on(on).any(|a| a.id == *addon_id) {
                    return Err(format!("That extra is not running on {on}."));
                }
                stop!(self.addons, on, |a: &Addon| a.id == *addon_id);
            }
            What::StartShare { agreement_id, company_id, company, basis_points, until } => {
                if let Some(s) = self.shares.iter().find(|s| overlap((s.from, s.to), (on, *until))) {
                    return Err(format!("{} already pays part of it {}.", s.company, range(s.from, s.to)));
                }
                self.shares.push(Share {
                    from: on,
                    to: *until,
                    agreement_id: *agreement_id,
                    company_id: *company_id,
                    company: company.clone(),
                    basis_points: *basis_points,
                });
                self.shares.sort_by_key(|s| s.from);
            }
            What::EndShare => {
                if self.share_on(on).is_none() {
                    return Err(format!("No company pays part of it on {on}."));
                }
                stop!(self.shares, on, |s: &Share| within(s.from, s.to, on));
            }
        }
        Ok(Outcome::Done)
    }

    fn end(&mut self, on: Day) -> Result<(), String> {
        if on <= self.starts_on {
            // Called off before the first day, so it never was one.
            self.void_from = Some(on);
            self.ends_on = Some(self.starts_on);
            return Ok(());
        }
        let last = before(on);
        if let Some(end) = self.ends_on.filter(|e| *e <= last) {
            return Err(format!("It already ends on {end}."));
        }
        self.ends_on = Some(last);
        Ok(())
    }

    /// Counts the days past freezes added, so a new commitment does not get them a second time.
    fn settle_commitment(&mut self, on: Day) {
        let (past, running): (Vec<Freeze>, Vec<Freeze>) = std::mem::take(&mut self.freezes).into_iter().partition(|f| f.to.is_some_and(|t| t < on));
        self.freezes = past;
        self.commitment_ends_on = self.commitment();
        self.freezes.iter_mut().for_each(|f| f.extends = false);
        self.freezes.extend(running);
    }

    fn set_term(&mut self, term: Term) {
        self.terms.retain(|t| t.from != term.from);
        self.terms.push(term);
        self.terms.sort_by_key(|t| t.from);
    }

    fn set_payer(&mut self, on: Day, account_id: Uuid) {
        let term = Term { from: on.max(self.terms[0].from), account_id, ..self.term_on(on).clone() };
        self.set_term(term);
    }

    fn set_price(&mut self, on: Day, amount_minor: i64, reason: &str, note: &Option<String>, approved_by: Option<Uuid>) {
        stop!(self.prices, on, |_: &Price| true);
        self.prices.push(Price { from: on, to: None, amount_minor, reason: reason.into(), note: note.clone(), approved_by, versions: vec![] });
    }

    /// Where the price that was just set came from, and what is taken off it at first.
    fn take(&mut self, published: &Option<Published>) {
        let Some(p) = published else { return };
        if let Some(price) = self.prices.last_mut() {
            price.versions = p.versions.clone();
        }
        self.extras.extend(p.at_first.iter().cloned());
        self.extras.sort_by_key(|p| p.from);
    }

    fn not_below_zero(&self) -> Result<(), String> {
        for day in self.turns() {
            if self.price_on(day) < 0 {
                let amount = money::format(self.price_on(day), &self.term_on(day).currency);
                return Err(format!("With the price it has for a while, it would cost {amount} {} on {day}.", self.term_on(day).currency));
            }
        }
        Ok(())
    }

    /// Whether this person is free to be covered from this day on.
    fn clear_of(&self, on: Day, person: Uuid) -> Result<(), String> {
        match self.people.iter().find(|p| p.person_id == person && overlap((p.from, p.to), (on, None))) {
            Some(p) => Err(format!("They are already covered {}.", range(p.from, p.to))),
            None => Ok(()),
        }
    }

    fn fits(&self, on: Day, term: &Term) -> Result<(), String> {
        let covered = self.people_on(on).count();
        if covered > term.covers as usize {
            let people = if term.covers == 1 { "1 person".to_string() } else { format!("{} people", term.covers) };
            return Err(format!("{} covers up to {people}, and {covered} would be covered.", term.plan));
        }
        Ok(())
    }

    fn reopen(&mut self, old: Day, new: Option<Day>) {
        macro_rules! go_on {
            ($($track:ident),*) => { $( self.$track.iter_mut().filter(|x| x.to == Some(old)).for_each(|x| x.to = new); )* };
        }
        go_on!(prices, people);
    }
}
