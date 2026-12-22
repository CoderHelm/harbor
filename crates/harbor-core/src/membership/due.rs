//! What a membership owes for given dates, to the exact cent.
//!
//! A price is for one whole period: a calendar month, or a year from when it began. The part
//! for some days of it is the running share at the last day less the running share before the
//! first. Each running share is rounded down to a whole cent (`div_euclid`), and the one at the
//! end of the period is the whole price. So however a period is cut up, the parts always add up
//! to the whole.

use chrono::{Datelike, Months};
use serde::Serialize;
use uuid::Uuid;

use super::{Addon, Cadence, Day, Life, after, before, within};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Membership,
    /// Days that are frozen, with the fee for them.
    Frozen,
    /// Days given free.
    Free,
    Addon {
        id: Uuid,
        name: String,
    },
    /// Something owed once, such as the price of leaving early.
    Once {
        change_id: Uuid,
        what: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Line {
    pub item: Item,
    pub from: Day,
    pub to: Day,
    /// Out of how many days the whole price is for.
    pub of_days: i64,
    /// The price of the whole period.
    pub whole_minor: i64,
    /// Why it costs that, such as `list_price`, and `promotion` for a price for a while.
    pub reasons: Vec<String>,
    /// What the payer owes.
    pub amount_minor: i64,
    /// What the company owes. The two together are what these days cost.
    pub company_minor: i64,
    pub company_id: Option<Uuid>,
    pub agreement_id: Option<Uuid>,
    pub account_id: Uuid,
    pub club_id: Uuid,
    pub plan_id: Uuid,
    pub currency: String,
}

/// One period of the plan, or of an extra, and what is owed for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Owed {
    /// None for the plan itself.
    pub addon_id: Option<Uuid>,
    pub cadence: Cadence,
    pub from: Day,
    pub to: Day,
    pub lines: Vec<Line>,
}

/// Days of the plan, or of an extra, that were billed already.
#[derive(Clone, Debug, PartialEq)]
pub struct Billed {
    /// None for the plan itself.
    pub addon_id: Option<Uuid>,
    pub from: Day,
    pub to: Day,
}

impl Owed {
    pub fn total(&self) -> i64 {
        self.lines.iter().map(|l| l.amount_minor).sum()
    }
}

/// The period a day falls in. Months begin on `first_day`, from 1 to 28. Years begin on the day the cadence did.
pub fn period(cadence: Cadence, began: Day, first_day: u32, day: Day) -> (Day, Day) {
    match cadence {
        Cadence::Once => (began, began),
        Cadence::Monthly => {
            let first = day.with_day(first_day.clamp(1, 28)).unwrap_or(day);
            let start = if first > day { first - Months::new(1) } else { first };
            (start, before(start + Months::new(1)))
        }
        Cadence::Yearly => {
            let year = |n: i32| if n >= 0 { began + Months::new(12 * n as u32) } else { began - Months::new(12 * n.unsigned_abs()) };
            let mut n = day.year() - began.year();
            if year(n) > day {
                n -= 1;
            }
            (year(n), before(year(n + 1)))
        }
    }
}

/// What some days of a period cost, and how much of that a company pays. The company's side is
/// worked out from the running cost, so neither side is ever charged less than nothing for a day.
fn part(whole: i64, basis_points: u32, (start, end): (Day, Day), from: Day, to: Day) -> (i64, i64) {
    let days = i128::from((end - start).num_days() + 1);
    let so_far = |days_in: i64| {
        let cost = (i128::from(whole) * i128::from(days_in)).div_euclid(days);
        (cost as i64, company_side(cost as i64, basis_points))
    };
    let (last, first) = (so_far((to - start).num_days() + 1), so_far((from - start).num_days()));
    (last.0 - first.0, last.1 - first.1)
}

/// The company's part of a price by an agreement. A part of a cent is the member's.
pub(crate) fn company_side(amount: i64, basis_points: u32) -> i64 {
    (i128::from(amount) * i128::from(basis_points)).div_euclid(10_000) as i64
}

#[derive(Clone, Copy)]
enum Stream<'a> {
    Plan,
    Extra(&'a Addon),
}

impl Life {
    /// The day the current run of one cadence began, which is where its years are counted from.
    pub fn cadence_began(&self, day: Day) -> Day {
        let cadence = self.term_on(day).cadence;
        let mut began = self.starts_on;
        for t in self.terms.iter().filter(|t| t.from <= day).rev() {
            if t.cadence != cadence {
                return began;
            }
            began = t.from;
        }
        self.starts_on
    }

    /// The first day on or after this one on which a new period of the plan begins.
    /// A price that is paid by the year changes there and never in the middle of a year.
    pub fn renews_on(&self, day: Day, first_day: u32) -> Day {
        let day = day.max(self.starts_on);
        let (cadence, (start, end)) = self.stream_period(Stream::Plan, first_day, day);
        if cadence == Cadence::Once || start == day { day } else { after(end) }
    }

    fn streams(&self) -> impl Iterator<Item = Stream<'_>> {
        std::iter::once(Stream::Plan).chain(self.addons.iter().map(Stream::Extra))
    }

    /// The days a stream runs, inside the days asked for.
    fn span(&self, s: Stream, from: Day, to: Day) -> Option<(Day, Day)> {
        if self.void_from.is_some() {
            return None;
        }
        let mut from = from.max(self.starts_on);
        let mut to = self.ends_on.map_or(to, |e| to.min(e));
        if let Stream::Extra(a) = s {
            from = from.max(a.from);
            to = a.to.map_or(to, |t| to.min(t));
        }
        (from <= to).then_some((from, to))
    }

    fn stream_period(&self, s: Stream, first_day: u32, day: Day) -> (Cadence, (Day, Day)) {
        let (cadence, began) = match s {
            Stream::Plan => (self.term_on(day).cadence, self.cadence_began(day)),
            Stream::Extra(a) => (a.cadence, a.from),
        };
        (cadence, period(cadence, began, first_day, day))
    }

    fn lines(&self, s: Stream, from: Day, to: Day, first_day: u32) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        let Some((from, to)) = self.span(s, from, to) else { return out };
        let turns = self.turns();
        let mut day = from;
        while day <= to {
            let (cadence, whole) = self.stream_period(s, first_day, day);
            // Up to the next day on which anything is different, or the period ends.
            let mut last = to;
            if let Some(next) = turns.iter().find(|t| **t > day) {
                last = last.min(before(*next));
            }
            if cadence != Cadence::Once {
                last = last.min(whole.1);
                // The fee for a freeze is by the month, whatever the plan is by.
                if self.freeze_on(day).is_some() {
                    last = last.min(period(Cadence::Monthly, day, first_day, day).1);
                }
            }
            if let Some(line) = self.line(s, cadence, whole, day, last, first_day) {
                match out.last_mut() {
                    Some(l) if after(l.to) == line.from && l.same_as(&line) => {
                        l.to = line.to;
                        l.amount_minor += line.amount_minor;
                        l.company_minor += line.company_minor;
                    }
                    _ => out.push(line),
                }
            }
            day = after(last);
        }
        out
    }

    fn line(&self, s: Stream, cadence: Cadence, mut whole: (Day, Day), from: Day, to: Day, first_day: u32) -> Option<Line> {
        let term = self.term_on(from);
        let frozen = self.freeze_on(from);
        let free = self.free.iter().any(|f| within(f.from, Some(f.to), from));
        let mut reasons = Vec::new();
        let (item, price) = match s {
            // Paid once and whole, on the first day.
            Stream::Plan if cadence == Cadence::Once => {
                if from != whole.0 {
                    return None;
                }
                (Item::Membership, self.price_on(from))
            }
            Stream::Plan if frozen.is_some() => {
                whole = period(Cadence::Monthly, whole.0, first_day, from);
                (Item::Frozen, frozen.map_or(0, |f| f.fee_minor))
            }
            Stream::Plan if free => (Item::Free, 0),
            Stream::Plan => (Item::Membership, self.price_on(from)),
            Stream::Extra(a) => {
                let named = Item::Addon { id: a.id, name: a.name.clone() };
                if cadence == Cadence::Once {
                    if from != whole.0 {
                        return None;
                    }
                    (named, a.amount_minor)
                } else if frozen.is_some() && !a.while_frozen {
                    return None;
                } else {
                    (named, a.amount_minor)
                }
            }
        };
        if item == Item::Membership {
            reasons.extend(self.base_on(from).map(|p| p.reason.clone()));
            reasons.extend(self.extra_on(from).map(|p| p.reason.clone()));
        }
        // An agreement is about the plan itself.
        let share = self.share_on(from).filter(|_| item == Item::Membership);
        let basis_points = share.map_or(0, |s| s.basis_points);
        let (total, company_minor) = if cadence == Cadence::Once && item != Item::Frozen {
            (price, company_side(price, basis_points))
        } else {
            part(price, basis_points, whole, from, to)
        };
        Some(Line {
            item,
            from,
            to,
            of_days: (whole.1 - whole.0).num_days() + 1,
            whole_minor: price,
            reasons,
            amount_minor: total - company_minor,
            company_minor,
            company_id: share.map(|s| s.company_id),
            agreement_id: share.map(|s| s.agreement_id),
            account_id: term.account_id,
            club_id: term.club_id,
            plan_id: term.plan_id,
            currency: term.currency.clone(),
        })
    }
}

impl Line {
    fn same_as(&self, o: &Line) -> bool {
        (&self.item, self.of_days, self.whole_minor, &self.reasons, self.agreement_id, self.account_id, self.club_id, self.plan_id)
            == (&o.item, o.of_days, o.whole_minor, &o.reasons, o.agreement_id, o.account_id, o.club_id, o.plan_id)
    }
}

impl Stream<'_> {
    fn addon_id(self) -> Option<Uuid> {
        if let Stream::Extra(a) = self { Some(a.id) } else { None }
    }
}

impl Life {
    /// The periods of a stream that meet these dates, each cut to the days the stream runs.
    fn periods(&self, s: Stream, from: Day, to: Day, first_day: u32) -> Vec<(Cadence, Day, Day)> {
        let mut out = Vec::new();
        let Some((begins, ends)) = self.span(s, Day::MIN, Day::MAX) else { return out };
        let mut day = from.max(begins);
        while day <= to && day <= ends {
            let (cadence, whole) = self.stream_period(s, first_day, day);
            let next_term = self.terms.iter().map(|t| t.from).find(|t| *t > day);
            let mut start = whole.0.max(begins);
            let mut end = whole.1.min(ends);
            if let Stream::Plan = s {
                // A new cadence begins its own period.
                start = start.max(self.cadence_began(day));
                if let Some(next) = next_term.filter(|n| self.term_on(*n).cadence != cadence) {
                    end = if cadence == Cadence::Once { before(next) } else { end.min(before(next)) };
                } else if cadence == Cadence::Once {
                    end = ends;
                }
            } else if cadence == Cadence::Once {
                end = ends;
            }
            out.push((cadence, start, end));
            if end == Day::MAX {
                break;
            }
            day = after(end);
        }
        out
    }

    fn owed_for(&self, s: Stream, cadence: Cadence, from: Day, to: Day, first_day: u32) -> Owed {
        // One that is paid once has no other day to add up.
        let until = if cadence == Cadence::Once { from } else { to };
        Owed { addon_id: s.addon_id(), cadence, from, to, lines: self.lines(s, from, until, first_day) }
    }
}

/// What these days cost, day by day, by everything known now: prices, freezes, free days and extras.
/// Things owed once, such as the price of leaving early, are in [`once`] and not here.
pub fn due(life: &Life, from: Day, to: Day, first_day: u32) -> Vec<Line> {
    life.streams().flat_map(|s| life.lines(s, from, to, first_day)).collect()
}

/// What is owed once on a day in these dates. Nothing is, for a membership that was called off.
pub fn once(life: &Life, from: Day, to: Day) -> Vec<Line> {
    let charges = life.charges.iter().filter(|c| life.void_from.is_none() && within(from, Some(to), c.on));
    charges
        .map(|c| {
            let term = life.term_on(c.on);
            Line {
                item: Item::Once { change_id: c.change_id, what: c.what.clone() },
                from: c.on,
                to: c.on,
                of_days: 1,
                whole_minor: c.amount_minor,
                reasons: Vec::new(),
                amount_minor: c.amount_minor,
                company_minor: 0,
                company_id: None,
                agreement_id: None,
                account_id: term.account_id,
                club_id: term.club_id,
                plan_id: term.plan_id,
                currency: term.currency.clone(),
            }
        })
        .collect()
}

/// Every period that begins in these dates, with what is owed for the whole of it: a year is paid
/// when it begins, and a membership that starts in the middle of a month has a first period that is
/// only the rest of it.
pub fn owed(life: &Life, from: Day, to: Day, first_day: u32) -> Vec<Owed> {
    let mut out = Vec::new();
    for s in life.streams() {
        let periods = life.periods(s, from, to, first_day).into_iter().filter(|p| p.1 >= from);
        out.extend(periods.map(|(cadence, start, end)| life.owed_for(s, cadence, start, end, first_day)));
    }
    out.sort_by_key(|o| o.from);
    out
}

/// What a billing run asks for: the days nobody was billed for yet, of every period, when the first
/// of them is in these dates. Days that were billed stay billed, whatever they would cost now.
/// A period ends where the membership moves to another club, since each club bills its own days.
pub fn unbilled(life: &Life, from: Day, to: Day, first_day: u32, billed: &[Billed]) -> Vec<Owed> {
    let mut out = Vec::new();
    let moves: Vec<Day> = life.terms.windows(2).filter(|t| t[0].club_id != t[1].club_id).map(|t| t[1].from).collect();
    for s in life.streams() {
        let mut done: Vec<&Billed> = billed.iter().filter(|b| b.addon_id == s.addon_id()).collect();
        done.sort_by_key(|b| b.from);
        for (cadence, start, end) in life.periods(s, from, to, first_day) {
            if cadence == Cadence::Once {
                if start >= from && !done.iter().any(|b| b.from <= end && b.to >= start) {
                    out.push(life.owed_for(s, cadence, start, end, first_day));
                }
                continue;
            }
            let mut begins = vec![start];
            begins.extend(moves.iter().filter(|m| **m > start && **m <= end));
            for (n, begin) in begins.iter().enumerate() {
                let end = begins.get(n + 1).map_or(end, |next| before(*next));
                let mut day = *begin;
                let mut open = Vec::new();
                for b in &done {
                    if b.from > day && day <= end {
                        open.push((day, before(b.from).min(end)));
                    }
                    day = day.max(after(b.to));
                }
                if day <= end {
                    open.push((day, end));
                }
                let open = open.into_iter().filter(|o| o.0 >= from && o.0 <= to);
                out.extend(open.map(|(a, b)| life.owed_for(s, cadence, a, b, first_day)));
            }
        }
    }
    out.sort_by_key(|o| o.from);
    out
}

/// The first day after this one on which something is to be paid, and how much.
pub fn next_charge(life: &Life, day: Day, first_day: u32) -> Option<(Day, i64)> {
    let mut from = after(day);
    // Two years ahead is past the next payment of anything that still has one.
    for _ in 0..25 {
        let to = before(from + Months::new(1));
        let periods = owed(life, from, to, first_day).into_iter().map(|o| (o.from, o.total()));
        let charges = once(life, from, to).into_iter().map(|l| (l.from, l.amount_minor));
        let mut all: Vec<(Day, i64)> = periods.chain(charges).filter(|p| p.1 > 0).collect();
        all.sort();
        if let Some(first) = all.first().map(|p| p.0) {
            return Some((first, all.iter().filter(|p| p.0 == first).map(|p| p.1).sum()));
        }
        from = after(to);
    }
    None
}
