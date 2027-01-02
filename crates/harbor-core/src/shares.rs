//! Who pays how much of a membership that several people or companies pay for, and whether what an
//! import says about them can be billed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{Days, Months, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::check::{CheckedFile, Known, Problem, Row, Severity, clip};
use crate::format::Kind;
use crate::membership::{State, company_side, within};
use crate::money;
use crate::tax::part;

pub mod billed;

pub const MILLION: i64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pays {
    Amount(i64),
    /// Millionths of the whole. Half a cent is rounded up.
    Share(i64),
    /// The same by an agreement with a company, whose part is rounded down.
    Agreement(i64),
    /// What is left after all the others.
    Rest,
}

/// What one payer pays, and on which days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part<T> {
    pub who: T,
    pub pays: Pays,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

/// Who pays how much of a bill that begins on this day. The parts always come to the amount: nobody
/// pays more than is left, and what is left in the end is for the membership's own payer, who is always
/// listed last. This is the one place where that is worked out.
pub fn share<T: Copy>(amount: i64, own: T, parts: &[Part<T>], day: NaiveDate) -> Vec<(T, i64)> {
    let mut left = amount;
    let mut out = Vec::with_capacity(parts.len() + 1);
    let now = parts.iter().filter(|p| p.from.is_none_or(|d| d <= day) && p.to.is_none_or(|d| d >= day));
    let (last, first): (Vec<&Part<T>>, Vec<&Part<T>>) = now.partition(|p| p.pays == Pays::Rest);
    for p in first.into_iter().chain(last) {
        let wanted = match p.pays {
            Pays::Amount(n) => n,
            Pays::Share(ppm) => part(amount, ppm, MILLION),
            Pays::Agreement(ppm) => company_side(amount, (ppm / 100) as u32),
            Pays::Rest => left,
        };
        let paid = wanted.clamp(0, left.max(0));
        left -= paid;
        out.push((p.who, paid));
    }
    out.push((own, left));
    out
}

/// What each payer pays on one side and on the other.
pub type Sides<T> = Vec<(T, i64, i64)>;

/// How a membership stands on one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnDay {
    pub state: State,
    /// The price of a whole period, also while nobody is charged.
    pub price: i64,
    /// What is charged for a period that begins on this day.
    pub charged: i64,
}

/// What one side says about a membership: its own payer, the parts, and how it stands on a day.
pub struct Side<'a, T> {
    pub own: T,
    pub parts: &'a [Part<T>],
    pub on: &'a dyn Fn(NaiveDate) -> OnDay,
    /// The days on which that may change.
    pub turns: &'a [NaiveDate],
}

/// Why an import and Harbor would not charge the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    Currency,
    /// It has ended in the import and goes on in Harbor.
    Ended,
    /// It ends in Harbor, and the import goes on.
    EndsHere,
    Starts,
    FrozenThere,
    FrozenHere,
    Price,
    Payer,
}

impl Cause {
    pub fn text(self) -> &'static str {
        match self {
            Self::Currency => "currency",
            Self::Ended => "ended",
            Self::EndsHere => "ends_here_only",
            Self::Starts => "starts",
            Self::FrozenThere => "frozen_there",
            Self::FrozenHere => "frozen_here",
            Self::Price => "price",
            Self::Payer => "payer",
        }
    }
}

/// The first day on which an import and Harbor differ, every cause from then on, and what each payer pays on that day.
#[derive(Debug, PartialEq, Eq)]
pub struct Differ<T> {
    pub day: NaiveDate,
    pub causes: Vec<Cause>,
    pub sides: Sides<T>,
}

/// What is not the same from `from` on. Every day on which something changes is looked at, so that an answer about
/// one cause never hides another. Prices in two currencies are not compared.
pub fn apart<T: Copy + Ord>(import: &Side<T>, harbor: &Side<T>, from: NaiveDate, one_currency: bool) -> Option<Differ<T>> {
    let parts = import.parts.iter().chain(harbor.parts).flat_map(|p| [p.from, p.to.and_then(|d| d.checked_add_days(Days::new(1)))]).flatten();
    let turns = parts.chain(import.turns.iter().chain(harbor.turns).copied());
    let days: BTreeSet<NaiveDate> = turns.filter(|d| *d > from).chain([from]).collect();
    let mut first = None;
    let mut causes = BTreeSet::new();
    for day in days {
        let now = causes_on(import, harbor, day, one_currency);
        if first.is_none() && !now.is_empty() {
            first = Some(day);
        }
        causes.extend(now);
    }
    let day = first?;
    let sides = both((import, (import.on)(day).charged), (harbor, (harbor.on)(day).charged), day);
    Some(Differ { day, causes: causes.into_iter().collect(), sides })
}

fn causes_on<T: Copy + Ord>(import: &Side<T>, harbor: &Side<T>, day: NaiveDate, one_currency: bool) -> Vec<Cause> {
    let (there, here) = ((import.on)(day), (harbor.on)(day));
    // What costs nothing on the side that would charge it is no question.
    let one = |costs: i64, cause: Cause| if costs == 0 { Vec::new() } else { vec![cause] };
    let mut out = match (there.state, here.state) {
        (State::Ended | State::Pending, State::Ended | State::Pending) => return Vec::new(),
        (State::Ended, _) => return one(here.price, Cause::Ended),
        (_, State::Ended) => return one(there.price, Cause::EndsHere),
        (State::Pending, _) => return one(here.price, Cause::Starts),
        (_, State::Pending) => return one(there.price, Cause::Starts),
        (State::Frozen, State::Active) => one(here.price, Cause::FrozenThere),
        (State::Active, State::Frozen) => one(there.price, Cause::FrozenHere),
        _ => Vec::new(),
    };
    if (there.price, here.price) == (0, 0) {
        return out;
    }
    if !one_currency {
        out.push(Cause::Currency);
    } else if there.price != here.price {
        out.push(Cause::Price);
    }
    // Worked out from one price, so that another price alone is not another payer.
    let price = if here.price == 0 { there.price } else { here.price };
    if both((import, price), (harbor, price), day).iter().any(|(_, a, b)| a != b) {
        out.push(Cause::Payer);
    }
    out
}

/// What everybody pays of these amounts on a day, by one side and by the other.
fn both<T: Copy + Ord>(one: (&Side<T>, i64), other: (&Side<T>, i64), day: NaiveDate) -> Sides<T> {
    let mut sums: BTreeMap<T, (i64, i64)> = BTreeMap::new();
    for (who, n) in share(one.1, one.0.own, one.0.parts, day) {
        sums.entry(who).or_default().0 += n;
    }
    for (who, n) in share(other.1, other.0.own, other.0.parts, day) {
        sums.entry(who).or_default().1 += n;
    }
    sums.into_iter().filter(|(_, s)| *s != (0, 0)).map(|(who, (a, b))| (who, a, b)).collect()
}

/// The key in `Known` for shared memberships where files of this source said so before.
pub const SHARED: &str = "memberships shared";
/// The key in `Known` for every shared membership, also where somebody shared it in Harbor.
pub const SHARED_HERE: &str = "memberships shared in Harbor";
/// The key in `Known` that is there when the folder holds only what changed.
pub const CHANGES: &str = "only changes";

const FILE: &str = "membership_payers";

/// Who pays, by the key in the old system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Payer<'a> {
    Person(&'a str),
    Company(&'a str),
}

/// A row of memberships.csv with an id that came before. Empty where it says nothing.
pub(crate) struct Again {
    pub id: String,
    pub line: u64,
    pub payer: String,
    /// As it is shown, with its currency.
    pub price: String,
    pub time: Time,
}

/// What decides from when and until when a row is billed.
#[derive(Clone)]
pub(crate) struct Time {
    pub state: String,
    pub starts: String,
    pub ends: String,
    pub billed: String,
}

impl Time {
    fn of(r: &Row) -> Time {
        let [state, starts, ends, billed] = ["state", "starts_on", "ends_on", "billed_through"].map(|c| r.text(c).unwrap_or_default().to_string());
        Time { state, starts, ends, billed }
    }

    /// A row for one more person on a membership often has no dates at all.
    fn says_something(&self) -> bool {
        !(self.starts.is_empty() && self.ends.is_empty() && self.billed.is_empty())
    }

    /// Whether a later row says the same. One without the day it was billed through adds nothing. One without a last day does:
    /// it goes on.
    fn agrees(&self, later: &Time) -> bool {
        let billed = later.billed.is_empty() || later.billed == self.billed;
        billed && (&self.state, &self.starts, &self.ends) == (&later.state, &later.starts, &later.ends)
    }

    fn in_words(&self) -> String {
        let all = [("", &self.state), ("from ", &self.starts), ("billed through ", &self.billed), ("last day ", &self.ends)];
        let mut said: Vec<String> = all.iter().filter(|(_, v)| !v.is_empty()).map(|(what, v)| format!("{what}{}", clip(v))).collect();
        if self.ends.is_empty() {
            said.push("no last day".into());
        }
        said.join(", ")
    }
}

/// What could not be seen from accepted rows alone.
#[derive(Default)]
pub(crate) struct Seen {
    pub twice: Vec<Again>,
    /// Memberships that a refused row of membership_payers.csv is about.
    pub refused: HashSet<String>,
    /// Some rows of membership_payers.csv could not be read at all.
    pub unreadable: bool,
    /// Memberships, ways to pay and balances whose payer is in no list: the file, the row and the payer.
    pub strangers: Vec<(&'static str, String, String)>,
    /// Refused rows of memberships.csv that somebody pays for, as far as can be told.
    pub broken: Vec<Unbilled>,
    pub owing: Vec<Owing>,
    /// Refused rows of membership_people.csv: the membership and the person.
    pub covered: Vec<(String, String)>,
    /// Memberships that refused rows of price_changes.csv are about.
    pub priced: HashSet<String>,
    /// Rows that could be read and are not loaded after all, by file.
    pub dropped: Vec<(&'static str, Row)>,
}

pub fn payer_of(row: &Row) -> Option<Payer<'_>> {
    row.text("person_id").map(Payer::Person).or_else(|| row.text("company_id").map(Payer::Company))
}

pub fn pays_of(row: &Row) -> Pays {
    let whole = |c: &str| row.values.get(c).and_then(serde_json::Value::as_i64).unwrap_or_default();
    match row.text("pays") {
        Some("amount") => Pays::Amount(whole("amount")),
        Some("percent") if row.values.get("agreed") == Some(&json!(true)) => Pays::Agreement(whole("percent")),
        Some("percent") => Pays::Share(whole("percent")),
        _ => Pays::Rest,
    }
}

fn part_of(row: &Row) -> Option<Part<Payer<'_>>> {
    Some(Part { who: payer_of(row)?, pays: pays_of(row), from: day(row, "starts_on"), to: day(row, "ends_on") })
}

fn day(row: &Row, column: &str) -> Option<NaiveDate> {
    row.text(column).and_then(|d| d.parse().ok())
}

/// The first day of a membership that was not billed yet.
pub fn next_day(membership: &Row) -> Option<NaiveDate> {
    let starts = day(membership, "starts_on")?;
    Some(day(membership, "billed_through").and_then(|d| d.checked_add_days(Days::new(1))).map_or(starts, |d| d.max(starts)))
}

/// First day, last day and price. Without a last day it is the usual price from then on.
pub type PriceChange = (NaiveDate, Option<NaiveDate>, i64);

/// What a membership costs on a day, with the changes that are known already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prices {
    pub usual: i64,
    pub changes: Vec<PriceChange>,
}

impl Prices {
    pub fn on(&self, day: NaiveDate) -> i64 {
        let begun = || self.changes.iter().filter(move |c| c.0 <= day);
        let passing = begun().find(|c| c.1.is_some_and(|to| day <= to));
        passing.or_else(|| begun().filter(|c| c.1.is_none()).max_by_key(|c| c.0)).map_or(self.usual, |c| c.2)
    }

    pub fn turns(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        self.changes.iter().flat_map(|c| [Some(c.0), c.1.and_then(|d| d.checked_add_days(Days::new(1)))]).flatten()
    }
}

/// What is said about memberships outside their own row.
struct About<'a> {
    payers: HashMap<&'a str, Vec<&'a Row>>,
    prices: HashMap<&'a str, Vec<PriceChange>>,
}

impl<'a> About<'a> {
    fn read(files: &'a [CheckedFile]) -> Self {
        let mut payers: HashMap<&str, Vec<&Row>> = HashMap::new();
        for r in rows(files, FILE) {
            payers.entry(r.text("membership_id").unwrap_or_default()).or_default().push(r);
        }
        let mut prices: HashMap<&str, Vec<PriceChange>> = HashMap::new();
        for r in rows(files, "price_changes") {
            if let (Some(id), Some(from)) = (r.text("membership_id"), day(r, "starts_on")) {
                prices.entry(id).or_default().push((from, day(r, "ends_on"), minor(r)));
            }
        }
        Self { payers, prices }
    }

    fn payers(&self, membership: &Row) -> &[&'a Row] {
        self.payers.get(membership.id.as_str()).map(Vec::as_slice).unwrap_or_default()
    }

    fn prices(&self, membership: &Row) -> Prices {
        Prices { usual: minor(membership), changes: self.prices.get(membership.id.as_str()).cloned().unwrap_or_default() }
    }
}

fn rows<'a>(files: &'a [CheckedFile], name: &str) -> &'a [Row] {
    files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default()
}

/// A file with nothing but its heading says nothing.
fn filled(files: &[CheckedFile], name: &str) -> bool {
    files.iter().any(|f| f.spec.name == name && f.total > 0)
}

fn minor(row: &Row) -> i64 {
    row.values.get("amount").and_then(serde_json::Value::as_i64).unwrap_or_default()
}

/// Somebody who pays, by the file that lists them and their key in it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Listed {
    pub file: String,
    pub key: String,
}

fn listed(p: Payer) -> Listed {
    match p {
        Payer::Person(key) => Listed { file: "people".into(), key: key.into() },
        Payer::Company(key) => Listed { file: "companies".into(), key: key.into() },
    }
}

/// Who pays for one membership, how much, and on which days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paying {
    pub own: Listed,
    pub parts: Vec<Part<Listed>>,
    pub currency: String,
    pub prices: Prices,
    pub first: NaiveDate,
    /// The last day it costs anything.
    pub last: Option<NaiveDate>,
    /// First and last day of each freeze.
    pub freezes: Vec<(NaiveDate, Option<NaiveDate>)>,
    /// The last day that was billed there.
    pub billed: Option<NaiveDate>,
}

impl Paying {
    pub fn on(&self, day: NaiveDate) -> OnDay {
        let state = if self.last.is_some_and(|last| last < day) {
            State::Ended
        } else if day < self.first {
            State::Pending
        } else if self.freezes.iter().any(|f| within(f.0, f.1, day)) {
            State::Frozen
        } else {
            State::Active
        };
        let price = self.prices.on(day);
        OnDay { state, price, charged: if state == State::Active { price } else { 0 } }
    }

    pub fn turns(&self) -> Vec<NaiveDate> {
        let after = |d: Option<NaiveDate>| d.and_then(|d| d.checked_add_days(Days::new(1)));
        let freezes = self.freezes.iter().flat_map(|f| [Some(f.0), after(f.1)]).flatten();
        self.prices.turns().chain(freezes).chain([self.first]).chain(after(self.last)).collect()
    }
}

/// What the files say about who pays, by the membership's id. The state in a file is that of `today`.
pub fn paying(files: &[CheckedFile], today: NaiveDate) -> HashMap<&str, Paying> {
    let about = About::read(files);
    let mut frozen: HashMap<&str, Vec<(NaiveDate, Option<NaiveDate>)>> = HashMap::new();
    for r in rows(files, "freezes") {
        if let (Some(id), Some(from)) = (r.text("membership_id"), day(r, "starts_on")) {
            frozen.entry(id).or_default().push((from, day(r, "ends_on")));
        }
    }
    let one = |m: &Row| {
        let mut prices = about.prices(m);
        prices.changes.sort_unstable();
        let parts = about.payers(m).iter().filter_map(|r| part_of(r));
        let first = day(m, "starts_on")?;
        // One that has ended without a last day costs nothing any more.
        let ended = || (m.text("state") == Some("ended")).then(|| first.pred_opt()).flatten();
        let mut freezes = frozen.get(m.id.as_str()).cloned().unwrap_or_default();
        // Frozen now and no dates that say so: it lies between the freezes that have some.
        if m.text("state") == Some("frozen") && !freezes.iter().any(|f| within(f.0, f.1, today)) {
            let since = freezes.iter().filter_map(|f| f.1?.succ_opt()).filter(|d| *d <= today).fold(first, NaiveDate::max);
            let until = freezes.iter().filter(|f| f.0 > today).filter_map(|f| f.0.pred_opt()).min();
            freezes.push((since, until));
        }
        freezes.sort_unstable();
        Some(Paying {
            own: listed(Payer::Person(m.text("payer_person_id").unwrap_or_default())),
            parts: parts.map(|p| Part { who: listed(p.who), pays: p.pays, from: p.from, to: p.to }).collect(),
            currency: m.text("currency").unwrap_or_default().into(),
            prices,
            first,
            last: day(m, "ends_on").or_else(ended),
            freezes,
            billed: day(m, "billed_through"),
        })
    };
    rows(files, "memberships").iter().filter_map(|m| Some((m.id.as_str(), one(m)?))).collect()
}

fn first_of<'a>(about: &About<'a>, membership: &'a Row) -> Vec<(Payer<'a>, i64)> {
    let own = Payer::Person(membership.text("payer_person_id").unwrap_or_default());
    let Some(first) = next_day(membership) else { return Vec::new() };
    let parts: Vec<Part<Payer>> = about.payers(membership).iter().filter_map(|r| part_of(r)).collect();
    let mut sums: BTreeMap<Payer, i64> = BTreeMap::new();
    for (who, n) in share(about.prices(membership).on(first), own, &parts, first) {
        *sums.entry(who).or_default() += n;
    }
    sums.into_iter().filter(|s| s.1 != 0).collect()
}

/// What each payer owes for the first whole period that is not billed yet, by the membership's id.
pub fn first_bills(files: &[CheckedFile]) -> HashMap<&str, Vec<(Payer<'_>, i64)>> {
    let about = About::read(files);
    rows(files, "memberships").iter().map(|m| (m.id.as_str(), first_of(&about, m))).collect()
}

/// Checks everybody who pays for one membership together. An answer that is no error is worth knowing.
fn judge(membership: &Row, rows: &[&Row], prices: &Prices, harbors: bool) -> Result<Option<String>, String> {
    let currency = membership.text("currency").unwrap_or_default();
    let write = |n: i64| format!("{} {currency}", money::format(n, currency));
    if let Some(r) = rows.iter().find(|r| r.text("currency").is_some_and(|c| c != currency)) {
        return Err(format!("Line {} is in {} and the membership is in {currency}", r.line, r.text("currency").unwrap_or_default()));
    }
    let rests: Vec<_> = rows.iter().filter(|r| pays_of(r) == Pays::Rest).collect();
    if let [a, b, ..] = rests[..] {
        return Err(format!("Two rows pay the rest, in lines {} and {}. Only one can", a.line, b.line));
    }
    for (n, a) in rows.iter().enumerate() {
        let meets = |b: &&&Row| {
            payer_of(a) == payer_of(b)
                && day(a, "starts_on").is_none_or(|d| day(b, "ends_on").is_none_or(|e| d <= e))
                && day(b, "starts_on").is_none_or(|d| day(a, "ends_on").is_none_or(|e| d <= e))
        };
        if let Some(b) = rows[n + 1..].iter().find(meets) {
            return Err(format!("The same payer is in lines {} and {} for the same days. Make them one row", a.line, b.line));
        }
    }
    let Some(first) = next_day(membership) else { return Ok(None) };
    let last = day(membership, "ends_on").unwrap_or(NaiveDate::MAX);
    if membership.text("state") == Some("ended") || first > last {
        return Ok(None);
    }
    let changes = rows.iter().flat_map(|r| [day(r, "starts_on"), day(r, "ends_on").and_then(|d| d.checked_add_days(Days::new(1)))]).flatten();
    let days: BTreeSet<NaiveDate> = [first].into_iter().chain(changes.chain(prices.turns()).filter(|d| *d > first && *d <= last)).collect();
    let mut told = None;
    for on in days {
        let now: Vec<Part<bool>> = rows
            .iter()
            .filter_map(|r| part_of(r))
            .map(|p| Part { who: true, pays: p.pays, from: p.from, to: p.to })
            .filter(|p| p.from.is_none_or(|d| d <= on) && p.to.is_none_or(|d| d >= on))
            .collect();
        let price = prices.on(on);
        // Nobody shares it on this day, so its own payer pays all of it. In a free time nobody pays.
        if now.is_empty() || price <= 0 {
            continue;
        }
        let amounts = now.iter().map(|p| if let Pays::Amount(n) = p.pays { n } else { 0 }).fold(0, i64::saturating_add);
        let ppm: i64 = now.iter().map(|p| if let Pays::Share(n) = p.pays { n } else { 0 }).sum();
        let parts = amounts.saturating_add(part(price, ppm, MILLION));
        let left: i64 = share(price, false, &now, on).iter().filter(|p| !p.0).map(|p| p.1).sum();
        if parts > price || ppm > MILLION {
            let message = format!("On {on} the parts come to {} and the price is {}", write(parts), write(price));
            if !harbors {
                return Err(message);
            }
            told = Some(format!("{message}. The last to pay pays less."));
        } else if left > 0 {
            return Err(format!(
                "On {on} the parts come to {} and the price is {}. Say who pays the other {} with a row that pays rest",
                write(price - left),
                write(price),
                write(left)
            ));
        }
    }
    Ok(told)
}

fn problem(severity: Severity, file: &str, row: Option<&Row>, column: Option<&str>, message: String) -> Problem {
    Problem {
        severity,
        file: file.into(),
        line: row.map(|r| r.line),
        old_id: row.map(|r| r.id.clone()),
        column: column.map(Into::into),
        message,
        kind: None,
        value: None,
    }
}

/// A membership that is not loaded because nobody can say who pays how much of it, or what was billed. Nobody bills it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsettled {
    pub id: String,
    pub club: String,
    pub currency: String,
    pub amount_minor: i64,
}

/// A membership that is paid for in the old system and refused here, for whatever reason, so that nobody would bill it.
/// What its row does not say in a way that can be read is empty, and it counts as paid until the row says otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unbilled {
    pub id: String,
    /// Its rows in memberships.csv.
    pub lines: Vec<u64>,
    /// What it has in common with others, where the refusal itself is about this one only.
    pub cause: Option<String>,
    pub club: String,
    pub plan: String,
    pub currency: String,
    /// Every price its rows name. Nothing when none can be read.
    pub prices: Vec<i64>,
    /// Everybody the files name as a payer.
    pub payers: Vec<Listed>,
    /// Whom it covers, by the key in the old system.
    pub covers: Vec<String>,
    /// The first day that is not billed yet.
    pub from: Option<NaiveDate>,
}

/// What a refused row of balances.csv says. What it does not say is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owing {
    pub line: u64,
    pub id: String,
    pub payer: Option<Listed>,
    pub club: String,
    pub currency: String,
    /// As it was sent.
    pub amount: String,
    /// Negative for credit. Nothing when it cannot be read.
    pub amount_minor: Option<i64>,
}

/// Whether an accepted row costs anything after the last day that was billed.
fn is_paid(about: &About, r: &Row) -> bool {
    let over = r.text("state") == Some("ended") || day(r, "ends_on").zip(day(r, "billed_through")).is_some_and(|(last, billed)| last <= billed);
    !over && (minor(r) != 0 || !about.prices(r).changes.is_empty())
}

/// What an accepted row says, without whom it covers.
fn unbilled(about: &About, r: &Row) -> Unbilled {
    let payers: BTreeSet<Payer> = about.payers(r).iter().filter_map(|x| payer_of(x)).chain(r.text("payer_person_id").map(Payer::Person)).collect();
    Unbilled {
        id: r.id.clone(),
        lines: vec![r.line],
        cause: None,
        club: r.text("club_id").unwrap_or_default().into(),
        plan: r.text("plan_id").unwrap_or_default().into(),
        currency: r.text("currency").unwrap_or_default().into(),
        prices: vec![minor(r)],
        payers: payers.into_iter().map(listed).collect(),
        covers: Vec::new(),
        from: next_day(r),
    }
}

fn cover<'a>(all: &mut [Unbilled], people: impl Iterator<Item = (&'a str, &'a str)>) {
    let mut at: HashMap<String, Vec<String>> = all.iter().filter(|u| !u.id.is_empty()).map(|u| (u.id.clone(), Vec::new())).collect();
    for (membership, person) in people {
        if let Some(covers) = at.get_mut(membership) {
            covers.push(person.into());
        }
    }
    for u in all {
        u.covers = at.remove(&u.id).unwrap_or_default();
    }
}

fn covered(files: &[CheckedFile]) -> impl Iterator<Item = (&str, &str)> {
    rows(files, "membership_people").iter().filter_map(|r| r.text("membership_id").zip(r.text("person_id")))
}

/// Accepted rows of memberships.csv, by their lines, that could not be saved in the end.
pub fn not_saved(files: &[CheckedFile], lines: &HashSet<u64>) -> Vec<Unbilled> {
    let about = About::read(files);
    let mut all: Vec<Unbilled> =
        rows(files, "memberships").iter().filter(|r| lines.contains(&r.line) && is_paid(&about, r)).map(|r| unbilled(&about, r)).collect();
    cover(&mut all, covered(files));
    all
}

/// Who pays for one membership, in the words of the files.
fn told_payers(membership: &Row, rows: &[&Row], own: &str, price: &str) -> String {
    let currency = membership.text("currency").unwrap_or_default();
    let mut all: Vec<String> = Vec::new();
    for r in rows {
        let (Some(Payer::Person(who) | Payer::Company(who)), n) = (payer_of(r), minor(r)) else { continue };
        all.push(match pays_of(r) {
            Pays::Amount(_) => format!("{} {}", clip(who), money::format(n, currency)),
            Pays::Share(ppm) | Pays::Agreement(ppm) => format!("{} {} percent", clip(who), written(ppm)),
            Pays::Rest => format!("{} the rest", clip(who)),
        });
    }
    if all.is_empty() {
        all.push(own.into());
    }
    format!("Nobody is billed for it until this is settled. The price is {price}. Who pays: {}.", all.join(", "))
}

pub(crate) fn priced(amount: &str, currency: &str) -> String {
    format!("{amount} {currency}").trim_end().into()
}

/// Millionths as a percent, without zeros at the end.
pub fn written(ppm: i64) -> String {
    let text = format!("{}.{:04}", ppm / 10_000, ppm % 10_000);
    text.trim_end_matches('0').trim_end_matches('.').into()
}

/// Refuses every membership whose payers cannot be settled, with everything that points at it. Loaded
/// without them, its own payer would get the whole bill. Runs last, because prices come after payers.
/// Says too which paid memberships nobody would bill, these and those that were refused before.
pub(crate) fn settle(
    files: &mut [CheckedFile],
    seen: &mut Seen,
    known: &Known,
    harbors: bool,
    problems: &mut Vec<Problem>,
) -> (Vec<Unsettled>, Vec<Unbilled>, [HashSet<String>; 2]) {
    let broken = std::mem::take(&mut seen.broken);
    let mut left: Vec<Unbilled> = Vec::new();
    let has_file = filled(files, FILE);
    let changes = known.contains_key(CHANGES);
    let shared = |id: &str| [SHARED, SHARED_HERE].map(|k| known.get(k).is_some_and(|s| s.contains(id)));
    let mut unsettled = Vec::new();
    let mut found = Vec::new();
    let mut warned = Vec::new();
    // Rows of membership_payers.csv that need no part of their own, and those that are an agreement with a company.
    let mut own_rows: HashSet<String> = HashSet::new();
    let mut agreed: HashSet<String> = HashSet::new();
    let mut left_as_is: BTreeSet<String> = BTreeSet::new();
    let mut made_here: BTreeSet<String> = BTreeSet::new();
    let mut twice: HashMap<&str, Vec<&Again>> = HashMap::new();
    for a in &seen.twice {
        twice.entry(a.id.as_str()).or_default().push(a);
    }
    let paid_again: HashSet<&str> = broken.iter().filter(|u| u.prices != [0]).map(|u| u.id.as_str()).collect();
    // What the later rows of one membership say, so that all of them are looked at and answered as one.
    let mut alike: HashMap<u64, (String, String)> = HashMap::new();
    {
        let about = About::read(files);
        for r in rows(files, "memberships") {
            let id = r.id.as_str();
            let own = Payer::Person(r.text("payer_person_id").unwrap_or_default());
            let mine = about.payers(r);
            let again = twice.get(id).map(Vec::as_slice).unwrap_or_default();
            let named: BTreeSet<&str> = again.iter().map(|t| t.payer.as_str()).filter(|p| !p.is_empty()).chain(r.text("payer_person_id")).collect();
            let currency = r.text("currency").unwrap_or_default();
            let mut prices = vec![priced(&money::format(minor(r), currency), currency)];
            for a in again.iter().filter(|a| !a.price.is_empty()) {
                if !prices.contains(&a.price) {
                    prices.push(a.price.clone());
                }
            }
            // Rows that differ are one question, also when only one of them is paid.
            let paid = is_paid(&about, r) || paid_again.contains(id);
            let mut times = vec![Time::of(r)];
            for a in again.iter().filter(|a| paid && a.time.says_something()) {
                if !times.iter().any(|t| t.agrees(&a.time)) {
                    times.push(a.time.clone());
                }
            }
            let two = named.len() > 1 || prices.len() > 1 || times.len() > 1;
            let price = prices.join(" or ");
            let own_payer = named.iter().map(|n| clip(n)).collect::<Vec<_>>().join(" or ");
            let reason: Option<(String, String)> = if two {
                let differ: Vec<(&str, String)> = [
                    (named.len() > 1, "they do not name the same payer", own_payer.clone()),
                    (prices.len() > 1, "they do not have the same price", price.clone()),
                    (times.len() > 1, "they do not have the same state and days", times.iter().map(Time::in_words).collect::<Vec<_>>().join("; or ")),
                ]
                .into_iter()
                .filter(|d| d.0)
                .map(|(_, what, all)| (what, format!("{what}: {all}")))
                .collect();
                let cause = format!("There are several rows for one membership, and {}.", differ.iter().map(|d| d.0).collect::<Vec<_>>().join(", and "));
                let what = format!(
                    "The file has several rows for this membership, and {}. Harbor does not choose between them. Keep one row, and name everybody who pays in membership_payers.csv.",
                    differ.iter().map(|d| d.1.as_str()).collect::<Vec<_>>().join(", and ")
                );
                Some((cause, what))
            } else if seen.unreadable {
                let what = "membership_payers.csv could not be read in full, so nobody knows whether others pay for it too.";
                Some((what.into(), what.into()))
            } else if seen.refused.contains(id) {
                let what = "A row about who pays for it was refused in membership_payers.csv.";
                Some((what.into(), what.into()))
            } else {
                match judge(r, mine, &about.prices(r), harbors) {
                    Err(e) => Some(("The rows in membership_payers.csv do not settle who pays how much.".into(), format!("{e}, in membership_payers.csv."))),
                    Ok(told) => {
                        warned.extend(told.map(|t| problem(Severity::Warning, FILE, mine.first().copied(), None, t)));
                        None
                    }
                }
            };
            if let Some((cause, reason)) = reason {
                let message = format!("{reason} {}", told_payers(r, mine, &own_payer, &price));
                if two {
                    alike.extend(again.iter().map(|t| (t.line, (message.clone(), cause.clone()))));
                }
                let one = problem(Severity::Refused, "memberships", Some(r), Some("payer_person_id"), message);
                // The full one repeats what the rows say, whatever stands there.
                found.push(Problem { kind: two.then(|| cause.clone()), ..one });
                if is_paid(&about, r) || two && paid {
                    let mut u = unbilled(&about, r);
                    if two {
                        let payers: BTreeSet<Payer> = named.iter().map(|n| Payer::Person(n)).chain(mine.iter().filter_map(|x| payer_of(x))).collect();
                        u.payers = payers.into_iter().map(listed).collect();
                        u.lines.extend(again.iter().map(|a| a.line));
                    }
                    left.push(Unbilled { cause: Some(cause), ..u });
                }
                unsettled.push(Unsettled {
                    id: id.into(),
                    club: r.text("club_id").unwrap_or_default().into(),
                    currency: r.text("currency").unwrap_or_default().into(),
                    amount_minor: minor(r),
                });
                continue;
            }
            if mine.is_empty() && (!has_file || changes) {
                let [by_files, at_all] = shared(id);
                if by_files {
                    left_as_is.insert(id.into());
                } else if at_all {
                    made_here.insert(id.into());
                }
            }
            if mine.iter().any(|x| pays_of(x) == Pays::Rest && payer_of(x) != Some(own)) {
                continue;
            }
            // Whoever pays what is left needs no part of their own.
            let (theirs, others): (Vec<&Row>, Vec<&Row>) = mine.iter().copied().partition(|x| payer_of(x) == Some(own));
            own_rows.extend(theirs.iter().map(|x| x.id.clone()));
            if by_agreement(&others) {
                agreed.extend(others.iter().map(|x| x.id.clone()));
            }
        }
        if !left_as_is.is_empty() {
            let message = format!(
                "Others paid a part of these when they were loaded before, and membership_payers.csv says nothing about them now: {}. Harbor keeps the parts as they are. To end one, send its rows with a last day.",
                named(left_as_is.iter().map(String::as_str))
            );
            warned.push(problem(Severity::Warning, "memberships", None, None, message));
        }
        if !made_here.is_empty() {
            let message = format!(
                "Somebody shared the bill of these in Harbor, and the files name one payer: {}. Harbor keeps the parts as they are.",
                named(made_here.iter().map(String::as_str))
            );
            warned.push(problem(Severity::Warning, "memberships", None, None, message));
        }
    }
    for p in problems.iter_mut().filter(|p| p.file == "memberships" && p.column.as_deref() == Some("id")) {
        if let Some((message, cause)) = p.line.and_then(|line| alike.remove(&line)) {
            (p.column, p.message, p.kind, p.value) = (Some("payer_person_id".into()), message, Some(cause), None);
        }
    }
    let gone: HashSet<&str> = unsettled.iter().map(|u| u.id.as_str()).collect();
    let here: HashSet<String> = rows(files, "memberships").iter().filter(|r| !gone.contains(r.id.as_str())).map(|r| r.id.clone()).collect();
    let billed: HashSet<String> = {
        let about = About::read(files);
        rows(files, "memberships").iter().filter(|r| here.contains(&r.id) && is_paid(&about, r)).map(|r| r.id.clone()).collect()
    };
    let mut at: HashMap<String, usize> = left.iter().enumerate().map(|(n, u)| (u.id.clone(), n)).collect();
    for u in broken {
        // Another row of the same membership is taken and will be billed.
        if billed.contains(&u.id) || u.prices == [0] && !seen.priced.contains(&u.id) {
            continue;
        }
        match at.get(&u.id).filter(|_| !u.id.is_empty()) {
            Some(&at_row) => {
                for line in u.lines {
                    if !left[at_row].lines.contains(&line) {
                        left[at_row].lines.push(line);
                    }
                }
                for n in u.prices {
                    if !left[at_row].prices.contains(&n) {
                        left[at_row].prices.push(n);
                    }
                }
                for p in u.payers {
                    if !left[at_row].payers.contains(&p) {
                        left[at_row].payers.push(p);
                    }
                }
            }
            None => {
                at.insert(u.id.clone(), left.len());
                left.push(u);
            }
        }
    }
    cover(&mut left, covered(files).chain(seen.covered.iter().map(|(membership, person)| (membership.as_str(), person.as_str()))));
    if !gone.is_empty() {
        drop_with(files, &gone, known, &mut found, &mut seen.dropped);
    }
    if let Some(f) = files.iter_mut().find(|f| f.spec.name == FILE) {
        f.rows.retain_mut(|r| {
            if r.text("membership_id").is_some_and(|m| here.contains(m)) {
                r.values.insert("own".into(), json!(own_rows.contains(&r.id)));
                r.values.insert("agreed".into(), json!(agreed.contains(&r.id)));
                return true;
            }
            found.push(problem(Severity::Refused, FILE, Some(&*r), Some("membership_id"), ALONE.into()));
            seen.dropped.push((FILE, r.clone()));
            false
        });
    }
    // On top of the report, before every other row that was refused.
    problems.splice(0..0, found);
    problems.append(&mut warned);
    (unsettled, left, [left_as_is, made_here].map(|s| s.into_iter().collect()))
}

/// Whether Harbor can keep these as an agreement with a company, which bills to the day. That holds one
/// company at a time and hundredths of a percent.
fn by_agreement(others: &[&Row]) -> bool {
    let plain = |r: &&Row| matches!((payer_of(r), pays_of(r)), (Some(Payer::Company(_)), Pays::Share(ppm)) if ppm % 100 == 0);
    let meet = |a: &Row, b: &Row| {
        day(a, "starts_on").is_none_or(|d| day(b, "ends_on").is_none_or(|e| d <= e))
            && day(b, "starts_on").is_none_or(|d| day(a, "ends_on").is_none_or(|e| d <= e))
    };
    others.iter().all(plain) && others.iter().enumerate().all(|(n, a)| others[n + 1..].iter().all(|b| !meet(a, b)))
}

/// Takes these memberships out of the folder, and then every row that points at something taken out,
/// file by file in loading order. What was loaded before can still be pointed at.
fn drop_with(files: &mut [CheckedFile], memberships: &HashSet<&str>, known: &Known, found: &mut Vec<Problem>, dropped: &mut Vec<(&'static str, Row)>) {
    let mut gone: HashMap<&'static str, HashSet<String>> = HashMap::from([("memberships", memberships.iter().map(|m| (*m).to_string()).collect())]);
    for f in files.iter_mut() {
        if f.spec.name == "memberships" {
            f.rows.retain(|r| {
                let stays = !memberships.contains(r.id.as_str());
                if !stays {
                    dropped.push(("memberships", r.clone()));
                }
                stays
            });
            continue;
        }
        if f.spec.name == FILE {
            continue;
        }
        let mut out = HashSet::new();
        f.rows.retain(|r| {
            let lost = f.spec.columns.iter().find_map(|c| {
                let Kind::Ref(to) = c.kind else { return None };
                let id = r.text(c.name)?;
                let lost = gone.get(to).is_some_and(|g| g.contains(id)) && !known.get(to).is_some_and(|k| k.contains(id));
                lost.then(|| {
                    (
                        c.name,
                        clip(id),
                        format!("points at \"{}\", which is not in {to}.csv or was refused there.", clip(id)),
                        format!("{} points at something that is not in {to}.csv or was refused there.", c.name),
                    )
                })
            });
            let Some((column, value, message, kind)) = lost else { return true };
            let one = problem(Severity::Refused, f.spec.name, Some(r), Some(column), format!("{column} {message}"));
            found.push(Problem { kind: Some(kind), value: Some(value), ..one });
            dropped.push((f.spec.name, r.clone()));
            out.insert(r.id.clone());
            false
        });
        if !out.is_empty() {
            gone.insert(f.spec.name, out);
        }
    }
}

/// What a folder says about who shares a bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Said {
    /// membership_payers.csv is there.
    File,
    /// There is no membership.
    Nothing,
    /// The file came with an earlier import and is missing now.
    Before,
    /// No file says it, so a person has to.
    Nobody,
    /// Only what changed was sent, which cannot answer it.
    Changes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub said: Said,
    /// Memberships that what was paid or billed before shows with more payers than one. While there
    /// is one, the answer cannot be that nobody shares.
    pub against: Vec<String>,
}

pub(crate) fn told(files: &[CheckedFile], known: &Known, harbors: bool, problems: &mut Vec<Problem>) -> Told {
    let sent = files.iter().any(|f| f.spec.name == "memberships" && f.total > 0);
    let said = if harbors || filled(files, FILE) {
        Said::File
    } else if known.contains_key(CHANGES) {
        Said::Changes
    } else if known.get(SHARED).is_some_and(|s| !s.is_empty()) {
        Said::Before
    } else if sent {
        Said::Nobody
    } else {
        Said::Nothing
    };
    let against = if said == Said::File { BTreeSet::new() } else { evidence(files) };
    if !against.is_empty() {
        let message = format!(
            "Payments or invoices show that somebody else pays a part of these: {}. Say who pays how much in membership_payers.csv.",
            named(against.iter().map(String::as_str))
        );
        problems.push(problem(Severity::Warning, "memberships", None, None, message));
    }
    Told { said, against: against.into_iter().collect() }
}

/// Memberships that two payers paid for in the same days, or whose payer paid less than the price for
/// the last whole period.
fn evidence(files: &[CheckedFile]) -> BTreeSet<String> {
    struct Paid<'a> {
        who: Payer<'a>,
        from: NaiveDate,
        to: NaiveDate,
        whole: bool,
        minor: i64,
    }
    let about = About::read(files);
    let cadence: HashMap<&str, &str> = rows(files, "plans").iter().filter_map(|p| Some((p.id.as_str(), p.text("billing_cadence")?))).collect();
    let mut out = BTreeSet::new();
    for (name, on) in [("payments", "paid_on"), ("invoices", "issued_on")] {
        let mut by: HashMap<&str, Vec<Paid>> = HashMap::new();
        for r in rows(files, name) {
            let back = r.values.get("refunded").and_then(serde_json::Value::as_i64).unwrap_or_default();
            if r.text("result") == Some("declined") || minor(r) - back <= 0 {
                continue;
            }
            let who = r.text("payer_person_id").map(Payer::Person).or_else(|| r.text("payer_company_id").map(Payer::Company));
            let (Some(m), Some(who), Some(on)) = (r.text("membership_id"), who, day(r, on)) else { continue };
            let period = day(r, "period_from").zip(day(r, "period_to"));
            let (from, to) = period.unwrap_or((on, on));
            by.entry(m).or_default().push(Paid { who, from, to, whole: period.is_some(), minor: minor(r) - back });
        }
        for m in rows(files, "memberships") {
            let Some(paid) = by.get(m.id.as_str()) else { continue };
            let two = paid.iter().enumerate().any(|(n, a)| paid[n + 1..].iter().any(|b| a.who != b.who && a.from <= b.to && b.from <= a.to));
            let months = match m.text("plan_id").and_then(|p| cadence.get(p)) {
                Some(&"monthly") => 1,
                Some(&"yearly") => 12,
                _ => 0,
            };
            let last = paid.iter().filter(|p| p.whole && months > 0 && p.from.checked_add_months(Months::new(months)).and_then(|d| d.pred_opt()) == Some(p.to));
            let less = last.max_by_key(|p| p.from).is_some_and(|l| {
                let sum: i64 = paid.iter().filter(|p| (p.from, p.to) == (l.from, l.to)).map(|p| p.minor).sum();
                sum < about.prices(m).on(l.from)
            });
            if two || less {
                out.insert(m.id.clone());
            }
        }
    }
    out
}

const ALONE: &str = "The membership is not in this folder, or was refused. Send a membership and everybody who pays for it together.";

/// A long list, cut short.
fn named<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    let ids: BTreeSet<&str> = ids.into_iter().collect();
    let more = if ids.len() > 10 { format!(" and {} more", ids.len() - 10) } else { String::new() };
    ids.iter().take(10).map(|i| clip(i)).collect::<Vec<_>>().join(", ") + &more
}

/// Those who pay a part and have no way to pay, and what in older files hints that others pay too.
pub(crate) fn hints(files: &[CheckedFile], seen: &Seen, known: &Known, harbors: bool, problems: &mut Vec<Problem>) {
    let refused_people: HashSet<&str> =
        problems.iter().filter(|p| p.file == "people" && p.severity == Severity::Refused).filter_map(|p| p.old_id.as_deref()).collect();
    let mut strangers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (file, id, payer) in &seen.strangers {
        if !refused_people.contains(payer.as_str()) {
            strangers.entry(file).or_default().push(id);
        }
    }
    let mut found = Vec::new();
    if !filled(files, "companies") {
        for (file, ids) in strangers {
            found.push(problem(
                Severity::Warning,
                file,
                None,
                None,
                format!(
                    "The payer of these is in no list: {}. If a company pays them, name it in companies.csv. If a person does, add them to people.csv.",
                    named(ids)
                ),
            ));
        }
    }
    let memberships: HashMap<&str, &Row> = rows(files, "memberships").iter().map(|r| (r.id.as_str(), r)).collect();
    if filled(files, FILE) {
        let changes = known.contains_key(CHANGES);
        let methods: HashSet<(Payer, &str)> = rows(files, "payment_methods")
            .iter()
            .filter_map(|r| {
                let who = r.text("payer_person_id").map(Payer::Person).or_else(|| r.text("payer_company_id").map(Payer::Company))?;
                Some((who, r.text("club_id")?))
            })
            .collect();
        let charged: HashSet<&str> = rows(files, "companies").iter().filter(|r| r.text("collect") == Some("charge")).map(|r| r.id.as_str()).collect();
        for r in rows(files, FILE) {
            let Some((m, who)) = r.text("membership_id").and_then(|m| memberships.get(m)).zip(payer_of(r)) else { continue };
            let needs = match who {
                Payer::Person(_) => true,
                Payer::Company(c) => charged.contains(c),
            };
            let over = m.text("state") == Some("ended") || day(r, "ends_on").zip(next_day(m)).is_some_and(|(e, n)| e < n);
            // With only what changed, the way to pay may have come before.
            if needs && !over && !changes && !m.text("club_id").is_some_and(|c| methods.contains(&(who, c))) {
                let who = match who {
                    Payer::Person(p) | Payer::Company(p) => clip(p),
                };
                let message = format!("{who} pays part of membership {} and has no way to pay at its club in payment_methods.csv.", clip(&m.id));
                found.push(problem(Severity::Warning, FILE, Some(r), None, message));
            }
        }
    } else if !harbors {
        let mut pays: HashMap<&str, HashSet<&str>> = HashMap::new();
        for r in rows(files, "relationships").iter().filter(|r| r.text("kind") == Some("payer") && r.text("ends_on").is_none()) {
            if let (Some(from), Some(to)) = (r.text("from_person_id"), r.text("to_person_id")) {
                pays.entry(to).or_default().insert(from);
            }
        }
        let shared: HashSet<&str> = rows(files, "membership_people")
            .iter()
            .filter(|r| r.text("ends_on").is_none())
            .filter_map(|r| {
                let m = memberships.get(r.text("membership_id")?).filter(|m| m.text("state") != Some("ended"))?;
                let own = m.text("payer_person_id")?;
                pays.get(r.text("person_id")?)?.iter().any(|p| *p != own).then_some(m.id.as_str())
            })
            .collect();
        if !shared.is_empty() {
            let message = format!(
                "relationships.csv names another payer for somebody on these: {}. Harbor bills payer_person_id for all of it. If they share the price, say so in membership_payers.csv.",
                named(shared)
            );
            found.push(problem(Severity::Warning, "memberships", None, None, message));
        }
    }
    problems.append(&mut found);
}

/// Companies that may be one, under names that differ a little. They are asked about and never made one.
pub(crate) fn alike(companies: &[Row], problems: &mut Vec<Problem>) {
    // Every way to leave one letter out, so that a slip of one letter meets.
    let close = |key: &str| -> Vec<String> {
        let letters: Vec<char> = key.chars().collect();
        let less = (0..letters.len()).filter(|_| letters.len() >= 8).map(|n| letters[..n].iter().chain(&letters[n + 1..]).collect());
        [key.to_string()].into_iter().chain(less).collect()
    };
    let mut names: HashMap<String, &Row> = HashMap::new();
    let mut taxes: HashMap<String, &Row> = HashMap::new();
    for r in companies {
        let name = r.text("name").unwrap_or_default();
        let keys = close(&bare(name));
        let tax: String = r.text("tax_number").unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        if let Some(first) = taxes.get(&tax).filter(|_| !tax.is_empty()).or_else(|| keys.iter().find_map(|k| names.get(k))) {
            let message = format!(
                "\"{}\" may be the same company as \"{}\" in line {}. Harbor keeps two. If they are one, give both the same id in the old system.",
                clip(name),
                clip(first.text("name").unwrap_or_default()),
                first.line
            );
            problems.push(problem(Severity::Warning, "companies", Some(r), Some("name"), message));
        }
        for k in keys.into_iter().filter(|k| !k.is_empty()) {
            names.entry(k).or_insert(r);
        }
        if !tax.is_empty() {
            taxes.entry(tax).or_insert(r);
        }
    }
}

/// A company's name without what only says that it is one.
fn bare(name: &str) -> String {
    let plain: String = name.to_lowercase().replace('&', " and ").chars().map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' }).collect();
    let words: Vec<String> = plain.split_whitespace().map(|w| w.replace('\'', "")).collect();
    let form =
        |w: &str| ["inc", "incorporated", "llc", "ltd", "limited", "corp", "corporation", "co", "company", "plc", "gmbh", "sa", "the", "and"].contains(&w);
    let kept: String = words.iter().filter(|w| !form(w)).map(String::as_str).collect();
    if kept.is_empty() { words.concat() } else { kept }
}

#[cfg(test)]
mod tests;
