//! What was asked of another system, and how it ended.

/// What is asked, its tags, and how it reads to ask for it and to have done it.
macro_rules! asked {
    ($(($kind:literal, $tags:literal, $to:literal, $did:literal)),* $(,)?) => {
        pub const ROWS: &[super::Row] = &[$(
            (concat!($kind, ".asked"), concat!("switch ", $tags), concat!("Asked the other system to ", $to), "[{amount_minor|money}]"),
            (concat!($kind, ".done"), concat!("switch ", $tags), concat!("The other system ", $did), "[{amount_minor|money}]"),
            (concat!($kind, ".refused"), concat!("switch refuse ", $tags), concat!("The other system did not ", $to), "[{words}]"),
            (concat!($kind, ".not_known"), concat!("switch ", $tags), concat!("No clear answer on whether the other system could ", $to), ""),
            (concat!($kind, ".found"), concat!("switch ", $tags), concat!("Found that the other system ", $did), "[{amount_minor|money}]"),
            (concat!($kind, ".came_after_all"), concat!("switch ", $tags), concat!("After all, the other system ", $did), "[{amount_minor|money}]"),
        )*
            ("cancel_membership.ended_there", "switch membership end", "The membership of {person} ended in the other system too", ""),
        ];
    };
}

asked![
    ("book", "booking add", "book a class for {person}", "booked a class for {person}"),
    ("cancel_booking", "booking cancel", "cancel a booking of {person}", "cancelled a booking of {person}"),
    ("show_up", "booking attend", "check {person} in to a class", "checked {person} in to a class"),
    ("give_card", "entry give", "give {person} a card", "gave {person} a card"),
    ("end_card", "entry take", "turn off a card of {person}", "turned off a card of {person}"),
    ("add_person", "person add", "add {person}", "added {person}"),
    ("change_person", "person", "change the details of {person}", "changed the details of {person}"),
    ("join", "membership sell add", "sell {person} a membership", "sold {person} a membership"),
    ("freeze", "membership freeze", "freeze the membership of {person}", "froze the membership of {person}"),
    ("end_freeze", "membership unfreeze", "end the freeze of {person}", "ended the freeze of {person}"),
    ("cancel_membership", "membership cancel end", "cancel the membership of {person}", "cancelled the membership of {person}"),
    ("pay", "payment", "take a payment from {person}", "took a payment from {person}"),
];
