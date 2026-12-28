//! A first recipe for a database nobody wrote one for: their tables as they are, and what each column most likely is.

use std::fmt::Write;

use chrono::{NaiveTime, TimeZone};

use super::recipe::Engine;
use super::shape::moment;
use super::sql::Select;
use crate::bring::{self, FieldKind, Subject, Table};
use crate::zone::Zone;

#[derive(Debug, Clone)]
pub struct FoundColumn {
    pub name: String,
    /// The type, in the database's words.
    pub kind: String,
}

/// A table that was seen, with a few of its rows.
#[derive(Debug, Clone)]
pub struct Found {
    pub schema: String,
    pub table: String,
    pub columns: Vec<FoundColumn>,
    pub rows: Vec<Vec<String>>,
}

fn quoted(text: &str) -> String {
    toml::Value::String(text.into()).to_string()
}

/// Whether every one of these times is midnight in a zone, when they are written on a clock.
fn midnights(values: &[&str], clock: Zone, zone: Zone) -> bool {
    values.iter().all(|v| moment(v, Some(clock)).is_ok_and(|t| zone.from_utc_datetime(&t.naive_utc()).time() == NaiveTime::MIN))
}

/// Writes a recipe with the tables that look like members, memberships and the like. None when no table does.
/// `zone` is the one the club lives in, where a day begins at midnight.
pub fn propose(source: &str, engine: Engine, zone: Zone, found: &[Found]) -> Option<String> {
    let several = |f: &Found| found.iter().filter(|o| o.table == f.table).count() > 1;
    let plain = |t: &str| t.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' }).collect::<String>();
    let name = |f: &Found| if several(f) { plain(&format!("{}-{}", f.schema, f.table)) } else { plain(&f.table) };
    let sketches: Vec<_> = found
        .iter()
        .map(|f| {
            let rows = f.rows.iter().enumerate().map(|(n, r)| (n as u64 + 2, r.clone())).collect();
            bring::sketch(&Table { name: format!("{}.csv", name(f)), headings: f.columns.iter().map(|c| c.name.clone()).collect(), rows })
        })
        .collect();
    let guess = bring::guess(&sketches);
    let kept: Vec<_> = found.iter().zip(&guess.tables).filter(|(_, t)| t.subject != Subject::Ignore && !t.columns.is_empty()).collect();
    if kept.is_empty() {
        return None;
    }
    let utc = Zone::of_club("UTC");
    let word = if engine == Engine::Mysql { "mysql" } else { "postgres" };
    let mut out = format!(
        "# Written by Harbor from the names and a few rows of the tables. Read it line by line before you use it.\n\
         version = 1\nsource = {}\nengine = \"{word}\"\n\n\
         # Say here how Harbor sees when the data was last refreshed, if a table tells.\n\
         # [fresh]\n# select = \"SELECT max(...) FROM ...\"\n# at_most_minutes = 180\n",
        quoted(source)
    );
    for (f, t) in &kept {
        let used: Vec<&str> = f.columns.iter().filter(|c| t.columns.contains_key(&c.name)).map(|c| c.name.as_str()).collect();
        let select = Select::columns(engine, &f.schema, &f.table, &used, None).ok()?;
        let (mut days, mut clocks) = (Vec::new(), Vec::new());
        for (n, column) in f.columns.iter().enumerate().filter(|(_, c)| used.contains(&c.name.as_str())) {
            let kind = column.kind.to_lowercase();
            if !kind.starts_with("timestamp") && !kind.starts_with("datetime") {
                continue;
            }
            let values: Vec<&str> = f.rows.iter().filter_map(|r| r.get(n)).map(String::as_str).filter(|v| !v.is_empty()).collect();
            let field = t.columns.get(&column.name).and_then(|field| bring::field(t.subject, field));
            let day = field.is_some_and(|f| f.kind == FieldKind::Date && f.name != "written_at");
            let own = midnights(&values, zone, zone);
            let clock = if !own && midnights(&values, utc, zone) { utc } else { zone };
            let line = |clock: Zone| format!("{} = {}", quoted(&column.name), quoted(clock.name()));
            if day {
                days.push(line(zone));
            }
            if !kind.contains("with time zone") && !kind.contains("timestamptz") {
                clocks.push(line(clock));
            }
        }
        let _ = write!(out, "\n[tables.{}]\nselect = {}\n", quoted(&name(f)), quoted(select.sql()));
        if !days.is_empty() {
            let _ = writeln!(out, "# These are days. Each begins at midnight on this clock.\ndays = {{ {} }}", days.join(", "));
        }
        if !clocks.is_empty() {
            let _ = writeln!(out, "# These have no time zone. Harbor took them to be on this clock. Is that right?\nclocks = {{ {} }}", clocks.join(", "));
        }
        let left: Vec<&str> = f.columns.iter().filter(|c| !used.contains(&c.name.as_str())).map(|c| c.name.as_str()).collect();
        if !left.is_empty() {
            let _ = writeln!(out, "# Not used: {}", left.join(", ").replace(char::is_control, " "));
        }
    }
    let d = &guess.defaults;
    let _ = write!(
        out,
        "\n# What each column is. Leave this part out and Harbor asks you on the screen instead.\n\
         [match.defaults]\ntime_zone = {}\ncurrency = {}\n",
        quoted(zone.name()),
        quoted(&d.currency)
    );
    for (_, t) in &kept {
        let columns: Vec<_> = t.columns.iter().map(|(theirs, ours)| format!("{} = {}", quoted(theirs), quoted(ours))).collect();
        let subject = serde_json::to_value(t.subject).ok()?;
        let dates = serde_json::to_value(t.dates).ok()?;
        let _ = write!(out, "\n[[match.tables]]\nname = {}\nsubject = {subject}\ndates = {dates}\ncolumns = {{ {} }}\n", quoted(&t.name), columns.join(", "));
    }
    Some(out)
}
