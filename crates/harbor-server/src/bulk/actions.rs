//! What can be done to many rows at once. To add something:
//!
//! 1. Write its `look` and its `act` in the module it belongs to, over the function that does it to one row. `look` says for
//!    each row what would change, or the first reason why not, and checks the rights at each row. `act` does it in the
//!    transaction it is given, and writes one line of activity for each row, with `part_of` and `count`.
//! 2. Add an entry to `ACTIONS`: what it asks of the caller, the activity it writes, and whether it needs a sign in of the last
//!    ten minutes.
//! 3. Give the activity its words in web/src/pages/activity.tsx or a words.ts, and test it in tests/bulk.rs.
//!
//! Both are asked in parts, each time with the rights of that moment. `act` only gets rows that `look` has let through.

use futures_util::future::BoxFuture;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::auth::Caller;
use crate::billing::missed;
use crate::error::{Error, Result};
use crate::schedule::closures;

/// The key of the reason for a row that is already as it would be made. Work that comes to one counts it as done.
pub const ALREADY: &str = "already";

/// One of the chosen rows.
pub struct Seen {
    pub id: Uuid,
    pub name: String,
    pub detail: Option<String>,
    pub was: Option<String>,
    pub value: Option<String>,
    pub note: Option<String>,
    /// Why it cannot be done to this one: a key, and the words.
    pub cannot: Option<(String, String)>,
}

pub struct Looked {
    /// A line for each row the caller may know of. The others are left out as not there.
    pub rows: Vec<Seen>,
    /// What happens in all, such as the sum that is owed. Only of the rows it can be done to.
    pub effect: Vec<(&'static str, String)>,
}

/// What `look` is asked. `chosen` is every row of the choice, and `ids` those to answer for.
pub struct Choice<'a> {
    pub set: &'a Value,
    pub ids: &'a [Uuid],
    pub chosen: &'a [Uuid],
}

/// The work a change is part of, for its line of activity.
#[derive(Clone, Copy)]
pub struct Part {
    pub of: Uuid,
    pub count: i64,
}

pub type Look = for<'a> fn(&'a mut PgConnection, &'a Caller, Choice<'a>) -> BoxFuture<'a, Result<Looked>>;
pub type Act = for<'a> fn(&'a mut PgConnection, &'a Caller, Choice<'a>, Part) -> BoxFuture<'a, Result<()>>;

pub struct Action {
    /// Its address, `POST /v1/bulk/{name}`.
    pub name: &'static str,
    /// What the work is called while it goes on.
    pub title: &'static str,
    /// The list whose rows it is for.
    pub list: &'static str,
    /// What the caller needs, each of them. Without one somewhere the action is not offered.
    pub rights: &'static [&'static str],
    /// The activity it writes for each row.
    pub logged: &'static str,
    /// Whether the caller must have signed in within the last ten minutes.
    pub fresh: bool,
    pub look: Look,
    pub act: Act,
}

pub static ACTIONS: &[Action] = &[
    Action {
        name: closures::CLEAR,
        title: "Cancelling what is in the way of a closure",
        list: "closures",
        rights: &["schedule.write"],
        logged: "session.cancelled",
        fresh: false,
        look: |db, caller, choice| Box::pin(closures::look(db, caller, choice)),
        act: |tx, caller, choice, part| Box::pin(closures::clear(tx, caller, choice, part)),
    },
    Action {
        name: "club-hours.day",
        title: "Hours on one day",
        list: "club-hours",
        rights: &["content.write", "content.publish"],
        logged: "content.published",
        fresh: false,
        look: |db, caller, choice| Box::pin(crate::content::one_day::look(db, caller, choice)),
        act: |tx, caller, choice, part| Box::pin(crate::content::one_day::act(tx, caller, choice, part)),
    },
    Action {
        name: "unbilled.bill",
        title: "Billing a month that was left out",
        list: "unbilled",
        rights: &["billing.read", "billing.write"],
        logged: "membership.month_billed",
        fresh: true,
        look: |db, caller, choice| Box::pin(missed::look_to_bill(db, caller, choice)),
        act: |tx, caller, choice, part| Box::pin(missed::bill_many(tx, caller, choice, part)),
    },
    Action {
        name: "unbilled.let-go",
        title: "Not billing a month",
        list: "unbilled",
        rights: &["billing.read", "billing.write"],
        logged: "membership.month_not_billed",
        fresh: true,
        look: |db, caller, choice| Box::pin(missed::look_to_let_go(db, caller, choice)),
        act: |tx, caller, choice, part| Box::pin(missed::let_many_go(tx, caller, choice, part)),
    },
];

pub fn action(name: &str) -> Result<&'static Action> {
    ACTIONS.iter().find(|a| a.name == name).ok_or_else(|| Error::not_found("action"))
}

impl Action {
    pub fn offered(&self, caller: &Caller) -> bool {
        self.rights.iter().all(|r| caller.clubs(r).is_ok())
    }

    /// Whoever asks has to be a person with these rights at one club at least. `look` checks each row.
    pub fn allow(&self, caller: &Caller) -> Result<Uuid> {
        let me = caller.person()?;
        self.rights.iter().try_for_each(|r| caller.clubs(r).map(drop))?;
        Ok(me)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{NEVER_FOR_A_KEY, PERMISSIONS};

    #[test]
    fn every_action_says_what_it_needs_and_what_it_writes_down() {
        let words = concat!(
            include_str!("../../../../web/src/pages/activity.tsx"),
            include_str!("../../../../web/src/pages/billing/words.ts"),
            include_str!("../../../../web/src/pages/schedule/words.ts")
        );
        for a in ACTIONS {
            assert_eq!(ACTIONS.iter().filter(|b| b.name == a.name).count(), 1, "{} is there twice", a.name);
            assert!(!a.rights.is_empty() && a.rights.iter().all(|r| PERMISSIONS.contains(r)), "{} needs a permission there is", a.name);
            assert!(words.contains(&format!("\"{}\"", a.logged)), "{} has no words for {} in activity.tsx or a words.ts", a.name, a.logged);
            // What a key can never be given is done by somebody who proved lately who they are.
            assert!(a.fresh || !a.rights.iter().any(|r| NEVER_FOR_A_KEY.contains(r)), "{} needs a new sign in", a.name);
            assert!(!a.title.is_empty() && !a.list.is_empty() && a.name.contains('.'), "{}", a.name);
        }
    }
}
