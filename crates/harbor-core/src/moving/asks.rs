//! What to ask the current provider for, and what they can never give.

/// One kind of data a club should ask for.
pub struct Ask {
    pub key: &'static str,
    pub label: &'static str,
    /// What should be in it, for the letter.
    pub holds: &'static str,
    pub why: &'static str,
    /// What the report or export is usually called.
    pub called: &'static str,
    /// Files of the import format that show it arrived.
    pub files: &'static [&'static str],
    /// The move cannot be proved without it.
    pub needed: bool,
    /// Harbor has no place to load it yet. Ask for it all the same, while you still can.
    pub later: bool,
    pub from_payments: bool,
}

const fn ask_for(key: &'static str, label: &'static str, holds: &'static str, why: &'static str, called: &'static str, files: &'static [&'static str]) -> Ask {
    Ask { key, label, holds, why, called, files, needed: false, later: false, from_payments: false }
}
const fn needed(a: Ask) -> Ask {
    Ask { needed: true, ..a }
}
const fn later(a: Ask) -> Ask {
    Ask { later: true, ..a }
}

pub const ASKS: &[Ask] = &[
    needed(ask_for(
        "people",
        "Everyone you have a record of",
        "Member number, first and last name, birth date, home club, status and joining date. Include children, people who left and people who only pay.",
        "Everything else points at a person by member number. A parent who only pays is often missing from a list of members.",
        "Member list, customer export, contact report",
        &["people"],
    )),
    needed(ask_for(
        "contacts",
        "Emails, phones and addresses",
        "Member number with every email, phone and address, and which one is used first.",
        "It is how members sign in and hear from you. It is often in the same file as the people.",
        "Contact details, mailing list, member list",
        &["contacts"],
    )),
    ask_for(
        "families",
        "Families, and who looks after whom",
        "A family number for each member, the role of each person in the family, and the member number of a child's parent or guardian.",
        "Without it a child has nobody who may book, pay or sign.",
        "Household report, family accounts, linked members",
        &["households", "relationships"],
    ),
    needed(ask_for(
        "memberships",
        "Memberships and contracts",
        "Member number, plan, club, status, start and end dates, end of the commitment, the notice this member agreed to, the price this member really pays, how often it is billed, who pays, and the last day already billed, or the word never when nobody was billed for it yet.",
        "The price each member pays often differs from the price list. The last day already billed is what keeps anybody from being charged twice.",
        "Agreement report, active memberships, contract export, subscriptions",
        &["memberships"],
    )),
    ask_for(
        "shares",
        "Who shares a bill",
        "Membership number, the member number or the company of everybody who pays a part, the amount or the percent each pays, and from when to when. If no bill is shared, please say so in writing.",
        "Every payer gets a bill for their own part. When this is missing, the whole price goes to one of them.",
        "Split billing, sponsored memberships, company accounts",
        &["membership_payers"],
    ),
    ask_for(
        "freezes",
        "Freezes, with their dates",
        "Member number, first day, last day and reason, for current and coming freezes.",
        "A freeze with no end date is the most common cause of a wrong first bill.",
        "Hold report, freezes, suspended members",
        &["freezes"],
    ),
    ask_for(
        "plans",
        "Plans and prices",
        "Name, price, how often it is billed, the commitment, the notice, and how many people it covers.",
        "Harbor can make plans from the names on the memberships. With this list they are complete.",
        "Product list, membership types, price list",
        &["plans"],
    ),
    needed(ask_for(
        "balances",
        "What each member owes or has in credit",
        "Payer's member number, club, amount and the day it was true, with zero balances left in.",
        "Debts and credits move with the member. Ask whether a plus means owed or in credit, because reports differ.",
        "Aged receivables, account balances, debtors list",
        &["balances"],
    )),
    Ask {
        from_payments: true,
        ..needed(ask_for(
            "payments",
            "Payment references",
            "For each payer: member number, the provider's reference for the stored card or bank account, the provider's reference for the payer, the kind, the last four digits, and the expiry month. Never the full number.",
            "With the references nobody types a card again. Who holds them, and whether they may move, is a matter between payment providers, and it can take weeks.",
            "Token export, stored payment methods, vault migration",
            &["payment_methods"],
        ))
    },
    needed(ask_for(
        "bills",
        "What was billed in the last two months",
        "One line for each payer: member number, amount, and whether tax is in it.",
        "Harbor works out the same months and compares. This is how you know the first real bills will be right.",
        "Billing run, recurring charges, dues report",
        &[],
    )),
    ask_for(
        "cards",
        "Entry cards and barcodes",
        "Member number and card number.",
        "Members keep the card they have.",
        "Key tags, access cards, barcode list",
        &["old_ids"],
    ),
    ask_for(
        "notes",
        "Notes staff wrote",
        "Member number, date, author and text.",
        "What the desk knows about people is usually nowhere else.",
        "Member notes, comments, contact log",
        &["notes"],
    ),
    ask_for(
        "bookings",
        "The class schedule, and bookings already made",
        "Kinds of class, weekly times, every class ahead with its room and coach, who is booked, who waits, and since when. Add courses, camps, lessons and appointments if you have them.",
        "Members booked these and expect them to stand.",
        "Reservations, rosters, class schedule",
        &["class_types", "class_sessions", "class_bookings"],
    ),
    later(ask_for(
        "documents",
        "Signed contracts and waivers",
        "The signed files, named by member number, with a list of member number, document, version, signer and date.",
        "You may have to show one years from now, when the old system is long gone.",
        "Document export, signed waivers, contract archive",
        &[],
    )),
    later(ask_for(
        "entries",
        "Visits",
        "Member number, club, date and time.",
        "Useful for reports, and for finding members who stopped coming.",
        "Check in history, attendance",
        &[],
    )),
    later(ask_for(
        "packs",
        "Packs and lessons left",
        "Member number, what was bought, how many are left, and when they expire.",
        "Members paid for these. A lost lesson is remembered longer than a wrong bill.",
        "Session packs, credits, unused visits",
        &[],
    )),
    later(ask_for(
        "gifts",
        "Gift cards",
        "The code, what is left on it, and when it expires.",
        "It is money you owe to whoever holds the card.",
        "Gift card balances, stored value",
        &[],
    )),
];

/// What no provider can hand over, or must not.
pub const CANNOT_MOVE: &[(&str, &str)] = &[
    ("Passwords", "No system can read them back, and it should not try. Members get a link by email the first time and choose a new one."),
    ("Full card and bank account numbers", "Harbor refuses them. Your payment provider's references move in their place."),
    ("The security code on a card", "Nobody may store it, so nobody has it."),
    ("Approvals given to your current provider by name", "Some bank debit agreements name who collects. Ask your bank whether yours carry over."),
    ("Reports and screens", "Their figures move. The reports themselves do not, so save the ones finance needs as files."),
];

pub fn ask(key: &str) -> Option<&'static Ask> {
    ASKS.iter().find(|a| a.key == key)
}

/// A letter to the current provider, ready to send. `asked` are the keys still wanted.
pub fn letter(club: &str, from: &str, asked: &[&str]) -> String {
    let mut out = format!(
        "Subject: Export of our data\n\nHello,\n\nWe are preparing to move {club} to another system. Please send us a complete export of our data, and tell us by when we can have it.\n\n\
         We need:\n\n"
    );
    for (n, a) in ASKS.iter().filter(|a| !a.from_payments && asked.contains(&a.key)).enumerate() {
        out.push_str(&format!("{}. {}. {}\n", n + 1, a.label, a.holds));
    }
    out.push_str(
        "\nPlease send spreadsheets, Excel or CSV, and not PDF. Each row should carry the member number, and the numbers should be the same in every export. \
         Please leave out passwords and full card or bank account numbers.\n\n\
         We will ask for the same export again, once a day if your system can schedule it, and one last time on the day we move. Please tell us how to run it ourselves.\n\n",
    );
    if asked.contains(&"payments") {
        out.push_str(
            "Our members' stored payment methods should move from payment provider to payment provider, and never through us. \
             Please tell us which payment provider holds them, whose account they are in, and whom to contact to have them moved.\n\n",
        );
    }
    out.push_str(&format!("Please also confirm how long we can still sign in to look things up after our contract ends.\n\nThank you,\n{from}\n"));
    out
}
