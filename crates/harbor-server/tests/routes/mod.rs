//! What every route asks of its caller, a file for each area. docs/routes.md says how to add one.

mod back_office;
mod billing;
mod connected;
mod content;
mod desk;
mod developer;
mod memberships;
mod moves;
mod payments;
mod schedule;
pub mod who;

use serde_json::Value;

/// An id that nothing has.
pub const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

#[derive(PartialEq)]
pub enum Asks {
    /// Works for anyone, signed in or not.
    Nothing,
    /// A member's token or the key of a website. What staff may do opens nothing here.
    ItsOwnKey,
    /// Anyone who is signed in, about themselves.
    SignedIn,
    /// Any role at all.
    AnyRole,
    /// This permission, at the clubs it is about.
    May(&'static str, Where),
    /// Each of these, at every club.
    Both(&'static str, &'static str),
    /// Billing a whole club: `billing.write` there, and for a person `billing.read` as well.
    Bills(Where),
    /// The same, and `settings.manage` with it.
    BillsAndSets(Where),
    /// Two permissions together, at the club of the record.
    Together(&'static str, &'static str),
    /// A report: `reports.read` and this, at the clubs somebody has both for.
    Report(&'static str),
    /// One of these is enough, at the club of the record.
    Any(&'static [&'static str]),
    /// The same as the line inside, and never for a key, whatever it was given.
    PersonOnly(Box<Asks>),
}

/// A person only.
pub fn person(asks: Asks) -> Asks {
    Asks::PersonOnly(Box::new(asks))
}

/// Which clubs the permission has to cover.
#[derive(Clone, Copy, PartialEq)]
pub enum Where {
    /// Every club, as it reaches all of them.
    Every,
    /// The club named in the body or the query.
    Named,
    /// The club of the record in the path, or the caller's own clubs in a list.
    Its,
}

/// The operation, what it asks for, and a body it can read or the query of a GET.
pub type Route = (&'static str, Asks, Value);

pub fn all() -> Vec<Route> {
    [
        back_office::routes(),
        billing::routes(),
        connected::routes(),
        content::routes(),
        desk::routes(),
        developer::routes(),
        memberships::routes(),
        moves::routes(),
        payments::routes(),
        schedule::routes(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn none() -> Value {
    Value::Object(Default::default())
}
