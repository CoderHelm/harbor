//! Reads an import folder and finds every problem in it, without a database.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::format::{self, Column, FILES, File, Kind};
use crate::money;
use crate::shares::billed::{NEVER, Never};
use crate::shares::{self, Again, Listed, Owing, Seen, Time, Told, Unbilled, Unsettled};

/// The files of a folder or a zip, by file name.
pub type Folder = BTreeMap<String, Vec<u8>>;
/// Ids already loaded from this source, by file. A row may point at them.
pub type Known = HashMap<String, HashSet<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The row is not loaded.
    Refused,
    /// The row is loaded, and this is worth knowing.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub severity: Severity,
    pub file: String,
    /// The line in the file. Empty when the problem is the file itself.
    pub line: Option<u64>,
    pub old_id: Option<String>,
    pub column: Option<String>,
    pub message: String,
    /// The same sentence for every row with this mistake, when `message` names a value of its own.
    pub kind: Option<String>,
    /// The value that `message` names.
    pub value: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub line: u64,
    pub id: String,
    /// Checked and tidied values by column. Money is in the smallest unit.
    pub values: Map<String, Value>,
}

impl Row {
    pub fn text(&self, column: &str) -> Option<&str> {
        self.values.get(column).and_then(Value::as_str)
    }

    /// A fingerprint of the content, to tell whether a later import changed it.
    pub fn fingerprint(&self) -> String {
        // The map is sorted by key, so column order in the file does not matter.
        let mut hash = Sha256::new();
        for (key, value) in &self.values {
            if !value.is_null() {
                hash.update(format!("{}={}\n", key, value));
            }
        }
        hex::encode(hash.finalize())
    }
}

#[derive(Debug, Clone)]
pub struct CheckedFile {
    pub spec: &'static File,
    pub rows: Vec<Row>,
    /// Rows in the file, refused ones included.
    pub total: usize,
}

#[derive(Debug, Clone)]
pub struct Checked {
    pub source: String,
    pub files: Vec<CheckedFile>,
    pub problems: Vec<Problem>,
    /// Memberships that nobody would bill, because who pays for them does not add up or what was billed is not known.
    pub unsettled: Vec<Unsettled>,
    /// Memberships that began long ago and were never billed, for a person to look at.
    pub never_billed: Vec<Never>,
    /// Memberships somebody pays for that were refused, those above among them.
    pub unbilled: Vec<Unbilled>,
    /// Refused rows of balances.csv, unless they say that nothing is owed.
    pub owing: Vec<Owing>,
    /// Memberships that others pay a part of by earlier files, about which these say nothing. Their parts stay.
    pub as_is: HashSet<String>,
    /// The same where no file ever said it, because somebody shared the bill in Harbor.
    pub shared_here: HashSet<String>,
    /// What the files say about shared bills.
    pub shares: Told,
    /// Refused rows whose columns could be read, by file, with the ids they point at as written.
    pub refused_rows: Vec<(&'static str, Row)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileSummary {
    pub file: String,
    pub rows: usize,
    pub accepted: usize,
    pub refused: usize,
    pub warnings: usize,
}

impl Checked {
    pub fn summary(&self) -> Vec<FileSummary> {
        self.files
            .iter()
            .map(|f| FileSummary {
                file: f.spec.name.into(),
                rows: f.total,
                accepted: f.rows.len(),
                refused: f.total - f.rows.len(),
                warnings: self.problems.iter().filter(|p| p.severity == Severity::Warning && p.file == f.spec.name).count(),
            })
            .collect()
    }

    pub fn refused(&self) -> usize {
        self.files.iter().map(|f| f.total - f.rows.len()).sum()
    }
}

/// The folder as a whole cannot be read. Nothing in it was checked.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{0}")]
pub struct Unreadable(pub String);

#[derive(Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    source: String,
}

pub fn source_name(folder: &Folder) -> Result<String, Unreadable> {
    let bad = |m: String| Err(Unreadable(m));
    let Some(bytes) = folder.get(format::MANIFEST) else {
        return bad("There is no harbor.json. It names the format and the system the data is from.".into());
    };
    let m: Manifest = serde_json::from_slice(bytes).map_err(|e| Unreadable(format!("harbor.json could not be read: {e}.")))?;
    if m.format != format::FORMAT {
        return bad(format!("harbor.json has the format \"{}\". It should be \"{}\".", m.format, format::FORMAT));
    }
    if m.version != format::VERSION {
        return bad(format!("This folder uses version {} of the format. This Harbor reads version {}.", m.version, format::VERSION));
    }
    let ok = !m.source.is_empty() && m.source.len() <= 60 && m.source.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !ok {
        return bad("The source in harbor.json should be a short name in lower case letters, digits and dashes.".into());
    }
    Ok(m.source)
}

/// The key in `Known` for ways to pay that were removed in Harbor. None of them is the one to charge, whatever a file says.
pub const REMOVED: &str = "payment_methods removed";

pub fn check(folder: &Folder, known: &Known) -> Result<Checked, Unreadable> {
    let source = source_name(folder)?;
    let mut problems = Vec::new();
    for name in folder.keys() {
        let expected = name == format::MANIFEST || name.strip_suffix(".csv").is_some_and(|n| format::file(n).is_some());
        if !expected {
            problems.push(Problem {
                severity: Severity::Warning,
                file: name.clone(),
                line: None,
                old_id: None,
                column: None,
                message: "This file is not part of the format and was ignored.".into(),
                kind: None,
                value: None,
            });
        }
    }

    let mut accepted: HashMap<&'static str, HashSet<String>> = HashMap::new();
    let mut files = Vec::new();
    let own = source == format::HARBOR_SOURCE;
    let mut seen = Seen::default();
    let mut refused_rows = Vec::new();
    for spec in FILES {
        let Some(bytes) = folder.get(&format!("{}.csv", spec.name)) else { continue };
        let mut reader =
            FileCheck { spec, own, accepted: &accepted, known, problems: &mut problems, seen: &mut seen, doubled: Vec::new(), refused: Vec::new() };
        let checked = reader.read(bytes);
        refused_rows.extend(reader.refused.drain(..).map(|r| (spec.name, r)));
        accepted.insert(spec.name, checked.rows.iter().map(|r| r.id.clone()).collect());
        files.push(checked);
    }
    if files.is_empty() {
        return Err(Unreadable("There are no data files in this folder. Start with clubs.csv and people.csv.".into()));
    }
    if let Some(f) = files.iter().find(|f| f.spec.name == "companies") {
        shares::alike(&f.rows, &mut problems);
    }
    let (mut unsettled, never_billed) = shares::billed::settle(&mut files, &mut seen, known, own, &mut problems);
    let (unclear, unbilled, [as_is, shared_here]) = shares::settle(&mut files, &mut seen, known, own, &mut problems);
    unsettled.extend(unclear);
    shares::hints(&files, &seen, known, own, &mut problems);
    refused_rows.append(&mut seen.dropped);
    let shares = shares::told(&files, known, own, &mut problems);
    Ok(Checked { source, files, problems, unsettled, never_billed, unbilled, owing: seen.owing, as_is, shared_here, shares, refused_rows })
}

struct FileCheck<'a> {
    spec: &'static File,
    /// The folder is one of Harbor's own exports, whose ids are kept.
    own: bool,
    accepted: &'a HashMap<&'static str, HashSet<String>>,
    known: &'a Known,
    problems: &'a mut Vec<Problem>,
    seen: &'a mut Seen,
    /// Lines about one thing that do not agree: the first, and the one that says otherwise.
    doubled: Vec<(u64, u64)>,
    refused: Vec<Row>,
}

/// Files where the first of two rows about one thing is no better than the second. Loading either
/// would be a guess about somebody's money.
const NEVER_GUESSED: &[&str] = &["payment_methods", "balances", "payments", "invoices", "price_changes", "freezes"];

/// What is wrong with a value: the column and a sentence that follows its name.
type Wrong = (&'static str, Said);

/// A sentence, and how it goes for every row alike when it names a value of this one.
struct Said {
    text: String,
    alike: Option<(String, String)>,
}

impl From<String> for Said {
    fn from(text: String) -> Self {
        Said { text, alike: None }
    }
}

impl From<&str> for Said {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

/// `{}` in the sentence stands for the value.
fn said(sentence: &str, value: impl ToString, alike: &str) -> Said {
    let value = value.to_string();
    Said { text: sentence.replacen("{}", &value, 1), alike: Some((alike.into(), value)) }
}

impl FileCheck<'_> {
    fn report(&mut self, severity: Severity, line: Option<u64>, id: Option<&str>, column: Option<&str>, message: impl Into<Said>) {
        let Said { text: message, alike } = message.into();
        let (kind, value) = alike.unzip();
        let (file, old_id, column) = (self.spec.name.into(), id.map(Into::into), column.map(Into::into));
        self.problems.push(Problem { severity, file, line, old_id, column, message, kind, value });
    }

    fn read(&mut self, bytes: &[u8]) -> CheckedFile {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut out = CheckedFile { spec: self.spec, rows: Vec::new(), total: 0 };
        let mut csv = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
        let headers: Vec<String> = match csv.headers() {
            Ok(h) => h.iter().map(|h| h.trim().to_lowercase()).collect(),
            Err(_) => {
                self.report(Severity::Refused, Some(1), None, None, "The heading row could not be read. Save the file as CSV in UTF-8.");
                Vec::new()
            }
        };
        let mut usable = !headers.is_empty();
        for (n, name) in headers.iter().enumerate() {
            if headers[..n].contains(name) {
                self.report(Severity::Refused, Some(1), None, Some(name), format!("The column {name} appears twice."));
                usable = false;
            } else if !self.spec.columns.iter().any(|c| c.name == name) {
                self.report(Severity::Warning, Some(1), None, Some(name), format!("The column \"{name}\" is not part of the format and was ignored."));
            }
        }
        for c in self.spec.columns.iter().filter(|c| c.required) {
            if !headers.is_empty() && !headers.iter().any(|h| h == c.name) {
                self.report(Severity::Refused, Some(1), None, Some(c.name), format!("The column {} is missing, so no row in this file can be loaded.", c.name));
                usable = false;
            }
        }

        let places: Vec<(usize, &'static Column)> =
            headers.iter().enumerate().filter_map(|(n, h)| self.spec.columns.iter().find(|c| c.name == h).map(|c| (n, c))).collect();
        let mut seen = HashMap::new();
        let mut once = HashMap::new();
        let mut record = csv::ByteRecord::new();
        loop {
            match csv.read_byte_record(&mut record) {
                Ok(false) => break,
                Ok(true) => {}
                Err(e) => {
                    self.seen.unreadable |= self.spec.name == "membership_payers";
                    let line = e.position().map(|p| p.line());
                    match self.spec.name {
                        "memberships" => self.seen.broken.push(Unbilled { lines: line.into_iter().collect(), ..Unbilled::default() }),
                        "balances" => self.seen.owing.push(Owing { line: line.unwrap_or_default(), ..Owing::default() }),
                        _ => {}
                    }
                    self.report(Severity::Refused, line, None, None, "The file could not be read past this line.");
                    break;
                }
            }
            if record.iter().all(|v| v.trim_ascii().is_empty()) {
                continue;
            }
            out.total += 1;
            let line = record.position().map_or(0, |p| p.line());
            if !usable {
                self.seen.unreadable |= self.spec.name == "membership_payers";
                self.remember(line, "", None);
                continue;
            }
            if let Some(row) = self.row(line, &headers, &places, &record, &mut seen, &mut once) {
                out.rows.push(row);
            }
        }
        if NEVER_GUESSED.contains(&self.spec.name) {
            self.neither(&mut out.rows);
        }
        if self.spec.name == "payment_methods" {
            self.defaults(&mut out.rows);
        }
        out
    }

    /// Takes back the first of two rows about one thing. The second is refused already.
    fn neither(&mut self, rows: &mut Vec<Row>) {
        let doubled: BTreeMap<u64, u64> = self.doubled.drain(..).rev().collect();
        let (kept, back) = rows.drain(..).partition(|r| !doubled.contains_key(&r.line));
        *rows = kept;
        for row in back {
            let message = said(
                "Line {} is about the same and does not agree, so neither is loaded. Keep the one that is right.",
                doubled[&row.line],
                "Another line is about the same and does not agree, so neither is loaded. Keep the one that is right.",
            );
            self.report(Severity::Refused, Some(row.line), Some(&row.id), None, message);
            if self.spec.name == "balances" {
                let amount = money::format(row.values["amount"].as_i64().unwrap_or_default(), row.text("currency").unwrap_or_default());
                let texts = self.spec.columns.iter().filter_map(|c| Some((c.name, row.text(c.name)?)));
                let raw = texts.chain([("amount", amount.as_str())]).collect();
                self.remember(row.line, &row.id, Some(&raw));
            }
            self.refused.push(row);
        }
    }

    /// Two defaults for one payer would mean guessing whom to charge, so neither stays one.
    fn defaults(&mut self, rows: &mut [Row]) {
        let key = |r: &Row| ["payer_person_id", "payer_company_id", "club_id"].map(|c| r.text(c).unwrap_or_default().to_string());
        let removed = self.known.get(REMOVED);
        let usual = |r: &Row| r.values["is_default"] == json!(true) && r.text("ended_on").is_none() && removed.is_none_or(|ids| !ids.contains(&r.id));
        let mut marked: HashMap<[String; 3], usize> = HashMap::new();
        rows.iter().filter(|r| usual(r)).for_each(|r| *marked.entry(key(r)).or_default() += 1);
        for row in rows.iter_mut().filter(|r| usual(r) && marked[&key(r)] > 1) {
            row.values.insert("is_default".into(), json!(false));
            row.values.insert("said_default".into(), json!(true));
            let message = "Several ways to pay are marked as the default of this payer at this club, so none of them is. Choose one before the switch.";
            self.report(Severity::Warning, Some(row.line), Some(&row.id), Some("is_default"), message);
        }
    }

    fn row(
        &mut self,
        line: u64,
        headers: &[String],
        places: &[(usize, &'static Column)],
        record: &csv::ByteRecord,
        seen: &mut HashMap<String, u64>,
        once: &mut HashMap<String, u64>,
    ) -> Option<Row> {
        let mut raw: HashMap<&'static str, &str> = HashMap::new();
        let mut wrong: Vec<Wrong> = Vec::new();
        for (n, c) in places {
            match std::str::from_utf8(record.get(*n).unwrap_or_default()) {
                Ok(v) => {
                    raw.insert(c.name, v.trim());
                }
                Err(_) => wrong.push((c.name, "is not UTF-8 text. Save the file as CSV in UTF-8".into())),
            }
        }
        let id = raw.get("id").copied().unwrap_or_default().to_string();
        if record.len() != headers.len() {
            // Nobody can say which membership such a row is about.
            self.seen.unreadable |= self.spec.name == "membership_payers";
            self.remember(line, &id, None);
            self.report(
                Severity::Refused,
                Some(line),
                Some(&id).filter(|i| !i.is_empty()).map(|i| i.as_str()),
                None,
                said(
                    &format!("This line has {{}} values and the heading has {}. A value with a comma in it needs quotes.", headers.len()),
                    record.len(),
                    "This line does not have as many values as the heading. A value with a comma in it needs quotes.",
                ),
            );
            return None;
        }

        let mut values = Map::new();
        for c in self.spec.columns {
            let text = raw.get(c.name).copied().unwrap_or_default();
            if text.is_empty() {
                if c.required && !wrong.iter().any(|w| w.0 == c.name) {
                    wrong.push((c.name, "is empty".into()));
                }
                values.insert(c.name.into(), Value::Null);
                continue;
            }
            match self.value(c, text, &raw) {
                Ok(v) => {
                    values.insert(c.name.into(), v);
                }
                Err(m) => wrong.push((c.name, m)),
            }
        }
        if self.own && !id.is_empty() && !is_uuid(&id) {
            wrong.push(("id", "is not an id Harbor made. Use another source name in harbor.json for data from elsewhere".into()));
        }
        if !id.is_empty() {
            let earlier = *seen.entry(id.clone()).or_insert(line);
            if earlier != line {
                if self.spec.name == "memberships" {
                    let payer = raw.get("payer_person_id").copied().unwrap_or_default();
                    let currency = raw.get("currency").copied().unwrap_or_default().to_uppercase();
                    let price = match raw.get("amount").copied().unwrap_or_default() {
                        "" => String::new(),
                        text => money::parse(text, &currency)
                            .map_or_else(|_| shares::priced(&clip(text), &currency), |n| shares::priced(&money::format(n, &currency), &currency)),
                    };
                    let on = |c: &str| raw.get(c).filter(|t| !t.is_empty()).map(|t| date(t).unwrap_or_else(|_| clip(t))).unwrap_or_default();
                    let state = raw.get("state").copied().unwrap_or_default().to_lowercase();
                    let time = Time { state, starts: on("starts_on"), ends: on("ends_on"), billed: on("billed_through") };
                    self.seen.twice.push(Again { id: id.clone(), line, payer: payer.into(), price, time });
                }
                wrong.push(("id", "is used by an earlier row in this file".into()));
                self.doubled.push((earlier, line));
            }
        }
        let mut row = Row { line, id, values };
        if wrong.is_empty() {
            self.whole_row(&mut row, once, &mut wrong);
        }
        if wrong.is_empty() {
            return Some(row);
        }
        if self.spec.name == "membership_payers" {
            match raw.get("membership_id").copied().filter(|m| !m.is_empty()) {
                Some(m) => drop(self.seen.refused.insert(m.into())),
                None => self.seen.unreadable = true,
            }
        }
        self.remember(line, &row.id, Some(&raw));
        let about = raw.get("membership_id").copied().unwrap_or_default();
        match (self.spec.name, raw.get("person_id")) {
            ("membership_people", Some(person)) => self.seen.covered.push((about.into(), person.to_string())),
            ("price_changes", _) => drop(self.seen.priced.insert(about.into())),
            _ => {}
        }
        for column in ["payer_person_id", "person_id"] {
            let payer = raw.get(column).copied().unwrap_or_default();
            let pays = ["memberships", "payment_methods", "balances"].contains(&self.spec.name);
            if pays && !payer.is_empty() && !self.is_there("people", payer) {
                self.seen.strangers.push((self.spec.name, row.id.clone(), payer.into()));
            }
        }
        for (column, message) in wrong {
            let id = Some(row.id.as_str()).filter(|i| !i.is_empty());
            let message = Said { text: format!("{column} {}.", message.text), alike: message.alike.map(|(kind, value)| (format!("{column} {kind}."), value)) };
            self.report(Severity::Refused, Some(line), id, Some(column), message);
        }
        let points = self.spec.columns.iter().filter(|c| matches!(c.kind, Kind::Ref(_)));
        row.values = points.map(|c| (c.name.to_string(), raw.get(c.name).filter(|v| !v.is_empty()).map_or(Value::Null, |v| json!(v)))).collect();
        self.refused.push(row);
        None
    }

    /// Remembers the money of a refused row, so that it is never missing from the sums without a word.
    fn remember(&mut self, line: u64, id: &str, raw: Option<&HashMap<&'static str, &str>>) {
        match self.spec.name {
            "memberships" => self.nobody_bills(line, id, raw),
            "balances" => {
                let get = |c: &str| raw.and_then(|r| r.get(c)).copied().unwrap_or_default();
                let currency = get("currency").to_uppercase();
                let amount_minor = money::parse(get("amount"), &currency).ok().filter(|n| *n == 0 || !currency.is_empty());
                if amount_minor == Some(0) {
                    return;
                }
                let payer = [("people", "person_id"), ("companies", "company_id")].into_iter().find(|p| !get(p.1).is_empty());
                self.seen.owing.push(Owing {
                    line,
                    id: id.into(),
                    payer: payer.map(|(file, c)| Listed { file: file.into(), key: get(c).into() }),
                    club: get("club_id").into(),
                    currency,
                    amount: clip(get("amount")),
                    amount_minor,
                });
            }
            _ => {}
        }
    }

    /// Remembers a refused membership that somebody may pay for. Without values nobody can tell, and it counts as paid.
    fn nobody_bills(&mut self, line: u64, id: &str, raw: Option<&HashMap<&'static str, &str>>) {
        let get = |c: &str| raw.and_then(|r| r.get(c)).copied().unwrap_or_default();
        let on = |c: &str| date(get(c)).ok().and_then(|d| d.parse::<NaiveDate>().ok());
        let (starts, ends, billed) = (on("starts_on"), on("ends_on"), on("billed_through"));
        if get("state").eq_ignore_ascii_case("ended") || ends.zip(billed).is_some_and(|(last, billed)| last <= billed) {
            return;
        }
        let from = match billed.and_then(|d| d.succ_opt()) {
            Some(next) => Some(starts.map_or(next, |s| s.max(next))),
            None => starts,
        };
        let currency = get("currency").to_uppercase();
        let price = money::parse(get("amount"), &currency).ok().filter(|n| *n == 0 || !currency.is_empty());
        self.seen.broken.push(Unbilled {
            id: id.into(),
            lines: vec![line],
            cause: None,
            club: get("club_id").into(),
            plan: get("plan_id").into(),
            currency,
            prices: price.into_iter().collect(),
            payers: Some(get("payer_person_id")).filter(|p| !p.is_empty()).map(|p| Listed { file: "people".into(), key: p.into() }).into_iter().collect(),
            covers: Vec::new(),
            from,
        });
    }

    fn is_there(&self, file: &str, id: &str) -> bool {
        self.accepted.get(file).is_some_and(|ids| ids.contains(id)) || self.known.get(file).is_some_and(|ids| ids.contains(id))
    }

    fn value(&self, column: &Column, text: &str, raw: &HashMap<&'static str, &str>) -> Result<Value, Said> {
        Ok(match column.kind {
            Kind::Text(max) => {
                if text.chars().count() > max {
                    return Err(format!("is longer than {max} characters").into());
                }
                if text.contains('\0') {
                    return Err("holds a character that cannot be stored".into());
                }
                json!(text)
            }
            Kind::DateOrNever if text.eq_ignore_ascii_case(NEVER) => json!(NEVER),
            Kind::Date | Kind::DateOrNever => json!(date(text)?),
            Kind::Timestamp => {
                let t = DateTime::parse_from_rfc3339(text).map_err(|_| "is not a time with its zone, such as 2030-01-15T14:02:11Z".to_string())?;
                json!(t.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::AutoSi, true))
            }
            Kind::Bool => match text.to_lowercase().as_str() {
                "true" | "yes" | "1" => json!(true),
                "false" | "no" | "0" => json!(false),
                _ => return Err("should be true or false".into()),
            },
            Kind::Count => match text.parse::<i32>() {
                Ok(n) if n >= 0 => json!(n),
                _ => return Err("is not a whole number".into()),
            },
            Kind::Days(most) => match text.parse::<i32>() {
                Ok(n) if (0..=most).contains(&n) => json!(n),
                _ => return Err(format!("should be a whole number of days from 0 to {most}").into()),
            },
            Kind::Money => {
                let currency = raw.get("currency").copied().unwrap_or_default().to_uppercase();
                json!(money::parse(text, &currency)?)
            }
            Kind::Percent => json!(percent(text)?),
            Kind::Currency | Kind::Country => {
                let length = if column.kind == Kind::Currency { 3 } else { 2 };
                if text.len() != length || !text.bytes().all(|b| b.is_ascii_alphabetic()) {
                    return Err(format!("should be {} letters", if length == 3 { "three" } else { "two" }).into());
                }
                json!(text.to_uppercase())
            }
            Kind::TimeZone => {
                text.parse::<crate::zone::Zone>().map_err(|_| "is not a time zone Harbor knows, such as America/New_York".to_string())?;
                json!(text)
            }
            Kind::OneOf(items) => {
                let text = text.to_lowercase();
                if !items.contains(&text.as_str()) {
                    return Err(format!("should be one of {}", items.join(", ")).into());
                }
                json!(text)
            }
            Kind::AnyOf(items) => {
                let mut picked: Vec<&str> = Vec::new();
                for word in text.split_whitespace() {
                    match items.iter().find(|i| **i == word) {
                        Some(i) if !picked.contains(i) => picked.push(i),
                        Some(_) => {}
                        None => return Err(format!("can hold only {}", items.join(", ")).into()),
                    }
                }
                picked.sort_unstable();
                json!(picked)
            }
            Kind::Ref(to) => {
                if !self.is_there(to, text) {
                    return Err(said(
                        &format!("points at \"{{}}\", which is not in {to}.csv or was refused there"),
                        clip(text),
                        &format!("points at something that is not in {to}.csv or was refused there"),
                    ));
                }
                json!(text)
            }
        })
    }

    /// Rules that need more than one column, or more than one row.
    fn whole_row(&mut self, row: &mut Row, once: &mut HashMap<String, u64>, wrong: &mut Vec<Wrong>) {
        for (from, to) in [("starts_on", "ends_on"), ("joined_on", "left_on"), ("starts_on", "commitment_ends_on")] {
            if let (Some(a), Some(b)) = (row.text(from), row.text(to))
                && b < a
            {
                wrong.push((
                    if to == "ends_on" {
                        "ends_on"
                    } else if to == "left_on" {
                        "left_on"
                    } else {
                        "commitment_ends_on"
                    },
                    format!("is before {from}").into(),
                ));
            }
        }
        let line = row.line;
        let mut first = |key: String| *once.entry(key).or_insert(line);
        let before = row.values.clone();
        let get = |c: &str| before.get(c).and_then(Value::as_str).unwrap_or_default().to_string();
        let mut demote = None;
        match self.spec.name {
            "people" => {
                if row.text("birth_date").is_some_and(|d| d < "1900-01-01") {
                    wrong.push(("birth_date", "is before 1900".into()));
                }
            }
            "companies" => {
                let earlier = first(get("name").to_lowercase());
                if earlier != line {
                    wrong.push(("name", format!("is the same as in line {earlier}. If it is one company, use one id for it everywhere").into()));
                }
                if row.values["terms_days"].as_i64().is_some_and(|d| d > 365) {
                    wrong.push(("terms_days", "is more than 365".into()));
                }
            }
            "membership_payers" => {
                one_payer(row, "person_id", "company_id", wrong);
                let pays = get("pays");
                for (column, goes_with) in [("amount", "amount"), ("currency", "amount"), ("percent", "percent")] {
                    let filled = !row.values[column].is_null();
                    if pays == goes_with && !filled {
                        wrong.push((column, format!("is needed when pays is {goes_with}").into()));
                    } else if pays != goes_with && filled {
                        wrong.push((column, format!("should be empty when pays is {pays}").into()));
                    }
                }
                if row.values["amount"].as_i64().is_some_and(|a| a <= 0) {
                    wrong.push(("amount", "should be above zero".into()));
                }
                for column in ["starts_on", "ends_on"] {
                    if pays == "rest" && row.text(column).is_some() {
                        wrong.push((column, "should be empty when pays is rest. That is for the whole time".into()));
                    }
                }
            }
            "old_ids" => {
                let earlier = first(format!("{}\n{}", get("system"), get("value")));
                if earlier != line {
                    wrong.push((
                        "value",
                        said("is already used in line {} for the same system", earlier, "is already used in another line for the same system"),
                    ));
                }
            }
            "contacts" => {
                let kind = get("kind");
                let value = get("value");
                match kind.as_str() {
                    "address" => {
                        if !value.is_empty() {
                            wrong.push(("value", "should be empty for an address. Use line1, city and the rest".into()));
                        }
                        if row.text("line1").is_none() && row.text("city").is_none() {
                            wrong.push(("line1", "and city are both empty".into()));
                        }
                    }
                    "email" => match email(&value) {
                        Some(v) => {
                            row.values.insert("value".into(), json!(v));
                        }
                        None => wrong.push(("value", "is not an email address".into())),
                    },
                    _ => match phone(&value) {
                        Some(v) => {
                            row.values.insert("value".into(), json!(v));
                        }
                        None => wrong.push(("value", "is not a phone number".into())),
                    },
                }
                if wrong.is_empty() && row.values["is_primary"] == json!(true) {
                    let earlier = first(format!("{}\n{kind}", get("person_id")));
                    if earlier != line {
                        demote =
                            Some(("is_primary", format!("Line {earlier} is already the primary {kind} for this person, so this one was loaded as an extra.")));
                    }
                }
            }
            "household_members" => {
                if row.text("left_on").is_none() {
                    let earlier = first(format!("{}\n{}", get("household_id"), get("person_id")));
                    if earlier != line {
                        wrong.push(("person_id", said("is already in this household in line {}", earlier, "is already in this household in another line")));
                    }
                }
            }
            "relationships" => {
                if get("from_person_id") == get("to_person_id") {
                    wrong.push(("to_person_id", "is the same person as from_person_id".into()));
                }
            }
            "memberships" => {
                if get("state") == "ended" && row.text("ends_on").is_none() {
                    wrong.push(("ends_on", "is needed when the state is ended".into()));
                }
                if row.values["amount"].as_i64().is_some_and(|a| a < 0) {
                    wrong.push(("amount", "is below zero".into()));
                }
            }
            "membership_people" => {
                if row.text("ends_on").is_none() {
                    let earlier = first(format!("{}\n{}", get("membership_id"), get("person_id")));
                    if earlier != line {
                        wrong.push((
                            "person_id",
                            said("is already covered by this membership in line {}", earlier, "is already covered by this membership in another line"),
                        ));
                    }
                }
            }
            "plans" => {
                if row.values["people_covered"] == json!(0) {
                    wrong.push(("people_covered", "should be at least 1".into()));
                }
            }
            "payment_methods" => {
                one_payer(row, "payer_person_id", "payer_company_id", wrong);
                for column in ["id", "token_ref", "payer_ref", "label", "provider", "merchant_account"] {
                    if holds_card_number(&get(column)) {
                        wrong.push((column, "seems to hold a card number. Harbor never takes one. Use your payment provider's reference".into()));
                    }
                }
                // One payer can have the same card at several clubs that collect in one account.
                let card = format!("token\n{}\n{}", get("provider"), get("token_ref"));
                let payer = format!("{card}\n{}", get("payer_person_id"));
                let (any, own, here) = (first(card), first(payer.clone()), first(format!("{payer}\n{}", get("club_id"))));
                if any != own || here != line {
                    let earlier = if any != own { any } else { here };
                    wrong.push(("token_ref", said("is already used in line {}", earlier, "is already used in another line")));
                    self.doubled.push((earlier, line));
                }
                if row.text("last_four").is_some_and(|v| v.len() != 4 || !v.bytes().all(|b| b.is_ascii_digit())) {
                    wrong.push(("last_four", "should be four digits".into()));
                }
            }
            "price_changes" if row.values["amount"].as_i64().is_some_and(|a| a < 0) => wrong.push(("amount", "is below zero".into())),
            "invoices" => {
                let (amount, open) = (row.values["amount"].as_i64().unwrap_or_default(), row.values["open"].as_i64().unwrap_or_default());
                if amount < 0 {
                    wrong.push(("amount", "is below zero. What a payer has in credit goes in balances.csv".into()));
                } else if !(0..=amount).contains(&open) {
                    wrong.push(("open", "should be between zero and the amount".into()));
                }
                period(row, wrong);
            }
            "payments" => {
                let (amount, back) = (row.values["amount"].as_i64().unwrap_or_default(), row.values["refunded"].as_i64().unwrap_or_default());
                if amount < 0 {
                    wrong.push(("amount", "is below zero. Money given back goes in refunded, on the row of the payment".into()));
                } else if !(0..=amount).contains(&back) {
                    wrong.push(("refunded", "should be between zero and the amount".into()));
                } else if back > 0 && get("result") != "paid" {
                    wrong.push(("refunded", "is only possible for a payment that was paid".into()));
                }
                for column in ["payment_ref", "payment_method_id"] {
                    if holds_card_number(&get(column)) {
                        wrong.push((column, "seems to hold a card number. Harbor never takes one. Use your payment provider's reference".into()));
                    }
                }
                if row.text("payment_ref").is_some() {
                    let earlier = first(format!("{}\n{}", get("provider"), get("payment_ref")));
                    if earlier != line {
                        let message = said(
                            "is already used in line {}. One payment is one row, with what was given back in refunded",
                            earlier,
                            "is already used in another line. One payment is one row, with what was given back in refunded",
                        );
                        wrong.push(("payment_ref", message));
                        self.doubled.push((earlier, line));
                    }
                }
                period(row, wrong);
            }
            "balances" => {
                one_payer(row, "person_id", "company_id", wrong);
                let earlier = first(format!("{}\n{}\n{}\n{}", get("person_id"), get("company_id"), get("club_id"), get("currency")));
                if earlier != line {
                    let message = said(
                        "already has a balance at this club in line {}. Add them into one row",
                        earlier,
                        "already has a balance at this club in another line. Add them into one row",
                    );
                    wrong.push((if row.text("company_id").is_some() { "company_id" } else { "person_id" }, message));
                    self.doubled.push((earlier, line));
                }
            }
            "class_series" if NaiveTime::parse_from_str(&get("at_time"), "%H:%M").is_err() => {
                wrong.push(("at_time", "should be a time such as 18:30".into()));
            }
            "class_types" | "class_series" | "class_sessions" => {
                let within = |column: &str, least: i64, most: i64| row.values.get(column).and_then(Value::as_i64).is_none_or(|n| (least..=most).contains(&n));
                if !within("minutes", 5, 1440) {
                    wrong.push(("minutes", "should be from 5 to 1440".into()));
                }
                if !within("capacity", 1, 10_000) {
                    wrong.push(("capacity", "should be from 1 to 10000".into()));
                }
            }
            "class_bookings" if get("state") != "cancelled" => {
                let earlier = first(format!("{}\n{}", get("session_id"), get("person_id")));
                if earlier != line {
                    wrong.push((
                        "person_id",
                        said("is already booked into this class in line {}", earlier, "is already booked into this class in another line"),
                    ));
                }
            }
            "notes" if holds_card_number(&get("body")) => {
                wrong.push(("body", "seems to hold a card number. Remove it from the note".into()));
            }
            _ => {}
        }
        if let (true, Some((column, message))) = (wrong.is_empty(), demote) {
            row.values.insert(column.into(), json!(false));
            let id = row.id.clone();
            self.report(Severity::Warning, Some(line), Some(&id), Some(column), message);
        }
    }
}

/// Money is owed by a person or by a company.
fn one_payer(row: &Row, person: &'static str, company: &'static str, wrong: &mut Vec<Wrong>) {
    match (row.text(person), row.text(company)) {
        (None, None) => wrong.push((person, "is empty".into())),
        (Some(_), Some(_)) => wrong.push((company, format!("and {person} are both filled. One of them pays").into())),
        _ => {}
    }
}

fn period(row: &Row, wrong: &mut Vec<Wrong>) {
    match (row.text("period_from"), row.text("period_to")) {
        (Some(a), Some(b)) if b < a => wrong.push(("period_to", "is before period_from".into())),
        (Some(_), None) => wrong.push(("period_to", "is needed together with period_from".into())),
        (None, Some(_)) => wrong.push(("period_from", "is needed together with period_to".into())),
        _ => {}
    }
}

/// "33.3333" as 333333 millionths. Exact or refused.
fn percent(text: &str) -> Result<i64, String> {
    let (whole, cents) = text.split_once('.').unwrap_or((text, "0"));
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !number(whole) || !number(cents) {
        return Err("is not a percent. Write it like 33.3333, with no sign".into());
    }
    let cents = cents.trim_end_matches('0');
    if cents.len() > 4 {
        return Err("has more than 4 decimals".into());
    }
    let ppm: i64 = format!("{whole}{cents:0<4}").parse().unwrap_or(i64::MAX);
    if (1..=shares::MILLION).contains(&ppm) { Ok(ppm) } else { Err("should be above 0 and up to 100".into()) }
}

/// Keeps a long or odd value from filling a report.
pub(crate) fn clip(text: &str) -> String {
    if text.chars().count() <= 60 { text.into() } else { text.chars().take(57).chain("...".chars()).collect() }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(n, b)| match n {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

fn date(text: &str) -> Result<String, String> {
    let shape = text.len() == 10 && text.is_ascii();
    match NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        Ok(d) if shape => Ok(d.to_string()),
        _ => Err("is not a date like 2030-01-31".into()),
    }
}

pub fn email(text: &str) -> Option<String> {
    let (user, host) = text.rsplit_once('@')?;
    let ok = !user.is_empty()
        && host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !text.contains(|c: char| c.is_whitespace() || c == ',' || c == ';')
        && !user.contains('@');
    ok.then(|| text.to_lowercase())
}

pub fn phone(text: &str) -> Option<String> {
    if text.contains(|c: char| !c.is_ascii_digit() && !" +-().".contains(c)) {
        return None;
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let plus = if text.starts_with('+') { "+" } else { "" };
    (7..=15).contains(&digits.len()).then(|| format!("{plus}{digits}"))
}

/// A run of 13 to 19 digits, spaces and dashes allowed, that starts like a card
/// number and passes the card check digit. An id like the ones Harbor makes is not
/// a card, though the digits in one can pass by chance.
pub fn holds_card_number(text: &str) -> bool {
    if is_uuid(&text.to_ascii_lowercase()) {
        return false;
    }
    let mut run: Vec<u32> = Vec::new();
    for c in text.chars().chain(['x']) {
        match c.to_digit(10) {
            Some(d) => run.push(d),
            None if c == ' ' || c == '-' => {}
            None => {
                if (13..=19).contains(&run.len()) && (2..=6).contains(&run[0]) && luhn(&run) {
                    return true;
                }
                run.clear();
            }
        }
    }
    false
}

fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits.iter().rev().enumerate().map(|(n, d)| if n % 2 == 1 { if d * 2 > 9 { d * 2 - 9 } else { d * 2 } } else { *d }).sum();
    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> Folder {
        let mut f: Folder = files.iter().map(|(n, t)| (format!("{n}.csv"), t.as_bytes().to_vec())).collect();
        f.insert(format::MANIFEST.into(), format::manifest("old-system").into_bytes());
        f
    }

    const CLUBS: (&str, &str) = ("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,usd,us\n");
    const PEOPLE: (&str, &str) = ("people", "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\n");

    fn run(files: &[(&str, &str)]) -> Checked {
        let mut all = vec![CLUBS, PEOPLE];
        all.extend_from_slice(files);
        check(&folder(&all), &Known::new()).unwrap()
    }

    fn messages(c: &Checked) -> Vec<String> {
        c.problems.iter().map(|p| format!("{}:{} {}", p.file, p.line.unwrap_or(0), p.message)).collect()
    }

    #[test]
    fn a_clean_folder_has_no_problems_and_tidy_values() {
        let c = run(&[("contacts", "id,person_id,kind,value,is_primary\nK1,P1,email,Ada.Moss@Example.com,yes\nK2,P1,phone,+1 (555) 010-0100,\n")]);
        assert_eq!(messages(&c), Vec::<String>::new());
        assert_eq!(c.files[0].rows[0].text("currency"), Some("USD"));
        assert_eq!(c.files[2].rows[0].text("value"), Some("ada.moss@example.com"));
        assert_eq!(c.files[2].rows[1].text("value"), Some("+15550100100"));
    }

    #[test]
    fn a_row_that_points_at_a_refused_row_is_refused_too() {
        let c = check(
            &folder(&[
                CLUBS,
                ("people", "id,first_name,last_name,birth_date\nP1,Ada,Moss,03/02/1980\nP2,Ben,Moss,\n"),
                ("contacts", "id,person_id,kind,value\nK1,P1,email,a@example.com\nK2,P2,email,b@example.com\n"),
            ]),
            &Known::new(),
        )
        .unwrap();
        assert_eq!(
            messages(&c),
            ["people:2 birth_date is not a date like 2030-01-31.", "contacts:2 person_id points at \"P1\", which is not in people.csv or was refused there."]
        );
        assert_eq!(c.refused(), 2);
        assert_eq!(c.files[2].rows.len(), 1);
    }

    #[test]
    fn a_row_may_point_at_one_loaded_before() {
        let known = Known::from([("people".to_string(), HashSet::from(["P9".to_string()]))]);
        let f = folder(&[("contacts", "id,person_id,kind,value\nK1,P9,email,a@example.com\n")]);
        assert_eq!(check(&f, &known).unwrap().refused(), 0);
        assert_eq!(check(&f, &Known::new()).unwrap().refused(), 1);
    }

    #[test]
    fn card_numbers_are_refused_and_never_repeated() {
        let c = run(&[(
            "payment_methods",
            "id,payer_person_id,club_id,provider,token_ref,kind,label\n\
             M1,P1,C1,demo,4111 1111 1111 1111,card,\n\
             M2,P1,C1,demo,tok_8421,card,Visa ending 4242\n",
        )]);
        assert_eq!(c.refused(), 1);
        assert!(!format!("{:?}", c.problems).contains("4111"));
        assert!(!holds_card_number("order 1234567890123 of 2030"));
        assert!(holds_card_number("card is 5555-5555-5555-4444 thanks"));
    }

    #[test]
    fn one_card_is_listed_once_for_each_club_of_one_payer() {
        let clubs = ("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\nC2,Tidewater South,America/New_York,USD,US\n");
        let people = ("people", "id,first_name,last_name\nP1,Ada,Moss\nP2,Ben,Moss\n");
        for (second, refused) in [("P1,C2", 0), ("P1,C1", 2), ("P2,C2", 2), ("P2,C1", 2)] {
            let list = format!("id,payer_person_id,club_id,provider,token_ref,kind\nM1,P1,C1,adyen,tok_8421,card\nM2,{second},adyen,tok_8421,card\n");
            assert_eq!(run(&[clubs, people, ("payment_methods", &list)]).refused(), refused, "{second}");
        }
    }

    #[test]
    fn an_id_whose_digits_pass_as_a_card_is_still_an_id() {
        let id = "019b4a2c-d4f1-7f41-8111-1111111116ab";
        assert!(holds_card_number(&format!("{id} and more")));
        let c = run(&[("payment_methods", &format!("id,payer_person_id,club_id,provider,token_ref,kind\n{id},P1,C1,demo,{id},card\n"))]);
        assert_eq!(messages(&c), Vec::<String>::new());
    }

    #[test]
    fn a_second_primary_is_loaded_as_an_extra() {
        let c = run(&[("contacts", "id,person_id,kind,value,is_primary\nK1,P1,email,a@example.com,true\nK2,P1,email,b@example.com,true\n")]);
        assert_eq!(c.refused(), 0);
        assert_eq!(c.problems[0].severity, Severity::Warning);
        assert_eq!(c.files[2].rows[1].values["is_primary"], json!(false));
    }

    /// Were a refused or removed card the one to charge, nobody would be charged.
    #[test]
    fn only_a_card_that_can_be_charged_is_the_one_to_charge() {
        let f = folder(&[(
            "payment_methods",
            "id,payer_person_id,club_id,provider,token_ref,kind,is_default\n\
             M1,P1,C1,demo,4111 1111 1111 1111,card,true\n\
             M2,P1,C1,demo,tok_2,card,true\n\
             M3,P1,C1,demo,tok_3,card,true\n\
             M4,P1,C1,demo,tok_4,card,false\n",
        )]);
        let known = Known::from([
            ("people".to_string(), HashSet::from(["P1".to_string()])),
            ("clubs".to_string(), HashSet::from(["C1".to_string()])),
            (REMOVED.to_string(), HashSet::from(["M2".to_string()])),
        ]);
        let c = check(&f, &known).unwrap();
        assert_eq!(c.refused(), 1);
        let one: Vec<_> =
            c.files.iter().flat_map(|f| &f.rows).filter(|r| r.id != "M2" && r.values.get("is_default") == Some(&json!(true))).map(|r| r.id.as_str()).collect();
        assert_eq!(one, ["M3"]);
    }

    #[test]
    fn two_defaults_are_a_question_and_never_a_guess() {
        let c = run(&[(
            "payment_methods",
            "id,payer_person_id,club_id,provider,token_ref,kind,is_default,ended_on\n\
             M1,P1,C1,demo,T1,card,true,\nM2,P1,C1,demo,T2,bank,true,\nM3,P2,C1,demo,T3,card,true,\nM4,P2,C1,demo,T4,card,true,2030-01-01\n",
        )]);
        assert_eq!((c.refused(), c.problems.len()), (0, 2));
        let flags: Vec<_> = c.files[2].rows.iter().map(|r| (r.values["is_default"] == json!(true), r.values.contains_key("said_default"))).collect();
        assert_eq!(flags, [(false, true), (false, true), (true, false), (true, false)]);
    }

    #[test]
    fn history_that_cannot_be_right_is_refused() {
        let c = run(&[
            ("invoices", "id,payer_person_id,club_id,issued_on,amount,open,currency\nI1,P1,C1,2030-01-01,10,10,USD\nI2,P1,C1,2030-01-01,10,11,USD\n"),
            (
                "payments",
                "id,payer_person_id,club_id,paid_on,period_from,period_to,kind,result,amount,refunded,currency,provider,payment_ref\n\
                 Y1,P1,C1,2030-01-01,2030-01-01,2030-01-31,card,paid,10,4,USD,demo,R1\n\
                 Y2,P1,C1,2030-01-01,,,card,paid,10,,USD,demo,R1\n\
                 Y3,P1,C1,2030-01-01,2030-01-31,2030-01-01,card,paid,10,,USD,,\n\
                 Y4,P1,C1,2030-01-01,,,card,declined,10,4,USD,,\n\
                 Y5,P1,C1,2030-01-01,,,card,paid,-10,,USD,,\n",
            ),
        ]);
        let columns: Vec<_> = c.problems.iter().map(|p| (p.old_id.as_deref().unwrap(), p.column.as_deref().unwrap_or_default())).collect();
        // One reference on two rows is one payment told in two ways, so neither is loaded.
        assert_eq!(columns, [("I2", "open"), ("Y2", "payment_ref"), ("Y3", "period_to"), ("Y4", "refunded"), ("Y5", "amount"), ("Y1", "")]);
    }

    #[test]
    fn a_broken_file_says_what_to_do() {
        let c = run(&[("plans", "id,name,cadence\nL1,Monthly,monthly\n")]);
        assert_eq!(
            messages(&c),
            [
                "plans:1 The column \"cadence\" is not part of the format and was ignored.",
                "plans:1 The column billing_cadence is missing, so no row in this file can be loaded."
            ]
        );
        assert_eq!(c.refused(), 1);
        let c = run(&[("plans", "id,name,billing_cadence\nL1,Monthly, all access,monthly\n")]);
        assert!(messages(&c)[0].contains("needs quotes"));
    }

    #[test]
    fn the_folder_must_say_what_it_is() {
        assert!(check(&Folder::new(), &Known::new()).unwrap_err().0.contains("no harbor.json"));
        let mut f = folder(&[PEOPLE]);
        f.insert(format::MANIFEST.into(), br#"{"format":"harbor-import","version":2,"source":"x"}"#.to_vec());
        assert!(check(&f, &Known::new()).unwrap_err().0.contains("version 2"));
    }

    #[test]
    fn the_fingerprint_ignores_column_order_and_empty_columns() {
        let a = check(&folder(&[PEOPLE]), &Known::new()).unwrap();
        let b = check(&folder(&[("people", "last_name,id,first_name,birth_date,category\nMoss,P1,Ada,1980-02-03,\n")]), &Known::new()).unwrap();
        assert_eq!(a.files[0].rows[0].fingerprint(), b.files[0].rows[0].fingerprint());
        assert_ne!(a.files[0].rows[0].fingerprint(), a.files[0].rows[1].fingerprint());
    }
}
