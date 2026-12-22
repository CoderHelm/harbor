//! Reading spreadsheets as people really have them: any separator, old encodings,
//! titles above the headings, several sheets in one file.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use calamine::{Data, Reader};
use serde::{Deserialize, Serialize};

use super::DateOrder;
use super::fields::plain;
use crate::check::{Folder, Unreadable, holds_card_number};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub headings: Vec<String>,
    /// Each row with its line in the file.
    pub rows: Vec<(u64, Vec<String>)>,
}

/// What is kept of a table to show it on screen and to try a recipe on.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Sketch {
    pub name: String,
    pub rows: usize,
    pub columns: Vec<SketchColumn>,
    pub head: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SketchColumn {
    pub heading: String,
    pub filled: usize,
    /// Every value and how often it is used, for a column with only a few.
    pub few: Vec<(String, usize)>,
    /// The order its dates are in, when the values prove it.
    pub dates: Option<DateOrder>,
}

const HEAD: usize = 30;
const FEW: usize = 40;

pub fn read(folder: &Folder) -> Result<Vec<Table>, Unreadable> {
    let mut out = Vec::new();
    for (name, bytes) in folder {
        let ending = name.rsplit_once('.').map(|e| e.1.to_lowercase()).unwrap_or_default();
        match ending.as_str() {
            "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" => sheets(name, bytes, &mut out)?,
            "csv" | "txt" | "tsv" => out.extend(shape(name.clone(), separated(name, bytes)?)),
            _ => {}
        }
    }
    if out.is_empty() {
        return Err(Unreadable("There is no spreadsheet with rows in these files. Export your members as CSV or Excel and send that.".into()));
    }
    Ok(out)
}

fn sheets(name: &str, bytes: &[u8], out: &mut Vec<Table>) -> Result<(), Unreadable> {
    let bad = || Unreadable(format!("{name} could not be opened. If it has a password, save a copy without one, or save it as CSV."));
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| bad())?;
    let names = book.sheet_names().to_vec();
    for sheet in &names {
        let range = book.worksheet_range(sheet).map_err(|_| bad())?;
        let first = range.start().map_or(0, |s| s.0) as u64 + 1;
        let rows = range.rows().enumerate().map(|(n, r)| (first + n as u64, r.iter().map(cell).collect())).collect();
        out.extend(shape(if names.len() == 1 { name.to_string() } else { format!("{name}, {sheet}") }, rows));
    }
    Ok(())
}

fn cell(data: &Data) -> String {
    match data {
        Data::Empty | Data::Error(_) => String::new(),
        // Excel keeps every number as a float. A member number is not 1042.0
        Data::Float(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{n:.0}"),
        Data::DateTime(d) => d
            .as_datetime()
            .map(|t| if t.time() == chrono::NaiveTime::MIN { t.date().to_string() } else { t.format("%Y-%m-%dT%H:%M:%S").to_string() })
            .unwrap_or_default(),
        other => other.to_string().trim().to_string(),
    }
}

/// Text in the encodings exports are really in.
fn text(bytes: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|b| of(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    if bytes.starts_with(&[0xff, 0xfe]) {
        return wide(u16::from_le_bytes);
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        return wide(u16::from_be_bytes);
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if let Ok(t) = std::str::from_utf8(bytes) {
        return t.to_string();
    }
    // Windows-1252, what older programs on Windows write.
    const HIGH: [char; 32] = [
        '€', ' ', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', ' ', 'Ž', ' ', ' ', '‘', '’', '“', '”', '•', '\u{2013}', '\u{2014}', '˜', '™', 'š',
        '›', 'œ', ' ', 'ž', 'Ÿ',
    ];
    bytes.iter().map(|b| if (0x80..0xa0).contains(b) { HIGH[usize::from(b - 0x80)] } else { char::from(*b) }).collect()
}

/// The line where a quotation mark opens and is not closed as it should be, when that takes
/// the lines after it into the same value. Everybody on them would be lost.
fn swallowed(text: &str, by: char) -> Option<u64> {
    let (mut line, mut opened, mut fresh) = (1, None, true);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            line += 1;
        }
        match opened {
            None => {
                if c == '"' && fresh {
                    opened = Some(line);
                }
                fresh = c == by || c == '\n';
            }
            Some(at) if c == '"' => match chars.peek() {
                Some('"') => {
                    chars.next();
                }
                Some(n) if *n != by && *n != '\n' => {
                    if line > at {
                        return Some(at);
                    }
                    (opened, fresh) = (None, false);
                }
                _ => (opened, fresh) = (None, false),
            },
            Some(_) => {}
        }
    }
    opened.filter(|at| line > *at)
}

fn separated(name: &str, bytes: &[u8]) -> Result<Vec<(u64, Vec<String>)>, Unreadable> {
    let text = text(bytes).replace("\r\n", "\n").replace('\r', "\n");
    let start: Vec<&str> = text.lines().take(20).collect();
    let used = |c: char| start.iter().map(|l| l.matches(c).count()).max().unwrap_or(0);
    let by = [',', ';', '\t', '|'].into_iter().rev().max_by_key(|c| used(*c)).unwrap_or(',');
    if let Some(line) = swallowed(&text, by) {
        return Err(Unreadable(format!(
            "{name} has a quotation mark in line {line} that is never closed, so the lines after it cannot be told apart. Correct that line and send the file again."
        )));
    }
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter(by as u8).from_reader(text.as_bytes());
    Ok(reader.records().filter_map(Result::ok).map(|r| (r.position().map_or(0, |p| p.line()), r.iter().map(|v| v.trim().to_string()).collect())).collect())
}

/// Finds the heading row, which often sits under a title and a date.
fn shape(name: String, mut rows: Vec<(u64, Vec<String>)>) -> Option<Table> {
    let filled = |r: &[String]| r.iter().filter(|v| !v.is_empty()).count();
    rows.retain(|r| filled(&r.1) > 0);
    let most = rows.iter().take(20).map(|r| filled(&r.1)).max()?;
    let at = rows.iter().take(20).position(|r| filled(&r.1) * 10 >= most * 6 && !r.1.iter().any(|v| v.parse::<f64>().is_ok()))?;
    let mut rows = rows.split_off(at).into_iter();
    let (_, first) = rows.next()?;
    let mut headings: Vec<String> = Vec::new();
    for (n, h) in first.into_iter().enumerate() {
        let h = if h.is_empty() { format!("Column {}", n + 1) } else { h.split_whitespace().collect::<Vec<_>>().join(" ") };
        let mut own = h.clone();
        let mut times = 1;
        while headings.contains(&own) {
            times += 1;
            own = format!("{h} ({times})");
        }
        headings.push(own);
    }
    let wide = headings.len();
    let rows: Vec<_> = rows
        .map(|(line, mut r)| {
            r.resize(wide, String::new());
            (line, r)
        })
        .collect();
    (!rows.is_empty()).then_some(Table { name, headings, rows })
}

/// Never shown and never kept, whatever is in them.
fn secret(heading: &str) -> bool {
    let h = plain(heading);
    ["password", "ssn", "social security", "cvv", "cvc", "pin", "card pan", "routing", "bank account", "credit card"]
        .iter()
        .any(|w| format!(" {h} ").contains(&format!(" {w} ")))
}

fn shown(value: &str, secret: bool) -> String {
    if value.is_empty() {
        String::new()
    } else if secret || holds_card_number(value) {
        "hidden".into()
    } else if value.chars().count() > 200 {
        value.chars().take(200).collect()
    } else {
        value.into()
    }
}

/// Day and month of a date written with numbers, in the order they stand.
pub(super) fn parts(value: &str) -> Option<(u32, u32)> {
    let mut p = value.split_whitespace().next()?.split(['/', '-', '.']);
    let (a, b, c) = (p.next()?, p.next()?, p.next()?);
    let short = |s: &str| (1..=2).contains(&s.len()).then(|| s.parse::<u32>().ok()).flatten();
    (c.len() >= 2 && c.bytes().all(|b| b.is_ascii_digit())).then_some((short(a)?, short(b)?))
}

pub fn sketch(table: &Table) -> Sketch {
    let columns = table
        .headings
        .iter()
        .enumerate()
        .map(|(n, heading)| {
            let secret = secret(heading);
            let mut filled = 0;
            let mut few: HashMap<&str, usize> = HashMap::new();
            let mut many = secret;
            let (mut day, mut month) = (false, false);
            for (_, row) in &table.rows {
                let v = row[n].as_str();
                if v.is_empty() {
                    continue;
                }
                filled += 1;
                if !many {
                    *few.entry(v).or_default() += 1;
                    many = few.len() > FEW;
                }
                if let Some((a, b)) = parts(v) {
                    day |= a > 12 && b <= 12;
                    month |= b > 12 && a <= 12;
                }
            }
            let mut few: Vec<(String, usize)> = if many { Vec::new() } else { few.into_iter().map(|(v, n)| (shown(v, false), n)).collect() };
            few.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let dates = match (day, month) {
                (true, false) => Some(DateOrder::DayFirst),
                (false, true) => Some(DateOrder::MonthFirst),
                _ => None,
            };
            SketchColumn { heading: heading.clone(), filled, few, dates }
        })
        .collect();
    let hidden: HashSet<usize> = table.headings.iter().enumerate().filter(|h| secret(h.1)).map(|h| h.0).collect();
    let head = table.rows.iter().take(HEAD).map(|(_, r)| r.iter().enumerate().map(|(n, v)| shown(v, hidden.contains(&n))).collect()).collect();
    Sketch { name: table.name.clone(), rows: table.rows.len(), columns, head }
}
