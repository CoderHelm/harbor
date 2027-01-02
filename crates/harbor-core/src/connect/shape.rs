//! Rows as a database gives them, written the way the import format wants them.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone, Utc};

use super::recipe::{Clock, Pull};
use crate::format::Kind;
use crate::money;
use crate::shares::billed::NEVER;
use crate::zone::Zone;

struct Place {
    /// Where the column is in a row.
    at: usize,
    name: String,
    /// None for a column of a table that is matched later.
    kind: Option<Kind>,
}

/// Turns the rows of one SELECT into the rows of one file, one at a time.
pub struct Shape<'a> {
    pull: &'a Pull,
    /// The columns of the file, in the order they are written.
    places: Vec<Place>,
    row_zone: Option<usize>,
    pub rows: u64,
    /// Every column with numbers, added up as the database gave it.
    pub sums: Vec<(String, i128)>,
}

impl<'a> Shape<'a> {
    pub fn new(pull: &'a Pull, headings: &[String]) -> Result<Self, String> {
        let mut places = Vec::new();
        for (n, heading) in headings.iter().enumerate() {
            let name = heading.to_lowercase();
            if headings[..n].iter().any(|h| h.to_lowercase() == name) {
                return Err(format!("the column {name} is there twice"));
            }
            if name.starts_with('_') {
                continue;
            }
            let Some(spec) = pull.spec else {
                places.push(Place { at: n, name: heading.clone(), kind: None });
                continue;
            };
            let known = spec.columns.iter().find(|c| c.name == name);
            let known = known.ok_or_else(|| format!("{name} is not a column of {}.csv. Start its name with _ if the file does not need it", pull.name))?;
            places.push(Place { at: n, name, kind: Some(known.kind) });
        }
        let find = |name: &str| headings.iter().position(|h| h.eq_ignore_ascii_case(name));
        if let Some(lost) = pull.spec.iter().flat_map(|s| s.columns).find(|c| c.required && find(c.name).is_none()) {
            return Err(format!("the column {} is missing", lost.name));
        }
        let asked = pull.clocks.keys().chain(pull.days.keys()).chain(&pull.minor);
        if let Some(lost) = asked.into_iter().find(|c| find(c).is_none()) {
            return Err(format!("the recipe says how to read {lost}, but the SELECT does not give it"));
        }
        let row_zone = find("_zone");
        if row_zone.is_none() && pull.clocks.values().chain(pull.days.values()).any(|c| *c == Clock::Row) {
            return Err("a clock is said to be in the row, but there is no _zone column".into());
        }
        let sums = places.iter().filter(|p| matches!(p.kind, Some(Kind::Money | Kind::Count))).map(|p| (p.name.clone(), 0)).collect();
        Ok(Self { pull, places, row_zone, rows: 0, sums })
    }

    pub fn header(&self) -> Vec<&str> {
        self.places.iter().map(|p| p.name.as_str()).collect()
    }

    pub fn row(&mut self, cells: &[Option<&str>]) -> Result<Vec<String>, String> {
        self.rows += 1;
        let at = |n: usize| cells.get(n).copied().flatten().map(str::trim).unwrap_or_default();
        let zone = match self.row_zone.map(at) {
            None | Some("") => None,
            Some(name) => Some(name.parse::<Zone>().map_err(|_| self.wrong("_zone", "is not a time zone Harbor knows"))?),
        };
        let currency = self.places.iter().find(|p| p.kind == Some(Kind::Currency)).map(|p| at(p.at).to_uppercase()).unwrap_or_default();
        let mut out = Vec::with_capacity(self.places.len());
        for column in &self.places {
            let text = at(column.at);
            if text.is_empty() {
                out.push(String::new());
                continue;
            }
            let clock = |c: Option<&Clock>| match c {
                Some(Clock::Zone(tz)) => Ok(Some(*tz)),
                Some(Clock::Row) => zone.map(Some).ok_or("needs a zone in _zone, which is empty"),
                None => Ok(None),
            };
            let days = self.pull.days.get(&column.name);
            let clocks = self.pull.clocks.get(&column.name);
            let kind = match column.kind {
                Some(kind) => kind,
                // What a table of theirs holds is known only from what the recipe says about it.
                None if days.is_some() => Kind::Date,
                None if clocks.is_some() => Kind::Timestamp,
                None if told(text).is_ok_and(|t| !t.only_a_day) => {
                    return Err(self.wrong(&column.name, "is a time, and the recipe does not say in days or in clocks how to read it"));
                }
                None => {
                    out.push(text.into());
                    continue;
                }
            };
            let made = match kind {
                Kind::DateOrNever if text.eq_ignore_ascii_case(NEVER) => Ok(NEVER.into()),
                Kind::Date | Kind::DateOrNever => clock(days).and_then(|day| clock(clocks).and_then(|clock| date(text, day, clock))).map(|d| d.to_string()),
                Kind::Timestamp => clock(clocks).and_then(|clock| moment(text, clock)).map(|t| t.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
                Kind::Bool => Ok(match text {
                    "t" | "T" => "true".into(),
                    "f" | "F" => "false".into(),
                    other => other.into(),
                }),
                Kind::Money | Kind::Count => match exact(text) {
                    None => Err("is not an exact number"),
                    Some(value) => {
                        if let Some(sum) = self.sums.iter_mut().find(|s| s.0 == column.name) {
                            sum.1 = sum.1.checked_add(value).ok_or("the numbers are too large to add up")?;
                        }
                        if self.pull.minor.contains(&column.name) { whole(value).map(|m| money::format(m, &currency)) } else { Ok(text.into()) }
                    }
                },
                _ => Ok(text.into()),
            };
            out.push(made.map_err(|why| self.wrong(&column.name, why))?);
        }
        Ok(out)
    }

    fn wrong(&self, column: &str, why: &str) -> String {
        format!("row {}: {column} {why}", self.rows)
    }
}

const PLACES: usize = 6;

/// A number written out in full, in millionths. Never a rounded one.
pub fn exact(text: &str) -> Option<i128> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let part = part.trim_end_matches('0');
    if whole.is_empty() || !number(whole) || !number(part) || part.len() > PLACES {
        return None;
    }
    format!("{whole}{part:0<PLACES$}").parse::<i128>().ok().map(|n| sign * n)
}

fn whole(millionths: i128) -> Result<i64, &'static str> {
    let one = 10i128.pow(PLACES as u32);
    if millionths % one != 0 {
        return Err("should be whole cents");
    }
    i64::try_from(millionths / one).map_err(|_| "is too large")
}

struct Told {
    time: NaiveDateTime,
    offset: Option<i32>,
    only_a_day: bool,
}

fn told(text: &str) -> Result<Told, &'static str> {
    const WHY: &str = "is not a date or a time Harbor can read, such as 2030-01-15 14:00:00";
    let day = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| WHY);
    let Some((date, rest)) = text.split_once([' ', 'T']) else {
        return Ok(Told { time: day(text)?.and_time(NaiveTime::MIN), offset: None, only_a_day: true });
    };
    let cut = rest.find(['+', '-', 'Z', 'z']).unwrap_or(rest.len());
    let (clock, offset) = (rest[..cut].trim(), &rest[cut..]);
    let clock = NaiveTime::parse_from_str(clock, "%H:%M:%S%.f").or_else(|_| NaiveTime::parse_from_str(clock, "%H:%M")).map_err(|_| WHY)?;
    let offset = match offset {
        "" => None,
        "Z" | "z" => Some(0),
        _ => {
            let digits: String = offset[1..].chars().filter(|c| *c != ':').collect();
            if !matches!(digits.len(), 2 | 4 | 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(WHY);
            }
            let part = |n: usize| digits.get(n..n + 2).and_then(|p| p.parse::<i32>().ok()).unwrap_or(0);
            let seconds = part(0) * 3600 + part(2) * 60 + part(4);
            Some(if offset.starts_with('-') { -seconds } else { seconds })
        }
    };
    Ok(Told { time: day(date)?.and_time(clock), offset, only_a_day: false })
}

fn at(told: &Told, clock: Option<Zone>) -> Option<DateTime<Utc>> {
    if let Some(offset) = told.offset {
        return Some((told.time - Duration::seconds(offset.into())).and_utc());
    }
    let clock = clock?;
    // A clock that jumps forward skips an hour, and a time written in it means the hour after.
    let found = clock.from_local_datetime(&told.time).earliest().or_else(|| clock.from_local_datetime(&(told.time + Duration::hours(1))).earliest());
    found.map(|t| t.to_utc())
}

/// A point in time. One without a zone needs to be told whose clock it is on.
pub fn moment(text: &str, clock: Option<Zone>) -> Result<DateTime<Utc>, &'static str> {
    let told = told(text)?;
    at(&told, clock).ok_or("has no time zone, and the recipe does not say in clocks which one it is")
}

/// A day. One stored as a time is the day it was on the clock where it began at midnight.
fn date(text: &str, day: Option<Zone>, clock: Option<Zone>) -> Result<NaiveDate, &'static str> {
    let told = told(text)?;
    if told.only_a_day {
        return Ok(told.time.date());
    }
    let day = day.ok_or("is a time and not a day, and the recipe does not say in days on which clock the day begins")?;
    let moment = at(&told, clock.or(Some(day))).ok_or("is a time that never was")?;
    Ok(day.from_utc_datetime(&moment.naive_utc()).date_naive())
}
