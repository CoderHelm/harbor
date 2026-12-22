//! Everything that can go wrong between Harbor and another system, on purpose.

use std::collections::VecDeque;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::{Call, Lost, Reply};

/// Another system, or something that plays one.
pub trait Other {
    fn answer(&mut self, call: &Call, now: DateTime<Utc>) -> Reply;
    /// How many changes were made in it.
    fn changes(&self) -> u64;
}

impl<O: Other + ?Sized> Other for Box<O> {
    fn answer(&mut self, call: &Call, now: DateTime<Utc>) -> Reply {
        (**self).answer(call, now)
    }

    fn changes(&self) -> u64 {
        (**self).changes()
    }
}

/// What happens to one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    /// Nothing answers at the address.
    Down,
    /// Whoever carries the call waits this many seconds for the answer, and it comes.
    Slow(u32),
    /// It never arrives, and the caller cannot tell.
    LostOnTheWay,
    /// It is done, and the answer never comes back.
    AnswerLost,
    /// It arrives twice, as after a line that tries again by itself.
    Twice,
    /// The caller gives up, and it is done after this many seconds.
    Late(u32),
    /// It is done, and the answer is a page in place of the usual one.
    Nonsense,
    /// Something in front of the other system says that it failed. Nothing was done.
    BadGateway,
    /// The same, though it was done.
    BadGatewayAfter,
    WrongKey,
}

/// Another system behind a bad connection. Each fault happens once, in this order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Faulty<O> {
    pub other: O,
    pub next: VecDeque<Fault>,
    waiting: Vec<(DateTime<Utc>, Call)>,
}

impl<O: Other> Faulty<O> {
    pub fn new(other: O, next: impl IntoIterator<Item = Fault>) -> Self {
        Self { other, next: next.into_iter().collect(), waiting: Vec::new() }
    }

    /// What was on its way until now arrives.
    pub fn arrive(&mut self, now: DateTime<Utc>) {
        let (due, still): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|(at, _)| *at <= now);
        self.waiting = still;
        for (at, call) in due {
            self.other.answer(&call, at);
        }
    }

    pub fn send(&mut self, call: &Call, now: DateTime<Utc>) -> Result<Reply, Lost> {
        self.arrive(now);
        let silence = || Lost { left: true, words: "No answer came in time.".into() };
        let page = |status| Reply { status, body: "<html><body>Something went wrong</body></html>".into() };
        match self.next.pop_front() {
            None | Some(Fault::Slow(_)) => Ok(self.other.answer(call, now)),
            Some(Fault::Down) => Err(Lost { left: false, words: "Nothing answers at that address.".into() }),
            Some(Fault::LostOnTheWay) => Err(silence()),
            Some(Fault::AnswerLost) => {
                self.other.answer(call, now);
                Err(silence())
            }
            Some(Fault::Twice) => {
                let first = self.other.answer(call, now);
                self.other.answer(call, now);
                Ok(first)
            }
            Some(Fault::Late(seconds)) => {
                self.waiting.push((now + Duration::seconds(seconds.into()), call.clone()));
                Err(silence())
            }
            Some(Fault::Nonsense) => {
                self.other.answer(call, now);
                Ok(page(200))
            }
            Some(Fault::BadGateway) => Ok(page(502)),
            Some(Fault::BadGatewayAfter) => {
                self.other.answer(call, now);
                Ok(page(502))
            }
            Some(Fault::WrongKey) => Ok(Reply { status: 401, body: String::new() }),
        }
    }
}
