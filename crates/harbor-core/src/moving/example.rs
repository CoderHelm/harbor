//! The invented exports in examples/moving, with their dates moved to today, so that a club
//! can try a whole move before it has its own files.

use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, TimeZone};

use crate::check::Folder;
use crate::zone::Zone;

macro_rules! files {
    ($($name:literal),* $(,)?) => { &[$(($name, include_str!(concat!("../../../../examples/moving/", $name)))),*] };
}

const FILES: &[(&str, &str)] = files![
    "mapping.json",
    "exports/Aged Receivables.csv",
    "exports/Agreements.csv",
    "exports/Locations.csv",
    "exports/Member List.csv",
    "exports/Member Notes.csv",
    "exports/Products.csv",
    "exports/class_bookings.csv",
    "exports/class_series.csv",
    "exports/class_sessions.csv",
    "exports/class_types.csv",
    "exports/coaches.csv",
    "exports/rooms.csv",
    "billed/North, last month.csv",
    "billed/North, this month.csv",
];

const ZONE: &str = "America/New_York";

/// The day the files are written for.
pub const WRITTEN: NaiveDate = NaiveDate::from_ymd_opt(2030, 3, 12).expect("a day");

/// Years before this are birth dates.
const FIRST_YEAR: i32 = 2018;

/// The files as that system would have written them today.
pub fn example(today: NaiveDate) -> Folder {
    let months = (today.year() - WRITTEN.year()) * 12 + today.month() as i32 - WRITTEN.month() as i32;
    let weeks = (today - WRITTEN).num_days().div_euclid(7);
    FILES
        .iter()
        .map(|(name, text)| {
            // Weekly classes stay on their weekday, and bills on their day of the month.
            let text = if name.contains("/class_") { redated(text, |d| days(d, weeks * 7)) } else { redated(text, |d| by_months(d, months)) };
            ((*name).to_string(), text.into_bytes())
        })
        .collect()
}

fn days(d: NaiveDate, n: i64) -> NaiveDate {
    let by = Days::new(n.unsigned_abs());
    if n < 0 { d - by } else { d + by }
}

/// The last day of a month stays the last day.
fn by_months(d: NaiveDate, n: i32) -> NaiveDate {
    let last = (d + Days::new(1)).day() == 1;
    let from = if last { d + Days::new(1) } else { d };
    let by = Months::new(n.unsigned_abs());
    let there = if n < 0 { from - by } else { from + by };
    if last { there - Days::new(1) } else { there }
}

fn redated(text: &str, to: impl Fn(NaiveDate) -> NaiveDate) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let found = ["%m/%d/%Y", "%Y-%m-%d"].into_iter().find_map(|format| {
            let d = NaiveDate::parse_from_str(text.get(at..at + 10)?, format).ok()?;
            // Anything but ten characters for a date is a number that only looks like one.
            (d.format(format).to_string() == text[at..at + 10] && d.year() >= FIRST_YEAR).then_some((d, format))
        });
        let Some((day, format)) = found else {
            out.push(c);
            at += c.len_utf8();
            continue;
        };
        let time = text.get(at + 10..at + 19).and_then(|t| NaiveDateTime::parse_from_str(&format!("{}{t}", to(day)), "%Y-%m-%dT%H:%M:%S").ok());
        // A class is at the same hour on the wall, whatever the season.
        match time.filter(|_| text.get(at + 19..at + 20) == Some("-")).and_then(|t| Zone::of_club(ZONE).from_local_datetime(&t).earliest()) {
            Some(t) => {
                out.push_str(&t.to_rfc3339());
                at += 25;
            }
            None => {
                out.push_str(&to(day).format(format).to_string());
                at += 10;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bring::{self, Recipe};
    use crate::check::{Known, Severity, check};
    use crate::shares::billed;

    fn exports(folder: &Folder, part: &str) -> Folder {
        folder.iter().filter_map(|(n, b)| Some((n.strip_prefix(part)?.to_string(), b.clone()))).collect()
    }

    #[test]
    fn on_the_day_they_are_written_for_nothing_moves() {
        for (name, bytes) in example(WRITTEN) {
            let as_it_lies = FILES.iter().find(|f| f.0 == name).unwrap().1;
            assert_eq!(String::from_utf8(bytes).unwrap(), as_it_lies, "{name}");
        }
    }

    #[test]
    fn dates_move_with_the_calendar() {
        let day = NaiveDate::from_ymd_opt(2030, 12, 22).unwrap();
        let files = example(day);
        let text = |name: &str| String::from_utf8(files[name].clone()).unwrap();
        let agreements = text("exports/Agreements.csv");
        // The end of March becomes the end of December, and the first of a month stays the first.
        assert!(agreements.contains("$189.00,12/31/2030") && agreements.contains("11/01/2030"), "{agreements}");
        assert!(text("exports/Member List.csv").contains("04/17/1984"));
        let sessions = text("exports/class_sessions.csv");
        // Winter time, still a Monday and still seven in the morning.
        assert!(sessions.contains("2030-12-16T07:00:00-05:00"), "{sessions}");
    }

    #[test]
    fn the_guide_can_be_followed_with_the_example() {
        for today in [WRITTEN, NaiveDate::from_ymd_opt(2031, 1, 31).unwrap(), NaiveDate::from_ymd_opt(2028, 2, 29).unwrap()] {
            let all = example(today);
            let mut known = Known::new();
            billed::made_on(&mut known, today);
            let settled: Recipe = serde_json::from_slice(&all["mapping.json"]).unwrap();
            let mut folder = exports(&all, "exports/");
            let classes = bring::own(&mut folder);
            assert_eq!(classes.len(), 6);
            let tables = bring::read(&folder).unwrap();
            let sketches: Vec<_> = tables.iter().map(bring::sketch).collect();

            // Every column is found without help, and what is left is asked as the guide says.
            let guessed = bring::guess(&sketches);
            assert_eq!(guessed.tables, settled.tables);
            let review = bring::review(&sketches, &guessed, today);
            let must: Vec<_> = review.needs.iter().filter(|n| n.must).map(|n| n.field.as_str()).collect();
            assert_eq!(must, ["balance_means"]);
            let words: Vec<_> = review.unknown.iter().map(|u| (u.field.as_str(), u.value.as_str())).collect();
            assert_eq!(words, [("state", "Winding Down"), ("status", "Prospect")]);
            let review = bring::review(&sketches, &settled, today);
            assert!(review.needs.iter().all(|n| !n.must) && review.unknown.is_empty());

            let made = bring::convert(&tables, &settled, today);
            assert_eq!(made.left.len(), 1, "the one who only asked for a price");
            let mut whole = made.folder;
            whole.extend(classes);
            let checked = check(&whole, &known).unwrap();
            let refused = |file: &str| -> Vec<&str> {
                checked.problems.iter().filter(|p| p.file == file && p.severity == Severity::Refused).filter_map(|p| p.old_id.as_deref()).collect()
            };
            assert_eq!(refused("people"), ["1026"], "a birth date that is none");
            assert_eq!(refused("memberships"), ["A-526", "A-599"], "theirs, and one of a member the list does not have");
            for file in ["clubs", "plans", "balances", "notes", "households", "freezes", "class_types", "class_series", "class_sessions", "class_bookings"] {
                assert_eq!(refused(file), [""; 0], "{file}");
            }

            // With the birth date corrected there, only the agreement that belongs to nobody is left.
            let fixed = String::from_utf8(folder["Member List.csv"].clone()).unwrap().replace("13/32/1986", "11/12/1986");
            folder.insert("Member List.csv".into(), fixed.into_bytes());
            let made = bring::convert(&bring::read(&folder).unwrap(), &settled, today);
            let checked = check(&made.folder, &known).unwrap();
            let left: Vec<_> =
                checked.problems.iter().filter(|p| p.severity == Severity::Refused && p.file == "memberships").map(|p| p.old_id.clone()).collect();
            assert_eq!(left, [Some("A-599".to_string())]);
        }
    }
}
