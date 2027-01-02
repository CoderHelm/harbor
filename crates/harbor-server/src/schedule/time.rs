//! A club's own clock. Sessions are kept as moments, and staff read and write them as the club's clock shows them.

use chrono::{DateTime, Datelike, Days, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc};
use harbor_core::zone::Zone;

use crate::error::{Error, Result};

const LOCAL: &str = "%Y-%m-%dT%H:%M";

pub fn zone(name: &str) -> Result<Zone> {
    name.parse().map_err(|_| Error::Broken(anyhow::anyhow!("{name} is not a time zone")))
}

/// The moment a club's clock shows this time.
/// A time the clock jumps over moves forward by the jump. A time it shows twice is the first of the two.
pub fn moment(zone: Zone, local: NaiveDateTime) -> DateTime<Utc> {
    match zone.from_local_datetime(&local) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t.to_utc(),
        LocalResult::None => {
            let before = zone.offset_from_utc_datetime(&(local - Duration::days(1))).fix();
            (local - before).and_utc()
        }
    }
}

pub fn local(zone: Zone, moment: DateTime<Utc>) -> NaiveDateTime {
    moment.with_timezone(&zone).naive_local()
}

/// `2030-01-31T18:00`, as the club's clock shows it.
pub fn write(zone: Zone, moment: DateTime<Utc>) -> String {
    local(zone, moment).format(LOCAL).to_string()
}

pub fn read(field: &str, text: &str) -> Result<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text.trim(), LOCAL).map_err(|_| Error::invalid(field, "This is not a time like 2030-01-31T18:00."))
}

pub fn read_clock(field: &str, text: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M").map_err(|_| Error::invalid(field, "This is not a time like 18:00."))
}

pub fn today(zone: Zone) -> NaiveDate {
    local(zone, Utc::now()).date()
}

/// Monday is 1 and Sunday is 7.
pub fn weekday(date: NaiveDate) -> i32 {
    date.weekday().number_from_monday() as i32
}

/// Midnight to midnight on the club's clock, for days from the first to the last.
pub fn span(zone: Zone, from: NaiveDate, to: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    let start = |d: NaiveDate| moment(zone, d.and_time(NaiveTime::MIN));
    (start(from), start(to + Days::new(1)))
}

/// `18:00 to 19:00 on 2030-01-31`.
pub fn say(zone: Zone, from: DateTime<Utc>, to: DateTime<Utc>) -> String {
    let (a, b) = (local(zone, from), local(zone, to));
    if a.date() == b.date() {
        format!("{} to {} on {}", a.format("%H:%M"), b.format("%H:%M"), a.date())
    } else {
        format!("{} at {} to {} at {}", a.date(), a.format("%H:%M"), b.date(), b.format("%H:%M"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(zone: &str, text: &str) -> String {
        moment(super::zone(zone).unwrap(), read("t", text).unwrap()).format("%H:%M").to_string()
    }

    #[test]
    fn six_in_the_evening_stays_six_in_the_evening_through_the_year() {
        assert_eq!(at("America/New_York", "2030-01-15T18:00"), "23:00");
        assert_eq!(at("America/New_York", "2030-07-15T18:00"), "22:00");
        assert_eq!(at("Europe/Madrid", "2030-01-15T18:00"), "17:00");
    }

    #[test]
    fn a_time_the_clock_jumps_over_moves_forward_and_one_shown_twice_is_the_first() {
        // Clocks in New York go from 02:00 to 03:00 on 10 March 2030, and from 02:00 back to 01:00 on 3 November.
        let ny = zone("America/New_York").unwrap();
        assert_eq!(write(ny, moment(ny, read("t", "2030-03-10T02:30").unwrap())), "2030-03-10T03:30");
        assert_eq!(at("America/New_York", "2030-11-03T01:30"), "05:30");
    }

    #[test]
    fn a_day_with_a_clock_change_is_23_or_25_hours() {
        let ny = zone("America/New_York").unwrap();
        let hours = |text: &str| {
            let day = text.parse().unwrap();
            let (a, b) = span(ny, day, day);
            (b - a).num_hours()
        };
        assert_eq!((hours("2030-03-10"), hours("2030-06-10"), hours("2030-11-03")), (23, 24, 25));
    }
}
