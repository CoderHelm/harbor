//! Days as another system writes them. A paid through date is a day in the club, and a time
//! in some other zone must not move it to the day before or after.

use chrono::{DateTime, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};

use crate::zone::Zone;

/// A time that no rule turns into one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotADay;

/// The first moment of a day in a place. Where clocks go forward at midnight it is later.
fn begins(day: NaiveDate, zone: Zone) -> Option<DateTime<Utc>> {
    (0..4).find_map(|n| {
        let at = day.and_hms_opt(n / 2, n % 2 * 30, 0)?;
        zone.from_local_datetime(&at).earliest().map(|t| t.with_timezone(&Utc))
    })
}

/// Reads `2030-01-31`, or a time that stands for a day: the first or last moment of it, by the
/// clock it is written in or by the club's. Any other time is refused, since it names no day.
/// None when the text is not in this form at all.
pub fn day(text: &str, zone: Zone) -> Option<Result<NaiveDate, NotADay>> {
    let text = text.trim();
    let head = text.get(..10)?;
    let written = NaiveDate::parse_from_str(head, "%Y-%m-%d").ok()?;
    let rest = &text[10..];
    if rest.is_empty() {
        return Some(Ok(written));
    }
    if !rest.starts_with(['T', ' ']) {
        return None;
    }
    let tidy = format!("{head}T{}", rest[1..].trim());
    let instant = DateTime::parse_from_rfc3339(&tidy).or_else(|_| DateTime::parse_from_str(&tidy, "%Y-%m-%dT%H:%M:%S%.f%#z")).ok();
    let clock = match &instant {
        Some(t) => t.time(),
        None => ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"].iter().find_map(|f| NaiveDateTime::parse_from_str(&tidy, f).ok())?.time(),
    };
    let last = NaiveTime::from_hms_opt(23, 59, 0)?;
    // Midnight, or the last minute, by the clock it is written in.
    if clock == NaiveTime::MIN || clock >= last {
        return Some(Ok(written));
    }
    let Some(instant) = instant.map(|t| t.with_timezone(&Utc)) else { return Some(Err(NotADay)) };
    let here = instant.with_timezone(&zone).date_naive();
    let ends = begins(here + Days::new(1), zone)?;
    let edge = begins(here, zone) == Some(instant) || (ends - instant).num_seconds() <= 60;
    Some(if edge { Ok(here) } else { Err(NotADay) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, zone: &str) -> Option<Result<String, NotADay>> {
        day(text, zone.parse().unwrap()).map(|r| r.map(|d| d.to_string()))
    }

    #[test]
    fn a_plain_day_and_midnight_anywhere_stay_the_day_they_say() {
        for zone in ["America/New_York", "Asia/Tokyo", "Pacific/Auckland", "UTC"] {
            for text in [
                "2030-01-31",
                "2030-01-31T00:00:00Z",
                "2030-01-31 00:00:00",
                "2030-01-31T00:00:00.000+09:00",
                "2030-01-31T23:59:59Z",
                "2030-01-31 23:59:59.999",
            ] {
                assert_eq!(read(text, zone), Some(Ok("2030-01-31".into())), "{text} in {zone}");
            }
        }
    }

    #[test]
    fn the_edges_of_the_clubs_own_day_are_that_day() {
        let ny = "America/New_York";
        for (text, day) in [
            ("2030-01-31T05:00:00Z", "2030-01-31"),
            ("2030-02-01T04:59:59Z", "2030-01-31"),
            ("2030-07-31T04:00:00Z", "2030-07-31"),
            ("2030-08-01T03:59:59Z", "2030-07-31"),
            // The day the clocks go forward, and the day they go back.
            ("2030-03-10T05:00:00Z", "2030-03-10"),
            ("2030-03-11T03:59:59Z", "2030-03-10"),
            ("2030-11-03T04:00:00Z", "2030-11-03"),
            ("2030-11-04T04:59:59Z", "2030-11-03"),
        ] {
            assert_eq!(read(text, ny), Some(Ok(day.into())), "{text}");
        }
        // East of Greenwich the day begins on the evening before.
        assert_eq!(read("2030-01-30T15:00:00Z", "Asia/Tokyo"), Some(Ok("2030-01-31".into())));
        // Here the clocks go forward at midnight, so the day begins at one.
        assert_eq!(read("2030-09-08T04:00:00Z", "America/Santiago"), Some(Ok("2030-09-08".into())));
    }

    #[test]
    fn a_time_in_the_middle_of_a_day_is_not_taken_for_one() {
        assert_eq!(read("2030-01-31T14:30:00Z", "America/New_York"), Some(Err(NotADay)));
        // An hour off, as when summer time was forgotten, is not rounded.
        assert_eq!(read("2030-07-31T05:00:00Z", "America/New_York"), Some(Err(NotADay)));
        assert_eq!(read("2030-01-31T14:30:00", "America/New_York"), Some(Err(NotADay)));
        assert_eq!(read("31/01/2030", "UTC"), None);
        assert_eq!(read("2030-13-01", "UTC"), None);
    }
}
