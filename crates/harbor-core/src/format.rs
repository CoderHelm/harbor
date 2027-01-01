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
    /// A date, or `never`.
    DateOrNever,
    Timestamp,
    Bool,
    /// A whole number, zero or more.
    Count,
    /// An amount in the currency of the row's `currency` column.
    Money,
    /// Above 0 and up to 100, kept as millionths.
    Percent,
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

const SHARES: &str = "Everybody who pays for a membership, when more than one does or a company does. \
A membership that is not here is paid by its `payer_person_id` alone.

The parts have to come to the price to the last cent, or one row pays the rest. This is checked for every day that \
was not billed yet. When something is wrong, the membership is refused with all of its rows here, so that nobody gets \
a bill for the whole. Send a membership and everybody who pays for it in the same folder.

Here Ada pays 40.00 of 129.00, Ben a quarter, which is 32.25, and a company the other 56.75:

```csv
id,membership_id,person_id,company_id,pays,amount,currency,percent
S1,M1,ada,,amount,40.00,USD,
S2,M1,ben,,percent,,,25
S3,M1,,quayside,rest,,,
```

How a bill is shared: the rows that pay an amount or a percent come first, in the order of the file. A percent is taken \
of the whole bill before tax and rounded to the nearest cent, half a cent up. Nobody pays more than is left, so on a \
bill that is smaller than usual, such as a fee while frozen, a fixed amount takes what is there and the others pay \
nothing. A fixed amount counts once for a month, or for a year of a plan paid by the year, however many bills Harbor \
makes for it. Whoever pays the rest gets what is left, with every part of a cent. Without such a row that is `payer_person_id`. A company \
that pays a percent next to nobody but `payer_person_id` has an agreement: its part is counted by the day and rounded down.

When the price changes on a day in `price_changes.csv`, the parts have to come to the new price too. In a free time \
nobody pays. A fixed amount is a part of the plan and is not taken again from extras. What is owed once, such as \
leaving early, stays with `payer_person_id`.

Without this file Harbor asks: before a club is switched, a person says in writing that no bill is shared. When the \
file came once and is missing later, the parts stay as they were.

Once Harbor has billed a membership, no file changes who pays for it, so what somebody owes or has paid never moves \
to somebody else. The import names those memberships, and the change is made in Harbor. When a club went back to its \
old system, the files count again for what comes next.";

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
        name: "companies",
        about: "Companies that pay for somebody's membership, or for a part of it. Who works there is not kept here.",
        columns: &[
            ID,
            must("name", Kind::Text(200), "What it is called. Two companies cannot have the same name"),
            may("tax_number", Kind::Text(100), "The number its bills have to show"),
            may("address", Kind::Text(1000), "Where its bills go, as they show it"),
            may("contact_name", Kind::Text(200), "Who to talk to there"),
            may("contact_email", Kind::Text(320), "Their email"),
            may("bill_email", Kind::Text(320), "Where bills are sent, when it is another address"),
            may(
                "collect",
                Kind::OneOf(&["charge", "invoice"]),
                "`charge` takes the money at once, `invoice` sends a bill to pay later. `invoice` when left empty",
            ),
            may("terms_days", Kind::Count, "Days it has to pay a bill, up to 365. The club's usual days when left empty"),
            may("po_number", Kind::Text(100), "The order number its bills have to show"),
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
        about: "Each membership and who pays for it. When others pay a part, they are in `membership_payers.csv`. Who it covers is in `membership_people.csv`. Harbor bills from the day after `billed_through`. When it is empty the row is refused, unless the membership costs nothing, so its `amount` is 0. One that has ended counts as billed to its last day. With `never`, a membership that began more than 31 days before the files were made waits until a person has said that nobody was billed for it.",
        columns: &[
            ID,
            must("plan_id", Kind::Ref("plans"), "The plan"),
            must("club_id", Kind::Ref("clubs"), "The club it is billed at"),
            must("payer_person_id", Kind::Ref("people"), "Who pays what nobody else pays. They need not be covered"),
            must("state", Kind::OneOf(&["pending", "active", "frozen", "ended"]), "Where it stands today"),
            must("starts_on", Kind::Date, "First day"),
            may("ends_on", Kind::Date, "Last day. Needed when it has ended"),
            may("commitment_ends_on", Kind::Date, "Last day of the commitment"),
            may("billed_through", Kind::DateOrNever, "Last day already billed, or `never` when nobody was billed for it yet. Needed when it costs anything"),
            must("amount", Kind::Money, "Price each billing period before tax, such as `129.00`"),
            must("currency", Kind::Currency, "Currency of the amount"),
            may("payment_method_id", Kind::Text(200), "The `id` in `payment_methods.csv` it is charged to. Leave it empty when the payer's default is used"),
        ],
    },
    File {
        name: "membership_payers",
        about: SHARES,
        columns: &[
            ID,
            must("membership_id", Kind::Ref("memberships"), "The membership"),
            may("person_id", Kind::Ref("people"), "The person who pays. Give this or `company_id`"),
            may("company_id", Kind::Ref("companies"), "The company that pays"),
            must("pays", Kind::OneOf(&["amount", "percent", "rest"]), "`rest` is what the others leave. One row at most, for the whole time"),
            may("amount", Kind::Money, "For each month before tax, or each year of a plan paid by the year, with `amount`"),
            may("currency", Kind::Currency, "The membership's currency, with `amount`"),
            may("percent", Kind::Percent, "Of each bill, with `percent`, such as `33.3333`"),
            may("starts_on", Kind::Date, "First day. The membership's when left empty"),
            may("ends_on", Kind::Date, "Last day"),
            may("note", Kind::Text(500), "Why, such as `Staff benefit`"),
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
            may("payer_person_id", Kind::Ref("people"), "The person who pays with it. Give this or `payer_company_id`"),
            may("payer_company_id", Kind::Ref("companies"), "The company that pays with it"),
            must("club_id", Kind::Ref("clubs"), "The club it is used at"),
            must("provider", Kind::Text(100), "The payment provider"),
            must(
                "token_ref",
                Kind::Text(300),
                "The provider's reference for the stored method. One payer can have the same one at several clubs that collect in the same account",
            ),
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
            may("person_id", Kind::Ref("people"), "The person who owes it. Give this or `company_id`"),
            may("company_id", Kind::Ref("companies"), "The company that owes it"),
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
            may(
                "all_bookings",
                Kind::Bool,
                "`true` when `class_bookings` has everybody who is booked into this class or waits for it. A booking loaded before that is not there any more is then cancelled",
            ),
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
        Kind::DateOrNever => "Date, `YYYY-MM-DD`, or `never`".into(),
        Kind::Timestamp => "Time with its zone".into(),
        Kind::Bool => "`true` or `false`".into(),
        Kind::Count => "Whole number".into(),
        Kind::Money => "Amount".into(),
        Kind::Percent => "Above 0 and up to 100, with at most 4 decimals".into(),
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
