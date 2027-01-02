//! What the clock on the wall shows in each time zone, by the rules in `zones.txt`. The database has the same rules in
//! `platform.zone`, and the newer of the two is used on both sides. infra/zones/zones.py makes the file.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::{LazyLock, PoisonError, RwLock};

use chrono::{DateTime, FixedOffset, MappedLocalTime, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc};

const DAY: i64 = 86_400;

/// One zone. Two are the same when they have the same name and rules.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Zone(&'static Clock);

#[derive(Debug, PartialEq, Eq)]
struct Clock {
    name: String,
    /// Seconds since 1970.
    moments: Vec<i64>,
    /// Seconds from UTC: before every moment, and from each moment on.
    offsets: Vec<i32>,
}

/// The zones of one release.
pub struct Rules {
    release: String,
    zones: BTreeMap<String, Zone>,
}

/// Not the name of a time zone.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0} is not a time zone Harbor knows")]
pub struct Unknown(pub String);

/// Rules that cannot be right.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("the rules of {0} cannot be read")]
pub struct Unreadable(String);

static NOW: LazyLock<RwLock<&'static Rules>> = LazyLock::new(|| {
    let rules = Rules::read(include_str!("zones.txt")).expect("zones.txt is made by a script and read by a test");
    RwLock::new(Box::leak(Box::new(rules)))
});

/// Up to here zones-before.txt says what the clocks showed: 2031-01-01.
const BEFORE_ENDS: i64 = 1_924_992_000;

static BEFORE: LazyLock<Rules> = LazyLock::new(|| Rules::read(include_str!("zones-before.txt")).expect("zones-before.txt is read by a test"));

/// The rules this program goes by.
pub fn rules() -> &'static Rules {
    *NOW.read().unwrap_or_else(PoisonError::into_inner)
}

/// Goes by newer rules from now on. A name they do not have keeps the rules it had. Older ones change nothing.
pub fn bring(release: &str, zones: impl IntoIterator<Item = (String, Vec<i64>, Vec<i32>)>) -> Result<(), Unreadable> {
    let mut now = NOW.write().unwrap_or_else(PoisonError::into_inner);
    if release > now.release.as_str() {
        let mut all = now.zones.clone();
        for (name, moments, offsets) in zones {
            all.insert(name.clone(), Zone::new(name, moments, offsets)?);
        }
        *now = Box::leak(Box::new(Rules { release: release.into(), zones: all }));
    }
    Ok(())
}

impl Rules {
    pub fn release(&self) -> &str {
        &self.release
    }

    pub fn zones(&self) -> impl Iterator<Item = Zone> {
        self.zones.values().copied()
    }

    fn read(text: &str) -> Result<Self, Unreadable> {
        let mut lines = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
        let first = lines.next().unwrap_or_default();
        let release = first.strip_prefix("release ").ok_or_else(|| Unreadable(first.into()))?.to_owned();
        let (mut zones, mut others) = (BTreeMap::new(), Vec::new());
        for line in lines {
            let (name, says) = line.split_once(' ').ok_or_else(|| Unreadable(line.into()))?;
            if let Some(same) = says.strip_prefix("= ") {
                others.push((name, same));
                continue;
            }
            let bad = || Unreadable(name.into());
            let words: Vec<&str> = says.split(' ').collect();
            let offsets = words.iter().step_by(2).map(|w| offset(w)).collect::<Option<_>>().ok_or_else(bad)?;
            let moments = words.iter().skip(1).step_by(2).map(|w| moment(w)).collect::<Option<_>>().ok_or_else(bad)?;
            zones.insert(name.to_owned(), Zone::new(name.into(), moments, offsets)?);
        }
        for (name, same) in others {
            let Zone(clock) = zones.get(same).ok_or_else(|| Unreadable(name.into()))?;
            let zone = Zone::new(name.into(), clock.moments.clone(), clock.offsets.clone())?;
            zones.insert(name.to_owned(), zone);
        }
        Ok(Self { release, zones })
    }
}

/// `-5`, `+5:30` or `-0:44:30`, in seconds.
fn offset(word: &str) -> Option<i32> {
    let (sign, rest) = word.strip_prefix('-').map(|r| (-1, r)).or_else(|| Some((1, word.strip_prefix('+')?)))?;
    let mut seconds = 0;
    for (part, each) in rest.split(':').zip([3600, 60, 1]) {
        seconds += part.parse::<i32>().ok()? * each;
    }
    Some(sign * seconds)
}

/// `2030-03-10T07:00`, or with seconds.
fn moment(word: &str) -> Option<i64> {
    ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S"].iter().find_map(|f| NaiveDateTime::parse_from_str(word, f).ok()).map(|t| t.and_utc().timestamp())
}

impl Zone {
    fn new(name: String, moments: Vec<i64>, offsets: Vec<i32>) -> Result<Self, Unreadable> {
        let fine = offsets.len() == moments.len() + 1 && moments.is_sorted_by(|a, b| a < b) && offsets.iter().all(|o| i64::from(o.abs()) < DAY);
        if !fine {
            return Err(Unreadable(name));
        }
        Ok(Self(Box::leak(Box::new(Clock { name, moments, offsets }))))
    }

    /// The zone of a club. The database takes no club without a zone it knows, so another name is a fault, and to go on
    /// with any other clock would be a worse one.
    pub fn of_club(name: &str) -> Self {
        name.parse().unwrap_or_else(|e: Unknown| panic!("{e}"))
    }

    /// The clock Harbor went by for this zone before it had rules of its own. After 2030 it is the same as this one.
    pub fn before(self) -> (Vec<i64>, Vec<i32>) {
        let Some(Zone(was)) = BEFORE.zones.get(self.name()) else { return (self.0.moments.clone(), self.0.offsets.clone()) };
        let later = self.0.moments.partition_point(|m| *m < BEFORE_ENDS);
        let then = std::iter::once(&BEFORE_ENDS).chain(&self.0.moments[later..]);
        (was.moments.iter().chain(then).copied().collect(), was.offsets.iter().chain(&self.0.offsets[later..]).copied().collect())
    }

    pub fn name(&self) -> &'static str {
        &self.0.name
    }

    /// The moments its offset changes, in seconds since 1970.
    pub fn moments(&self) -> &'static [i64] {
        &self.0.moments
    }

    /// Its seconds from UTC: before every moment, and from each moment on.
    pub fn offsets(&self) -> &'static [i32] {
        &self.0.offsets
    }

    fn at(self, moment: i64) -> Local {
        let seconds = self.0.offsets[self.0.moments.partition_point(|m| *m <= moment)];
        Local { zone: self, offset: FixedOffset::east_opt(seconds).expect("less than a day") }
    }
}

impl FromStr for Zone {
    type Err = Unknown;
    fn from_str(name: &str) -> Result<Self, Unknown> {
        rules().zones.get(name).copied().ok_or_else(|| Unknown(name.into()))
    }
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The offset of a zone at one time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Local {
    zone: Zone,
    offset: FixedOffset,
}

impl Offset for Local {
    fn fix(&self) -> FixedOffset {
        self.offset
    }
}

impl fmt::Debug for Local {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.offset, f)
    }
}

impl fmt::Display for Local {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.offset, f)
    }
}

impl TimeZone for Zone {
    type Offset = Local;

    fn from_offset(offset: &Local) -> Self {
        offset.zone
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<Local> {
        self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
    }

    /// No zone changes its clock twice within two days, so the offsets of the day before and the day after are all there are.
    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> MappedLocalTime<Local> {
        let shown = local.and_utc().timestamp();
        let (before, after) = (self.at(shown - DAY), self.at(shown + DAY));
        let holds = |o: Local| self.at(shown - i64::from(o.offset.local_minus_utc())) == o;
        match (holds(before), holds(after)) {
            (true, true) if before != after => MappedLocalTime::Ambiguous(before, after),
            (true, _) => MappedLocalTime::Single(before),
            (false, true) => MappedLocalTime::Single(after),
            (false, false) => MappedLocalTime::None,
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> Local {
        self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Local {
        self.at(utc.and_utc().timestamp())
    }
}

/// The day an import is of, by the clock of the club it is for. While nobody has said where that is, it is the earliest day
/// it is anywhere, as for a question about no club in particular.
pub fn day_of_import(zone: &str, at: DateTime<Utc>) -> NaiveDate {
    zone.parse::<Zone>().map_or_else(|_| (at - chrono::Duration::hours(12)).date_naive(), |z| at.with_timezone(&z).date_naive())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> Zone {
        name.parse().unwrap()
    }

    fn shown(name: &str, moment: &str) -> String {
        moment.parse::<DateTime<Utc>>().unwrap().with_timezone(&zone(name)).format("%Y-%m-%dT%H:%M %:z").to_string()
    }

    fn told(name: &str, local: &str) -> MappedLocalTime<String> {
        zone(name).from_local_datetime(&local.parse().unwrap()).map(|t| t.to_utc().to_rfc3339())
    }

    #[test]
    fn the_file_is_whole() {
        let rules = rules();
        assert!(rules.release() >= "2026f", "{}", rules.release());
        assert!(rules.zones().count() > 590);
        assert!(rules.zones().all(|z| z.moments().windows(2).all(|m| m[1] - m[0] > 2 * DAY)), "two changes within two days");
    }

    #[test]
    fn what_changed_in_2026_is_known() {
        assert_eq!(shown("America/Winnipeg", "2027-01-15T18:00:00Z"), "2027-01-15T13:00 -05:00");
        assert_eq!(shown("America/Vancouver", "2027-01-15T18:00:00Z"), "2027-01-15T11:00 -07:00");
        assert_eq!(shown("Africa/Casablanca", "2027-01-15T18:00:00Z"), "2027-01-15T18:00 +00:00");
        assert_eq!(shown("America/New_York", "2027-01-15T18:00:00Z"), "2027-01-15T13:00 -05:00");
        assert_eq!(shown("Asia/Kathmandu", "2027-01-15T18:00:00Z"), "2027-01-15T23:45 +05:45");
    }

    #[test]
    fn what_harbor_went_by_before_is_known() {
        let at = |name: &str, moment: &str| {
            let (moments, offsets) = zone(name).before();
            assert_eq!(offsets.len(), moments.len() + 1);
            assert!(moments.is_sorted_by(|a, b| a < b), "{name}");
            let moment = moment.parse::<DateTime<Utc>>().unwrap().timestamp();
            offsets[moments.partition_point(|m| *m <= moment)] / 3600
        };
        assert_eq!((at("America/Vancouver", "2027-01-15T18:00:00Z"), at("America/Vancouver", "2027-07-15T18:00:00Z")), (-8, -7));
        assert_eq!((at("America/Winnipeg", "2027-01-15T18:00:00Z"), at("America/Winnipeg", "2031-01-15T18:00:00Z")), (-6, -5));
        assert_eq!((at("Africa/Casablanca", "2027-01-15T18:00:00Z"), at("Africa/Casablanca", "2027-02-15T18:00:00Z")), (1, 0));
        for name in ["America/New_York", "Europe/Madrid", "Australia/Sydney", "Asia/Tokyo"] {
            for month in ["2026-12", "2027-07", "2030-12", "2032-07"] {
                let moment = format!("{month}-15T18:00:00Z");
                let now = zone(name).offset_from_utc_datetime(&moment.parse::<DateTime<Utc>>().unwrap().naive_utc()).fix().local_minus_utc() / 3600;
                assert_eq!(at(name, &moment), now, "{name} {moment}");
            }
        }
        assert!(rules().zones().filter(|z| BEFORE.zones.contains_key(z.name())).count() > 590);
    }

    #[test]
    fn a_time_the_clock_skips_is_none_and_one_it_shows_twice_is_both() {
        let ny = "America/New_York";
        assert_eq!(told(ny, "2030-03-10T02:30:00"), MappedLocalTime::None);
        assert_eq!(told(ny, "2030-03-10T03:00:00"), MappedLocalTime::Single("2030-03-10T07:00:00+00:00".into()));
        let both = MappedLocalTime::Ambiguous("2030-11-03T05:30:00+00:00".into(), "2030-11-03T06:30:00+00:00".into());
        assert_eq!(told(ny, "2030-11-03T01:30:00"), both);
        assert_eq!(told(ny, "2030-11-03T02:00:00"), MappedLocalTime::Single("2030-11-03T07:00:00+00:00".into()));
        // A whole day was left out here.
        assert_eq!(told("Pacific/Apia", "2011-12-30T12:00:00"), MappedLocalTime::None);
        assert_eq!(told("Pacific/Apia", "2011-12-31T00:00:00"), MappedLocalTime::Single("2011-12-30T10:00:00+00:00".into()));
        assert_eq!(told("Pacific/Apia", "2011-12-29T23:59:00"), MappedLocalTime::Single("2011-12-30T09:59:00+00:00".into()));
    }

    #[test]
    fn a_moment_shown_and_told_again_is_the_same_moment() {
        for zone in rules().zones() {
            for m in zone.moments() {
                for near in [-3601, -1, 0, 1, 3601] {
                    let moment = DateTime::from_timestamp(m + near, 0).unwrap();
                    let back = zone.from_local_datetime(&moment.with_timezone(&zone).naive_local());
                    assert!(back.earliest().is_some_and(|t| t == moment) || back.latest().is_some_and(|t| t == moment), "{zone:?} {moment}");
                }
            }
        }
    }

    #[test]
    fn another_name_is_an_error() {
        for name in ["", "Nowhere", "america/new_york", "EST5", "UTC+1"] {
            assert_eq!(name.parse::<Zone>(), Err(Unknown(name.into())));
        }
        assert_eq!(zone("US/Eastern").moments(), zone("America/New_York").moments());
    }

    #[test]
    fn rules_that_cannot_be_right_are_not_read() {
        for text in [
            "",
            "A/B +0",
            "release 2030a\nA/B",
            "release 2030a\nA/B 5",
            "release 2030a\nA/B +5 2030-01-01T00:00",
            "release 2030a\nA/B +5 2030-01-02T00:00 +6 2030-01-01T00:00 +5",
            "release 2030a\nA/B +24",
            "release 2030a\nA/B = A/C",
        ] {
            assert!(Rules::read(text).is_err(), "{text}");
        }
        let rules = Rules::read("release 2030a\nA/B -0:44:30 2030-01-02T00:00:30 +5:30\nA/C = A/B\n").unwrap();
        let of: Vec<_> = rules.zones().map(|z| (z.name(), z.moments().to_vec(), z.offsets().to_vec())).collect();
        assert_eq!(of, [("A/B", vec![1_893_542_430], vec![-2670, 19_800]), ("A/C", vec![1_893_542_430], vec![-2670, 19_800])]);
    }

    #[test]
    fn an_import_without_a_zone_goes_by_the_earliest_day_anywhere() {
        let at = "2030-01-15T11:00:00Z".parse().unwrap();
        assert_eq!(day_of_import("", at).to_string(), "2030-01-14");
        assert_eq!(day_of_import("Pacific/Kiritimati", at).to_string(), "2030-01-16");
        assert_eq!(day_of_import("UTC", at).to_string(), "2030-01-15");
    }
}
