//! A move from another system, as a project: its steps, what to ask the current provider for,
//! the switch day run sheet, and the dates. The screens, the plan to print and the guide in
//! docs/moving all come from here, so they never say different things.

mod asks;
mod dates;
mod differences;
mod example;
mod sheet;
mod together;

pub use asks::{ASKS, Ask, CANNOT_MOVE, ask, letter};
pub use dates::{Planned, Size, billing_days, plan};
pub use differences::{Cause, Differs, Facts, causes};
pub use example::example;
pub use sheet::{Line, Measured, SHEET};
pub use together::{Comes, Link, Split, Tie, together};

/// One step. Its key is also the name of its page in the guide.
pub struct Step {
    pub key: &'static str,
    pub title: &'static str,
    /// What to do, in one or two sentences.
    pub todo: &'static str,
    pub who: &'static str,
    /// What shows that it is done.
    pub proof: &'static str,
}

const fn step(key: &'static str, title: &'static str, who: &'static str, todo: &'static str, proof: &'static str) -> Step {
    Step { key, title, todo, who, proof }
}

pub const STEPS: &[Step] = &[
    step(
        "collect",
        "Collect",
        "Whoever has the contract with your current provider",
        "Ask your current provider and your payment provider for the files on the list. Ask first for whatever takes them longest, which is nearly always the payment references.",
        "Harbor has received every kind of data you need, or somebody wrote down why you do not have it.",
    ),
    step(
        "match",
        "Match",
        "Someone who knows your current reports",
        "Send the exports and tell Harbor what each column is. You do this once, and it is remembered.",
        "The latest files went through with no column or word left open.",
    ),
    step(
        "check",
        "Check",
        "The same person",
        "Read what was refused. Correct it in your current system and export again, so that the correction lasts. What will stay refused gets a reason with a name under it.",
        "No refused row is left without a reason.",
    ),
    step(
        "trial",
        "Trial load",
        "Whoever runs the move",
        "Load everything. Nobody is billed, because the club has not switched.",
        "Harbor counted every row and added up the money on both sides, and they agree.",
    ),
    step(
        "look",
        "Compare",
        "Front desk staff who know the members",
        "Open the people Harbor picked and compare each one with your current system. Say right or wrong, and what is wrong.",
        "Everyone picked was looked at, and nobody is still wrong.",
    ),
    step(
        "current",
        "Keep current",
        "Whoever can schedule an export",
        "Send a new export every day, by itself if you can. Harbor loads only what changed.",
        "The last three runs came in on time, whole, and with nothing refused that is not explained.",
    ),
    step(
        "billing",
        "Prove billing",
        "Finance",
        "Send the list of what your current system billed for a month. Harbor works out the same month without billing anybody, and shows where the two differ and why.",
        "Two months in a row have no difference left that is not explained by name.",
    ),
    step(
        "prices",
        "Prices for new members",
        "Whoever decides what you charge",
        "Look at the price of every plan for people who join from now on, change what is wrong, and publish them. Members who came along keep their own price.",
        "Every plan that has members has a published price, or somebody left it out.",
    ),
    step(
        "rehearse",
        "Rehearse",
        "Everyone who has a line on the run sheet",
        "Do the whole switch on a quiet day, with a clock, and then go back. Nothing opens and nobody is billed.",
        "One rehearsal went all the way there and all the way back.",
    ),
    step(
        "switch",
        "Switch",
        "The person named on the run sheet",
        "Stop changes in your current system, bring in the last export, and switch the club. It is one press, and there is a way back.",
        "The club is switched.",
    ),
    step(
        "close",
        "Close",
        "Whoever runs the move, with finance",
        "Look at the daily checks for a week, watch the first billing run, and keep your current system readable until that month has closed.",
        "The first billing month in Harbor closed, and somebody closed the move.",
    ),
];

/// Who writes each part of a class while the current system still runs the classes, and after.
pub const CLASS_PARTS: &[(&str, &str, &str)] = &[
    ("Name shown to members, description and photographs", "Harbor", "Harbor"),
    ("The page of the class, its web address and search words", "Harbor", "Harbor"),
    ("Days and times", "Your current system", "Harbor"),
    ("Room and number of places", "Your current system", "Harbor"),
    ("Coach", "Your current system", "Harbor"),
    ("Bookings and waiting lists", "Your current system", "Harbor"),
    ("Cancelling one class", "Your current system", "Harbor"),
];

#[cfg(test)]
mod tests;
