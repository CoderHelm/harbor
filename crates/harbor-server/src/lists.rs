//! One way to ask for a long list: where, what to look for, which rows, in what order, and a page at a time.
//!
//! No question is kept prepared. The database would soon plan it once for all values, and the right plan depends on them.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::{Datelike, NaiveDate};
use harbor_core::zone::Zone;
use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{Encode, FromRow, PgConnection, PgExecutor, PgPool, Postgres, QueryBuilder, Type};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth;
use crate::billing::invoices::Sum;
use crate::error::{Error, Result};
use crate::people::like;
use crate::schedule::time;

pub(crate) const GUESS: &str = "EXPLAIN (FORMAT JSON) SELECT 1";
/// So many rows are quickly sorted.
pub(crate) const FEW: i64 = 150_000;
/// In a very long list they can lie far apart, and then only so many are found first. The work is in the units of the database,
/// about two for a row that lies by itself, and a twentieth for one among others of its club.
const FEW_APART: i64 = 2_000;
const LITTLE_WORK: f64 = 40_000.0;
/// No index has the rows of several clubs in one order. Going through all clubs for them is slower than finding them first, up to here.
const LITTLE_WORK_FOR_CLUBS: f64 = 200_000.0;
/// In such a list the guess about a question can be far off. So the way that looks better gets this long, in milliseconds, then
/// the other one longer, and only then the first one as long as it takes.
const TRIES_FOR: i32 = 150;
/// A search and the rows of a few clubs are found by an index. That is nearly always the quick way, so it is not given up so soon.
const TRIES_WHAT_IT_FINDS_FOR: i32 = 500;
const TRIES_THE_OTHER_FOR: i32 = 1_000;
/// More work than this is never finished in the time there is for counting.
const COUNTABLE_WORK: f64 = 100_000.0;
/// From so many clubs on, collecting all that is theirs takes longer than looking at each row that is found.
pub(crate) const MANY: usize = 50;
/// Up to here a list is counted. Above it the number is the database's estimate.
const COUNTED: i64 = 10_000;
/// So many are never counted while somebody waits for the rows.
const TOO_MANY: i64 = 1_000_000;
/// How long counting may take, in milliseconds. What somebody searched or filtered for is counted to its end within the longer time.
const COUNTS_FOR: i32 = 150;
const COUNTS_FOUND_FOR: i32 = 200;
/// The same for adding up money while somebody waits for the rows, and when only the sums are asked for.
const SUMS_FOR: i32 = 200;
const ONLY_SUMS_FOR: i32 = 2_000;
const MARKS: i64 = 100;
/// The marks of a list that is too long to walk are taken from about this many of its rows.
const SAMPLED: i64 = 20_000;
/// The most rows a picker gives.
const PICKED: i64 = 50;
const IDS: usize = 100;
const WORDS: usize = 6;

#[derive(Default, Clone, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Ask {
    /// `club:<id>`, `region:<id>` or `set:<id>`. Every club you may see when it is left out.
    pub scope: Option<String>,
    /// Words to look for. A row has to hold all of them.
    pub search: Option<String>,
    /// `field:operator:value`, as often as needed. All of them have to hold. Operators are `any` and `none` with values
    /// between commas, `is` and `empty` with `yes` or `no`, `over` and `under` with a number, `from` and `to` with a day.
    /// Write a comma inside a value as `%2C`.
    #[param(rename = "where")]
    pub filters: Vec<String>,
    /// One field or two, with a comma between them. `-` in front of a field turns it round.
    pub sort: Option<String>,
    /// The rows below this place, from `next`.
    pub after: Option<String>,
    /// The rows above this place, from `prev`.
    pub before: Option<String>,
    /// Only for marks: where the part begun with `after` ends. To the end of the list without it.
    pub until: Option<String>,
    /// The rows from this value of the first field in `sort` on.
    pub starts: Option<String>,
    /// 50 when it is left out, and 200 at most.
    pub limit: Option<i64>,
    /// `sums` for the sums and the count alone, without rows. They get more time than on the first page.
    pub only: Option<String>,
}

impl<S: Send + Sync> FromRequestParts<S> for Ask {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        let mut ask = Ask::default();
        for (name, value) in url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes()) {
            // The database takes no text with this in it.
            let value = value.replace('\0', "");
            let slot = match &*name {
                "where" => {
                    ask.filters.push(value);
                    continue;
                }
                "limit" => {
                    ask.limit = Some(value.parse().map_err(|_| Error::invalid("limit", "This is not a number."))?);
                    continue;
                }
                "scope" => &mut ask.scope,
                "search" => &mut ask.search,
                "sort" => &mut ask.sort,
                "after" => &mut ask.after,
                "before" => &mut ask.before,
                "until" => &mut ask.until,
                "starts" => &mut ask.starts,
                "only" => &mut ask.only,
                _ => continue,
            };
            *slot = Some(value.trim().to_string()).filter(|v| !v.is_empty());
        }
        Ok(ask)
    }
}

impl Ask {
    /// Whether it filters or sorts by one of these fields.
    pub fn uses(&self, fields: &[&str]) -> bool {
        let filters = self.filters.iter().filter_map(|w| w.split(':').next());
        let sort = self.sort.iter().flat_map(|s| s.split(',')).map(|s| s.trim().trim_start_matches('-'));
        filters.chain(sort).any(|name| fields.contains(&name))
    }
}

/// What a field holds, which decides the questions that can be asked about it.
pub enum Holds {
    Id,
    /// A region. The condition gets the clubs in it.
    Region,
    OneOf(&'static [&'static str]),
    /// Words that only the data knows.
    Word,
    Number,
    /// An amount, which can only be compared in one currency.
    Money,
    Day,
    Moment,
    /// Whole years. The value is the day of birth.
    Age,
    Yes,
    /// Only to sort by.
    Text,
}

pub struct Field {
    name: &'static str,
    holds: Holds,
    /// For an id or a word, a condition where `{}` is the list of values. `{at}` is the clubs that were asked for, or those
    /// the caller looks after, and null for every club. Otherwise the value itself.
    is: &'static str,
    /// Holds when there is nothing.
    empty: &'static str,
    /// What to sort by. Never null, so that a place in the list can be found through an index.
    sort: &'static [&'static str],
    /// Tables that are only read when this field is asked for or sorted by.
    join: &'static str,
    /// Holds for every row that has more than the smallest value. The others are left alone as long as they can be.
    some: &'static str,
    /// Holds for the same rows as `some` and finds them before anything else is read. Not used together with an amount, because
    /// the database takes them for far fewer than they are and then guesses worse still.
    ahead: &'static str,
    /// The currency of an amount, or null where there is none. Amounts of two currencies are never compared: sorted by them, all
    /// of one stand together, those of the currency most clubs use at the end that goes down.
    of: &'static str,
    /// Holds for the rows that have no such value. Sorted by it they come last, whichever way it goes.
    last: &'static str,
    /// Holds for the rows an amount can be compared with, where a list has rows of several currencies.
    within: &'static str,
    /// The day of a moment on the clock of the row's own club. Without it, days are the ones most of the clubs asked for have.
    local: &'static str,
    /// Values with a condition of their own for when only that one is asked for, which the database can join by and guess better.
    /// A list that has them is so long that finding all rows of a question counts as work, however few they are.
    alone: &'static [(&'static str, &'static str)],
}

impl Field {
    pub const fn new(name: &'static str, holds: Holds) -> Self {
        Self { name, holds, is: "", empty: "", sort: &[], join: "", some: "", ahead: "", of: "", last: "", within: "", local: "", alone: &[] }
    }
    pub const fn is(mut self, sql: &'static str) -> Self {
        self.is = sql;
        self
    }
    pub const fn empty(mut self, sql: &'static str) -> Self {
        self.empty = sql;
        self
    }
    pub const fn sort(mut self, sql: &'static [&'static str]) -> Self {
        self.sort = sql;
        self
    }
    pub const fn join(mut self, sql: &'static str) -> Self {
        self.join = sql;
        self
    }
    pub const fn some(mut self, sql: &'static str) -> Self {
        self.some = sql;
        self
    }
    pub const fn ahead(mut self, sql: &'static str) -> Self {
        self.ahead = sql;
        self
    }
    pub const fn of(mut self, sql: &'static str) -> Self {
        self.of = sql;
        self
    }
    pub const fn last(mut self, sql: &'static str) -> Self {
        self.last = sql;
        self
    }
    pub const fn within(mut self, sql: &'static str) -> Self {
        self.within = sql;
        self
    }
    pub const fn local(mut self, sql: &'static str) -> Self {
        self.local = sql;
        self
    }

    pub const fn alone(mut self, sql: &'static [(&'static str, &'static str)]) -> Self {
        self.alone = sql;
        self
    }

    fn those(&self) -> &'static str {
        if self.ahead.is_empty() { self.some } else { self.ahead }
    }

    fn type_name(&self) -> &'static str {
        match self.holds {
            Holds::Number | Holds::Money => "bigint",
            Holds::Day | Holds::Age => "date",
            Holds::Moment => "timestamptz",
            _ => "text",
        }
    }
}

/// A list as its module describes it. The row is called `r` and has an `id`. In all of its parts `{at}` is the clubs that
/// were asked for, or those the caller looks after, and null for every club. `{currency}` is the one amounts are in, or null.
/// `{found}` is what the module found out before it asked, or null. `{today}` is the day at these clubs, and `{currencies}` their currencies, the one most clubs use last.
pub struct List {
    pub name: &'static str,
    /// `{sample}` stands after a table that can be read in part to tell about where things lie.
    pub from: &'static str,
    /// Whether the caller looks after the row, where `{}` is the clubs they look after.
    pub mine: &'static str,
    /// Whether the row belongs to one of the clubs `{}`.
    pub at: &'static str,
    /// Both of them for more than `MANY` clubs, when there is a better way to ask then.
    pub many: Option<(&'static str, &'static str)>,
    /// Whether the row holds the word `{}`.
    pub search: &'static str,
    /// The same for a word of one or two letters, where `{}` is what a name begins with.
    pub short: &'static str,
    pub fields: &'static [Field],
    /// The order when none is asked for.
    pub usual: &'static str,
    /// What is added up over the whole list, by currency: a name, and a question for currency and amount where `{from}` is where the rows come from.
    pub sums: &'static [Adds],
}

#[derive(Clone)]
enum Test {
    Ids(&'static str, Vec<Uuid>, bool),
    Words(&'static str, Vec<String>, bool),
    /// The value, how it compares, and with what.
    Number(&'static str, &'static str, i64),
    Day(&'static str, &'static str, NaiveDate),
    Moment(&'static str, &'static str, NaiveDate),
    /// The same with the day on the clock of the row's club between them.
    Local(&'static str, &'static str, &'static str, NaiveDate),
    Yes(&'static str, bool),
    Some(&'static str),
}

#[derive(Clone)]
struct By {
    sql: String,
    type_name: &'static str,
    down: bool,
    /// Whether it is shown as an age.
    age: bool,
}

/// The line just below one row.
#[derive(Clone)]
struct Line {
    keys: Vec<String>,
    id: Uuid,
}

#[derive(FromRow)]
struct Key {
    id: Uuid,
    keys: Vec<String>,
    /// How many there are, when that was asked.
    #[sqlx(default)]
    many: Option<i64>,
}

impl From<Key> for Line {
    fn from(k: Key) -> Self {
        Line { keys: k.keys, id: k.id }
    }
}

/// What is added up over a whole list, by currency.
pub struct Adds {
    pub name: &'static str,
    /// A question for currency and amount, where `{from}` is where the rows come from.
    pub sql: &'static str,
    /// Whether it says something about what these filters find. Nothing is added up in vain while somebody waits.
    pub when: fn(&[String]) -> bool,
}

/// What a row has to be for one word, written by the module itself where words are more than text.
pub type Own = Arc<dyn Fn(&mut QueryBuilder<Postgres>) + Send + Sync>;

/// A question that was understood.
#[derive(Clone)]
pub struct Asked {
    list: &'static List,
    own: Vec<Own>,
    mine: Option<Vec<Uuid>>,
    at: Option<Vec<Uuid>>,
    /// What was searched or filtered for.
    guess: Option<Guess>,
    /// Whether its rows are found first and sorted then. Going through the whole list in its order until a page is full is
    /// quicker when many fit, and very slow when those that fit all lie at its end.
    few: bool,
    /// Each word, and whether it is a short one.
    words: Vec<(String, bool)>,
    tests: Vec<Test>,
    filters: Vec<String>,
    order: Vec<By>,
    joins: Vec<&'static str>,
    /// Holds for the rows that come first in this order, when the others all have the same value.
    first: &'static str,
    /// Whether the first thing it is sorted by is the currency of what was asked for.
    apart: bool,
    currency: Option<String>,
    /// The currencies of these clubs, the one most clubs use last.
    currencies: Vec<String>,
    zone: Zone,
    today: NaiveDate,
    found: Option<serde_json::Value>,
    after: Option<Line>,
    before: Option<Line>,
    until: Option<Line>,
    starts: Option<String>,
    limit: i64,
    only_sums: bool,
    /// Says which question a place belongs to.
    print: String,
}

#[derive(Serialize, ToSchema, Clone, Copy)]
pub struct ListTotal {
    pub count: i64,
    /// Whether it was counted. Otherwise it is about so many.
    pub exact: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ListPlace {
    /// Send this as `after` for the rows below. Null at the end.
    pub next: Option<String>,
    /// Send this as `before` for the rows above. Null at the top.
    pub prev: Option<String>,
    /// How many match. Only on the first page.
    pub total: Option<ListTotal>,
    /// Sums over everything that matches, by currency. Only on the first page of a list that has them, and only when they
    /// could be added up in time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sums: Option<BTreeMap<String, Vec<Sum>>>,
    /// The sums or the exact count take longer than the page. Ask the same question with `only=sums` for both.
    pub sums_later: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ListMark {
    /// How many rows are above it in this part of the list.
    pub position: i64,
    /// What the first field in `sort` holds there.
    pub value: String,
    /// Send this as `after` for the rows from here on. Null for the top of the list.
    pub after: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ListMarks {
    pub marks: Vec<ListMark>,
    /// Whether the positions were counted.
    pub exact: bool,
}

fn yes_or_no(value: &str) -> Result<bool> {
    match value {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(Error::invalid("where", "Answer yes or no.")),
    }
}

fn day(value: &str) -> Result<NaiveDate> {
    value.parse().map_err(|_| Error::invalid("where", format!("{value} is not a day like 2030-01-31.")))
}

fn values(text: &str) -> Vec<String> {
    text.split(',').map(|v| v.trim().replace("%2C", ",").replace("%2c", ",")).filter(|v| !v.is_empty()).collect()
}

/// The clubs a list is asked for, cut to those the caller looks after. None is every club.
/// A club that is not theirs is answered like one that is not there.
pub async fn scope(db: &mut PgConnection, scope: Option<&str>, mine: Option<&[Uuid]>) -> Result<Option<Vec<Uuid>>> {
    let Some(scope) = scope else { return Ok(None) };
    let gone = || Error::invalid("scope", "There is no such club here.");
    let (kind, id) = scope.split_once(':').and_then(|(kind, id)| Some((kind, id.parse::<Uuid>().ok()?))).ok_or_else(gone)?;
    let sql = match kind {
        "club" => "SELECT id FROM platform.club WHERE id = $1",
        "region" => "SELECT unnest(platform.region_clubs($1))",
        "set" => "SELECT club_id FROM platform.club_in_set WHERE set_id = $1",
        _ => return Err(gone()),
    };
    let mut clubs: Vec<Uuid> = sqlx::query_scalar(sql).bind(id).fetch_all(db).await?;
    clubs.retain(|c| mine.is_none_or(|m| m.contains(c)));
    if clubs.is_empty() { Err(gone()) } else { Ok(Some(clubs)) }
}

/// Every list can be asked for rows by their id.
static ID: Field = Field::new("id", Holds::Id).is("r.id = ANY({})");

impl List {
    fn field(&self, name: &str) -> Option<&'static Field> {
        let fields: &'static [Field] = self.fields;
        fields.iter().chain([&ID]).find(|f| f.name == name)
    }

    fn test(&self, text: &str, today: NaiveDate) -> Result<(Vec<Test>, &'static str)> {
        let mut parts = text.splitn(3, ':');
        let (Some(name), Some(how), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(Error::invalid("where", format!("Write {text} as field:operator:value.")));
        };
        let known = self.field(name).filter(|f| !f.is.is_empty() || !f.empty.is_empty());
        let field = known.ok_or_else(|| {
            let all: Vec<&str> = self.fields.iter().chain([&ID]).filter(|f| !f.is.is_empty() || !f.empty.is_empty()).map(|f| f.name).collect();
            Error::invalid("where", format!("{name} is not a field to filter by. Use one of {}.", all.join(", ")))
        })?;
        if how == "empty" && !field.empty.is_empty() {
            let empty = yes_or_no(value)?;
            let test = if empty || field.some.is_empty() { Test::Yes(field.empty, empty) } else { Test::Some(field.those()) };
            return Ok((vec![test], field.join));
        }
        let wrong = || Error::invalid("where", format!("{name} cannot be asked with {how}."));
        if field.is.is_empty() {
            return Err(wrong());
        }
        let mut tests = Vec::new();
        if matches!(field.holds, Holds::Day | Holds::Age) && !field.some.is_empty() {
            tests.push(Test::Some(field.some));
        }
        let test = match (&field.holds, how) {
            (Holds::Id | Holds::Region, "any" | "none") => {
                let ids = values(value).iter().map(|v| v.parse()).collect::<std::result::Result<Vec<Uuid>, _>>();
                Test::Ids(field.is, ids.map_err(|_| Error::invalid("where", format!("{name} is asked for by id.")))?, how == "any")
            }
            (Holds::OneOf(known), "any" | "none") => {
                let words = values(value);
                if let Some(bad) = words.iter().find(|w| !known.contains(&w.as_str())) {
                    return Err(Error::invalid("where", format!("{name} is never {bad}. Use one of {}.", known.join(", "))));
                }
                match field.alone.iter().find(|(word, _)| how == "any" && words == [*word]) {
                    Some((_, sql)) => Test::Some(sql),
                    None => Test::Words(field.is, words, how == "any"),
                }
            }
            (Holds::Word, "any" | "none") => Test::Words(field.is, values(value), how == "any"),
            (Holds::Number | Holds::Money, "over" | "under") => {
                let number = value.parse().map_err(|_| Error::invalid("where", format!("{value} is not a whole number.")))?;
                if how == "over" && number >= 0 && !field.some.is_empty() {
                    tests.push(Test::Some(field.some));
                }
                if !field.within.is_empty() {
                    tests.push(Test::Some(field.within));
                }
                Test::Number(field.is, if how == "over" { ">" } else { "<" }, number)
            }
            (Holds::Age, "over" | "under") => {
                let years =
                    value.parse::<i32>().ok().filter(|y| (0..200).contains(y)).ok_or_else(|| Error::invalid("where", format!("{value} is not an age.")))?;
                // Whoever is over 17 has had their 18th birthday.
                if how == "over" { Test::Day(field.is, "<=", years_before(today, years + 1)) } else { Test::Day(field.is, ">", years_before(today, years)) }
            }
            (Holds::Day, "from") => Test::Day(field.is, ">=", day(value)?),
            (Holds::Day, "to") => Test::Day(field.is, "<=", day(value)?),
            (Holds::Moment, "from") if !field.local.is_empty() => Test::Local(field.is, field.local, ">=", day(value)?),
            (Holds::Moment, "to") if !field.local.is_empty() => Test::Local(field.is, field.local, "<=", day(value)?),
            (Holds::Moment, "from") => Test::Moment(field.is, ">=", day(value)?),
            (Holds::Moment, "to") => {
                let next = day(value)?.succ_opt().ok_or_else(|| Error::invalid("where", format!("{value} is too far away.")))?;
                Test::Moment(field.is, "<", next)
            }
            (Holds::Yes, "is") => Test::Yes(field.is, yes_or_no(value)?),
            _ => return Err(wrong()),
        };
        tests.push(test);
        Ok((tests, field.join))
    }

    /// Whether it lies in a table that can be read in the order of the list. Otherwise all its rows are worked out first.
    fn walks(&self) -> bool {
        self.from.contains("{sample}")
    }

    /// Whether this can be filtered by.
    pub fn has(&self, field: &str) -> bool {
        self.field(field).is_some_and(|f| !f.is.is_empty() || !f.empty.is_empty()) || (field == "currency" && self.has_money())
    }

    /// Whether a condition can be asked of it as it is written.
    pub fn takes(&self, filter: &str) -> bool {
        match filter.strip_prefix("currency:any:") {
            Some(code) if self.has_money() => code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic()),
            _ => self.test(filter, NaiveDate::default()).is_ok(),
        }
    }

    pub fn sorts(&self, sort: &str) -> bool {
        self.order(sort, &[]).is_ok()
    }

    fn is_long(&self) -> bool {
        self.fields.iter().any(|f| !f.alone.is_empty())
    }

    fn has_amounts(&self) -> bool {
        self.fields.iter().any(|f| !f.of.is_empty())
    }

    fn has_money(&self) -> bool {
        self.fields.iter().any(|f| matches!(f.holds, Holds::Money))
    }

    /// A word as a pattern. A phone number is found however it is written.
    fn word(&self, word: &str) -> (String, bool) {
        if self.short.is_empty() {
            return (like(word), false);
        }
        let digits: String = word.chars().filter(char::is_ascii_digit).collect();
        if digits.len() > 2 && word.chars().all(|c| c.is_ascii_digit() || "+-().".contains(c)) {
            return (like(&digits), false);
        }
        let short = word.chars().count() < 3;
        (if short { like(word)[1..].to_string() } else { like(word) }, short)
    }

    /// `apart` is the currencies to keep apart, the one most clubs use last.
    fn order(&self, sort: &str, apart: &[String]) -> Result<(Vec<By>, Vec<&'static str>, &'static str)> {
        let (mut order, mut joins, mut first) = (Vec::new(), Vec::new(), "");
        let names: Vec<&str> = sort.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
        if names.is_empty() || names.len() > 2 {
            return Err(Error::invalid("sort", "Sort by one field or two."));
        }
        for name in names {
            let (down, name) = name.strip_prefix('-').map_or((false, name), |n| (true, n));
            let field = self.field(name).filter(|f| !f.sort.is_empty()).ok_or_else(|| {
                let all: Vec<&str> = self.fields.iter().filter(|f| !f.sort.is_empty()).map(|f| f.name).collect();
                Error::invalid("sort", format!("{name} is not a field to sort by. Use one of {}.", all.join(", ")))
            })?;
            if down && order.is_empty() {
                first = field.those();
            }
            let age = matches!(field.holds, Holds::Age);
            let mut group = None;
            if !field.of.is_empty() && apart.len() > 1 {
                let known = apart.iter().map(|c| format!("'{}'", c.replace('\'', "''"))).collect::<Vec<_>>().join(", ");
                group = Some(format!("coalesce(array_position(ARRAY[{known}], ({})::text), 0)::bigint", field.of));
            }
            if !field.last.is_empty() {
                let end = if down { -1 } else { i64::try_from(apart.len()).unwrap_or_default() + 1 };
                group = Some(format!("CASE WHEN {} THEN {end} ELSE {} END::bigint", field.last, group.as_deref().unwrap_or("0")));
            }
            order.extend(group.map(|sql| By { sql, type_name: "bigint", down, age: false }));
            // The youngest was born last.
            order.extend(field.sort.iter().map(|sql| By { sql: sql.to_string(), type_name: field.type_name(), down: down != age, age }));
            joins.push(field.join);
        }
        Ok((order, joins, first))
    }

    /// Reads a question about this list. `mine` is the clubs the caller may see it for.
    pub async fn read(&'static self, db: &mut PgConnection, ask: &Ask, mine: Option<Vec<Uuid>>) -> Result<Asked> {
        self.read_with(db, ask, mine, None).await
    }

    /// The same, with `own` in the place of the words that were searched for.
    pub async fn read_with(&'static self, db: &mut PgConnection, ask: &Ask, mine: Option<Vec<Uuid>>, own: Option<Vec<Own>>) -> Result<Asked> {
        let at = scope(db, ask.scope.as_deref(), mine.as_deref()).await?;
        let clubs = at.as_ref().or(mine.as_ref());
        // Hours are read on the clock most of these clubs go by. Today is the day all of them have reached, as in `platform.today`.
        let (zone, today): (String, NaiveDate) = sqlx::query_as(
            "SELECT coalesce(mode() WITHIN GROUP (ORDER BY time_zone), 'UTC'), coalesce(min(platform.local(now(), zone_moments, zone_offsets)::date), platform.today(NULL))
             FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)",
        )
        .bind(clubs)
        .fetch_one(&mut *db)
        .await?;
        let (money, filters): (Vec<&String>, Vec<&String>) = ask.filters.iter().partition(|w| self.has_money() && w.starts_with("currency:"));
        let sort = ask.sort.as_deref().unwrap_or(self.usual);
        let mut joins = Vec::new();
        let mut tests = Vec::new();
        for filter in &filters {
            let (mut more, join) = self.test(filter, today)?;
            let regions = self.field(filter.split(':').next().unwrap_or_default()).is_some_and(|f| matches!(f.holds, Holds::Region));
            if let (true, [Test::Ids(_, ids, _)]) = (regions, &mut more[..]) {
                *ids = sqlx::query_scalar("SELECT platform.clubs_in($1)").bind(&*ids).fetch_one(&mut *db).await?;
            }
            tests.extend(more);
            joins.push(join);
        }
        let compares = filters
            .iter()
            .any(|w| self.field(w.split(':').next().unwrap_or_default()).is_some_and(|f| matches!(f.holds, Holds::Money)) && !w.contains(":empty:"));
        let sorted = self.field(sort.split(',').next().unwrap_or_default().trim().trim_start_matches('-'));
        let by_amount = sorted.is_some_and(|f| !f.of.is_empty());
        let (currencies, currency) = if self.has_money() || self.has_amounts() {
            currency(db, &money, clubs, compares || (by_amount && ask.starts.is_some())).await?
        } else {
            (Vec::new(), None)
        };
        let keep_apart = if currency.is_none() { &currencies[..] } else { &[] };
        let (order, more, first) = self.order(sort, keep_apart)?;
        joins.extend(more);
        joins.sort_unstable();
        joins.dedup();
        let ends = sorted.is_some_and(|f| !f.last.is_empty());
        if ends && ask.starts.is_some() {
            return Err(Error::invalid("starts", "This order has no value to start from."));
        }
        let apart = ends || (by_amount && keep_apart.len() > 1);
        if [&ask.after, &ask.before, &ask.starts].iter().filter(|p| p.is_some()).count() > 1 {
            return Err(Error::invalid("after", "Send one of after, before and starts."));
        }
        if ask.only.as_deref().is_some_and(|o| o != "sums") {
            return Err(Error::invalid("only", "This can only be sums."));
        }
        let asked = (self.name, &ask.scope, &ask.search, &ask.filters, sort);
        let mut print = auth::hash(&serde_json::to_string(&asked)?);
        print.truncate(12);
        let line = |field: &str, text: &Option<String>| -> Result<Option<Line>> {
            let Some(text) = text else { return Ok(None) };
            let read = BASE64_URL_SAFE_NO_PAD.decode(text).ok().and_then(|b| serde_json::from_slice::<(String, Vec<String>, Uuid)>(&b).ok());
            match read {
                Some((of, keys, id)) if of == print && keys.len() == order.len() => Ok(Some(Line { keys, id })),
                _ => Err(Error::invalid(field, "This place belongs to another question. Start from the first page again.")),
            }
        };
        let (after, before, until) = (line("after", &ask.after)?, line("before", &ask.before)?, line("until", &ask.until)?);
        let starts = ask.starts.as_deref().map(|v| start(&order[0], v, today)).transpose()?;
        let words =
            ask.search.as_deref().filter(|_| own.is_none()).unwrap_or_default().to_lowercase().split_whitespace().take(WORDS).map(|w| self.word(w)).collect();
        let limit = ask.limit.unwrap_or(50).clamp(1, 200);
        let mut asked = Asked {
            list: self,
            own: own.unwrap_or_default(),
            mine,
            at,
            words,
            tests,
            filters: ask.filters.clone(),
            order,
            joins,
            first,
            apart,
            currency,
            currencies,
            zone: Zone::of_club(&zone),
            today,
            found: None,
            after,
            before,
            until,
            starts,
            limit,
            only_sums: ask.only.is_some(),
            print,
            guess: None,
            few: false,
        };
        // The rows of a few clubs can all lie at the end of the list too.
        if asked.narrows() || !self.walks() || asked.clubs().is_some_and(|clubs| clubs.len() > 1) {
            let mut q = QueryBuilder::new(GUESS);
            asked.rows(&mut q);
            let guess = guess(&mut *db, q).await?;
            asked.guess = Some(guess);
            let little = if asked.clubs().is_some_and(|clubs| clubs.len() > 1) { LITTLE_WORK_FOR_CLUBS } else { LITTLE_WORK };
            asked.few = guess.rows < FEW && (guess.rows < FEW_APART || !self.is_long() || asked.searches() || guess.work < little);
        }
        Ok(asked)
    }
}

/// The same day this many years earlier. Who was born on February 29 has their birthday on March 1.
fn years_before(day: NaiveDate, years: i32) -> NaiveDate {
    let year = day.year() - years;
    day.with_year(year).or_else(|| NaiveDate::from_ymd_opt(year, 2, 28)).unwrap_or(day)
}

/// The currencies of these clubs, the one most clubs use last, and the one amounts are compared in: the one that was asked for, or the only one there is.
async fn currency(db: &mut PgConnection, asked: &[&String], clubs: Option<&Vec<Uuid>>, needed: bool) -> Result<(Vec<String>, Option<String>)> {
    let there: Vec<String> = sqlx::query_scalar(
        "SELECT currency::text FROM platform.club GROUP BY currency HAVING $1::uuid[] IS NULL OR bool_or(id = ANY($1)) ORDER BY count(*), currency DESC",
    )
    .bind(clubs)
    .fetch_all(db)
    .await?;
    let one = |text: &str| {
        let mut named = there.clone();
        named.sort_unstable();
        Error::invalid("where", format!("{text} Write one of {}, such as currency:any:{}.", named.join(", "), there.last().map_or("USD", String::as_str)))
    };
    let chosen = match asked {
        [] if there.len() > 1 && needed => return Err(one("Amounts can only be compared in one currency.")),
        [] => there.last().filter(|_| needed).cloned(),
        [text] => {
            let code = text.strip_prefix("currency:any:").map(str::to_uppercase).unwrap_or_default();
            if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) { Some(code) } else { return Err(one("Ask for one currency.")) }
        }
        _ => return Err(one("Ask for one currency.")),
    };
    Ok((there, chosen))
}

/// The value a page starts from, as text the database can read.
fn start(by: &By, value: &str, today: NaiveDate) -> Result<String> {
    let wrong = |what: &str| Error::invalid("starts", format!("{value} is not {what}."));
    if by.age {
        let years = value.parse::<i32>().ok().filter(|y| (0..200).contains(y)).ok_or_else(|| wrong("an age"))?;
        let day = if by.down { Some(years_before(today, years)) } else { years_before(today, years + 1).succ_opt() };
        return Ok(day.unwrap_or(today).to_string());
    }
    match by.type_name {
        "bigint" => value.parse::<i64>().map(|n| n.to_string()).map_err(|_| wrong("a whole number")),
        "date" | "timestamptz" => value.parse::<NaiveDate>().map(|d| d.to_string()).map_err(|_| wrong("a day like 2030-01-31")),
        _ => Ok(value.to_lowercase()),
    }
}

/// About how many rows a question finds and how much work that is, as the database guesses it.
#[derive(Clone, Copy)]
struct Guess {
    rows: i64,
    work: f64,
}

/// The question begins with `GUESS`.
async fn guess(db: &mut PgConnection, mut q: QueryBuilder<Postgres>) -> Result<Guess> {
    let plan: serde_json::Value = q.build_query_scalar().persistent(false).fetch_one(db).await?;
    let says = |what: &str| plan[0]["Plan"][what].as_f64().unwrap_or_default();
    Ok(Guess { rows: says("Plan Rows") as i64, work: says("Total Cost") })
}

pub(crate) async fn about(db: &mut PgConnection, q: QueryBuilder<Postgres>) -> Result<i64> {
    Ok(guess(db, q).await?.rows)
}

type Lines = (Option<Line>, Vec<Line>, Option<i64>);

/// Whether the database stopped the question because its time was over.
fn stopped(e: &Error) -> bool {
    matches!(e, Error::Told(problem) if problem.kind == "too_long")
}

fn took_too_long(e: &sqlx::Error) -> bool {
    e.as_database_error().and_then(|d| d.code()).as_deref() == Some("57014")
}

impl Asked {
    /// Whether something was searched or filtered for.
    fn narrows(&self) -> bool {
        !self.words.is_empty() || !self.own.is_empty() || !self.tests.is_empty()
    }

    /// Hands over what the database cannot work out by itself, for `{found}`.
    pub fn with(self, found: serde_json::Value) -> Asked {
        Asked { found: Some(found), ..self }
    }

    /// The clubs that were asked for, or those the caller looks after. None is every club.
    pub fn clubs(&self) -> Option<&Vec<Uuid>> {
        self.at.as_ref().or(self.mine.as_ref())
    }

    /// The currencies of these clubs, the one most clubs use last.
    pub fn currencies(&self) -> &[String] {
        &self.currencies
    }

    /// The currency amounts are in, when there is one for all of them.
    pub fn currency(&self) -> Option<&str> {
        self.currency.as_deref()
    }

    pub fn today(&self) -> NaiveDate {
        self.today
    }

    /// Begins to read the whole list in its order, with `go_on`. It lasts as long as the transaction.
    pub async fn begin(&self, tx: &mut PgConnection) -> Result<()> {
        // All of it is wanted, so what is quickest for the first rows does not count.
        sqlx::query("SET LOCAL cursor_tuple_fraction = 1").execute(&mut *tx).await?;
        let mut q = self.keys_after("DECLARE whole_list NO SCROLL CURSOR FOR ", "");
        self.in_order(&mut q, false);
        q.build().persistent(false).execute(tx).await?;
        Ok(())
    }

    /// The next ids of a list that was begun. None at its end.
    pub async fn go_on(tx: &mut PgConnection, many: i64) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar(crate::db::fixed(format!("FETCH {many} FROM whole_list"))).persistent(false).fetch_all(tx).await?)
    }

    /// The first rows, without a word about the rest. One more than the limit says that there are others.
    pub async fn top(&self, pool: &PgPool) -> Result<Vec<Uuid>> {
        let rows = self.take(&mut *pool.acquire().await?, self.keys(), false, self.limit + 1).await?;
        Ok(rows.iter().map(|r| r.id).collect())
    }

    /// What a page says about its rows, in their order.
    pub async fn read<T: for<'r> FromRow<'r, PgRow> + Send + Unpin>(&self, db: impl PgExecutor<'_>, columns: &str, ids: &[Uuid]) -> Result<Vec<T>> {
        let mut q = QueryBuilder::new(format!("SELECT {columns} FROM "));
        self.part(&mut q, &self.list.from.replace("{sample}", ""), None::<&i64>);
        q.push(" WHERE r.id = ANY(").push_bind(ids.to_vec()).push(") ORDER BY array_position(").push_bind(ids.to_vec()).push(", r.id)");
        Ok(q.build_query_as().persistent(false).fetch_all(db).await?)
    }

    fn cursor(&self, line: &Line) -> Result<String> {
        Ok(BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&(&self.print, &line.keys, line.id))?))
    }

    fn keys_sql(&self) -> String {
        format!("ARRAY[{}]", self.order.iter().map(|b| format!("({})::text", b.sql)).collect::<Vec<_>>().join(", "))
    }

    /// Writes a part of the question that names clubs or a currency, with `value` in each place that is kept for it.
    fn part<T>(&self, q: &mut QueryBuilder<Postgres>, sql: &str, value: Option<&T>)
    where
        T: Clone + for<'q> Encode<'q, Postgres> + Type<Postgres>,
    {
        let mut rest = sql;
        while let Some(from) = rest.find('{') {
            let to = from + rest[from..].find('}').unwrap_or(0);
            q.push(&rest[..from]);
            match (&rest[from..=to], value) {
                ("{at}", _) => drop(q.push_bind(self.clubs().cloned())),
                ("{currency}", _) => drop(q.push_bind(self.currency.clone())),
                ("{currencies}", _) => drop(q.push_bind(self.currencies.clone())),
                ("{today}", _) => drop(q.push_bind(self.today)),
                ("{found}", _) => drop(q.push_bind(self.found.clone())),
                ("{}", Some(value)) => drop(q.push_bind(value.clone())),
                (other, _) => drop(q.push(other)),
            }
            rest = &rest[to + 1..];
        }
        q.push(rest);
    }

    /// One id is asked for by itself. Only then does the database read an index of club and time in its order: asked for any of
    /// one, it goes through the payments of all clubs until it has found a page of this one.
    fn ids(&self, q: &mut QueryBuilder<Postgres>, sql: &str, ids: &[Uuid]) {
        match (sql.strip_suffix(" = ANY({})").filter(|column| !column.contains(' ')), ids) {
            (Some(column), [id]) => drop(q.push(column).push(" = ").push_bind(*id)),
            _ => self.part(q, sql, Some(&ids.to_vec())),
        }
    }

    /// The tables, and what a row has to be.
    fn rows(&self, q: &mut QueryBuilder<Postgres>) {
        self.some_rows(q, "");
    }

    fn some_rows(&self, q: &mut QueryBuilder<Postgres>, sample: &str) {
        q.push(" FROM ");
        self.part(q, &self.list.from.replace("{sample}", sample), None::<&i64>);
        for join in &self.joins {
            q.push(" ");
            self.part(q, join, None::<&i64>);
        }
        q.push(" WHERE true");
        let (mine, at) = self.list.many.unwrap_or((self.list.mine, self.list.at));
        for (few, many, clubs) in [(self.list.mine, mine, &self.mine), (self.list.at, at, &self.at)] {
            if let Some(clubs) = clubs {
                q.push(" AND (");
                self.ids(q, if clubs.len() > MANY { many } else { few }, clubs);
                q.push(")");
            }
        }
        for (word, short) in &self.words {
            q.push(" AND (");
            self.part(q, if *short { self.list.short } else { self.list.search }, Some(word));
            q.push(")");
        }
        for own in &self.own {
            q.push(" AND (");
            own(q);
            q.push(")");
        }
        for test in &self.tests {
            q.push(" AND (");
            match test {
                Test::Ids(sql, ids, any) => {
                    self.ids(q, sql, ids);
                    q.push(if *any { "" } else { ") IS NOT TRUE AND (true" });
                }
                Test::Words(sql, words, any) => {
                    self.part(q, sql, Some(words));
                    q.push(if *any { "" } else { ") IS NOT TRUE AND (true" });
                }
                Test::Number(sql, how, n) => {
                    q.push(sql).push(") ").push(how).push(" (").push_bind(*n);
                }
                Test::Day(sql, how, d) => {
                    q.push(sql).push(") ").push(how).push(" (").push_bind(*d);
                }
                Test::Moment(sql, how, d) => {
                    q.push(sql).push(") ").push(how).push(" (").push_bind(time::span(self.zone, *d, *d).0);
                }
                // No clock is further than a day away. So the zone only matters for the rows next to that day, and an index finds the others.
                Test::Local(sql, local, how, d) => {
                    let (near, by, far, sure) = if *how == ">=" { (">=", "- 1", ">=", "+ 2") } else { ("<", "+ 2", "<", "- 1") };
                    q.push(format!("{sql}) {near} (")).push_bind(*d).push(format!("::date {by}) AND (({sql}) {far} ("));
                    q.push_bind(*d).push(format!("::date {sure}) OR {local} {how} (")).push_bind(*d).push(")");
                }
                Test::Some(sql) => self.part(q, sql, None::<&i64>),
                Test::Yes(sql, yes) => {
                    self.part(q, sql, None::<&i64>);
                    q.push(if *yes { ") IS TRUE AND (true" } else { ") IS NOT TRUE AND (true" });
                }
            }
            q.push(")");
        }
    }

    fn value(&self, q: &mut QueryBuilder<Postgres>, line: &Line, n: usize) {
        match (line.keys.get(n), self.order.get(n)) {
            (Some(key), Some(by)) => q.push("CAST(").push_bind(key.clone()).push(" AS ").push(by.type_name).push(")"),
            _ => q.push_bind(line.id),
        };
    }

    /// Everything to sort by, and which way each goes in the order of the list. The id decides between equals.
    fn columns(&self) -> Vec<(&str, bool)> {
        let mut all: Vec<_> = self.order.iter().map(|b| (b.sql.as_str(), b.down)).collect();
        all.push(("r.id", all.last().is_some_and(|l| l.1)));
        all
    }

    /// Below the line, or above it with the row it lies under.
    fn past(&self, q: &mut QueryBuilder<Postgres>, line: &Line, up: bool) {
        let all = self.columns();
        let sign = |down: bool, last: bool| match (down != up, up && last) {
            (false, false) => " > ",
            (false, true) => " >= ",
            (true, false) => " < ",
            (true, true) => " <= ",
        };
        q.push(" AND (");
        if all.iter().all(|c| c.1 == all[0].1) {
            // One comparison, which an index on these columns answers by itself.
            q.push("(").push(all.iter().map(|c| c.0).collect::<Vec<_>>().join(", ")).push(")").push(sign(all[0].1, true)).push("(");
            for n in 0..all.len() {
                q.push(if n > 0 { ", " } else { "" });
                self.value(q, line, n);
            }
            q.push(")");
        } else {
            for (n, (sql, down)) in all.iter().enumerate() {
                q.push(if n > 0 { " OR (" } else { "(" });
                for (m, (same, _)) in all[..n].iter().enumerate() {
                    q.push(same).push(" = ");
                    self.value(q, line, m);
                    q.push(" AND ");
                }
                q.push(sql).push(sign(*down, n + 1 == all.len()));
                self.value(q, line, n);
                q.push(")");
            }
        }
        q.push(")");
    }

    fn order_by(&self, up: bool) -> String {
        self.columns().iter().map(|(sql, down)| format!("{sql}{}", if *down != up { " DESC" } else { "" })).collect::<Vec<_>>().join(", ")
    }

    fn keys(&self) -> QueryBuilder<Postgres> {
        self.keys_and("")
    }

    /// With one more column over all rows when they are found first.
    fn keys_and(&self, more: &str) -> QueryBuilder<Postgres> {
        self.keys_after("", more)
    }

    fn keys_after(&self, start: &str, more: &str) -> QueryBuilder<Postgres> {
        let mut q = if self.few {
            let columns: String = self.columns().iter().enumerate().map(|(n, (sql, _))| format!(", {sql} AS k{n}")).collect();
            QueryBuilder::new(format!("{start}SELECT id, keys{more} FROM (SELECT r.id, {} AS keys{columns}", self.keys_sql()))
        } else {
            QueryBuilder::new(format!("{start}SELECT r.id, {} AS keys", self.keys_sql()))
        };
        self.rows(&mut q);
        q
    }

    async fn take(&self, db: &mut PgConnection, q: QueryBuilder<Postgres>, up: bool, many: i64) -> Result<Vec<Line>> {
        Ok(self.take_keys(db, q, up, many).await?.into_iter().map(Line::from).collect())
    }

    async fn take_keys(&self, db: &mut PgConnection, mut q: QueryBuilder<Postgres>, up: bool, many: i64) -> Result<Vec<Key>> {
        self.in_order(&mut q, up);
        q.push(" LIMIT ").push_bind(many);
        Ok(q.build_query_as().persistent(false).fetch_all(db).await?)
    }

    fn in_order(&self, q: &mut QueryBuilder<Postgres>, up: bool) {
        if self.few {
            let order: Vec<_> = self.columns().iter().enumerate().map(|(n, c)| format!("k{n}{}", if c.1 != up { " DESC" } else { "" })).collect();
            q.push(" OFFSET 0) x ORDER BY ").push(order.join(", "));
        } else {
            q.push(" ORDER BY ").push(self.order_by(up));
        }
    }

    /// The line above the first row that holds this value or a later one.
    async fn above(&self, db: &mut PgConnection, value: &str) -> Result<Option<Line>> {
        let by = &self.order[0];
        let mut q = self.keys();
        q.push(" AND ").push(&by.sql);
        match (by.type_name, by.down) {
            // Down to the end of that day.
            ("timestamptz", down) => {
                let day = value.parse().map_err(|_| Error::invalid("starts", format!("{value} is not a day like 2030-01-31.")))?;
                let (begins, ends) = time::span(self.zone, day, day);
                q.push(if down { " >= " } else { " < " }).push_bind(if down { ends } else { begins });
            }
            (name, down) => {
                q.push(if down { " > CAST(" } else { " < CAST(" }).push_bind(value.to_string()).push(" AS ").push(name).push(")");
                // Going down from M begins with the names in M.
                if down && name == "text" {
                    q.push(" AND NOT starts_with(").push(&by.sql).push(", ").push_bind(value.to_string()).push(")");
                }
            }
        }
        Ok(self.take(db, q, true, 1).await?.pop())
    }

    fn searches(&self) -> bool {
        !self.own.is_empty() || !self.words.is_empty()
    }

    fn tries_for(&self) -> i32 {
        let finds = self.few && (self.searches() || self.clubs().is_some_and(|clubs| clubs.len() > 1));
        if finds { TRIES_WHAT_IT_FINDS_FOR } else { TRIES_FOR }
    }

    /// This question the other way round, where it is not sure which one is quick.
    fn other_way(&self) -> Option<Self> {
        let unsure = self.list.is_long() && self.guess.is_some_and(|g| g.rows <= TOO_MANY);
        unsure.then(|| Self { few: !self.few, ..self.clone() })
    }

    /// The rows of a page and one more, the line above them, and how many there are in all when that was found on the way.
    /// It stops after `within` milliseconds.
    async fn lines(&self, pool: &PgPool, within: Option<i32>) -> Result<Lines> {
        let mut db = pool.begin().await?;
        if let Some(most) = within {
            sqlx::query(crate::db::fixed(format!("SET LOCAL statement_timeout = {most}"))).execute(&mut *db).await?;
        }
        let db = &mut *db;
        if let Some(line) = &self.before {
            let mut q = self.keys();
            self.past(&mut q, line, true);
            return Ok((None, self.take(db, q, true, self.limit + 1).await?, None));
        }
        // Where all rows are found first, they are counted on the way.
        if self.few && self.first.is_empty() && self.is_top() {
            let found = self.take_keys(db, self.keys_and(", count(*) OVER () AS many"), false, self.limit + 1).await?;
            let many = found.first().map_or(Some(0), |k| k.many);
            return Ok((None, found.into_iter().map(Line::from).collect(), many));
        }
        let line = match &self.starts {
            Some(value) => self.above(db, value).await?,
            None => self.after.clone(),
        };
        let below = |first: bool| {
            let mut q = self.keys();
            if first {
                q.push(" AND ");
                self.part(&mut q, self.first, None::<&i64>);
            }
            if let Some(line) = &line {
                self.past(&mut q, line, false);
            }
            q
        };
        let mut rows = if self.first.is_empty() { Vec::new() } else { self.take(db, below(true), false, self.limit + 1).await? };
        if rows.len() as i64 <= self.limit {
            rows = self.take(db, below(false), false, self.limit + 1).await?;
        }
        Ok((line, rows, None))
    }

    async fn lines_in_time(&self, pool: &PgPool) -> Result<Lines> {
        if let Some(other) = self.other_way() {
            for (way, most) in [(self, self.tries_for()), (&other, TRIES_THE_OTHER_FOR)] {
                match way.lines(pool, Some(most)).await {
                    Err(e) if stopped(&e) => {}
                    done => return done,
                }
            }
        }
        self.lines(pool, None).await
    }

    fn is_top(&self) -> bool {
        self.after.is_none() && self.before.is_none() && self.starts.is_none()
    }

    /// The ids of one page in their order, and where it lies in the list.
    pub async fn page(&self, pool: &PgPool) -> Result<(Vec<Uuid>, ListPlace)> {
        if self.only_sums {
            let (sums, count) = tokio::try_join!(self.sums(pool, ONLY_SUMS_FOR), self.count(pool, ONLY_SUMS_FOR))?;
            let total = count.map(|count| ListTotal { count, exact: true });
            return Ok((Vec::new(), ListPlace { next: None, prev: None, total, sums, sums_later: false }));
        }
        let limit = self.limit as usize;
        if let Some(line) = &self.before {
            let (_, mut rows, _) = self.lines_in_time(pool).await?;
            let prev = rows.get(limit).map(|l| self.cursor(l)).transpose()?;
            rows.truncate(limit);
            return Ok((
                rows.iter().rev().map(|r| r.id).collect(),
                ListPlace { next: Some(self.cursor(line)?), prev, total: None, sums: None, sums_later: false },
            ));
        }
        let top = self.is_top();
        let counts = self.few && self.first.is_empty() && top;
        let adds = top && self.wanted().next().is_some();
        let ((line, mut rows, counted), mut total, sums) =
            tokio::try_join!(self.lines_in_time(pool), async { if top && !counts { Ok(Some(self.total(pool).await?)) } else { Ok(None) } }, async {
                if adds { self.sums(pool, SUMS_FOR).await } else { Ok(None) }
            },)?;
        if top && counted.is_none() && total.is_none() {
            total = Some(self.total(pool).await?);
        }
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = rows.last().filter(|_| more).map(|l| self.cursor(l)).transpose()?;
        let total = match (top, counted) {
            (true, _) if !more => Some(ListTotal { count: rows.len() as i64, exact: true }),
            (true, Some(count)) => Some(ListTotal { count, exact: true }),
            _ => total,
        };
        let prev = line.as_ref().map(|l| self.cursor(l)).transpose()?;
        Ok((
            rows.iter().map(|r| r.id).collect(),
            ListPlace { next, prev, total, sums_later: adds && (sums.is_none() || total.is_some_and(|t| !t.exact)), sums },
        ))
    }

    fn wanted(&self) -> impl Iterator<Item = &'static Adds> {
        self.list.sums.iter().filter(|a| (a.when)(&self.filters))
    }

    /// The sums, the currency most clubs use first. All of them, or none when one takes longer than this many milliseconds.
    async fn sums(&self, pool: &PgPool, time: i32) -> Result<Option<BTreeMap<String, Vec<Sum>>>> {
        if self.wanted().next().is_none() {
            return Ok(None);
        }
        let mut tx = pool.begin().await?;
        sqlx::query(crate::db::fixed(format!("SET LOCAL statement_timeout = {time}"))).execute(&mut *tx).await?;
        let known: Vec<String> =
            sqlx::query_scalar("SELECT currency::text FROM platform.club GROUP BY currency ORDER BY count(*) DESC, currency").fetch_all(&mut *tx).await?;
        let mut all = BTreeMap::new();
        for Adds { name, sql, .. } in self.wanted() {
            let (before, after) = sql.split_once("{from}").unwrap_or((sql, ""));
            let mut q = QueryBuilder::new("");
            self.part(&mut q, before, None::<&i64>);
            self.rows(&mut q);
            self.part(&mut q, after, None::<&i64>);
            match q.build_query_as::<(String, i64)>().persistent(false).fetch_all(&mut *tx).await {
                Ok(mut sums) => {
                    sums.sort_by_key(|(currency, _)| known.iter().position(|k| k == currency));
                    all.insert(name.to_string(), sums.into_iter().map(|(currency, amount_minor)| Sum { currency, amount_minor }).collect());
                }
                Err(e) if took_too_long(&e) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
        }
        Ok(Some(all))
    }

    async fn count(&self, pool: &PgPool, time: i32) -> Result<Option<i64>> {
        let mut tx = pool.begin().await?;
        sqlx::query(crate::db::fixed(format!("SET LOCAL statement_timeout = {time}"))).execute(&mut *tx).await?;
        let mut q = QueryBuilder::new("");
        self.counts(&mut q);
        match q.build_query_scalar().persistent(false).fetch_one(&mut *tx).await {
            Ok(count) => Ok(Some(count)),
            Err(e) if took_too_long(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes a question that counts what is found, however long that takes.
    pub fn counts(&self, q: &mut QueryBuilder<Postgres>) {
        q.push("SELECT count(*)");
        self.rows(q);
    }

    pub(crate) async fn total(&self, pool: &PgPool) -> Result<ListTotal> {
        let found = self.narrows();
        if let Some(guess) = self.guess.filter(|g| found && (g.rows > TOO_MANY || self.list.is_long() && g.work > COUNTABLE_WORK)) {
            return Ok(ListTotal { count: guess.rows, exact: false });
        }
        let mut tx = pool.begin().await?;
        sqlx::query(crate::db::fixed(format!("SET LOCAL statement_timeout = {}", if found { COUNTS_FOUND_FOR } else { COUNTS_FOR }))).execute(&mut *tx).await?;
        let mut q = QueryBuilder::new("SELECT count(*) FROM (SELECT 1");
        self.rows(&mut q);
        q.push(" LIMIT ").push_bind(if found { i64::MAX } else { COUNTED + 1 }).push(") x");
        let least = match q.build_query_scalar::<i64>().persistent(false).fetch_one(&mut *tx).await {
            Ok(count) if found || count <= COUNTED => return Ok(ListTotal { count, exact: true }),
            Ok(count) => count,
            Err(e) if took_too_long(&e) => 0,
            Err(e) => return Err(e.into()),
        };
        tx.rollback().await?;
        let mut q = QueryBuilder::new(GUESS);
        self.rows(&mut q);
        Ok(ListTotal { count: about(&mut *pool.acquire().await?, q).await?.max(least), exact: false })
    }

    /// What is shown for a value that was sorted by.
    fn shown(&self, key: Option<&String>) -> String {
        let key = key.map(String::as_str).unwrap_or_default();
        if !self.order[0].age {
            return key.into();
        }
        key.parse::<NaiveDate>().ok().and_then(|born| self.today.years_since(born)).map_or(String::new(), |years| years.to_string())
    }

    /// About a hundred places, spread evenly over the list or over a part of it.
    pub async fn marks(&self, pool: &PgPool) -> Result<ListMarks> {
        if let Some(other) = self.other_way() {
            for (way, most) in [(self, self.tries_for()), (&other, TRIES_THE_OTHER_FOR)] {
                match way.marks_within(pool, Some(most)).await {
                    Err(e) if stopped(&e) => {}
                    done => return done,
                }
            }
        }
        self.marks_within(pool, None).await
    }

    async fn marks_within(&self, pool: &PgPool, within: Option<i32>) -> Result<ListMarks> {
        // A long list is not walked for this. Some of its rows tell about where the others lie.
        // The rows of one club are read whole while they are fewer than a sample of all clubs would have to be. A number that was
        // counted to its end can still be too many rows to sort.
        let whole = if self.clubs().is_some() { FEW } else { 0 };
        let known_few = self.guess.is_some_and(|g| g.rows < whole);
        let about = if self.list.walks() && !self.few && !known_few && self.after.is_none() && self.until.is_none() {
            Some(self.total(pool).await?).filter(|t| t.count >= FEW || !t.exact && t.count >= whole).map(|t| t.count.max(1))
        } else {
            None
        };
        let mut db = pool.begin().await?;
        if let Some(most) = within {
            sqlx::query(crate::db::fixed(format!("SET LOCAL statement_timeout = {most}"))).execute(&mut *db).await?;
        }
        let part = |q: &mut QueryBuilder<Postgres>| {
            if let Some(line) = &self.after {
                self.past(q, line, false);
            }
            if let Some(line) = &self.until {
                self.past(q, line, true);
            }
        };
        // The currency says little about where one is.
        let value_at = usize::from(self.apart);
        let mut first = None;
        if about.is_some() {
            let mut found = Vec::new();
            if !self.first.is_empty() {
                let mut q = self.keys();
                q.push(" AND ");
                self.part(&mut q, self.first, None::<&i64>);
                found = self.take(&mut db, q, false, 1).await?;
            }
            if found.is_empty() {
                found = self.take(&mut db, self.keys(), false, 1).await?;
            }
            first = found.pop().and_then(|l| l.keys.into_iter().nth(value_at));
        }
        // Only the marks are written as text, not every row they are chosen from.
        let columns: String = self.order.iter().enumerate().map(|(n, by)| format!(", {} AS k{n}", by.sql)).collect();
        let keys: Vec<_> = (0..self.order.len()).map(|n| format!("k{n}::text")).collect();
        let mut q = QueryBuilder::new(format!(
            "SELECT n, ARRAY[{}], id, below::text, many FROM (SELECT row_number() OVER w AS n, count(*) OVER () AS many, r.id{columns}, lead({}) OVER w AS below",
            keys.join(", "),
            self.order[value_at].sql
        ));
        // Where few of the rows fit, a part of the table is enough: a few thousand of them tell as much.
        let most = if self.narrows() { 3.0 } else { 100.0 };
        let sample = about.map(|count| format!("TABLESAMPLE SYSTEM ({:.3}) REPEATABLE (1)", (100.0 * SAMPLED as f64 / count as f64).clamp(0.1, most)));
        self.some_rows(&mut q, sample.as_deref().unwrap_or_default());
        part(&mut q);
        q.push(" WINDOW w AS (ORDER BY ").push(self.order_by(false)).push(")) x WHERE n = 1 OR n % greatest(many / ").push_bind(MARKS);
        q.push(", 1) = 0 ORDER BY n");
        let rows: Vec<(i64, Vec<String>, Uuid, Option<String>, i64)> = q.build_query_as().persistent(false).fetch_all(&mut *db).await?;
        if about.is_none() {
            first = rows.first().and_then(|r| r.1.get(value_at).cloned());
        }
        let top_of_it = self.after.as_ref().map(|l| self.cursor(l)).transpose()?;
        let mut marks: Vec<ListMark> = first.iter().map(|value| ListMark { position: 0, value: self.shown(Some(value)), after: top_of_it.clone() }).collect();
        for (n, keys, id, value, many) in rows {
            let Some(value) = value.filter(|_| n % (many / MARKS).max(1) == 0) else { continue };
            let position = about.map_or(n, |count| (n as f64 * count as f64 / many as f64) as i64);
            marks.push(ListMark { position, value: self.shown(Some(&value)), after: Some(self.cursor(&Line { keys, id })?) });
        }
        Ok(ListMarks { marks, exact: about.is_none() })
    }
}

// ------------------------------------------------------------------ pickers

#[derive(Default, Clone, IntoParams, serde::Deserialize)]
#[into_params(parameter_in = Query)]
pub struct Seek {
    /// `club:<id>`, `region:<id>` or `set:<id>`. Every club you may see when it is left out.
    pub scope: Option<String>,
    /// Words to look for. The likely ones come when it is left out.
    pub search: Option<String>,
    /// The names of these instead, up to 100 ids with commas between them.
    pub ids: Option<String>,
    /// 20 when it is left out, and 50 at most.
    pub limit: Option<i64>,
}

impl Seek {
    pub fn limit(&self) -> i64 {
        if self.ids.is_some() { IDS as i64 } else { self.limit.unwrap_or(20).clamp(1, PICKED) }
    }

    /// The same as a question to a list.
    pub fn ask(&self) -> Result<Ask> {
        let ids = self.ids()?.map(|ids| format!("id:any:{}", ids.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",")));
        Ok(Ask { scope: self.scope.clone(), search: self.search.clone(), filters: ids.into_iter().collect(), limit: Some(self.limit()), ..Ask::default() })
    }

    pub fn ids(&self) -> Result<Option<Vec<Uuid>>> {
        let Some(text) = &self.ids else { return Ok(None) };
        let ids = values(text).iter().map(|v| v.parse()).collect::<std::result::Result<Vec<Uuid>, _>>();
        match ids {
            Ok(ids) if ids.len() <= IDS => Ok(Some(ids)),
            Ok(_) => Err(Error::invalid("ids", format!("Ask for {IDS} at most."))),
            Err(_) => Err(Error::invalid("ids", "One of these is not an id.")),
        }
    }

    /// Each word as a pattern. The row has to hold all of them.
    pub fn words(&self) -> Vec<String> {
        self.search.as_deref().unwrap_or_default().replace('\0', "").to_lowercase().split_whitespace().take(WORDS).map(like).collect()
    }
}

/// One to choose.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Choice {
    pub id: Uuid,
    pub name: String,
    /// Tells two with the same name apart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// More that tells them apart, such as the club and the role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Why this is not a good choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// False when it would be refused.
    pub can: bool,
    /// Whether it needs a reason.
    pub asks_reason: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ChoiceList {
    pub rows: Vec<Choice>,
    /// There are more. Type more to find them.
    pub more: bool,
}

impl ChoiceList {
    /// From one row more than was asked for.
    pub fn new(mut rows: Vec<Choice>, limit: i64) -> Self {
        let more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Self { rows, more }
    }
}
