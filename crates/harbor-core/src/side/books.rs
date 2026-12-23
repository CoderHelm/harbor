//! What was billed, paid and given back, by either system. Entries are only ever added and never changed,
//! so the same one may come again, late or in any order, and the sums stay right.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::Side;
use super::days::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Back {
    /// The bank or the card holder took it back. The bill is owed again.
    Returned,
    /// The club gave it back. Nothing is owed for it.
    Refunded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum What {
    Bill { from: NaiveDate, to: NaiveDate, amount_minor: i64 },
    Paid { bill: String, amount_minor: i64 },
    Back { payment: String, how: Back, amount_minor: i64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// For money, the one the payment provider gave.
    pub reference: String,
    pub by: Side,
    pub what: What,
}

/// What is owed on each bill. An entry that is there two times counts two times, as it would in a system
/// that wrote it down two times.
pub fn owed<'a>(entries: impl Iterator<Item = &'a Entry> + Clone) -> BTreeMap<&'a str, i64> {
    let bill_of: BTreeMap<&str, &str> = entries
        .clone()
        .filter_map(|e| match &e.what {
            What::Paid { bill, .. } => Some((e.reference.as_str(), bill.as_str())),
            _ => None,
        })
        .collect();
    let mut out: BTreeMap<&str, i64> = BTreeMap::new();
    for e in entries {
        let (bill, amount) = match &e.what {
            What::Bill { amount_minor, .. } => (e.reference.as_str(), *amount_minor),
            What::Paid { bill, amount_minor } => (bill.as_str(), -amount_minor),
            What::Back { payment, how: Back::Returned, amount_minor } => (bill_of.get(payment.as_str()).copied().unwrap_or(payment), *amount_minor),
            What::Back { how: Back::Refunded, .. } => continue,
        };
        *out.entry(bill).or_default() += amount;
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct Book {
    entries: BTreeMap<String, Entry>,
}

impl Book {
    /// Whether it was new. An entry that says something else under the same reference is not taken, and a
    /// person looks at the two.
    pub fn add(&mut self, entry: Entry) -> Result<bool, Entry> {
        match self.entries.get(&entry.reference) {
            Some(known) if *known == entry => Ok(false),
            Some(_) => Err(entry),
            None => {
                self.entries.insert(entry.reference.clone(), entry);
                Ok(true)
            }
        }
    }

    pub fn get(&self, reference: &str) -> Option<&Entry> {
        self.entries.get(reference)
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> + Clone {
        self.entries.values()
    }

    pub fn days(&self) -> Vec<Range> {
        self.entries()
            .filter_map(|e| match e.what {
                What::Bill { from, to, .. } => Some((from, to)),
                _ => None,
            })
            .collect()
    }

    pub fn last_day(&self) -> Option<NaiveDate> {
        self.days().into_iter().map(|d| d.1).max()
    }

    pub fn owes_minor(&self) -> i64 {
        owed(self.entries()).values().sum()
    }

    /// The oldest bill that something is owed on, and how much.
    pub fn oldest_open(&self) -> Option<(&str, i64)> {
        let first = |reference: &str| match self.get(reference).map(|e| &e.what) {
            Some(What::Bill { from, .. }) => Some(*from),
            _ => None,
        };
        owed(self.entries()).into_iter().filter(|(reference, minor)| *minor > 0 && first(reference).is_some()).min_by_key(|(reference, _)| first(reference))
    }

    /// What Harbor has and the other system does not show, in the order in which it has to be written there:
    /// a bill, then its payment, then what became of that.
    pub fn missing<'a>(&'a self, there: &[Entry]) -> Vec<&'a Entry> {
        let mut out: Vec<&Entry> = self.entries().filter(|e| !there.iter().any(|t| t.reference == e.reference)).collect();
        out.sort_by_key(|e| e.order());
        out
    }
}

impl Entry {
    pub fn order(&self) -> (u8, String) {
        let kind = match self.what {
            What::Bill { .. } => 0,
            What::Paid { .. } => 1,
            What::Back { .. } => 2,
        };
        (kind, self.reference.clone())
    }

    /// Whether the payer owes more because of it.
    fn raises(&self) -> bool {
        matches!(self.what, What::Bill { .. } | What::Back { how: Back::Returned, .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Write,
    Done,
    /// A person has to look, or to do it.
    Person(Look),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// It was sent, no answer came, and nobody can look whether it is there.
    Unsure,
    /// It is there two times.
    Twice,
    /// Something else is there under this reference.
    Other,
    /// The other system charges this payer. Written two times, it would charge two times.
    ChargedThere,
}

/// What to do about one entry that belongs in the other system. `found` is what is there now under its
/// reference, or None when that cannot be looked up. `off` is whether it is proved that nobody is charged there.
pub fn next(entry: &Entry, found: Option<&[Entry]>, sent: bool, off: bool) -> Write {
    match found {
        Some([one]) if one.what == entry.what => return Write::Done,
        Some([_]) => return Write::Person(Look::Other),
        Some([_, _, ..]) => return Write::Person(Look::Twice),
        None if sent => return Write::Person(Look::Unsure),
        _ => {}
    }
    if entry.raises() && !off { Write::Person(Look::ChargedThere) } else { Write::Write }
}
