//! One way to ask for a long list: where, what to look for, which rows, in what order, and a page at a time.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{Encode, FromRow, PgConnection, PgPool, Postgres, QueryBuilder, Type};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth;
use crate::error::{Error, Result};
use crate::people::like;

/// Up to here a list is counted. Above it the number is the database's estimate.
const COUNTED: i64 = 10_000;
/// How long counting may take, in milliseconds.
const COUNTS_FOR: i32 = 150;
const MARKS: i64 = 100;
/// The most rows a picker gives.
const PICKED: i64 = 50;
const IDS: usize = 100;
const WORDS: usize = 6;

#[derive(Default, Clone, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Ask {
    /// `club:<id>`. Every club you may see when it is left out.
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
                _ => continue,
            };
            *slot = Some(value.trim().to_string()).filter(|v| !v.is_empty());
        }
        Ok(ask)
    }
}

/// What a field holds, which decides the questions that can be asked about it.
pub enum Holds {
    Id,
    OneOf(&'static [&'static str]),
    Number,
    Day,
    Moment,
    Yes,
    /// Only to sort by.
    Text,
}

pub struct Field {
    name: &'static str,
    holds: Holds,
    /// For an id or a word, a condition where `{}` is the list of values. For a word, `{at}` is the clubs that were asked for,
    /// or those the caller looks after, and null for every club. Otherwise the value itself.
    is: &'static str,
    /// Holds when there is nothing.
    empty: &'static str,
    /// What to sort by. Never null, so that a place in the list can be found through an index.
    sort: &'static [&'static str],
}

impl Field {
    pub const fn new(name: &'static str, holds: Holds) -> Self {
        Self { name, holds, is: "", empty: "", sort: &[] }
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

    fn type_name(&self) -> &'static str {
        match self.holds {
            Holds::Number => "bigint",
            Holds::Day => "date",
            Holds::Moment => "timestamptz",
            _ => "text",
        }
    }
}

/// A list as its module describes it. The row is called `r` and has an `id`.
pub struct List {
    pub name: &'static str,
    /// `{at}` is the clubs that were asked for, or those the caller looks after, and null for every club.
    pub from: &'static str,
    /// Whether the caller looks after the row, where `{}` is the clubs they look after.
    pub mine: &'static str,
    /// Whether the row belongs to one of the clubs `{}`.
    pub at: &'static str,
    /// Whether the row holds the word `{}`.
    pub search: &'static str,
    pub fields: &'static [Field],
    /// The order when none is asked for.
    pub usual: &'static str,
}

enum Test {
    Ids(&'static str, Vec<Uuid>, bool),
    Words(&'static str, Vec<String>, bool),
    /// The value, how it compares, and with what.
    Number(&'static str, &'static str, i64),
    Day(&'static str, &'static str, NaiveDate),
    Moment(&'static str, &'static str, NaiveDate),
    Yes(&'static str, bool),
}

struct By {
    sql: &'static str,
    type_name: &'static str,
    down: bool,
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
}

impl From<Key> for Line {
    fn from(k: Key) -> Self {
        Line { keys: k.keys, id: k.id }
    }
}

/// A question that was understood.
pub struct Asked {
    list: &'static List,
    mine: Option<Vec<Uuid>>,
    at: Option<Vec<Uuid>>,
    words: Vec<String>,
    tests: Vec<Test>,
    order: Vec<By>,
    zone: String,
    after: Option<Line>,
    before: Option<Line>,
    until: Option<Line>,
    starts: Option<String>,
    limit: i64,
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

/// Writes a condition, with the value in each place that is kept for it.
fn fill<T>(q: &mut QueryBuilder<Postgres>, sql: &str, value: &T)
where
    T: Clone + for<'q> Encode<'q, Postgres> + Type<Postgres>,
{
    let mut parts = sql.split("{}");
    q.push(parts.next().unwrap_or_default());
    for part in parts {
        q.push_bind(value.clone()).push(part);
    }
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
    let club: Uuid = scope.strip_prefix("club:").and_then(|id| id.parse().ok()).ok_or_else(gone)?;
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.club WHERE id = $1)").bind(club).fetch_one(db).await?;
    if there && mine.is_none_or(|m| m.contains(&club)) { Ok(Some(vec![club])) } else { Err(gone()) }
}

/// Every list can be asked for rows by their id.
static ID: Field = Field::new("id", Holds::Id).is("r.id = ANY({})");

impl List {
    fn field(&self, name: &str) -> Option<&'static Field> {
        let fields: &'static [Field] = self.fields;
        fields.iter().chain([&ID]).find(|f| f.name == name)
    }

    fn test(&self, text: &str) -> Result<Test> {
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
            return Ok(Test::Yes(field.empty, yes_or_no(value)?));
        }
        let wrong = || Error::invalid("where", format!("{name} cannot be asked with {how}."));
        if field.is.is_empty() {
            return Err(wrong());
        }
        Ok(match (&field.holds, how) {
            (Holds::Id, "any" | "none") => {
                let ids = values(value).iter().map(|v| v.parse()).collect::<std::result::Result<Vec<Uuid>, _>>();
                Test::Ids(field.is, ids.map_err(|_| Error::invalid("where", format!("{name} is asked for by id.")))?, how == "any")
            }
            (Holds::OneOf(known), "any" | "none") => {
                let words = values(value);
                if let Some(bad) = words.iter().find(|w| !known.contains(&w.as_str())) {
                    return Err(Error::invalid("where", format!("{name} is never {bad}. Use one of {}.", known.join(", "))));
                }
                Test::Words(field.is, words, how == "any")
            }
            (Holds::Number, "over" | "under") => {
                let number = value.parse().map_err(|_| Error::invalid("where", format!("{value} is not a whole number.")))?;
                Test::Number(field.is, if how == "over" { ">" } else { "<" }, number)
            }
            (Holds::Day, "from") => Test::Day(field.is, ">=", day(value)?),
            (Holds::Day, "to") => Test::Day(field.is, "<=", day(value)?),
            (Holds::Moment, "from") => Test::Moment(field.is, ">=", day(value)?),
            (Holds::Moment, "to") => {
                let next = day(value)?.succ_opt().ok_or_else(|| Error::invalid("where", format!("{value} is too far away.")))?;
                Test::Moment(field.is, "<", next)
            }
            (Holds::Yes, "is") => Test::Yes(field.is, yes_or_no(value)?),
            _ => return Err(wrong()),
        })
    }

    fn order(&self, sort: &str) -> Result<Vec<By>> {
        let mut order = Vec::new();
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
            order.extend(field.sort.iter().map(|sql| By { sql, type_name: field.type_name(), down }));
        }
        Ok(order)
    }

    /// Reads a question about this list. `mine` is the clubs the caller may see it for.
    pub async fn read(&'static self, db: &mut PgConnection, ask: &Ask, mine: Option<Vec<Uuid>>) -> Result<Asked> {
        let at = scope(db, ask.scope.as_deref(), mine.as_deref()).await?;
        let tests = ask.filters.iter().map(|w| self.test(w)).collect::<Result<Vec<_>>>()?;
        let sort = ask.sort.as_deref().unwrap_or(self.usual);
        let order = self.order(sort)?;
        if [&ask.after, &ask.before, &ask.starts].iter().filter(|p| p.is_some()).count() > 1 {
            return Err(Error::invalid("after", "Send one of after, before and starts."));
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
        // Days are read on the clock most of these clubs go by.
        let zone: Option<String> = if tests.iter().any(|t| matches!(t, Test::Moment(..))) || (ask.starts.is_some() && order[0].type_name == "timestamptz") {
            sqlx::query_scalar("SELECT time_zone FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1) GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1")
                .bind(at.as_ref().or(mine.as_ref()))
                .fetch_optional(db)
                .await?
        } else {
            None
        };
        let starts = ask.starts.as_deref().map(|v| start(&order[0], v)).transpose()?;
        let words = ask.search.as_deref().unwrap_or_default().to_lowercase().split_whitespace().take(WORDS).map(like).collect();
        let limit = ask.limit.unwrap_or(50).clamp(1, 200);
        Ok(Asked { list: self, mine, at, words, tests, order, zone: zone.unwrap_or_else(|| "UTC".into()), after, before, until, starts, limit, print })
    }
}

/// The value a page starts from, as text the database can read.
fn start(by: &By, value: &str) -> Result<String> {
    let wrong = |what: &str| Error::invalid("starts", format!("{value} is not {what}."));
    match by.type_name {
        "bigint" => value.parse::<i64>().map(|n| n.to_string()).map_err(|_| wrong("a whole number")),
        "date" | "timestamptz" => value.parse::<NaiveDate>().map(|d| d.to_string()).map_err(|_| wrong("a day like 2030-01-31")),
        _ => Ok(value.to_lowercase()),
    }
}

impl Asked {
    fn cursor(&self, line: &Line) -> Result<String> {
        Ok(BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&(&self.print, &line.keys, line.id))?))
    }

    fn keys_sql(&self) -> String {
        format!("ARRAY[{}]", self.order.iter().map(|b| format!("({})::text", b.sql)).collect::<Vec<_>>().join(", "))
    }

    /// The tables, and what a row has to be.
    fn rows(&self, q: &mut QueryBuilder<Postgres>) {
        q.push(" FROM ");
        for (n, part) in self.list.from.split("{at}").enumerate() {
            if n > 0 {
                q.push_bind(self.at.clone().or_else(|| self.mine.clone()));
            }
            q.push(part);
        }
        q.push(" WHERE true");
        for (sql, clubs) in [(self.list.mine, &self.mine), (self.list.at, &self.at)] {
            if let Some(clubs) = clubs {
                q.push(" AND (");
                fill(q, sql, clubs);
                q.push(")");
            }
        }
        for word in &self.words {
            q.push(" AND (");
            fill(q, self.list.search, word);
            q.push(")");
        }
        for test in &self.tests {
            q.push(" AND (");
            match test {
                Test::Ids(sql, ids, any) => {
                    fill(q, sql, ids);
                    q.push(if *any { "" } else { ") IS NOT TRUE AND (true" });
                }
                Test::Words(sql, words, any) => {
                    for (n, part) in sql.split("{at}").enumerate() {
                        if n > 0 {
                            q.push_bind(self.at.clone().or_else(|| self.mine.clone()));
                        }
                        fill(q, part, words);
                    }
                    q.push(if *any { "" } else { ") IS NOT TRUE AND (true" });
                }
                Test::Number(sql, how, n) => {
                    q.push(sql).push(") ").push(how).push(" (").push_bind(*n);
                }
                Test::Day(sql, how, d) => {
                    q.push(sql).push(") ").push(how).push(" (").push_bind(*d);
                }
                Test::Moment(sql, how, d) => {
                    q.push(sql).push(") ").push(how).push(" (").push_bind(*d).push("::timestamp AT TIME ZONE ").push_bind(self.zone.clone());
                }
                Test::Yes(sql, yes) => {
                    q.push(sql).push(if *yes { ") IS TRUE AND (true" } else { ") IS NOT TRUE AND (true" });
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
    fn columns(&self) -> Vec<(&'static str, bool)> {
        let mut all: Vec<_> = self.order.iter().map(|b| (b.sql, b.down)).collect();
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
        let mut q = QueryBuilder::new(format!("SELECT r.id, {} AS keys", self.keys_sql()));
        self.rows(&mut q);
        q
    }

    async fn take(&self, db: &mut PgConnection, mut q: QueryBuilder<Postgres>, up: bool, many: i64) -> Result<Vec<Line>> {
        q.push(" ORDER BY ").push(self.order_by(up)).push(" LIMIT ").push_bind(many);
        Ok(q.build_query_as::<Key>().fetch_all(db).await?.into_iter().map(Line::from).collect())
    }

    /// The line above the first row that holds this value or a later one.
    async fn above(&self, db: &mut PgConnection, value: &str) -> Result<Option<Line>> {
        let by = &self.order[0];
        let mut q = self.keys();
        q.push(" AND ").push(by.sql);
        match (by.type_name, by.down) {
            // Down to the end of that day.
            ("timestamptz", down) => {
                q.push(if down { " >= (CAST(" } else { " < (CAST(" }).push_bind(value.to_string());
                q.push(if down { " AS date) + 1)" } else { " AS date))" }).push("::timestamp AT TIME ZONE ").push_bind(self.zone.clone());
            }
            (name, down) => {
                q.push(if down { " > CAST(" } else { " < CAST(" }).push_bind(value.to_string()).push(" AS ").push(name).push(")");
                // Going down from M begins with the names in M.
                if down && name == "text" {
                    q.push(" AND NOT starts_with(").push(by.sql).push(", ").push_bind(value.to_string()).push(")");
                }
            }
        }
        Ok(self.take(db, q, true, 1).await?.pop())
    }

    /// The ids of one page in their order, and where it lies in the list.
    pub async fn page(&self, pool: &PgPool) -> Result<(Vec<Uuid>, ListPlace)> {
        let mut db = pool.acquire().await?;
        let limit = self.limit as usize;
        if let Some(line) = &self.before {
            let mut q = self.keys();
            self.past(&mut q, line, true);
            let mut rows = self.take(&mut db, q, true, self.limit + 1).await?;
            let prev = rows.get(limit).map(|l| self.cursor(l)).transpose()?;
            rows.truncate(limit);
            return Ok((rows.iter().rev().map(|r| r.id).collect(), ListPlace { next: Some(self.cursor(line)?), prev, total: None }));
        }
        let line = match &self.starts {
            Some(value) => self.above(&mut db, value).await?,
            None => self.after.clone(),
        };
        let mut q = self.keys();
        if let Some(line) = &line {
            self.past(&mut q, line, false);
        }
        let mut rows = self.take(&mut db, q, false, self.limit + 1).await?;
        drop(db);
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = rows.last().filter(|_| more).map(|l| self.cursor(l)).transpose()?;
        let total = match (&line, &self.starts) {
            (None, None) if !more => Some(ListTotal { count: rows.len() as i64, exact: true }),
            (None, None) => Some(self.total(pool).await?),
            _ => None,
        };
        let prev = line.as_ref().map(|l| self.cursor(l)).transpose()?;
        Ok((rows.iter().map(|r| r.id).collect(), ListPlace { next, prev, total }))
    }

    async fn total(&self, pool: &PgPool) -> Result<ListTotal> {
        let mut tx = pool.begin().await?;
        sqlx::query(crate::db::fixed(format!("SET LOCAL statement_timeout = {COUNTS_FOR}"))).execute(&mut *tx).await?;
        let mut q = QueryBuilder::new("SELECT count(*) FROM (SELECT 1");
        self.rows(&mut q);
        q.push(" LIMIT ").push_bind(COUNTED + 1).push(") x");
        let least = match q.build_query_scalar::<i64>().fetch_one(&mut *tx).await {
            Ok(count) if count <= COUNTED => return Ok(ListTotal { count, exact: true }),
            Ok(count) => count,
            Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("57014") => 0,
            Err(e) => return Err(e.into()),
        };
        tx.rollback().await?;
        let mut q = QueryBuilder::new("EXPLAIN (FORMAT JSON) SELECT 1");
        self.rows(&mut q);
        let plan: serde_json::Value = q.build_query_scalar().fetch_one(pool).await?;
        let about = plan[0]["Plan"]["Plan Rows"].as_f64().unwrap_or_default() as i64;
        Ok(ListTotal { count: about.max(least), exact: false })
    }

    /// About a hundred places, spread evenly over the list or over a part of it.
    pub async fn marks(&self, pool: &PgPool) -> Result<ListMarks> {
        let mut db = pool.acquire().await?;
        let part = |q: &mut QueryBuilder<Postgres>| {
            if let Some(line) = &self.after {
                self.past(q, line, false);
            }
            if let Some(line) = &self.until {
                self.past(q, line, true);
            }
        };
        let mut q = self.keys();
        part(&mut q);
        let first = self.take(&mut db, q, false, 1).await?;
        let top_of_it = self.after.as_ref().map(|l| self.cursor(l)).transpose()?;
        let mut marks: Vec<ListMark> =
            first.iter().map(|l| ListMark { position: 0, value: l.keys.first().cloned().unwrap_or_default(), after: top_of_it.clone() }).collect();
        let top = format!("({})::text", self.order[0].sql);
        let mut q = QueryBuilder::new(format!(
            "SELECT n, keys, id, below FROM (SELECT row_number() OVER w AS n, count(*) OVER () AS many, r.id, {} AS keys, lead({top}) OVER w AS below",
            self.keys_sql()
        ));
        self.rows(&mut q);
        part(&mut q);
        q.push(" WINDOW w AS (ORDER BY ").push(self.order_by(false)).push(")) x WHERE below IS NOT NULL AND n % greatest(many / ").push_bind(MARKS);
        q.push(", 1) = 0 ORDER BY n");
        let rows: Vec<(i64, Vec<String>, Uuid, String)> = q.build_query_as().fetch_all(&mut *db).await?;
        for (position, keys, id, value) in rows {
            marks.push(ListMark { position, value, after: Some(self.cursor(&Line { keys, id })?) });
        }
        Ok(ListMarks { marks, exact: true })
    }
}

// ------------------------------------------------------------------ pickers

#[derive(Default, Clone, IntoParams, serde::Deserialize)]
#[into_params(parameter_in = Query)]
pub struct Seek {
    /// `club:<id>`. Every club you may see when it is left out.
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
