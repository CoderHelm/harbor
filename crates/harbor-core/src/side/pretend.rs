//! A pretend system to run beside Harbor. It bills on its own, prepares its charges long before it
//! sends them, shows its data late, and fails on every write in the way it is told to.

use std::collections::BTreeMap;

use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};

use super::Side;
use super::books::{Back, Entry, What, owed};
use super::handover::Data;

/// How long before it sends them charges are prepared. A stop in between does not reach them.
pub const PREPARED: TimeDelta = TimeDelta::hours(36);
/// How long a charge has no result.
const RESULT: TimeDelta = TimeDelta::hours(30);
const RETRY: TimeDelta = TimeDelta::hours(72);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// It was done, and the answer is lost.
    LostAfter,
    /// It never got there, and nobody says so.
    LostBefore,
    /// It was done two times.
    Twice,
    Refused,
}

#[derive(Clone, Debug)]
pub enum Write {
    Stop,
    Start,
    /// Billed, paid or given back elsewhere. Never a charge.
    Elsewhere(Entry),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Done,
    Refused,
    /// No answer. It may have been done.
    Lost,
}

/// Money it asked the provider for. The provider sees no more than this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Charge {
    /// The first day of the bill it is for.
    pub from: NaiveDate,
    pub at: DateTime<Utc>,
    pub paid: bool,
    pub returned: bool,
}

#[derive(Clone, Debug)]
pub struct Pretend {
    pub billing: bool,
    /// How far its clock is ahead.
    pub ahead: TimeDelta,
    /// Whether the member's card works.
    pub card_works: bool,
    /// What it wrote down. The same reference twice is a write that was done two times.
    pub entries: Vec<Entry>,
    pub charges: Vec<Charge>,
    prepared: Option<(DateTime<Utc>, Wanted)>,
    /// By the bill, with the number of the charge.
    waiting: BTreeMap<String, (DateTime<Utc>, usize)>,
    tried: DateTime<Utc>,
    copy: Report,
    period: Days,
    price_minor: i64,
}

#[derive(Clone, Debug)]
enum Wanted {
    Bill(String),
    Period(NaiveDate),
}

/// What it shows, which is older than what it knows.
#[derive(Clone, Debug)]
pub struct Report {
    pub data: Data,
    pub entries: Vec<Entry>,
}

impl Pretend {
    /// It has billed one period, up to `last_day`, and was paid.
    pub fn new(now: DateTime<Utc>, last_day: NaiveDate, period: u64, price_minor: i64) -> Self {
        let from = last_day - Days::new(period - 1);
        let entry = |reference: &str, what| Entry { reference: reference.into(), by: Side::There, what };
        let mut new = Self {
            billing: true,
            ahead: TimeDelta::zero(),
            card_works: true,
            entries: vec![
                entry("T-bill-0", What::Bill { from, to: last_day, amount_minor: price_minor }),
                entry("T-paid-first", What::Paid { bill: "T-bill-0".into(), amount_minor: price_minor }),
            ],
            charges: Vec::new(),
            prepared: None,
            waiting: BTreeMap::new(),
            tried: now,
            copy: Report { data: Data { read_at: now, billing: true, waiting: 0, last_day: None, owes_minor: 0 }, entries: Vec::new() },
            period: Days::new(period),
            price_minor,
        };
        new.refresh(now);
        new
    }

    fn note(&mut self, reference: String, what: What) {
        self.entries.push(Entry { reference, by: Side::There, what });
    }

    fn bills(&self) -> impl Iterator<Item = (&str, NaiveDate, NaiveDate)> {
        self.entries.iter().filter_map(|e| match e.what {
            What::Bill { from, to, .. } => Some((e.reference.as_str(), from, to)),
            _ => None,
        })
    }

    pub fn last_day(&self) -> Option<NaiveDate> {
        self.bills().map(|b| b.2).max()
    }

    pub fn owes_minor(&self) -> i64 {
        owed(self.entries.iter()).values().sum()
    }

    fn oldest_open(&self) -> Option<String> {
        let owed = owed(self.entries.iter());
        self.bills().filter(|b| owed.get(b.0).is_some_and(|minor| *minor > 0)).min_by_key(|b| b.1).map(|b| b.0.to_string())
    }

    /// What it would charge for next: the oldest bill nobody paid, or the next period when that begins.
    fn next(&self, now: DateTime<Utc>) -> Option<Wanted> {
        if let Some(bill) = self.oldest_open() {
            return (now - self.tried >= RETRY).then_some(Wanted::Bill(bill));
        }
        let next = self.last_day()?.succ_opt()?;
        (next <= (now + PREPARED).date_naive()).then_some(Wanted::Period(next))
    }

    /// One hour passes.
    pub fn hour(&mut self, now: DateTime<Utc>) {
        let over: Vec<(String, usize)> = self.waiting.iter().filter(|(_, w)| now - w.0 >= RESULT).map(|(bill, w)| (bill.clone(), w.1)).collect();
        for (bill, n) in over {
            self.waiting.remove(&bill);
            if self.card_works {
                self.charges[n].paid = true;
                self.note(format!("T-paid-{n}"), What::Paid { bill, amount_minor: self.price_minor });
            }
        }
        if let Some((_, wanted)) = self.prepared.take_if(|(at, _)| now - *at >= PREPARED) {
            self.charge(wanted, now);
        }
        if self.billing && self.prepared.is_none() && self.waiting.is_empty() {
            self.prepared = self.next(now).map(|wanted| (now, wanted));
        }
    }

    /// Charges what was prepared, and looks at nothing again.
    fn charge(&mut self, wanted: Wanted, now: DateTime<Utc>) {
        let (bill, from) = match wanted {
            Wanted::Bill(bill) => {
                let Some(from) = self.bills().find(|b| b.0 == bill).map(|b| b.1) else { return };
                (bill, from)
            }
            Wanted::Period(from) => {
                let bill = format!("T-bill-{}", self.charges.len() + 1);
                self.note(bill.clone(), What::Bill { from, to: from + self.period - Days::new(1), amount_minor: self.price_minor });
                (bill, from)
            }
        };
        self.tried = now;
        self.waiting.insert(bill, (now, self.charges.len()));
        self.charges.push(Charge { from, at: now, paid: false, returned: false });
    }

    /// Somebody at the desk presses the button, whoever is supposed to charge.
    pub fn press(&mut self, now: DateTime<Utc>) {
        if !self.waiting.is_empty() {
            return;
        }
        let next = self.last_day().and_then(|d| d.succ_opt()).map(Wanted::Period);
        if let Some(wanted) = self.oldest_open().map(Wanted::Bill).or(next) {
            self.charge(wanted, now);
        }
    }

    /// The bank takes one of its payments back.
    pub fn returned(&mut self, n: usize) {
        let Some(charge) = self.charges.get_mut(n).filter(|c| c.paid && !c.returned) else { return };
        charge.returned = true;
        self.note(format!("T-back-{n}"), What::Back { payment: format!("T-paid-{n}"), how: Back::Returned, amount_minor: self.price_minor });
    }

    pub fn refresh(&mut self, now: DateTime<Utc>) {
        let data =
            Data { read_at: now + self.ahead, billing: self.billing, waiting: self.waiting.len(), last_day: self.last_day(), owes_minor: self.owes_minor() };
        self.copy = Report { data, entries: self.entries.clone() };
    }

    pub fn read(&self) -> &Report {
        &self.copy
    }

    /// Looks at the record itself and not at what it shows elsewhere.
    pub fn find(&self, reference: &str) -> Vec<Entry> {
        self.entries.iter().filter(|e| e.reference == reference).cloned().collect()
    }

    /// A person takes out what was written two times.
    pub fn tidy(&mut self) {
        let mut seen = Vec::new();
        self.entries.retain(|e| {
            let first = !seen.contains(&e.reference);
            seen.push(e.reference.clone());
            first
        });
    }

    /// It has no key against repeats, and says nothing when it gets the same thing again.
    pub fn write(&mut self, write: &Write, fault: Fault) -> Answer {
        let times = match fault {
            Fault::Refused => return Answer::Refused,
            Fault::LostBefore => 0,
            Fault::Twice => 2,
            Fault::None | Fault::LostAfter => 1,
        };
        for _ in 0..times {
            match write {
                Write::Stop => self.billing = false,
                Write::Start => self.billing = true,
                Write::Elsewhere(entry) => self.entries.push(entry.clone()),
            }
        }
        if matches!(fault, Fault::LostAfter | Fault::LostBefore) { Answer::Lost } else { Answer::Done }
    }
}
