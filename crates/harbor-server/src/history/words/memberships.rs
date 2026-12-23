//! Memberships and their prices.

/// How it stood before, at the end of the details.
macro_rules! was {
    ($more:literal) => {
        concat!($more, "[Was: {was.state}][, {was.price_minor|money}][ {was.cadence|every}][, until {was.ends_on}]")
    };
}

#[rustfmt::skip]
pub const ROWS: &[super::Row] = &[
    ("membership.joined", "membership sell add", "Sold {plan|a} membership to {person}", "[Starts {on}. ][{price_minor|money}][ {cadence|every}]"),
    ("membership.cancelled", "membership cancel end", "Cancelled the {plan} membership of {person}", was!("[Ends {ends_on}. ]")),
    ("membership.bought_out", "membership cancel end payment", "Ended the {plan} membership of {person} early, for a fee", was!("[Ends {ends_on}. ][{says} ]")),
    ("membership.taken_back", "membership cancel end", "Took back the sale of the {plan} membership to {person}", was!("")),
    ("membership.frozen", "membership freeze", "Froze the {plan} membership of {person}", was!("[From {on}. ][{says} ]")),
    ("membership.unfrozen", "membership unfreeze", "Ended the freeze of the {plan} membership of {person}", was!("[From {on}. ]")),
    ("membership.plan_changed", "membership plan price", "Moved {person} from the {was.plan} to the {plan} membership", was!("[From {on}. ][{says} ]")),
    ("membership.moved", "membership move", "Moved the {plan} membership of {person} to another club", "[{says}]"),
    ("membership.handed_over", "membership move", "Gave the {plan} membership to {person}", "[{says}]"),
    ("membership.payer_changed", "membership payment", "Changed who pays for the {plan} membership of {person}", "[{says}]"),
    ("membership.extended", "membership", "Changed the last day of the {plan} membership of {person}", was!("[{says} ]")),
    ("membership.days_given", "membership give", "Gave {person} free days on the {plan} membership", "[{says}]"),
    ("membership.price_changed", "membership price", "Changed the price of the {plan} membership of {person}", was!("[From {on}: ][{says} ]")),
    ("membership.person_added", "membership add", "Added someone to the {plan} membership of {person}", "[{says}]"),
    ("membership.person_removed", "membership take", "Took someone off the {plan} membership of {person}", "[{says}]"),
    ("membership.addon_added", "membership add sell", "Added an extra to the {plan} membership of {person}", "[{says}]"),
    ("membership.addon_ended", "membership end cancel", "Ended an extra of the {plan} membership of {person}", "[{says}]"),
    ("membership.share_started", "membership company", "Agreed that a company pays part of the {plan} membership of {person}", "[{says}]"),
    ("membership.share_ended", "membership company end", "A company stops paying part of the {plan} membership of {person}", "[{says}]"),
    ("membership.changed", "membership", "Changed the {plan} membership of {person}", was!("[{says} ]")),
    ("membership.change_undone", "membership undo", "Took back a planned change to the {plan} membership of {person}", "[It was: {undone}]"),
    ("membership.state_changed", "membership", "The {plan} membership of {person} is active", "[Since {on}. ][Was: {was.state}]"),
    ("membership.state_changed:frozen", "membership freeze", "The {plan} membership of {person} is frozen", "[Since {on}. ][Was: {was.state}]"),
    ("membership.state_changed:ended", "membership end", "The {plan} membership of {person} has ended", "[Since {on}. ][Was: {was.state}]"),
    ("membership.billed_there", "membership payment switch", "Wrote down that the former system billed {payer} for the {plan} membership", "{from} to {to}"),
    ("membership.billed_here", "membership payment switch", "Wrote down that Harbor bills {payer} for the {plan} membership", "{from} to {to}"),
    ("price_increase.drafted", "price", "Prepared a price increase for {plan}", "[From {on}]"),
    ("price_increase.committed", "price membership", "Raised the price of {count|n membership}", "[{plan}][, from {on}]"),
    ("price_increase.dropped", "price", "Dropped a price increase for {plan}", ""),
    ("price_increase.left_out", "price", "Left {person} out of a price increase", "[{why}]"),
    ("price_increase.put_back", "price", "Put {person} back into a price increase", ""),
];
