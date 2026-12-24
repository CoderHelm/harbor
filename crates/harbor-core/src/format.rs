//! Import format, version 1: every file and every column, in one place.
//! The checks, the blank files and the written reference all come from this table.

use std::fmt::Write;

pub const FORMAT: &str = "harbor-import";
pub const VERSION: u32 = 1;
/// The source name Harbor's own exports carry. Ids in such a folder are kept as they are.
pub const HARBOR_SOURCE: &str = "harbor";
pub const MANIFEST: &str = "harbor.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Text up to this many characters.
    Text(usize),
    Date,
    Timestamp,
    Bool,
    /// A whole number, zero or more.
    Count,
    /// An amount in the currency of the row's `currency` column.
    Money,
    Currency,
    Country,
    TimeZone,
    OneOf(&'static [&'static str]),
    /// Several of these, separated by spaces.
    AnyOf(&'static [&'static str]),
    /// The `id` of a row in another file.
    Ref(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct Column {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
    pub about: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct File {
    /// The name without `.csv`.
    pub name: &'static str,
    pub about: &'static str,
    pub columns: &'static [Column],
}

const fn must(name: &'static str, kind: Kind, about: &'static str) -> Column {
    Column { name, kind, required: true, about }
}
const fn may(name: &'static str, kind: Kind, about: &'static str) -> Column {
    Column { name, kind, required: false, about }
}
const ID: Column = must("id", Kind::Text(200), "The row's key in the old system. Unique in this file and the same in every export");

pub const RIGHTS: &[&str] = &["book_for", "pay_for", "view", "sign_for", "pick_up"];

/// Monday first.
pub const WEEKDAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// In loading order: a file only points at files before it.
pub const FILES: &[File] = &[
    File {
        name: "clubs",
        about: "Each location.",
        columns: &[
            ID,
            must("name", Kind::Text(200), "What members call it"),
            must("time_zone", Kind::TimeZone, "Such as `America/New_York` or `Europe/Lisbon`"),
            must("currency", Kind::Currency, "The currency it charges in"),
            must("country", Kind::Country, "Two letters, such as `US`"),
        ],
    },
    File {
        name: "people",
        about: "Everyone: members, children, parents who only pay. No email is needed.",
        columns: &[
            ID,
            must("first_name", Kind::Text(200), "First name"),
            must("last_name", Kind::Text(200), "Last name"),
            may("preferred_name", Kind::Text(200), "What they like to be called"),
            may("birth_date", Kind::Date, "Birth date"),
            may("adult_said", Kind::Bool, "Whether staff know them to be an adult. Only counts without a birth date"),
            may("category", Kind::Text(100), "Your own grouping, such as `student` or `staff`"),
            may("home_club_id", Kind::Ref("clubs"), "The club they mostly use"),
            may("status", Kind::OneOf(&["active", "closed"]), "`active` when left empty"),
            may("joined_on", Kind::Date, "When they first joined"),
        ],
    },
    File {
        name: "old_ids",
        about: "Other keys a person is known by: a card number, or an id from a system before the last one. The `id` in `people.csv` is kept without being listed here.",
        columns: &[
            ID,
            must("person_id", Kind::Ref("people"), "Whose key it is"),
            must("system", Kind::Text(100), "A short name for where the key is from, such as `card`"),
            must("value", Kind::Text(200), "The key. Unique within its system"),
        ],
    },
    File {
        name: "contacts",
        about: "Emails, phones and addresses. A person can have several, and two people can share one.",
        columns: &[
            ID,
            must("person_id", Kind::Ref("people"), "Whose it is"),
            must("kind", Kind::OneOf(&["email", "phone", "address"]), "What it is"),
            may("value", Kind::Text(320), "The email or the phone. Needed for both, and empty for an address"),
            may("label", Kind::Text(100), "Such as `home`, `work` or `emergency`"),
            may("line1", Kind::Text(200), "Address, first line"),
            may("line2", Kind::Text(200), "Address, second line"),
            may("city", Kind::Text(200), "City"),
            may("region", Kind::Text(200), "State, province or region"),
            may("postal_code", Kind::Text(40), "Postal code"),
            may("country", Kind::Country, "Two letters"),
            may("is_primary", Kind::Bool, "The one to use first. At most one of each kind for a person"),
        ],
    },
    File {
        name: "households",
        about: "People who share a home. A household grants no rights by itself.",
        columns: &[ID, must("name", Kind::Text(200), "Such as `Okafor family`"), must("primary_person_id", Kind::Ref("people"), "The person to talk to first")],
    },
    File {
        name: "household_members",
        about: "Each person in a household, including the primary person.",
        columns: &[
            ID,
            must("household_id", Kind::Ref("households"), "The household"),
            must("person_id", Kind::Ref("people"), "The person"),
            may("role", Kind::OneOf(&["primary", "partner", "child", "other"]), "`other` when left empty"),
            may("joined_on", Kind::Date, "First day"),
            may("left_on", Kind::Date, "Last day, if they left"),
        ],
    },
    File {
        name: "relationships",
        about: "What one person may do for another.",
        columns: &[
            ID,
            must("from_person_id", Kind::Ref("people"), "The person who holds the rights"),
            must("to_person_id", Kind::Ref("people"), "The person they are held over"),
            must("kind", Kind::OneOf(&["guardian", "partner", "caregiver", "booking_delegate", "payer"]), "The kind of tie"),
            may("rights", Kind::AnyOf(RIGHTS), "Separated by spaces. When left empty, the usual rights of that kind"),
            may("starts_on", Kind::Date, "First day"),
            may("ends_on", Kind::Date, "Last day"),
        ],
    },
    File {
        name: "plans",
        about: "What people hold.",
        columns: &[
            ID,
            must("name", Kind::Text(200), "What members see"),
            may("description", Kind::Text(2000), "What it includes"),
            must("billing_cadence", Kind::OneOf(&["once", "monthly", "yearly"]), "How often it is billed"),
            may("commitment_months", Kind::Count, "Months a member agrees to stay"),
            may("notice_days", Kind::Count, "Days of notice to cancel"),
            may("people_covered", Kind::Count, "How many people one membership covers. `1` when left empty"),
        ],
    },
    File {
        name: "memberships",
        about: "Each membership and who pays for it. Who it covers is in the next file.",
        columns: &[
            ID,
            must("plan_id", Kind::Ref("plans"), "The plan"),
            must("club_id", Kind::Ref("clubs"), "The club it is billed at"),
            must("payer_person_id", Kind::Ref("people"), "Who pays. They need not be covered"),
            must("state", Kind::OneOf(&["pending", "active", "frozen", "ended"]), "Where it stands today"),
            must("starts_on", Kind::Date, "First day"),
            may("ends_on", Kind::Date, "Last day. Needed when it has ended"),
            may("commitment_ends_on", Kind::Date, "Last day of the commitment"),
            may(
                "billed_through",
                Kind::Date,
                "Last day already billed. A membership that began before today needs it at a club Harbor bills. When nothing was billed yet, the day before it began",
            ),
            must("amount", Kind::Money, "Price each billing period before tax, such as `129.00`"),
            must("currency", Kind::Currency, "Currency of the amount"),
            may("payment_method_id", Kind::Text(200), "The `id` in `payment_methods.csv` it is charged to. Leave it empty when the payer's default is used"),
        ],
    },
    File {
        name: "membership_people",
        about: "Everyone a membership covers. The holder is listed too.",
        columns: &[
            ID,
            must("membership_id", Kind::Ref("memberships"), "The membership"),
            must("person_id", Kind::Ref("people"), "The person covered"),
            may("role", Kind::OneOf(&["holder", "covered"]), "`holder` when left empty"),
            may("starts_on", Kind::Date, "First day. The membership's when left empty"),
            may("ends_on", Kind::Date, "Last day"),
        ],
    },
    File {
        name: "freezes",
        about: "Past, current and coming freezes.",
        columns: &[
            ID,
            must("membership_id", Kind::Ref("memberships"), "The membership"),
            must("starts_on", Kind::Date, "First day"),
            may("ends_on", Kind::Date, "Last day. Empty when it is open"),
            may("reason", Kind::Text(500), "Why"),
        ],
    },
    File {
        name: "payment_methods",
        about: "References held by your payment provider. **Never a card or bank account number.** A row that seems to hold a card number is refused.",
        columns: &[
            ID,
            must("payer_person_id", Kind::Ref("people"), "Who pays with it"),
            must("club_id", Kind::Ref("clubs"), "The club it is used at"),
            must("provider", Kind::Text(100), "The payment provider"),
            must("token_ref", Kind::Text(300), "The provider's reference for the stored method"),
            may("payer_ref", Kind::Text(300), "The provider's reference for the payer"),
            must("kind", Kind::OneOf(&["card", "bank"]), "What it is"),
            may("label", Kind::Text(100), "What the member sees, such as `Visa ending 4242`"),
            may("expires_on", Kind::Date, "Last day it can be used"),
            may(
                "is_default",
                Kind::Bool,
                "The one to charge when a membership names none. When two are marked for a payer at a club, neither is used until somebody chooses",
            ),
            may("last_four", Kind::Text(4), "The last four digits, to prove it is the right one"),
            may("agreed_on", Kind::Date, "The day the payer agreed to be charged with it"),
            may("ended_on", Kind::Date, "The day it stopped being used. Empty while it works"),
            may("merchant_account", Kind::Text(100), "The provider's account it is stored in, when there are several"),
        ],
    },
    File {
        name: "price_changes",
        about: "Free periods and prices that change on a day. The usual price stays in `memberships.csv` and comes back when a change ends.",
        columns: &[
            ID,
            must("membership_id", Kind::Ref("memberships"), "The membership"),
            must("starts_on", Kind::Date, "First day"),
            may("ends_on", Kind::Date, "Last day. Empty when it stays"),
            must("amount", Kind::Money, "The price in that time. `0` for a free period"),
            must("currency", Kind::Currency, "Currency of the amount"),
            may("reason", Kind::Text(500), "Why, such as `Two months free on joining`"),
        ],
    },
    File {
        name: "invoices",
        about: "Bills made before Harbor, kept to read. They change no balance: what is owed comes from `balances.csv`, and what is open here is held against it. One part of an installment plan is one row with its own `due_on`.",
        columns: &[
            ID,
            must("payer_person_id", Kind::Ref("people"), "Who it was sent to"),
            must("club_id", Kind::Ref("clubs"), "The club"),
            may("membership_id", Kind::Ref("memberships"), "The membership it was for"),
            may("number", Kind::Text(100), "The number on it"),
            may("description", Kind::Text(500), "What it was for"),
            must("issued_on", Kind::Date, "Its date"),
            may("due_on", Kind::Date, "The day it is due"),
            may("period_from", Kind::Date, "First day it pays for"),
            may("period_to", Kind::Date, "Last day it pays for"),
            must("amount", Kind::Money, "The whole of it, with tax"),
            may("open", Kind::Money, "What is still to be paid. `0` when left empty"),
            must("currency", Kind::Currency, "Currency of the amounts"),
        ],
    },
    File {
        name: "payments",
        about: "Payments taken before Harbor, kept to read. They change no balance. The rows marked `recurring` are the old system's own runs, and Harbor is held against the last one before it charges anybody.",
        columns: &[
            ID,
            must("payer_person_id", Kind::Ref("people"), "Who paid"),
            must("club_id", Kind::Ref("clubs"), "The club"),
            may("membership_id", Kind::Ref("memberships"), "The membership it paid for. Without it a payment taken twice is harder to see"),
            may("invoice_id", Kind::Ref("invoices"), "The bill it paid"),
            must("paid_on", Kind::Date, "The day it was asked for"),
            may("period_from", Kind::Date, "First day it pays for"),
            may("period_to", Kind::Date, "Last day it pays for"),
            must("kind", Kind::OneOf(&["card", "bank", "cash", "check", "other"]), "How it was paid"),
            may(
                "cause",
                Kind::OneOf(&["recurring", "joining", "desk", "other"]),
                "`recurring` for a run, `joining` for the first payment, `desk` when somebody paid in person. `other` when left empty",
            ),
            must("result", Kind::OneOf(&["paid", "declined", "pending"]), "What became of it"),
            must("amount", Kind::Money, "How much was asked for"),
            may("refunded", Kind::Money, "How much of it was given back"),
            must("currency", Kind::Currency, "Currency of the amounts"),
            may("payment_method_id", Kind::Text(200), "The `id` in `payment_methods.csv` it was charged to"),
            may("provider", Kind::Text(100), "The payment provider"),
            may("payment_ref", Kind::Text(300), "The provider's reference for the payment. Needed to refund it from Harbor"),
            may("merchant_account", Kind::Text(100), "The provider's account it was taken in"),
            may("dispute", Kind::OneOf(&["open", "won", "lost"]), "Set when the payer's bank disputed it"),
        ],
    },
    File {
        name: "balances",
        about: "What each payer owes, or has in credit. One row for each payer and club.",
        columns: &[
            ID,
            must("person_id", Kind::Ref("people"), "The payer"),
            must("club_id", Kind::Ref("clubs"), "The club"),
            must("amount", Kind::Money, "What they owe. Negative when they have credit"),
            must("currency", Kind::Currency, "Currency of the amount"),
            must("as_of", Kind::Date, "The day it was true"),
        ],
    },
    File {
        name: "notes",
        about: "Notes staff wrote about a person.",
        columns: &[
            ID,
            must("person_id", Kind::Ref("people"), "Who it is about"),
            must("body", Kind::Text(10_000), "The note"),
            may("author", Kind::Text(200), "Who wrote it"),
            must("written_at", Kind::Timestamp, "Such as `2030-01-15T14:02:11Z`"),
        ],
    },
    File {
        name: "packs",
        about: "Sessions somebody bought ahead, such as ten classes. They were paid for before Harbor, so a row holds no price and nobody is charged for it.",
        columns: &[
            ID,
            must("person_id", Kind::Ref("people"), "Whose it is"),
            must("club_id", Kind::Ref("clubs"), "The club it was bought at"),
            must("name", Kind::Text(200), "What members see, such as `Ten classes`"),
            must("good_for", Kind::OneOf(&["classes", "coaching"]), "What its sessions are for"),
            must("sessions", Kind::Count, "How many were bought. When only what is left is known, put that here"),
            may("used", Kind::Count, "How many of them are used. `0` when left empty"),
            may("bought_on", Kind::Date, "The day it was bought"),
            may("ends_on", Kind::Date, "The last day it can be used. Empty when it has no end"),
            may("every_club", Kind::Bool, "Whether it is good at every club. When left empty, only at its own club and those in the next file"),
            may("shared", Kind::Bool, "Whether others in the household may use it. `false` when left empty"),
        ],
    },
    File {
        name: "pack_clubs",
        about: "The other clubs a pack is good at, when it is not every club.",
        columns: &[ID, must("pack_id", Kind::Ref("packs"), "The pack"), must("club_id", Kind::Ref("clubs"), "A club it is good at")],
    },
    File {
        name: "class_types",
        about: "Each kind of class. Harbor uses this once, to find the class with the same name or to make it. From then on its name and page are written in Harbor.",
        columns: &[
            ID,
            must("name", Kind::Text(200), "What members see"),
            may("description", Kind::Text(5000), "What it is"),
            must("minutes", Kind::Count, "How long it usually is, from 5 to 1440"),
            must("capacity", Kind::Count, "How many places it usually has"),
        ],
    },
    File {
        name: "rooms",
        about: "Where classes are. Found by its name at the club, or made, once.",
        columns: &[
            ID,
            must("club_id", Kind::Ref("clubs"), "The club it is in"),
            must("name", Kind::Text(200), "Such as `Studio 2`"),
            may("holds", Kind::Count, "How many people fit"),
        ],
    },
    File { name: "coaches", about: "Who teaches. Found by name, or made, once.", columns: &[ID, must("name", Kind::Text(200), "First and last name")] },
    File {
        name: "class_series",
        about: "Classes that repeat every week. Harbor makes nothing from a series until it runs that kind of class.",
        columns: &[
            ID,
            must("class_type_id", Kind::Ref("class_types"), "The kind of class. It stays the same for a series"),
            must("club_id", Kind::Ref("clubs"), "The club. It stays the same for a series"),
            must("weekdays", Kind::AnyOf(WEEKDAYS), "Separated by spaces"),
            must("at_time", Kind::Text(5), "When it starts on the club's own clock, such as `18:30`"),
            may("minutes", Kind::Count, "How long it is, when it is not as usual"),
            may("capacity", Kind::Count, "How many places, when it is not as usual"),
            may("room_id", Kind::Ref("rooms"), "Where"),
            may("coach_id", Kind::Ref("coaches"), "Who usually teaches it"),
            must("starts_on", Kind::Date, "First day"),
            may("ends_on", Kind::Date, "Last day. Empty when it goes on"),
        ],
    },
    File {
        name: "class_sessions",
        about: "Each class on its day. Send at least every one ahead that people can book.",
        columns: &[
            ID,
            must("class_type_id", Kind::Ref("class_types"), "The kind of class"),
            must("club_id", Kind::Ref("clubs"), "The club"),
            may("series_id", Kind::Ref("class_series"), "The series it belongs to"),
            may("series_date", Kind::Date, "The day it stands for in its series, when it was moved to another day"),
            must("starts_at", Kind::Timestamp, "Such as `2030-01-15T18:30:00-05:00`"),
            may("minutes", Kind::Count, "How long it is, when it is not as usual"),
            may("capacity", Kind::Count, "How many places, when it is not as usual"),
            may("room_id", Kind::Ref("rooms"), "Where"),
            may("coach_id", Kind::Ref("coaches"), "Who teaches it that day"),
            may("state", Kind::OneOf(&["open", "cancelled"]), "`open` when left empty"),
            may("cancel_reason", Kind::Text(500), "What members were told"),
        ],
    },
    File {
        name: "class_bookings",
        about: "Everyone booked into a class or waiting for it. Nobody is charged and no pack is used for these.",
        columns: &[
            ID,
            must("session_id", Kind::Ref("class_sessions"), "The class on its day"),
            must("person_id", Kind::Ref("people"), "Who goes"),
            must("state", Kind::OneOf(&["booked", "waiting", "attended", "no_show", "cancelled"]), "Where it stands"),
            may("late", Kind::Bool, "Cancelled too late"),
            must("booked_at", Kind::Timestamp, "When it was made. This is also the place in the waiting list"),
        ],
    },
];

pub fn file(name: &str) -> Option<&'static File> {
    FILES.iter().find(|f| f.name == name)
}

impl File {
    pub fn header(&self) -> String {
        let names: Vec<_> = self.columns.iter().map(|c| c.name).collect();
        names.join(",") + "\n"
    }
}

pub fn manifest(source: &str) -> String {
    format!("{{\n  \"format\": \"{FORMAT}\",\n  \"version\": {VERSION},\n  \"source\": \"{source}\"\n}}\n")
}

fn describe(kind: Kind) -> String {
    let list = |items: &[&str]| items.iter().map(|i| format!("`{i}`")).collect::<Vec<_>>().join(", ");
    match kind {
        Kind::Text(max) => format!("Text, up to {max} characters"),
        Kind::Date => "Date, `YYYY-MM-DD`".into(),
        Kind::Timestamp => "Time with its zone".into(),
        Kind::Bool => "`true` or `false`".into(),
        Kind::Count => "Whole number".into(),
        Kind::Money => "Amount".into(),
        Kind::Currency => "Three letters, such as `USD`".into(),
        Kind::Country => "Two letters".into(),
        Kind::TimeZone => "Time zone name".into(),
        Kind::OneOf(items) => format!("One of {}", list(items)),
        Kind::AnyOf(items) => format!("Any of {}", list(items)),
        Kind::Ref(to) => format!("An `id` in `{to}.csv`"),
    }
}

/// The written reference, kept in `docs/import-format-v1.md`.
pub fn reference() -> String {
    let mut out = String::from(
        "<!-- Written by `harbor import format`. Change crates/harbor-core/src/format.rs instead. -->\n\n\
# Import format, version 1\n\n\
A folder, or a zip of it, with `harbor.json` and any of the files below. \
[Moving your data](spec/05-moving-your-data.md) explains how a move goes.\n\n\
## Rules for every file\n\n\
- CSV with a heading row, commas and UTF-8. Quote a value that holds a comma, a quote or a new line.\n\
- Columns can be in any order. Leave out optional columns you do not have. A column Harbor does not know is reported and ignored.\n\
- An empty value means not known.\n\
- `id` is the row's key in your old system. It is how a later import recognizes the row, so it must not change between exports.\n\
- A row can point at a row loaded earlier from the same source, so a later folder may hold only what changed.\n\
- Within version 1, files and optional columns are only added.\n\n\
## harbor.json\n\n```json\n",
    );
    out.push_str(&manifest("old-system"));
    out.push_str(
        "```\n\n`source` is a short name for the old system: lower case letters, digits and dashes. \
Use the same one every time. The name `harbor` is kept for Harbor's own exports, whose ids are kept as they are.\n",
    );
    for f in FILES {
        let _ = write!(out, "\n## {}.csv\n\n{}\n\n| Column | Needed | What goes in it | Format |\n| --- | --- | --- | --- |\n", f.name, f.about);
        for c in f.columns {
            let _ = writeln!(out, "| `{}` | {} | {} | {} |", c.name, if c.required { "Yes" } else { "" }, c.about, describe(c.kind));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_only_point_at_files_before_them() {
        for (n, f) in FILES.iter().enumerate() {
            assert_eq!(f.columns[0].name, "id");
            for c in f.columns {
                if let Kind::Ref(to) = c.kind {
                    assert!(FILES[..n].iter().any(|b| b.name == to), "{}.{}", f.name, c.name);
                }
            }
        }
    }

    #[test]
    fn the_written_reference_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/import-format-v1.md");
        let written = std::fs::read_to_string(path).unwrap_or_default();
        assert!(written == reference(), "run: cargo run -- import format > docs/import-format-v1.md");
    }
}
