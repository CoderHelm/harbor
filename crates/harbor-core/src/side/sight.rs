//! What Harbor looks at before each charge of a payer. It charges only while it can see what the other
//! system does.

use chrono::{DateTime, TimeDelta, Utc};

use super::Side;

/// How long a proof that notices arrive is good for.
pub const PROOF_LASTS: TimeDelta = TimeDelta::hours(24);

/// How a payment of the other system was made, as far as it can be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// With a way to pay on file, or in a way that nobody can tell.
    OnFile,
    /// By the member, in person. `may_be_ours` when it could be something Harbor bills, or does not say.
    InPerson { may_be_ours: bool },
}

/// A payment the other system took, or began, after the data the last count rests on.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub how: How,
    /// A person has looked at it and said what becomes of it.
    pub dealt_with: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Notices {
    /// The last notice of any kind.
    pub heard_at: Option<DateTime<Utc>>,
    /// The last one Harbor could check: a test it asked for, or the notice of a charge it knows.
    pub proved_at: Option<DateTime<Utc>>,
}

impl Notices {
    /// Silence proves nothing, since a quiet club may have no payments. A run needs a proof of its own.
    pub fn arrive(&self, now: DateTime<Utc>, run_began: Option<DateTime<Utc>>) -> bool {
        self.proved_at.is_some_and(|p| now - p <= PROOF_LASTS && run_began.is_none_or(|r| p >= r))
    }
}

pub struct View<'a> {
    pub now: DateTime<Utc>,
    /// From `handover::charges`.
    pub charges: Option<Side>,
    /// When the data of this payer was read in the other system.
    pub read_at: Option<DateTime<Utc>>,
    /// How old that may be.
    pub at_most: TimeDelta,
    pub notices: Notices,
    pub run_began: Option<DateTime<Utc>>,
    pub seen: &'a [Seen],
    /// Charges without a result there, by the last data.
    pub waiting: usize,
    /// Whether some days are on two bills. See `days::twice`.
    pub billed_twice: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The other system charges this payer, or nobody does at the moment.
    NotOurs,
    /// Nobody can say what the other system charges. With the last time anything was heard.
    Blind {
        heard_at: Option<DateTime<Utc>>,
    },
    OldData {
        read_at: Option<DateTime<Utc>>,
    },
    /// The other system charged this payer, too.
    ChargedThere,
    /// Some days are on a bill of each system, and a person has to say which one counts.
    BilledTwice,
    /// They paid in person there, and a person has to say what it was for.
    PaidThere,
}

/// Whether Harbor may charge now, or why not.
pub fn may_charge(v: &View<'_>) -> Result<(), Held> {
    if v.charges != Some(Side::Here) {
        return Err(Held::NotOurs);
    }
    let open = || v.seen.iter().filter(|s| !s.dealt_with);
    if v.waiting > 0 || open().any(|s| s.how == How::OnFile) {
        return Err(Held::ChargedThere);
    }
    if v.billed_twice {
        return Err(Held::BilledTwice);
    }
    if open().any(|s| s.how == How::InPerson { may_be_ours: true }) {
        return Err(Held::PaidThere);
    }
    if !v.notices.arrive(v.now, v.run_began) {
        return Err(Held::Blind { heard_at: v.notices.heard_at });
    }
    if v.read_at.is_none_or(|t| v.now - t > v.at_most) {
        return Err(Held::OldData { read_at: v.read_at });
    }
    Ok(())
}
