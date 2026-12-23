//! A payer at a club changes hands. From the moment the old side is told to stop until the new one is
//! released, Harbor charges nobody, and every step rests on something that was read, not on an answer.

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use super::Side;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Asked,
    Stopping,
    Proving,
    Quiet,
    Counting,
    Released,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handover {
    pub from: Side,
    /// The same as `from` once somebody changed their mind.
    pub to: Side,
    pub step: Step,
    /// When this step began.
    pub since: DateTime<Utc>,
    /// When the old side was last told to stop.
    pub stopped_at: Option<DateTime<Utc>>,
    /// The time of the first data that showed it as stopped.
    pub off_at: Option<DateTime<Utc>>,
    /// The time of the data the last count rests on. Whatever the old side charged later is in no book.
    pub counted_at: Option<DateTime<Utc>>,
    /// The first day the new side bills.
    pub first_day: Option<NaiveDate>,
}

/// What was read about this payer in the other system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Data {
    /// When the other system says it was true, which is not when it arrived. A system that does not say
    /// how old its data is can prove nothing, and has none of this. Always from [`super::back::earliest`].
    pub read_at: DateTime<Utc>,
    pub billing: bool,
    /// Charges without a result.
    pub waiting: usize,
    /// The last day billed, by either side.
    pub last_day: Option<NaiveDate>,
    pub owes_minor: i64,
}

/// What Harbor knows at this moment.
#[derive(Clone, Debug)]
pub struct Facts {
    pub now: DateTime<Utc>,
    /// Writes that are not confirmed, disagreements and holds about this payer.
    pub open: usize,
    /// Charges of either side that Harbor knows of and that have no result.
    pub waiting: usize,
    pub last_day: Option<NaiveDate>,
    pub owes_minor: i64,
    pub copy: Option<Data>,
    /// How long after its stop the other system may still send charges it had prepared.
    pub window: TimeDelta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Something about this payer is open.
    Open,
    /// No data from after the stop.
    NoProof,
    /// Charges that were prepared before the stop could still go out.
    Quiet,
    /// A charge has no result.
    Results,
    /// Both sides have the same days and not the same balance.
    Differ,
    /// The other system bills this payer while Harbor still has it.
    OnAlready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// Tell the other system to stop. Call `told` once it was tried, whatever came back.
    Stop,
    /// Record the days and bills of the other system in Harbor.
    Record,
    /// Write Harbor's days and bills to the other system.
    Write,
    /// Switch the other system on.
    Start,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    Wait(Why),
    Do(Do),
    /// Save this, and ask again.
    Go(Handover),
    Done,
}

impl Handover {
    pub fn ask(from: Side, to: Side, now: DateTime<Utc>) -> Self {
        Self { from, to, step: Step::Asked, since: now, stopped_at: None, off_at: None, counted_at: None, first_day: None }
    }

    fn at(&self, step: Step, now: DateTime<Utc>) -> Self {
        Self { step, since: now, ..self.clone() }
    }

    /// The other system was told to stop. Whether it did is read later.
    pub fn told(&self, now: DateTime<Utc>) -> Self {
        Self { stopped_at: Some(now), off_at: None, ..self.at(Step::Proving, now) }
    }

    /// Give it back to the first owner. Before anything was stopped it is simply over, which is None.
    /// Later it goes on with the same proof. After the release it takes a new handover.
    pub fn leave(&self) -> Result<Option<Self>, &'static str> {
        match self.step {
            Step::Asked => Ok(None),
            Step::Released => Err("This handover is finished. Ask for one in the other direction."),
            _ => Ok(Some(Self { to: self.from, ..self.clone() })),
        }
    }

    pub fn next(&self, f: &Facts) -> Next {
        let copy = f.copy.as_ref();
        let since = |t: Option<DateTime<Utc>>| copy.filter(|c| t.is_some_and(|t| c.read_at > t));
        match (self.step, self.from) {
            (Step::Asked, _) if f.open > 0 => Next::Wait(Why::Open),
            (Step::Asked, _) => Next::Go(self.at(Step::Stopping, f.now)),
            // Harbor charges nobody in this step, so by saving it Harbor has stopped.
            (Step::Stopping, Side::Here) => Next::Go(Self { off_at: Some(self.since), ..self.told(self.since) }),
            (Step::Stopping, Side::There) => Next::Do(Do::Stop),
            (Step::Proving, Side::Here) => Next::Go(self.at(Step::Quiet, f.now)),
            (Step::Proving, Side::There) => match since(self.stopped_at) {
                None => Next::Wait(Why::NoProof),
                Some(c) if c.billing => Next::Go(self.at(Step::Stopping, f.now)),
                Some(c) => Next::Go(Self { off_at: Some(c.read_at), ..self.at(Step::Quiet, f.now) }),
            },
            (Step::Quiet, _) => match self.settled(f) {
                Err(next) => next,
                Ok(_) => Next::Go(self.at(Step::Counting, f.now)),
            },
            (Step::Counting, _) => self.count(f),
            (Step::Released, _) if self.to == Side::Here => Next::Done,
            (Step::Released, _) => match since(Some(self.since)) {
                Some(c) if c.billing => Next::Done,
                _ => Next::Do(Do::Start),
            },
        }
    }

    /// Whether the old side has nothing on its way any more, by data from after its last chance to send.
    fn settled<'a>(&self, f: &'a Facts) -> Result<&'a Data, Next> {
        let end = match self.from {
            Side::Here => self.off_at,
            Side::There => self.off_at.map(|t| t + f.window),
        };
        let c = f.copy.as_ref().filter(|c| end.is_some_and(|t| c.read_at > t)).ok_or(Next::Wait(Why::Quiet))?;
        match (c.billing, self.from) {
            (true, Side::There) => Err(Next::Go(self.at(Step::Stopping, f.now))),
            (true, Side::Here) => Err(Next::Wait(Why::OnAlready)),
            _ if c.waiting + f.waiting > 0 => Err(Next::Wait(Why::Results)),
            _ => Ok(c),
        }
    }

    fn count(&self, f: &Facts) -> Next {
        let c = match self.settled(f) {
            Ok(c) => c,
            Err(next) => return next,
        };
        match c.last_day.cmp(&f.last_day) {
            std::cmp::Ordering::Greater => Next::Do(Do::Record),
            std::cmp::Ordering::Less => Next::Do(Do::Write),
            _ if f.open > 0 => Next::Wait(Why::Open),
            _ if c.owes_minor != f.owes_minor => Next::Wait(Why::Differ),
            _ => Next::Go(Self { counted_at: Some(c.read_at), first_day: f.last_day.and_then(|d| d.succ_opt()), ..self.at(Step::Released, f.now) }),
        }
    }
}

/// Whether it is proved that the other system charges nobody here. An answer that it stopped is not enough.
pub fn off(owner: Side, open: Option<&Handover>) -> bool {
    match open {
        Some(h) if matches!(h.step, Step::Quiet | Step::Counting) => true,
        _ => charges(owner, open) == Some(Side::Here),
    }
}

/// Who may charge a payer now. None while they change hands, and then the member must not suffer for it:
/// doors and bookings go on, and no step for a debt begins.
pub fn charges(owner: Side, open: Option<&Handover>) -> Option<Side> {
    match open {
        None => Some(owner),
        Some(h) => match h.step {
            Step::Asked => Some(h.from),
            Step::Released => Some(h.to),
            _ => None,
        },
    }
}
