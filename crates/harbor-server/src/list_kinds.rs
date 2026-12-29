//! Every list that a view can be saved of, and that can be written to a file. A new one is one entry here.
//! What the desks sold is left out: its page adds up no money, and a file of it could be added up.

use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::auth::{Caller, overlap};
use crate::billing::invoice_find::{self, INVOICES};
use crate::content::find::{self, HOURS, RECORDS};
use crate::content::prices::{self, PRICED};
use crate::entry_find::{self, ENTRIES};
use crate::error::{Error, Result};
use crate::lists::{Ask, Asked, List};
use crate::people_find::{self, PEOPLE, UNPAID, WITHOUT_MONEY};
use crate::schedule::instructor_find::{self, INSTRUCTORS};
use crate::staff_find::{self, STAFF};
use crate::stock_find::{self, STOCK};

/// How a value is written in a file.
pub enum Holds {
    Words,
    Number,
    /// An amount in the `currency` of the row.
    Money,
    /// A code, and what the page says for it.
    Says(&'static [(&'static str, &'static str)]),
    Yes,
    /// Words, or records with a name each, and the field that says how many there are when these are only the first.
    Names(&'static str),
}

/// What stands in a file under one heading. Two with the same key are asked for together.
pub struct Column {
    pub key: &'static str,
    pub title: &'static str,
    /// The field of the row on its page.
    pub from: &'static str,
    pub holds: Holds,
}

const fn column(key: &'static str, title: &'static str, from: &'static str, holds: Holds) -> Column {
    Column { key, title, from, holds }
}
const fn words(key: &'static str, title: &'static str) -> Column {
    column(key, title, key, Holds::Words)
}

type Rows = for<'a> fn(&'a mut PgConnection, &'a Caller, &'a Asked, &'a [Uuid]) -> BoxFuture<'a, Result<Vec<Value>>>;

pub struct Kind {
    pub list: &'static List,
    /// The list for whoever may not do all that `also` asks for at these clubs. It does not know those conditions.
    pub without: Option<&'static List>,
    /// The same rows from a list that finds them sooner, for some questions.
    pub sooner: Option<fn(&Ask) -> &'static List>,
    pub title: &'static str,
    /// Whether its rows are about people. Such a file is asked for and fetched only by somebody who proved who they are a moment ago.
    pub personal: bool,
    /// What somebody needs to see it.
    pub right: &'static str,
    /// Conditions and columns that need another permission as well. `field:value` is one value of a condition.
    pub also: &'static [(&'static str, &'static str)],
    pub columns: &'static [Column],
    /// Its rows as the page gives them.
    pub rows: Rows,
}

const STATUS: Holds = Holds::Says(&[
    ("active", "Active"),
    ("frozen", "Frozen"),
    ("leaving", "Leaving"),
    ("starts", "Starts soon"),
    ("ended", "Ended"),
    ("none", "No membership"),
]);
const WHY: Holds = Holds::Says(&[
    ("declined", "Card declined"),
    ("expired", "Card expired"),
    ("funds", "Not enough money"),
    ("closed", "Account closed"),
    ("no_method", "No payment method"),
    ("invoice", "Pays by invoice"),
]);
const PAYER: Holds = Holds::Says(&[("person", "Person"), ("company", "Company")]);
const INVOICE: Holds = Holds::Says(&[
    ("open", "Not due yet"),
    ("overdue", "Overdue"),
    ("paid", "Paid"),
    ("written_off", "Written off"),
    ("credited", "Taken back"),
    ("credit_note", "Credit note"),
]);
const NEEDS: Holds = Holds::Says(&[("guardian", "Guardian"), ("way_to_pay", "Payment method"), ("nobody_covered", "People"), ("no_end", "End of freeze")]);
const NAME: Column = words("name", "Name");
const NUMBER: Column = column("name", "Number", "number", Holds::Words);
const OWES: Column = column("owes", "Owes", "owes_minor", Holds::Money);
const NUMBER_ALONE: Column = words("number", "Number");
const CURRENCY: Column = column("owes", "Currency", "currency", Holds::Words);
const PLAN: Column = words("plan", "Membership");
const CLUB: Column = words("club", "Club");
const PHONE: Column = words("phone", "Phone");
const EMAIL: Column = words("email", "Email");
const CHANGED_AT: Column = words("changed_at", "Last change");
const CHANGED_BY: Column = words("changed_by", "Changed by");
const ANSWER: Holds =
    Holds::Says(&[("in", "Checked in"), ("anyway", "Checked in anyway"), ("refused", "Not checked in"), ("not_read", "Not read"), ("undone", "Undone")]);
const REASON: Holds = Holds::Says(&[
    ("ok", ""),
    ("booked", "Booked for a class"),
    ("photo", "Photo needed"),
    ("not_read", ""),
    ("owes", "Payment overdue"),
    ("unsigned", "Not signed"),
    ("frozen", "Membership frozen"),
    ("ended", "Membership ended"),
    ("no_membership", "No membership"),
    ("other_club", "Not at this club"),
    ("not_started", "Not started yet"),
    ("outside_hours", "Outside plan hours"),
    ("blocked", "Restricted"),
    ("closed", "Record closed"),
    ("card_ended", "Card turned off"),
    ("code_old", "Code expired"),
    ("not_on_list", "Not on the door's list"),
    ("turned_away", "Declined at the desk"),
    ("guest", "Guest"),
    ("unknown", "Not recognized"),
]);
const WITH: Holds = Holds::Says(&[("code", "Code on a phone"), ("card", "Card"), ("no_card", "Without a card"), ("guest", "Guest")]);
const EVERY: Holds = Holds::Says(&[("monthly", "Monthly"), ("yearly", "Yearly"), ("once", "Once")]);
const KIND: Holds = Holds::Says(&[
    ("plan", "Plan"),
    ("pack", "Session pack"),
    ("service", "Service"),
    ("fee", "Fee"),
    ("retail", "Shop item"),
    ("price", "Price"),
    ("offer", "Discount"),
    ("entitlement", "What it lets you do"),
    ("account_map", "Tax and account code"),
    ("message", "Automatic message"),
    ("club_details", "Club hours"),
]);

pub static KINDS: &[Kind] = &[
    Kind {
        list: &PEOPLE,
        without: Some(&WITHOUT_MONEY),
        sooner: None,
        title: "Members",
        personal: true,
        right: "people.read",
        also: &[("owes", "billing.read"), ("way_to_pay", "billing.read"), ("currency", "billing.read"), ("needs:way_to_pay", "billing.read")],
        columns: &[
            NAME,
            NUMBER,
            column("status", "Status", "status", STATUS),
            OWES,
            CURRENCY,
            PLAN,
            CLUB,
            column("needs", "Missing", "needs", NEEDS),
            PHONE,
            EMAIL,
            words("joined", "Joined"),
            column("age", "Age", "age", Holds::Number),
            words("company", "Company"),
        ],
        rows: |db, caller, asked, ids| Box::pin(async move { values(people_find::member_rows(db, caller, asked, ids).await?) }),
    },
    Kind {
        list: &UNPAID,
        without: None,
        sooner: None,
        title: "Unpaid",
        personal: true,
        right: "billing.read",
        also: &[],
        columns: &[
            NAME,
            column("name", "Payer", "kind", PAYER),
            NUMBER,
            CLUB,
            OWES,
            CURRENCY,
            column("late_days", "Days late", "late_days", Holds::Number),
            column("why", "Why", "why", WHY),
            words("card", "Payment method"),
            column("tries", "Tries", "tries", Holds::Number),
            words("told_on", "Last reminder"),
            PHONE,
            EMAIL,
            PLAN,
            column("invoices", "Invoices", "invoices", Holds::Number),
        ],
        rows: |db, _, asked, ids| Box::pin(async move { values(people_find::debt_rows(db, asked, ids).await?) }),
    },
    Kind {
        list: &INVOICES,
        without: None,
        sooner: Some(invoice_find::list),
        title: "Invoices",
        personal: true,
        right: "billing.read",
        also: &[],
        columns: &[
            column("name", "Number", "number", Holds::Words),
            column("payer", "Billed to", "payer", Holds::Words),
            CLUB,
            column("status", "Status", "status", INVOICE),
            column("status", "Days late", "late_days", Holds::Number),
            column("status", "Paid", "paid_minor", Holds::Money),
            column("open", "Not paid", "open_minor", Holds::Money),
            column("total", "Total", "total_minor", Holds::Money),
            column("total", "Currency", "currency", Holds::Words),
            words("due_on", "Due"),
            words("issued_on", "Date"),
        ],
        rows: |db, _, asked, ids| Box::pin(async move { values(invoice_find::rows(db, asked, ids).await?) }),
    },
    Kind {
        list: &RECORDS,
        without: None,
        sooner: None,
        title: "Records",
        personal: false,
        right: "content.read",
        also: &[("members", "people.read"), ("billed", "billing.read")],
        columns: &[
            words("name", "Name"),
            column("kind", "Type", "kind", KIND),
            column("price", "Price", "amount_minor", Holds::Money),
            column("price", "Currency", "currency", Holds::Words),
            column("price", "Billed", "every", EVERY),
            column("club", "Clubs", "where", Holds::Words),
            column("members", "Members", "members", Holds::Number),
            column("billed", "Billed a month", "billed_minor", Holds::Money),
            words("starts_on", "From"),
            words("ends_on", "Until"),
            words("changes_on", "Price changes"),
            column("changes_on", "Next price", "next_minor", Holds::Money),
            column("summary", "In short", "summary", Holds::Names("")),
            column(
                "state",
                "Status",
                "state",
                Holds::Says(&[("live", "Live"), ("later", "Starts later"), ("draft", "Draft"), ("gone", "Not offered any more")]),
            ),
            column(
                "state",
                "Draft",
                "draft",
                Holds::Says(&[("writing", "Draft"), ("asked", "Waits for review"), ("sent_back", "Sent back"), ("approved", "Approved")]),
            ),
            CHANGED_AT,
            CHANGED_BY,
        ],
        rows: |db, caller, asked, ids| Box::pin(async move { values(find::record_rows(db, caller, asked, ids).await?) }),
    },
    Kind {
        list: &PRICED,
        without: None,
        sooner: None,
        title: "Prices",
        personal: false,
        right: "content.read",
        also: &[],
        columns: &[
            words("name", "Product"),
            column("kind", "Type", "kind", KIND),
            column("club", "Sold at", "where", Holds::Words),
            column("lowest", "Lowest price", "lowest_minor", Holds::Money),
            column("lowest", "Currency", "currency", Holds::Words),
            column("lowest", "Billed", "every", EVERY),
            column("highest", "Highest price", "highest_minor", Holds::Money),
            column("prices", "Prices", "prices", Holds::Number),
            column("clubs", "Clubs", "clubs", Holds::Number),
            column("missing", "Clubs without a price", "missing", Holds::Number),
            words("next_on", "Next change"),
        ],
        rows: |db, _, asked, ids| Box::pin(async move { values(prices::priced_rows(db, asked, ids).await?) }),
    },
    Kind {
        list: &HOURS,
        without: None,
        sooner: None,
        title: "Club hours",
        personal: false,
        right: "content.read",
        also: &[],
        columns: &[
            words("name", "Club"),
            words("today", "Open today"),
            words("next_on", "Next different day"),
            column("next_on", "Hours that day", "next", Holds::Words),
            words("why", "Why"),
            PHONE,
            CHANGED_AT,
            CHANGED_BY,
        ],
        rows: |db, _, asked, ids| Box::pin(find::hours_in_words(db, asked, ids)),
    },
    Kind {
        list: &STAFF,
        without: None,
        sooner: None,
        title: "Staff",
        personal: true,
        right: "staff.manage",
        also: &[],
        columns: &[
            NAME,
            NUMBER,
            EMAIL,
            column(
                "status",
                "Status",
                "status",
                Holds::Says(&[("active", "Active"), ("invited", "Invited"), ("waiting", "No role yet"), ("off", "Turned off")]),
            ),
            column("roles", "Roles", "roles", Holds::Names("")),
            column("last_seen", "Last seen", "last_seen_at", Holds::Words),
            column("two_step", "Second step", "two_step", Holds::Yes),
        ],
        rows: |db, _, _, ids| Box::pin(async move { values(staff_find::rows(db, ids).await?) }),
    },
    Kind {
        list: &INSTRUCTORS,
        without: None,
        sooner: None,
        title: "Coaches",
        personal: true,
        right: "schedule.read",
        also: &[],
        columns: &[
            NAME,
            NUMBER,
            column("status", "Status", "status", Holds::Says(&[("active", "Active"), ("left", "Left")])),
            column("clubs", "Clubs", "clubs", Holds::Names("club_count")),
            column("qualifications", "Qualifications", "qualifications", Holds::Names("")),
            column("next_week", "Classes in the next 7 days", "next_week", Holds::Number),
        ],
        rows: |db, _, _, ids| Box::pin(async move { values(instructor_find::rows(db, ids).await?) }),
    },
    Kind {
        list: &ENTRIES,
        without: None,
        sooner: None,
        title: "Check-ins",
        personal: true,
        right: "desk.use",
        also: &[],
        columns: &[
            words("happened_at", "When"),
            words("name", "Name"),
            NUMBER_ALONE,
            column("answer", "Answer", "answer", ANSWER),
            column("reason", "Reason", "reason", REASON),
            words("note", "Note"),
            words("point", "Where"),
            column("how", "With", "how", WITH),
            CLUB,
            words("by", "By"),
        ],
        rows: |db, _, _, ids| Box::pin(entry_find::rows_in_words(db, ids)),
    },
    Kind {
        list: &STOCK,
        without: None,
        sooner: None,
        title: "Stock",
        personal: false,
        right: "desk.use",
        also: &[],
        columns: &[
            words("name", "Item"),
            words("category", "Category"),
            CLUB,
            column("barcode", "Barcodes", "barcodes", Holds::Names("")),
            column("price", "Price", "price_minor", Holds::Money),
            column("price", "Currency", "currency", Holds::Words),
            column("on_hand", "On hand", "on_hand", Holds::Number),
            column("low_at", "Low at", "low_at", Holds::Number),
            column("missing", "Missing", "missing", Holds::Number),
        ],
        rows: |db, _, _, ids| Box::pin(stock_find::rows_in_words(db, ids)),
    },
];

impl Kind {
    /// Whether somebody may see this column at all of these clubs. None is every club.
    pub fn may_see(&self, caller: &Caller, column: &str, clubs: Option<&[Uuid]>) -> bool {
        self.also.iter().filter(|a| a.0 == column).all(|(_, right)| covers(caller, right, clubs))
    }

    /// What a condition or an order needs beside the permission of the list.
    fn needs<'a>(&'a self, asked: &'a str) -> impl Iterator<Item = &'static str> + 'a {
        let mut parts = asked.splitn(3, ':');
        let (field, values) = (parts.next().unwrap_or_default().trim().trim_start_matches('-'), parts.nth(1).unwrap_or_default());
        let asks = move |what: &str| match what.split_once(':') {
            Some((of, value)) => of == field && values.split(',').any(|v| v.trim() == value),
            None => what == field,
        };
        self.also.iter().filter(move |(what, _)| asks(what)).map(|(_, right)| *right)
    }

    /// Whether somebody may ask this at one of these clubs at least.
    pub fn may_ask(&self, caller: &Caller, asked: &str, clubs: Option<&[Uuid]>) -> bool {
        self.needs(asked).all(|right| overlap(clubs.map(<[Uuid]>::to_vec), caller.clubs_or_none(right)).is_none_or(|left| !left.is_empty()))
    }

    /// The clubs whose rows somebody sees when they ask this. A question about money finds nobody at a club whose bills they may not read.
    pub fn clubs(&self, caller: &Caller, filters: &[String], sort: Option<&str>) -> Result<Option<Vec<Uuid>>> {
        let mut clubs = caller.clubs(self.right)?;
        for asked in filters.iter().map(String::as_str).chain(sort.into_iter().flat_map(|s| s.split(','))) {
            for right in self.needs(asked) {
                clubs = overlap(clubs, caller.clubs(right)?);
            }
        }
        Ok(clubs)
    }

    /// The list as somebody may ask this at these clubs.
    pub fn list(&self, caller: &Caller, clubs: Option<&[Uuid]>, ask: &Ask) -> &'static List {
        let without = self.without.filter(|_| !self.also.iter().all(|(_, right)| covers(caller, right, clubs)));
        without.unwrap_or_else(|| self.sooner.map_or(self.list, |sooner| sooner(ask)))
    }
}

/// Whether somebody may do this at every one of these clubs. None is every club.
pub fn covers(caller: &Caller, right: &str, clubs: Option<&[Uuid]>) -> bool {
    match (caller.clubs(right), clubs) {
        (Ok(None), _) => true,
        (Ok(Some(may)), Some(clubs)) => clubs.iter().all(|c| may.contains(c)),
        _ => false,
    }
}

fn values(rows: Vec<impl Serialize>) -> Result<Vec<Value>> {
    Ok(rows.into_iter().map(serde_json::to_value).collect::<serde_json::Result<_>>()?)
}

pub fn kind(name: &str) -> Result<&'static Kind> {
    KINDS.iter().find(|k| k.list.name == name).ok_or_else(|| {
        let all: Vec<&str> = KINDS.iter().map(|k| k.list.name).collect();
        Error::invalid("list", format!("There is no list {name}. Use one of {}.", all.join(", ")))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::auth::PERMISSIONS;

    #[test]
    fn every_list_can_be_named_and_asked_for() {
        assert_eq!(KINDS.iter().map(|k| k.list.name).collect::<BTreeSet<_>>().len(), KINDS.len());
        for k in KINDS {
            assert!(
                PERMISSIONS.contains(&k.right)
                    && k.also.iter().all(|(field, right)| k.list.has(field.split(':').next().unwrap()) && PERMISSIONS.contains(right)),
                "{}",
                k.title
            );
            assert_eq!(k.columns.iter().map(|c| c.title).collect::<BTreeSet<_>>().len(), k.columns.len(), "{}", k.title);
        }
    }
}
