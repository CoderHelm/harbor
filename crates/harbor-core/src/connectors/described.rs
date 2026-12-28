//! A connector that is one text file: where the lists are, how pages follow each other, and which field goes into
//! which column. It reads with GET only, works nothing out, and stops at a word it does not know.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{About, Asks, Call, Connector, Kind, Lacks, Later, One, Page, Path, Report, Row, Settings, SignIn, Stop, Told, Wire, plain_id};
use crate::format;
use crate::zone::Zone;

const VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    version: u32,
    code: String,
    name: String,
    /// What the app calls its key.
    #[serde(default)]
    key: String,
    tried: Option<String>,
    #[serde(default)]
    guide: Vec<String>,
    #[serde(default)]
    lacks: Vec<Lacks>,
    #[serde(default)]
    asks: Vec<Asks>,
    #[serde(default)]
    reports: Vec<Report>,
    api: Option<Api>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Api {
    /// `{name}` stands for a setting.
    host: String,
    per_minute: u32,
    sign_in: SignIn,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    pages: Pages,
    lists: Vec<List>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Pages {
    /// The names of the two parameters. Without the first there is only one page.
    page: Option<String>,
    size: Option<String>,
    most: u64,
    first: u64,
    /// Where the rows are in an answer. The answer itself when empty.
    rows: String,
    /// What says that there is another page: something that is there, or `true`.
    more: Option<String>,
    /// How many rows the whole list has.
    all: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    path: String,
    /// Where its rows are, when that is not the same for every list.
    rows: Option<String>,
    #[serde(default)]
    query: BTreeMap<String, String>,
    /// The parameter that asks only for what changed since a time.
    changed: Option<String>,
    /// The path of one of them, with `{}` for its id.
    one: Option<String>,
    files: BTreeMap<String, FileOf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileOf {
    /// A row is left out when this field is empty.
    needs: Option<String>,
    /// A row is only taken when a field is one of these words.
    only: Option<Only>,
    columns: BTreeMap<String, Column>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Only {
    from: String,
    is: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Column {
    /// Where the value is, such as `/name/first`. With braces, a text made of several, such as `{/id}-email`.
    Plain(String),
    Full(Full),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Full {
    from: Option<String>,
    /// The answer the club gave to this question.
    asked: Option<String>,
    /// The same for every row.
    fixed: Option<String>,
    /// Their word and Harbor's. Any other stops the read.
    words: Option<BTreeMap<String, String>>,
    /// The day a time falls on, in the time zone the club gave to this question.
    day_in: Option<String>,
    /// The value is the day of the next bill, and the column takes the last day that is billed.
    day_before: bool,
    /// The amount is in the smallest unit of the currency, with this many decimals.
    minor: Option<u32>,
}

#[derive(Debug)]
pub struct Described {
    about: About,
    api: Option<Api>,
}

impl Described {
    /// Reads a description and says what is wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t: Text = toml::from_str(text).map_err(|e| format!("The description could not be read. {}", e.message()))?;
        if t.version != VERSION {
            return Err(format!("This Harbor reads version {VERSION} of a description."));
        }
        let (mut gives, mut paths) = (BTreeSet::new(), Vec::new());
        if let Some(api) = &t.api {
            if !(1..=100_000).contains(&api.per_minute) {
                return Err("per_minute has to say how many calls the app allows in a minute.".into());
            }
            let fixed = api.host.rsplit_once('}').map_or(api.host.as_str(), |(_, end)| end.strip_prefix('.').unwrap_or_default());
            if !fixed.contains('.') {
                return Err("The host has to end in an address of the app that nobody types in, such as {account}.example.com.".into());
            }
            if api.pages.page.is_some() && api.pages.more.is_none() && api.pages.most == 0 {
                return Err("The pages need `more` or `most`, or nobody knows which one is the last.".into());
            }
            for list in &api.lists {
                paths.push(Path { post: false, path: list.path.clone() });
                paths.extend(list.one.iter().map(|p| Path { post: false, path: p.clone() }));
                for (name, file) in &list.files {
                    let spec = format::file(name).ok_or_else(|| format!("{name} is not a file of the import format."))?;
                    if !gives.insert(name.clone()) {
                        return Err(format!("{name} comes from two lists. A file has to come from one."));
                    }
                    if let Some(odd) = file.columns.keys().find(|k| spec.columns.iter().all(|c| c.name != **k)) {
                        return Err(format!("{odd} is not a column of {name}."));
                    }
                    if let Some(c) = spec.columns.iter().find(|c| c.required && !file.columns.contains_key(c.name)) {
                        return Err(format!("{name} needs {}. When the app does not give it, leave {name} out and say so under lacks.", c.name));
                    }
                }
            }
            if paths.iter().any(|p| !p.path.starts_with('/') || p.path.contains(['?', '#', '%', '\\']) || p.path.contains("..") || p.path.contains("//")) {
                return Err("A path begins with a slash and has no question mark.".into());
            }
        } else if t.reports.is_empty() {
            return Err("It has neither an api nor reports, so there is nothing to read.".into());
        }
        let about = About {
            code: t.code,
            name: t.name,
            gives: format::FILES.iter().map(|f| f.name.to_string()).filter(|f| gives.contains(f)).collect(),
            lacks: t.lacks,
            asks: t.asks,
            key: t.key,
            guide: t.guide,
            reports: t.reports,
            sign_in: t.api.as_ref().map_or(SignIn::Bearer, |a| a.sign_in.clone()),
            paths,
            per_minute: t.api.as_ref().map_or(1, |a| a.per_minute),
            tried: t.tried,
            acts: false,
        };
        Ok(Self { about, api: t.api })
    }

    fn api(&self) -> Result<&Api, Stop> {
        self.api.as_ref().ok_or_else(|| Stop::shape(self.about.name.clone(), "it is read from its exports and not over the web"))
    }
}

/// Puts settings into `{name}`.
fn filled(text: &str, settings: &Settings) -> Result<String, Stop> {
    fill(text, |name| settings.get(name).cloned().ok_or_else(|| Stop::shape("The connector", format!("it uses {name}, which it does not ask for"))))
}

fn fill(text: &str, mut value: impl FnMut(&str) -> Result<String, Stop>) -> Result<String, Stop> {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once('{') {
        let (name, after) = after.split_once('}').ok_or_else(|| Stop::shape("The connector", format!("a brace is not closed in {text}")))?;
        out += before;
        out += &value(name)?;
        rest = after;
    }
    Ok(out + rest)
}

/// The text of a field. A list or an object is not one.
fn text_at(record: &Value, at: &str, file: &str) -> Result<String, Stop> {
    match record.pointer(at) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.trim().to_string()),
        Some(Value::Number(n)) => Ok(n.to_string()),
        Some(Value::Bool(b)) => Ok(b.to_string()),
        Some(_) => Err(Stop::shape(file, format!("{at} holds more than one value"))),
    }
}

fn value(column: &str, spec: &Column, record: &Value, settings: &Settings, file: &str) -> Result<String, Stop> {
    let full = match spec {
        Column::Plain(t) if t.contains('{') => return fill(t, |at| text_at(record, at, file)),
        Column::Plain(at) => return text_at(record, at, file),
        Column::Full(full) => full,
    };
    if let Some(fixed) = &full.fixed {
        return Ok(fixed.clone());
    }
    let asked = |name: &String| settings.get(name).cloned().ok_or_else(|| Stop::shape(file, format!("the connector uses {name}, which it does not ask for")));
    if let Some(name) = &full.asked {
        return asked(name);
    }
    let from = full.from.as_ref().ok_or_else(|| Stop::shape(file, format!("the connector does not say where {column} comes from")))?;
    let mut text = text_at(record, from, file)?;
    if let Some(words) = &full.words {
        return words.get(&text).cloned().ok_or(Stop::Word { file: file.into(), column: column.into(), word: text });
    }
    if text.is_empty() {
        return Ok(text);
    }
    if let Some(name) = &full.day_in {
        let zone: Zone = asked(name)?.parse().map_err(|_| Stop::shape(file, "the time zone is not known"))?;
        let at = DateTime::parse_from_rfc3339(&text).map_err(|_| Stop::shape(file, format!("\"{text}\" in {column} is not a time with its zone")))?;
        text = at.with_timezone(&zone).format("%Y-%m-%d").to_string();
    }
    if full.day_before {
        let day: NaiveDate = text.parse().map_err(|_| Stop::shape(file, format!("\"{text}\" in {column} is not a day")))?;
        text = day.pred_opt().ok_or_else(|| Stop::shape(file, "there is no day before the first one"))?.to_string();
    }
    if let Some(decimals) = full.minor {
        let cents: i64 = text.parse().map_err(|_| Stop::shape(file, format!("\"{text}\" in {column} is not a whole number")))?;
        let places = decimals as usize;
        let digits = format!("{:0width$}", cents.unsigned_abs(), width = places + 1);
        let (whole, part) = digits.split_at(digits.len() - places);
        text = format!("{}{whole}{}{part}", if cents < 0 { "-" } else { "" }, if places > 0 { "." } else { "" });
    }
    Ok(text)
}

impl List {
    fn rows(&self, record: &Value, settings: &Settings) -> Result<Vec<Row>, Stop> {
        let mut rows = Vec::new();
        for (name, file) in &self.files {
            if let Some(at) = &file.needs
                && text_at(record, at, name)?.is_empty()
            {
                continue;
            }
            if let Some(only) = &file.only
                && !only.is.contains(&text_at(record, &only.from, name)?)
            {
                continue;
            }
            let mut cells = BTreeMap::new();
            for (column, spec) in &file.columns {
                let text = value(column, spec, record, settings, name)?;
                if !text.is_empty() {
                    cells.insert(column.clone(), text);
                }
            }
            rows.push(Row { file: name.clone(), cells });
        }
        Ok(rows)
    }
}

impl Api {
    fn headers(&self, settings: &Settings) -> Result<Vec<(String, String)>, Stop> {
        self.headers.iter().map(|(name, text)| Ok((name.clone(), filled(text, settings)?))).collect()
    }

    async fn page(&self, wire: &mut dyn Wire, settings: &Settings, since: Option<DateTime<Utc>>, from: Option<&str>) -> Result<Page, Stop> {
        let bad = || Stop::shape("The place to go on from", "it is not one of this connector");
        let (at, page) = match from {
            None => (0, self.pages.first),
            Some(place) => {
                let (list, page) = place.split_once(':').ok_or_else(bad)?;
                (list.parse::<usize>().map_err(|_| bad())?, page.parse::<u64>().map_err(|_| bad())?)
            }
        };
        let list = self.lists.get(at).ok_or_else(bad)?;
        let mut call = Call { path: list.path.clone(), headers: self.headers(settings)?, ..Call::default() };
        for (name, text) in &list.query {
            call.query.push((name.clone(), filled(text, settings)?));
        }
        if let (Some(name), Some(since)) = (&list.changed, since) {
            call.query.push((name.clone(), since.to_rfc3339_opts(SecondsFormat::Secs, true)));
        }
        if let Some(name) = &self.pages.page {
            call.query.push((name.clone(), page.to_string()));
        }
        if let Some(name) = &self.pages.size {
            call.query.push((name.clone(), self.pages.most.to_string()));
        }
        let answer = wire.ask(call).await?;
        let found = answer
            .pointer(list.rows.as_ref().unwrap_or(&self.pages.rows))
            .and_then(Value::as_array)
            .ok_or_else(|| Stop::shape(&list.path, "the answer holds no list"))?;
        let mut rows = Vec::new();
        for record in found {
            rows.extend(list.rows(record, settings)?);
        }
        let came = found.len() as u64;
        let told = match &self.pages.all {
            None => None,
            Some(place) => {
                let all = answer.pointer(place).and_then(Value::as_u64).ok_or_else(|| Stop::shape(&list.path, "the answer does not say how many there are"))?;
                Some(Told { list: at.to_string(), all, came })
            }
        };
        let more = match &self.pages.more {
            _ if self.pages.page.is_none() => false,
            Some(place) => match answer.pointer(place) {
                // A list cut short would look like people who left.
                None => return Err(Stop::shape(&list.path, "the answer does not say whether there is more")),
                Some(more) => !matches!(more, Value::Null | Value::Bool(false)),
            },
            None => came >= self.pages.most,
        };
        let next = match more {
            true => Some(format!("{at}:{}", page + 1)),
            false => (at + 1 < self.lists.len()).then(|| format!("{}:{}", at + 1, self.pages.first)),
        };
        Ok(Page { rows, told, next })
    }

    async fn one(&self, wire: &mut dyn Wire, settings: &Settings, kind: Kind, id: &str) -> Result<One, Stop> {
        let file = match kind {
            Kind::Person => "people",
            Kind::Membership => "memberships",
            Kind::ClassSession => "class_sessions",
            Kind::ClassBooking => "class_bookings",
        };
        let Some((list, path)) = self.lists.iter().find_map(|l| l.files.contains_key(file).then_some((l, l.one.as_ref()?))) else { return Ok(One::NotAlone) };
        if !plain_id(id) {
            return Ok(One::NotThere);
        }
        let mut call = Call { path: path.replace("{}", id), headers: self.headers(settings)?, ..Call::default() };
        for (name, text) in &list.query {
            call.query.push((name.clone(), filled(text, settings)?));
        }
        match wire.ask(call).await {
            Ok(record) => {
                let rows = list.rows(&record, settings)?;
                let same = rows.iter().any(|r| r.file == file && r.cells.get("id").is_some_and(|i| i == id));
                if same { Ok(One::Rows(rows)) } else { Err(Stop::shape(file, "the app answered with another record")) }
            }
            Err(Stop::NotThere(_)) => Ok(One::NotThere),
            Err(stop) => Err(stop),
        }
    }
}

impl Connector for Described {
    fn about(&self) -> &About {
        &self.about
    }

    fn host(&self, settings: &Settings) -> Result<String, Stop> {
        let host = filled(&self.api()?.host, settings)?;
        let good = host.contains('.') && host.len() <= 253 && host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b));
        if good { Ok(host) } else { Err(Stop::shape("The address", "it is not one of this app")) }
    }

    fn page<'a>(&'a self, wire: &'a mut dyn Wire, settings: &'a Settings, since: Option<DateTime<Utc>>, from: Option<&'a str>) -> Later<'a, Page> {
        Box::pin(async move { self.api()?.page(wire, settings, since, from).await })
    }

    fn one<'a>(&'a self, wire: &'a mut dyn Wire, settings: &'a Settings, kind: Kind, id: &'a str) -> Later<'a, One> {
        Box::pin(async move { self.api()?.one(wire, settings, kind, id).await })
    }
}
