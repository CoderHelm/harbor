//! What Harbor wrote into the other system comes back with the next data from there.

use chrono::{DateTime, TimeDelta, Utc};

/// The time from which data can be relied on, by our clock. The clock of the other system may be ahead by up
/// to `ahead`, and then old data says it is new. Every comparison with the time of a write uses this one.
pub fn earliest(taken_at: DateTime<Utc>, received_at: DateTime<Utc>, ahead: TimeDelta) -> DateTime<Utc> {
    taken_at.min(received_at) - ahead
}

/// What the way into another system can do. Each was tried there and not only promised.
#[derive(Clone, Copy, Debug, Default)]
pub struct Can {
    /// Its data says when it was true.
    pub say_when: bool,
    /// A test change was written there, and came back in data that says it is newer. What a system says about
    /// the age of its data proves nothing until this was seen.
    pub shown_back: bool,
    /// Its data says whether a payer is billed.
    pub show_billing: bool,
    pub stop: bool,
    pub start: bool,
    /// Bills, payments, refunds and returns made elsewhere can be written.
    pub record: bool,
    /// What was written can be found again by its reference.
    pub find: bool,
    /// What was written can be taken out again.
    pub undo: bool,
    /// How many requests it takes in a minute.
    pub a_minute: u32,
}

impl Can {
    /// What is missing to hand over a single payer, in words for a person. Stopping, starting and recording
    /// can be done by hand. These are the proof, so nobody can stand in for them.
    pub fn missing(&self) -> Vec<&'static str> {
        [
            (self.say_when, "say how old its data is"),
            (self.shown_back, "show a test change in newer data"),
            (self.show_billing, "show whether it bills a payer"),
        ]
        .into_iter()
        .filter_map(|(can, what)| (!can).then_some(what))
        .collect()
    }

    /// Whether Harbor may write there by itself. What cannot be found again could be written two times.
    pub fn by_itself(&self) -> bool {
        self.say_when && self.shown_back && self.record && self.find
    }
}

/// One value Harbor wrote, and what was there before.
#[derive(Clone, Debug)]
pub struct Written<T> {
    pub before: T,
    pub after: T,
    /// When it was seen there. None until then.
    pub landed_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Came {
    /// Harbor's own write.
    Echo,
    /// Read before the write was there. It says nothing yet.
    Old,
    /// Somebody changed it on the wrong side.
    Change,
}

pub fn came<T: PartialEq>(w: &Written<T>, value: &T, read_at: DateTime<Utc>) -> Came {
    if *value == w.after {
        Came::Echo
    } else if *value == w.before && w.landed_at.is_none_or(|t| read_at <= t) {
        Came::Old
    } else {
        Came::Change
    }
}
