//! Moving who pays, with what, and for which days, from one system to another without a
//! payment missed or taken twice. Nothing here is guessed: what cannot be settled is named.

mod after;
pub mod agree;
mod compare;
mod day;
mod join;
mod proof;

pub use after::{Cause, Next, TOLD_AGAIN, cause};
pub use compare::{ChargeTaken, Compared, LastRunKind, Reason, Was, Would, compare};
pub use day::{NotADay, day};
pub use join::{Joined, Match, Output, Payer, join, read_output};
pub use proof::{Expected, Finding, Listed, judge};
