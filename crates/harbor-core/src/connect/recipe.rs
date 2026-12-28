//! A recipe: how one system's database becomes files in the import format.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::sql::Select;
use crate::bring::{self, Defaults, TableRecipe};
use crate::format::{self, FILES, File, Kind};
use crate::zone::Zone;

pub const VERSION: u32 = 1;
const MOST_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = SourceEngine)]
pub enum Engine {
    /// PostgreSQL and every database that speaks its language.
    Postgres,
    /// MySQL and MariaDB.
    Mysql,
}

/// Which clock a time is read on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    Zone(Zone),
    /// The zone in the `_zone` column of the same row.
    Row,
}

#[derive(Debug, Clone)]
pub struct Pull {
    /// The file it becomes, without `.csv`.
    pub name: String,
    /// What the import format says about the file. None for a table of theirs that is matched later.
    pub spec: Option<&'static File>,
    pub select: Select,
    /// The clock of a time that is stored without one.
    pub clocks: BTreeMap<String, Clock>,
    /// The clock on which a day that is stored as a time begins at midnight.
    pub days: BTreeMap<String, Clock>,
    /// Columns that hold whole cents.
    pub minor: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Fresh {
    pub select: Select,
    pub clock: Option<Zone>,
    pub at_most: Duration,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub file: String,
    /// The column that is added up. The rows are counted when there is none.
    pub sum: Option<String>,
    pub select: Select,
}

#[derive(Debug, Clone)]
pub struct Recipe {
    pub source: String,
    pub engine: Engine,
    pub look_back: Duration,
    pub fresh: Option<Fresh>,
    /// In loading order.
    pub files: Vec<Pull>,
    /// What each column of their tables is. When it is missing, Harbor asks a person.
    pub matching: Option<bring::Recipe>,
    pub checks: Vec<Check>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    version: u32,
    source: String,
    engine: Engine,
    #[serde(default = "a_day")]
    look_back_minutes: u32,
    fresh: Option<WrittenFresh>,
    #[serde(default)]
    files: BTreeMap<String, WrittenPull>,
    #[serde(default)]
    tables: BTreeMap<String, WrittenPull>,
    #[serde(rename = "match")]
    matching: Option<WrittenMatch>,
    #[serde(default)]
    checks: Vec<WrittenCheck>,
}

fn a_day() -> u32 {
    24 * 60
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenFresh {
    select: String,
    clock: Option<String>,
    at_most_minutes: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenPull {
    select: String,
    #[serde(default)]
    clocks: BTreeMap<String, String>,
    #[serde(default)]
    days: BTreeMap<String, String>,
    #[serde(default)]
    minor: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenMatch {
    #[serde(default)]
    defaults: Defaults,
    tables: Vec<TableRecipe>,
    #[serde(default)]
    values: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenCheck {
    file: String,
    sum: Option<String>,
    select: String,
}

fn zone(at: &str, name: &str) -> Result<Zone, String> {
    name.parse().map_err(|_| format!("{at}: {name} is not a time zone Harbor knows, such as America/New_York or UTC."))
}

fn clocks(at: &str, told: BTreeMap<String, String>, fits: impl Fn(&str) -> bool) -> Result<BTreeMap<String, Clock>, String> {
    told.into_iter()
        .map(|(column, name)| {
            if !fits(&column) {
                return Err(format!("{at}: {column} is not a column of this file that can have one."));
            }
            let clock = if name == "row" { Clock::Row } else { Clock::Zone(zone(at, &name)?) };
            Ok((column, clock))
        })
        .collect()
}

impl Recipe {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("This file is too large to be a recipe.".into());
        }
        let w: Written = toml::from_str(text).map_err(|e| format!("The recipe could not be read. {}", e.to_string().trim()))?;
        if w.version != VERSION {
            return Err(format!("This recipe is written for version {}, and this Harbor reads version {VERSION}.", w.version));
        }
        let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if w.source.is_empty() || w.source.len() > 60 || w.source == format::HARBOR_SOURCE || !w.source.bytes().all(plain) {
            return Err("source: use a short name for the system: small letters, digits and hyphens.".into());
        }
        let select = |at: &str, sql: &str| Select::parse(sql, w.engine).map_err(|e| format!("{at}: the SELECT {e}."));
        let mut files = Vec::new();
        for (name, pull) in w.files {
            let at = format!("files.{name}");
            let spec = format::file(&name).ok_or_else(|| {
                let known: Vec<_> = FILES.iter().map(|f| f.name).collect();
                format!("{at}: there is no such file in the import format. There are {}.", known.join(", "))
            })?;
            let kind = |column: &str| spec.columns.iter().find(|c| c.name == column).map(|c| c.kind);
            let timed = |c: &str| c == "_changed" || matches!(kind(c), Some(Kind::Date | Kind::DateOrNever | Kind::Timestamp));
            if let Some(odd) = pull.minor.iter().find(|c| kind(c) != Some(Kind::Money)) {
                return Err(format!("{at}.minor: {odd} is not an amount in this file."));
            }
            files.push(Pull {
                name,
                spec: Some(spec),
                select: select(&at, &pull.select)?,
                clocks: clocks(&format!("{at}.clocks"), pull.clocks, timed)?,
                days: clocks(&format!("{at}.days"), pull.days, |c| matches!(kind(c), Some(Kind::Date | Kind::DateOrNever)))?,
                minor: pull.minor,
            });
        }
        files.sort_by_key(|p| FILES.iter().position(|f| f.name == p.name));
        if !files.is_empty() && !w.tables.is_empty() {
            return Err("tables: a recipe gives files in Harbor's format or tables as they are, and not both.".into());
        }
        for (name, pull) in w.tables {
            let at = format!("tables.{name}");
            if name.is_empty() || name.len() > 100 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                return Err(format!("{at}: use letters, digits, _ and - in the name of a table."));
            }
            if !pull.minor.is_empty() {
                return Err(format!("{at}.minor: a table has no known amounts. Divide by 100 in the SELECT."));
            }
            files.push(Pull {
                select: select(&at, &pull.select)?,
                clocks: clocks(&format!("{at}.clocks"), pull.clocks, |_| true)?,
                days: clocks(&format!("{at}.days"), pull.days, |_| true)?,
                minor: pull.minor,
                name,
                spec: None,
            });
        }
        if files.is_empty() {
            return Err("files: a recipe needs at least one file.".into());
        }
        let matching = w.matching.map(|m| bring::Recipe { source: w.source.clone(), defaults: m.defaults, tables: m.tables, values: m.values });
        let named = |t: &TableRecipe| files.iter().any(|f| f.spec.is_none() && t.name.strip_suffix(".csv") == Some(f.name.as_str()));
        if let Some(lost) = matching.iter().flat_map(|m| &m.tables).find(|t| !named(t)) {
            return Err(format!("match: {} is not one of the tables. Write the name of the table and .csv.", lost.name));
        }
        let fresh = match w.fresh {
            None => None,
            Some(f) => Some(Fresh {
                select: select("fresh", &f.select)?,
                clock: f.clock.map(|c| zone("fresh.clock", &c)).transpose()?,
                at_most: Duration::minutes(f.at_most_minutes.into()),
            }),
        };
        let mut checks = Vec::new();
        for c in w.checks {
            let at = format!("checks for {}", c.file);
            let pull = files.iter().find(|p| p.name == c.file).ok_or_else(|| format!("{at}: this recipe does not read that file."))?;
            let summed = |s: &String| pull.spec.is_some_and(|f| f.columns.iter().any(|c| c.name == s && matches!(c.kind, Kind::Money | Kind::Count)));
            if c.sum.as_ref().is_some_and(|s| !summed(s)) {
                return Err(format!("{at}: sum has to be a column with amounts or numbers."));
            }
            checks.push(Check { select: select(&at, &c.select)?, file: c.file, sum: c.sum });
        }
        Ok(Self { source: w.source, engine: w.engine, look_back: Duration::minutes(w.look_back_minutes.into()), fresh, files, matching, checks })
    }
}

impl Pull {
    /// From when to read, on the clock `_changed` is kept in, so that nothing falls between two reads.
    pub fn since(&self, last: DateTime<Utc>, look_back: Duration) -> NaiveDateTime {
        let from = last - look_back;
        match self.clocks.get("_changed") {
            Some(Clock::Zone(tz)) => tz.from_utc_datetime(&from.naive_utc()).naive_local(),
            _ => from.naive_utc(),
        }
    }
}
