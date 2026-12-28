//! Dates for a move, worked out back from the day of the switch and the day the club bills.

use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    /// One location and a few hundred members: about two weeks.
    Small,
    /// Several locations and thousands of members: three to four months.
    Large,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Planned {
    /// The step, as in the list of steps.
    pub key: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

/// Days before the switch on which each step starts and should be done.
const fn days(size: Size) -> [(&'static str, i64, i64); 11] {
    match size {
        Size::Small => [
            ("collect", 14, 12),
            ("match", 12, 11),
            ("check", 11, 9),
            ("trial", 9, 9),
            ("look", 8, 6),
            ("current", 8, 0),
            ("billing", 7, 3),
            ("prices", 4, 3),
            ("rehearse", 2, 2),
            ("switch", 0, 0),
            ("close", -1, -35),
        ],
        Size::Large => [
            ("collect", 112, 91),
            ("match", 98, 84),
            ("check", 91, 77),
            ("trial", 77, 70),
            ("look", 70, 49),
            ("current", 70, 0),
            ("billing", 63, 7),
            ("prices", 21, 10),
            ("rehearse", 10, 5),
            ("switch", 0, 0),
            ("close", -1, -45),
        ],
    }
}

/// The billing day of a month. The 31st is the last day of a shorter month.
fn in_month(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    (0..4).find_map(|less| NaiveDate::from_ymd_opt(year, month, day.saturating_sub(less).max(1)))
}

/// Every billing day from one date to another, both included.
pub fn billing_days(day: u32, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    let (mut year, mut month) = (from.year(), from.month());
    let mut out = Vec::new();
    while let Some(d) = in_month(year, month, day).filter(|d| *d <= to) {
        if d >= from {
            out.push(d);
        }
        (year, month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    }
    out
}

fn before(d: NaiveDate, days: i64) -> NaiveDate {
    if days >= 0 { d - Days::new(days.unsigned_abs()) } else { d + Days::new(days.unsigned_abs()) }
}

/// The dates of every step, and what is worth knowing about them.
pub fn plan(size: Size, switch_on: NaiveDate, billing_day: u32, today: NaiveDate) -> (Vec<Planned>, Vec<String>) {
    let mut notes = Vec::new();
    let mut out: Vec<Planned> =
        days(size).into_iter().map(|(key, from, to)| Planned { key: key.into(), from: before(switch_on, from), to: before(switch_on, to) }).collect();
    let past = billing_days(billing_day, before(switch_on, 95), before(switch_on, 1));
    let next = billing_days(billing_day, switch_on, before(switch_on, -62));
    // The second month can be compared only once it was billed, and somebody has to read it.
    if let ([.., first, last], Some(billing)) = (past.as_slice(), out.iter_mut().find(|p| p.key == "billing")) {
        billing.to = billing.to.max(before(*last, -1)).min(before(switch_on, 1));
        notes.push(format!("Billing is proved with the runs of {first} and {last}."));
        if switch_on.signed_duration_since(*last).num_days() < 3 {
            notes.push(format!("That leaves less than three days between the run of {last} and the switch to find out why two bills differ."));
        }
    }
    if let Some(next) = next.first() {
        let left = next.signed_duration_since(switch_on).num_days();
        if left < 7 {
            let better = past.last().copied().unwrap_or(switch_on);
            notes.push(format!(
                "The next billing day, {next}, is {left} days after the switch. It is calmer to switch in the week after a billing day, such as {}.",
                before(better, -4).max(before(today, -1))
            ));
        }
        // The first month Harbor bills has to end before the move does.
        if let Some(close) = out.iter_mut().find(|p| p.key == "close") {
            close.to = close.to.max(before(*next, -31));
        }
        notes.push(format!("The first bills from Harbor go out on {next}."));
    }
    let late = out.iter().filter(|p| p.from < today && p.key != "current").count();
    if switch_on <= today {
        notes.push("The day of the switch has passed. Choose another.".into());
    } else if late > 1 {
        notes.push(format!("{late} steps should have started before today. Choose a later day, or start with fewer clubs."));
    }
    (out, notes)
}
