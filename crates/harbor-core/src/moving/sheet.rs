//! The run sheet of a switch: what happens, when, and what shows that it did.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measured {
    /// A person ticks it.
    ByHand,
    /// Harbor knows whether it happened.
    Freeze,
    LastImport,
    Reconcile,
    Switch,
    Back,
    /// A regular delivery came in after going back.
    Follows,
}

pub struct Line {
    pub key: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    /// Days after the day of the switch.
    pub day: i32,
    pub hour: u32,
    pub minute: u32,
    /// How long it may take.
    pub minutes: i32,
    pub measured: Measured,
    /// Only on the sheet of a rehearsal, or only on that of the switch. None is both.
    pub rehearsal: Option<bool>,
}

const fn line(key: &'static str, day: i32, (hour, minute): (u32, u32), minutes: i32, measured: Measured, title: &'static str, detail: &'static str) -> Line {
    Line { key, title, detail, day, hour, minute, minutes, measured, rehearsal: None }
}
const fn only(rehearsal: bool, line: Line) -> Line {
    Line { rehearsal: Some(rehearsal), ..line }
}
use Measured::{Back, ByHand, Follows, Freeze, LastImport, Reconcile, Switch};

pub const SHEET: &[Line] = &[
    only(
        false,
        line("tell", -1, (17, 0), 15, ByHand, "Tell staff when to stop", "Everyone knows when your current system closes for changes, and whom to call."),
    ),
    only(
        false,
        line(
            "stop",
            0,
            (5, 0),
            10,
            ByHand,
            "Stop changes in your current system",
            "Turn its next billing run off. Take away the right to change things, or put a note on every desk.",
        ),
    ),
    only(
        true,
        line(
            "pause",
            0,
            (5, 0),
            10,
            ByHand,
            "Pause changes in your current system",
            "Leave its billing on, and choose hours without a billing run. Take away the right to change things, or put a note on every desk.",
        ),
    ),
    line("freeze", 0, (5, 10), 5, Freeze, "Stop the regular imports", "From here only the last import can change this club in Harbor."),
    line("export", 0, (5, 15), 30, ByHand, "Make the last export", "The same export as every day, with every file in it."),
    line("last_import", 0, (5, 45), 30, LastImport, "Bring in the last export", "Send it under Move data, and say that it is the last one for this club."),
    line("reconcile", 0, (6, 15), 15, Reconcile, "See that Harbor and the files agree", "Every row is accounted for and the money is the same on both sides."),
    line("switch", 0, (6, 30), 5, Switch, "Switch the club", "One press. If it is stopped in the middle, nothing has changed and it can be pressed again."),
    line("desk_member", 0, (6, 35), 5, ByHand, "Look up three members at the desk", "One alone, one family, one who is frozen."),
    only(
        false,
        line("desk_entry", 0, (6, 40), 5, ByHand, "Let one member in", "With the card they already have, at the front desk in Harbor and at your doors."),
    ),
    line("desk_change", 0, (6, 45), 5, ByHand, "Change one phone number", "And find the change on the member's page."),
    line("desk_money", 0, (6, 50), 10, ByHand, "Compare what three members owe", "The same as in your current system this morning."),
    only(
        false,
        line(
            "open",
            0,
            (7, 0),
            5,
            ByHand,
            "Open the doors",
            "The person who runs the move says so out loud. Until then your current system is still in charge.",
        ),
    ),
    only(
        false,
        line(
            "evening",
            0,
            (20, 0),
            20,
            ByHand,
            "Decide to stay or to go back",
            "Read the daily check together. If you go back, follow the page Going back to the end: billing in your current system is still off, and may only be turned on after the paid through dates are set there.",
        ),
    ),
    only(
        true,
        line(
            "back",
            0,
            (7, 0),
            10,
            Back,
            "Go back",
            "Press Go back and wait until the list of changes is ready. Then staff may change things in your current system again.",
        ),
    ),
    only(
        true,
        line(
            "typed",
            0,
            (7, 10),
            20,
            ByHand,
            "Type the changes into your current system",
            "The phone number you changed must be on the list. If it is not, the rehearsal failed.",
        ),
    ),
    only(
        true,
        line(
            "follow",
            0,
            (7, 30),
            5,
            Follows,
            "See that the regular imports run again",
            "Going back starts them by itself. If yours bring only what changed, send a whole export now, because changes from these hours were left out.",
        ),
    ),
    only(
        true,
        line(
            "billing_on",
            0,
            (7, 35),
            10,
            ByHand,
            "See that billing is on in your current system",
            "It stayed on. If somebody turned it off, turn it on now and look at the next run there.",
        ),
    ),
];
