//! A question as people write it, turned into the filters of the activity list. Names, days, amounts, clubs and kinds
//! of action are recognized by the words below, and nothing leaves Harbor.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Query, State};
use chrono::{Datelike, Days, Months, NaiveDate};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::reading::{self, AuditEntry, AuditFind, AuditPage, Sight};
use super::{apart, words};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};
use crate::schedule::time;

/// Someone or something a question can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Staff,
    Key,
    Member,
    Club,
}

struct Name {
    kind: Kind,
    id: Uuid,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    Who,
    When,
    Why,
    What,
}

#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct AuditFilter {
    /// `about`, `by`, `what`, `club` or `when`.
    pub field: String,
    pub label: String,
}

#[derive(Debug, PartialEq, Serialize, ToSchema)]
pub struct AuditChoiceOf {
    /// The filter to send it in: `person_id`, `subject_id` or `by`.
    pub field: String,
    pub value: Uuid,
    pub label: String,
    /// Where they work or are a member, such as `Front desk at Tidewater North`.
    pub about: String,
    /// What else tells two apart who have the same name at the same place: an email, or a number.
    pub also: Option<String>,
    #[serde(skip)]
    #[schema(ignore)]
    pub(super) kind: Kind,
}

/// A name that fits more than one.
#[derive(Debug, PartialEq, Serialize, ToSchema)]
pub struct AuditUnsure {
    pub word: String,
    pub choices: Vec<AuditChoiceOf>,
}

struct Read {
    asks: Asks,
    find: AuditFind,
    shown: Vec<AuditFilter>,
    unsure: Vec<AuditUnsure>,
    missed: Vec<String>,
}

const NOTHING: &[&str] = &[
    "a",
    "about",
    "all",
    "an",
    "and",
    "any",
    "anybody",
    "anyone",
    "anything",
    "are",
    "at",
    "be",
    "been",
    "being",
    "by",
    "change",
    "changed",
    "changes",
    "club",
    "did",
    "do",
    "does",
    "doing",
    "done",
    "edited",
    "ever",
    "every",
    "everything",
    "find",
    "for",
    "from",
    "get",
    "got",
    "had",
    "happened",
    "has",
    "have",
    "he",
    "her",
    "him",
    "his",
    "how",
    "i",
    "in",
    "is",
    "it",
    "its",
    "last",
    "latest",
    "list",
    "made",
    "make",
    "me",
    "member",
    "members",
    "my",
    "of",
    "off",
    "on",
    "or",
    "our",
    "out",
    "person",
    "please",
    "recent",
    "recently",
    "s",
    "she",
    "show",
    "since",
    "somebody",
    "someone",
    "something",
    "staff",
    "that",
    "the",
    "their",
    "them",
    "they",
    "thing",
    "things",
    "this",
    "time",
    "to",
    "up",
    "updated",
    "us",
    "was",
    "we",
    "went",
    "were",
    "what",
    "when",
    "where",
    "which",
    "who",
    "whom",
    "whose",
    "why",
    "with",
    "you",
];

/// The words of what was done, with the tag each stands for.
const THINGS: &[(&str, &[&str])] = &[
    ("membership", &["membership", "memberships", "contract", "contracts"]),
    ("refund", &["refund", "refunds", "refunded", "refunding"]),
    ("payment", &["payment", "payments", "paid", "pay", "charge", "charged", "charges"]),
    ("method", &["card", "cards", "method", "methods"]),
    ("invoice", &["invoice", "invoices", "bill", "bills", "billed", "invoiced"]),
    ("credit", &["credit", "credits", "credited"]),
    ("gift", &["gift"]),
    ("debt", &["debt", "debts", "balance", "balances", "unpaid"]),
    ("run", &["run", "runs"]),
    ("price", &["price", "prices", "raise", "raised", "increase", "increases", "increased"]),
    ("booking", &["booking", "bookings", "booked", "book", "waitlist", "reservation", "reservations"]),
    ("class", &["class", "classes", "session", "sessions", "schedule", "timetable", "pattern"]),
    ("program", &["program", "programs", "season", "seasons", "enrollment", "enrollments", "enrolled", "league", "team", "teams"]),
    ("instructor", &["instructor", "instructors", "coach", "coaches", "trainer", "trainers", "cover"]),
    ("room", &["room", "rooms", "space", "spaces", "rental", "rentals"]),
    ("content", &["content", "draft", "drafts", "release", "releases"]),
    ("document", &["document", "documents", "waiver", "waivers", "signature", "signatures"]),
    ("health", &["health"]),
    ("message", &["message", "messages"]),
    ("entry", &["door", "doors", "entry", "entries", "visit", "visits", "pass", "passes"]),
    ("drawer", &["drawer", "drawers", "cash"]),
    ("stock", &["stock", "item", "items"]),
    ("image", &["image", "images", "picture", "pictures", "photo", "photos"]),
    ("plan", &["plan", "plans"]),
    ("access", &["access", "role", "roles", "permission", "permissions", "admin", "administrator", "invited", "invite", "manager"]),
    ("key", &["key", "keys"]),
    ("signin", &["signin", "login", "signed", "logged"]),
    ("note", &["note", "notes"]),
    ("block", &["block", "blocks", "blocked", "banned", "ban"]),
    ("household", &["household", "households", "family", "families"]),
    ("rights", &["right", "rights"]),
    ("company", &["company", "companies", "employer"]),
    ("person", &["details", "email", "address", "phone", "birthday", "name", "merged"]),
    ("look", &["looked", "look", "read", "opened", "viewed", "saw", "seen", "downloaded", "exported", "export", "exports", "download", "downloads"]),
    ("refused", &["refused", "denied", "refusal", "refusals", "allowed"]),
    ("setting", &["setting", "settings"]),
    ("import", &["import", "imports", "imported"]),
];

const DEEDS: &[(&str, &[&str])] = &[
    ("cancel", &["cancel", "cancels", "canceled", "cancelled", "canceling", "cancelling", "cancellation", "cancellations"]),
    ("end", &["end", "ended", "ends", "ending", "stopped", "terminated"]),
    ("freeze", &["freeze", "freezes", "froze", "frozen", "paused", "pause"]),
    ("unfreeze", &["unfreeze", "unfroze", "unfrozen"]),
    ("sell", &["sell", "sold", "sale", "sales", "joined", "join"]),
    ("give", &["give", "gave", "gives", "given", "grant", "granted", "grants"]),
    ("take", &["take", "took", "taken", "remove", "removed", "revoke", "revoked"]),
    ("move", &["move", "moved", "transferred", "transfer"]),
    ("switch", &["switch", "switched", "switches", "switching"]),
    ("undo", &["undo", "undid", "undone"]),
    ("publish", &["publish", "published", "publishes", "publishing"]),
    ("approve", &["approve", "approved", "approves", "approval"]),
    ("lift", &["lift", "lifted", "unblocked"]),
    ("attend", &["attended", "attendance", "checked"]),
    ("add", &["add", "added", "adds", "created", "create", "new"]),
    ("writeoff", &["written", "wrote"]),
];

const MONTHS: &[&str] = &["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
const DAYS: &[&str] = &["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

fn tag(word: &str, list: &'static [(&'static str, &'static [&'static str])]) -> Option<&'static str> {
    list.iter().find(|(_, words)| words.contains(&word)).map(|t| t.0)
}

struct Word {
    /// As it was typed, for saying it back.
    typed: String,
    /// In small letters and without the ending of "Holt's".
    plain: String,
    used: bool,
}

struct Text(Vec<Word>);

impl Text {
    fn new(question: &str) -> Self {
        let one = |typed: &str| {
            let typed = typed.trim_matches(|c: char| !(c.is_alphanumeric() || "$€£".contains(c)));
            let small = typed.to_lowercase().replace('\u{2019}', "'");
            let plain = small.strip_suffix("'s").or(small.strip_suffix('\'')).unwrap_or(&small).to_string();
            (!plain.is_empty()).then(|| Word { typed: typed.into(), plain, used: false })
        };
        Text(question.split_whitespace().filter_map(one).collect())
    }

    fn at(&self, i: usize) -> &str {
        self.0.get(i).filter(|w| !w.used).map_or("", |w| w.plain.as_str())
    }

    /// The word before, used or not.
    fn before(&self, i: usize) -> &str {
        i.checked_sub(1).and_then(|i| self.0.get(i)).map_or("", |w| w.plain.as_str())
    }

    fn take(&mut self, from: usize, count: usize) {
        self.0.iter_mut().skip(from).take(count).for_each(|w| w.used = true);
    }
}

fn month(word: &str) -> Option<u32> {
    let found = MONTHS.iter().position(|m| *m == word || (word.len() >= 3 && word.len() <= 4 && m.starts_with(word) && *m != "may"))?;
    Some(found as u32 + 1)
}

fn whole_month(first: NaiveDate) -> (NaiveDate, NaiveDate) {
    (first, (first + Months::new(1)).pred_opt().unwrap_or(first))
}

/// A day, or several, from this word on, and how many words it took.
fn day(t: &Text, i: usize, today: NaiveDate) -> Option<((NaiveDate, NaiveDate), usize)> {
    let word = t.at(i);
    let one = |d: NaiveDate, n| Some(((d, d), n));
    let number = |i: usize| t.at(i).trim_end_matches(|c: char| c.is_alphabetic()).parse::<u32>().ok();
    // Without a year it is the last time that day came.
    let build = |m: u32, d: u32, year: Option<i32>| match year {
        Some(y) => NaiveDate::from_ymd_opt(y, m, d),
        None => NaiveDate::from_ymd_opt(today.year(), m, d).filter(|d| *d <= today).or(NaiveDate::from_ymd_opt(today.year() - 1, m, d)),
    };
    let year = |i: usize| t.at(i).parse::<i32>().ok().filter(|y| (1990..2200).contains(y));
    if let Ok(d) = NaiveDate::parse_from_str(word, "%Y-%m-%d") {
        return one(d, 1);
    }
    match word {
        "today" => return one(today, 1),
        "yesterday" => return one(today - Days::new(1), 1),
        _ => {}
    }
    if let Some(m) = month(word) {
        if let Some(d) = number(i + 1).filter(|d| (1..=31).contains(d)) {
            let y = year(i + 2);
            return build(m, d, y).and_then(|d| one(d, if y.is_some() { 3 } else { 2 }));
        }
        // "may" is a month only where nothing else fits.
        if word != "may" || ["in", "since", "last", "during", "before"].contains(&t.before(i)) {
            let y = year(i + 1);
            return build(m, 1, y).map(|d| (whole_month(d), if y.is_some() { 2 } else { 1 }));
        }
    }
    if let (Some(d), Some(m)) = (number(i).filter(|d| (1..=31).contains(d)), month(t.at(i + 1))) {
        let y = year(i + 2);
        return build(m, d, y).and_then(|d| one(d, if y.is_some() { 3 } else { 2 }));
    }
    if let Some(n) = DAYS.iter().position(|d| *d == word) {
        let back = (today.weekday().num_days_from_monday() + 7 - n as u32) % 7;
        let back = if back == 0 && t.before(i) == "last" { 7 } else { back };
        return one(today - Days::new(back.into()), 1);
    }
    let monday = today - Days::new(today.weekday().num_days_from_monday().into());
    let first = today.with_day(1)?;
    let january = first.with_month(1)?;
    let span = match (word, t.at(i + 1)) {
        ("this", "week") => (monday, today),
        ("last" | "past", "week") => (monday - Days::new(7), monday - Days::new(1)),
        ("this", "month") => (first, today),
        ("last" | "past", "month") => whole_month(first - Months::new(1)),
        ("this", "year") => (january, today),
        ("last" | "past", "year") => (january - Months::new(12), january - Days::new(1)),
        ("last" | "past", _) => {
            let n: u64 = t.at(i + 1).parse().ok().filter(|n| (1..5000).contains(n))?;
            let from = match t.at(i + 2) {
                "day" | "days" => today - Days::new(n - 1),
                "week" | "weeks" => today - Days::new(n * 7 - 1),
                "month" | "months" => today - Months::new(n as u32),
                _ => return None,
            };
            return Some(((from, today), 3));
        }
        _ => return None,
    };
    Some((span, 2))
}

fn days(t: &mut Text, find: &mut AuditFind, today: NaiveDate) {
    for i in 0..t.0.len() {
        let word = t.at(i).to_string();
        if ["since", "after", "before", "until"].contains(&word.as_str())
            && let Some(((from, to), n)) = day(t, i + 1, today)
        {
            match word.as_str() {
                "since" => find.from = Some(from),
                "after" => find.from = Some(to + Days::new(1)),
                "before" => find.to = Some(from - Days::new(1)),
                _ => find.to = Some(to),
            }
            t.take(i, n + 1);
            continue;
        }
        if ["between", "from"].contains(&word.as_str())
            && let Some(((from, _), n)) = day(t, i + 1, today)
            && ["and", "to", "until"].contains(&t.at(i + 1 + n))
            && let Some(((_, to), m)) = day(t, i + 2 + n, today)
        {
            // "Between Dec 30 and Jan 2" begins in the year before.
            let from = if from > to { from - Months::new(12) } else { from };
            (find.from, find.to) = (Some(from), Some(to));
            t.take(i, n + m + 2);
            continue;
        }
        if let Some(((from, to), n)) = day(t, i, today) {
            (find.from, find.to) = (Some(from), Some(to));
            t.take(i, n);
        }
    }
}

/// An amount in the smallest unit of the money.
fn money(word: &str, decimals: u32) -> Option<i64> {
    let number = word.trim_matches(|c: char| "$€£".contains(c)).replace(',', "");
    let value: f64 = number.parse().ok()?;
    (0.0..1e12).contains(&value).then(|| (value * 10f64.powi(decimals as i32)).round() as i64)
}

fn amounts(t: &mut Text, find: &mut AuditFind, decimals: u32) {
    for i in 0..t.0.len() {
        let (skip, more) = match (t.at(i), t.at(i + 1)) {
            ("more" | "less" | "higher" | "lower", "than") | ("at", "least" | "most") => (2, 0),
            ("over" | "above" | "under" | "below" | "exceeding", _) => (1, 0),
            (w, _) if w.starts_with(['$', '€', '£']) => (0, 0),
            (_, "dollars" | "dollar" | "usd" | "euros" | "euro" | "eur" | "pounds" | "gbp") => (0, 1),
            _ => continue,
        };
        let Some(sum) = money(t.at(i + skip), decimals) else { continue };
        let more = if more == 0 && ["dollars", "dollar", "usd", "euros", "euro", "eur", "pounds", "gbp"].contains(&t.at(i + skip + 1)) { 1 } else { more };
        match (t.at(i), t.at(i + 1)) {
            ("more" | "higher" | "over" | "above" | "exceeding", _) => find.at_least_minor = Some(sum + 1),
            ("at", "least") => find.at_least_minor = Some(sum),
            ("less" | "lower" | "under" | "below", _) => find.at_most_minor = Some(sum - 1),
            ("at", _) => find.at_most_minor = Some(sum),
            _ => (find.at_least_minor, find.at_most_minor) = (Some(sum), Some(sum)),
        }
        t.take(i, skip + 1 + more);
    }
}

fn parts(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| c.is_whitespace())
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Whether a word stands for something else than a name.
fn known(word: &str) -> bool {
    NOTHING.contains(&word) || tag(word, THINGS).is_some() || tag(word, DEEDS).is_some()
}

struct Met<'a> {
    /// The first word of it.
    at: usize,
    count: usize,
    who: Vec<&'a Name>,
}

fn names<'a>(t: &mut Text, all: &'a [Name]) -> Vec<Met<'a>> {
    let mut met: Vec<Met> = Vec::new();
    let split: Vec<(Vec<String>, &Name)> = all.iter().map(|n| (parts(&n.text), n)).collect();
    // Whole names, the longest first.
    for size in (2..=6).rev() {
        for i in 0..t.0.len() {
            if i + size > t.0.len() || (i..i + size).any(|j| t.0[j].used) {
                continue;
            }
            let who: Vec<&Name> = split.iter().filter(|(p, _)| p.len() == size && p.iter().enumerate().all(|(j, w)| t.at(i + j) == w)).map(|s| s.1).collect();
            if !who.is_empty() {
                t.take(i, size);
                met.push(Met { at: i, count: size, who });
            }
        }
    }
    // Then a part of one: "Priya", "Holt", or "North" for the only club with that word.
    for i in 0..t.0.len() {
        let word = t.at(i).to_string();
        let as_typed = t.0[i].typed.chars().next().is_some_and(char::is_uppercase) && i > 0;
        if word.len() < 2 || (known(&word) && !as_typed) {
            continue;
        }
        let who: Vec<&Name> = split
            .iter()
            .filter(|(p, n)| p.contains(&word) && (n.kind != Kind::Club || p.len() == 1 || !["club", "the"].contains(&word.as_str())))
            .map(|s| s.1)
            .collect();
        let clubs = who.iter().filter(|n| n.kind == Kind::Club).count();
        // A word in the name of every club names none of them.
        let who: Vec<&Name> =
            if clubs == 1 { who.into_iter().filter(|n| n.kind == Kind::Club).collect() } else { who.into_iter().filter(|n| n.kind != Kind::Club).collect() };
        if !who.is_empty() {
            t.take(i, 1);
            met.push(Met { at: i, count: 1, who });
        }
    }
    met.sort_by_key(|m| m.at);
    met
}

fn read(question: &str, all: &[Name], today: NaiveDate, decimals: u32) -> Read {
    let mut t = Text::new(question);
    let mut r = Read { asks: Asks::What, find: AuditFind::default(), shown: vec![], unsure: vec![], missed: vec![] };
    r.asks = match t.at(0) {
        "who" | "whom" | "whose" => Asks::Who,
        "when" => Asks::When,
        "why" => Asks::Why,
        _ => Asks::What,
    };
    let opened = r.asks;
    days(&mut t, &mut r.find, today);
    amounts(&mut t, &mut r.find, decimals);
    let met = names(&mut t, all);

    let (mut things, mut deeds) = (BTreeSet::new(), BTreeSet::new());
    for i in 0..t.0.len() {
        let word = t.at(i).to_string();
        if let Some(thing) = tag(&word, THINGS) {
            things.insert(thing);
        } else if let Some(deed) = tag(&word, DEEDS) {
            deeds.insert(deed);
        } else {
            continue;
        }
        t.take(i, 1);
    }

    let show = |field: &str, label: &str| AuditFilter { field: field.into(), label: label.into() };
    let mut about = None;
    for m in &met {
        let named = if t.before(m.at) == "the" { m.at - 1 } else { m.at };
        let before = t.before(named).to_string();
        let after = t.0.get(m.at + m.count).map_or("", |w| w.plain.as_str());
        let does = tag(after, DEEDS).is_some()
            || tag(after, THINGS).is_some_and(|t| ["refund", "look"].contains(&t))
            || ["made", "did", "changed", "do"].contains(&after);
        // Whoever did it: "by Grace", "what did Noor do", "refunds Grace made".
        let doing = before == "by" || (opened != Asks::Who && (["did", "has", "had"].contains(&before.as_str()) || does));
        let fits = |n: &&&Name| match n.kind {
            Kind::Member => !doing || before == "by" || m.who.iter().all(|o| o.kind == Kind::Member),
            _ => true,
        };
        let mut who: Vec<&&Name> = m.who.iter().filter(fits).collect();
        // Someone who works here and is a member too: what is asked decides.
        if who.len() > 1 && (doing || things.contains("access")) && who.iter().filter(|n| n.kind == Kind::Staff).count() == 1 {
            who.retain(|n| n.kind == Kind::Staff);
        }
        let typed = t.0[m.at..m.at + m.count].iter().map(|w| w.typed.as_str()).collect::<Vec<_>>().join(" ");
        let typed = typed.trim_end_matches("'s").trim_end_matches("\u{2019}s").to_string();
        // Staff alone, as in "Noor yesterday", are asked about for what they did. Not when it is their access.
        let acts = |n: &Name| n.kind != Kind::Member && (doing || (opened != Asks::Who && n.kind == Kind::Staff && !things.contains("access")));
        let field = |n: &Name| match n.kind {
            Kind::Club => "club_id",
            _ if acts(n) || (doing && n.kind == Kind::Member) => "by",
            Kind::Member => "person_id",
            Kind::Staff | Kind::Key => "subject_id",
        };
        let [one] = who[..] else {
            let one = |n: &&&Name| AuditChoiceOf { field: field(n).into(), value: n.id, label: n.text.clone(), about: String::new(), also: None, kind: n.kind };
            let choices = who.iter().take(8).map(one).collect();
            r.unsure.push(AuditUnsure { word: typed, choices });
            continue;
        };
        match field(one) {
            "club_id" if r.find.club_id.is_none() => {
                r.find.club_id = Some(one.id);
                r.shown.push(show("club", &one.text));
            }
            "by" if r.find.by.is_none() => {
                r.find.by = Some(one.id);
                r.shown.push(show("by", &one.text));
            }
            kind @ ("person_id" | "subject_id") if about.is_none() => {
                about = Some(one.kind);
                if kind == "person_id" {
                    r.find.person_id = Some(one.id);
                } else {
                    r.find.subject_id = Some(one.id);
                }
                r.shown.push(show("about", &one.text));
            }
            _ => r.missed.push(typed),
        }
    }

    // A person is in a class by a booking.
    if about == Some(Kind::Member) && things.remove("class") {
        things.insert("booking");
    }
    // A sign in is said with two words, and "sessions" are classes unless someone signed in.
    if things.contains("signin") && things.contains("class") {
        things.remove("class");
    }
    // "Gave Priya the role Manager" is about access, and a gift is given by itself.
    if about == Some(Kind::Staff) && things.is_empty() && !deeds.is_empty() {
        things.insert("access");
    }
    let mut tags: Vec<&str> = words_that_fit(&things, &deeds);
    if tags.is_empty() && !(things.is_empty() && deeds.is_empty()) {
        // They do not go together, so what was meant is left to the list.
        tags = things.iter().take(1).copied().collect();
        r.missed.extend(deeds.iter().map(|d| d.to_string()));
    }
    if !tags.is_empty() {
        let what = tags.join(" ");
        r.shown.push(show("what", &words::topic(&what)));
        r.find.what = Some(what);
    }
    for w in t.0.iter().filter(|w| !w.used && !NOTHING.contains(&w.plain.as_str())) {
        r.missed.push(w.typed.clone());
    }
    r
}

/// The tags that some action has all of. What was done to it is dropped before what it was done to.
fn words_that_fit(things: &BTreeSet<&'static str>, deeds: &BTreeSet<&'static str>) -> Vec<&'static str> {
    let both: Vec<&str> = things.iter().chain(deeds).copied().collect();
    if !both.is_empty() && !words::tagged(&both).is_empty() {
        return both;
    }
    // "Cancelled" and "ended" say the same of most things.
    for deed in deeds {
        let less: Vec<&str> = things.iter().copied().chain([*deed]).collect();
        if !words::tagged(&less).is_empty() {
            return less;
        }
    }
    vec![]
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditQuestion {
    /// Such as "who cancelled Wren Holt's membership".
    pub q: String,
    /// Whose clock days and times go by, such as `America/New_York`. Without it, that of the club, or of most clubs.
    pub time_zone: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct AuditAnswer {
    /// The answer in words, when one line answers it. Days are written `2030-01-31`.
    pub answer: Option<String>,
    /// What was understood. Send the same to `/v1/audit-log` for more.
    pub find: AuditFind,
    pub shown: Vec<AuditFilter>,
    /// Names that fit more than one. Choose, and ask again with its field.
    pub unsure: Vec<AuditUnsure>,
    /// Words that were not understood, and not used.
    pub missed: Vec<String>,
    pub page: AuditPage,
}

fn answer(asks: Asks, first: Option<&AuditEntry>, asked: Option<&str>, home: Zone) -> Result<Option<String>> {
    let Some(e) = first else { return Ok((asks != Asks::What).then(|| "Harbor found no record of that.".into())) };
    let zone = reading::clock(asked, e, home)?;
    let at = time::local(zone, e.occurred_at).format("%Y-%m-%d %H:%M");
    Ok(match asks {
        Asks::Who => Some(format!("{}, on {at}", e.by)),
        Asks::When => Some(format!("On {at}, by {}", e.by)),
        Asks::Why => Some(match &e.reason {
            Some(why) => format!("\u{201c}{why}\u{201d}, by {} on {at}", e.by),
            None => format!("{} did it on {at}, and gave no reason", e.by),
        }),
        Asks::What => None,
    })
}

/// Ask who did something, as you would ask a person.
#[utoipa::path(get, path = "/v1/audit-log/ask", operation_id = "askAuditLog", tag = "Audit", params(AuditQuestion),
    responses((status = 200, body = AuditAnswer), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn ask(State(app): State<App>, caller: Caller, Query(q): Query<AuditQuestion>) -> Result<Json<AuditAnswer>> {
    let sight = Sight::of(&caller)?;
    let clubs = &sight.clubs;
    let question = q.q.trim();
    if question.is_empty() || question.chars().count() > 300 {
        return Err(Error::invalid("q", "Ask in up to 300 characters."));
    }
    let mut db = app.pool.acquire().await?;
    let doers = reading::doers(&mut db, clubs.as_deref()).await?;
    let mut all: Vec<Name> = doers.into_iter().map(|d| Name { kind: if d.key { Kind::Key } else { Kind::Staff }, id: d.id, text: d.name }).collect();
    let here: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)").bind(clubs).fetch_all(&mut *db).await?;
    all.extend(here.into_iter().map(|(id, text)| Name { kind: Kind::Club, id, text }));
    if let Ok(known) = caller.clubs("people.read") {
        // Every word, and every two or three beside each other, could be a last name.
        let said: Vec<String> = Text::new(question).0.into_iter().map(|w| w.plain).collect();
        let runs: Vec<String> = (1..=3).flat_map(|n| said.windows(n).map(|w| w.join(" ")).collect::<Vec<_>>()).collect();
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT p.id, p.first_name || ' ' || p.last_name FROM people.listed l JOIN people.person p ON p.id = l.id
             WHERE (l.last_name = ANY($1) OR l.first_name = ANY($1)) AND people.at_clubs(l.id, $2)
             ORDER BY (l.last_name = ANY($1) AND l.first_name = ANY($1)) DESC, l.state = 'active' DESC, l.id LIMIT 200",
        )
        .bind(runs)
        .bind(known)
        .fetch_all(&mut *db)
        .await?;
        all.extend(rows.into_iter().map(|(id, text)| Name { kind: Kind::Member, id, text }));
    }
    let home = reading::zone(&mut db, q.time_zone.as_deref(), None, clubs.as_deref()).await?;
    let currency: Option<String> = sqlx::query_scalar(
        "SELECT currency::text FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1) GROUP BY currency ORDER BY count(*) DESC LIMIT 1",
    )
    .bind(clubs)
    .fetch_optional(&mut *db)
    .await?;
    let decimals = harbor_core::money::decimals(currency.as_deref().unwrap_or("USD"));
    let mut r = read(question, &all, time::today(home), decimals);
    apart::tell(&mut db, &caller, &mut r.unsure).await?;
    r.find.time_zone = q.time_zone;
    let page = reading::page(&mut db, &sight, r.find.clone(), 200).await?;
    // Nothing is answered while it is not known who was meant.
    let answer = if r.unsure.is_empty() { answer(r.asks, page.entries.first(), r.find.time_zone.as_deref(), home)? } else { None };
    Ok(Json(AuditAnswer { answer, find: r.find, shown: r.shown, unsure: r.unsure, missed: r.missed, page }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRACE: Uuid = Uuid::from_u128(1);
    const PRIYA: Uuid = Uuid::from_u128(2);
    const NOOR: Uuid = Uuid::from_u128(3);
    const WREN: Uuid = Uuid::from_u128(4);
    const NORTH: Uuid = Uuid::from_u128(5);
    const KIOSK: Uuid = Uuid::from_u128(9);

    fn of(question: &str) -> Read {
        let name = |kind, id, text: &str| Name { kind, id, text: text.into() };
        let all = [
            name(Kind::Staff, GRACE, "Grace Lin"),
            name(Kind::Staff, PRIYA, "Priya Shah"),
            name(Kind::Staff, NOOR, "Noor Haddad"),
            name(Kind::Member, WREN, "Wren Holt"),
            name(Kind::Member, Uuid::from_u128(6), "Ada Holt"),
            name(Kind::Member, Uuid::from_u128(7), "Mark Abara"),
            name(Kind::Club, NORTH, "Tidewater North"),
            name(Kind::Club, Uuid::from_u128(8), "Tidewater South"),
            name(Kind::Key, KIOSK, "Front door kiosk"),
        ];
        // A Wednesday.
        read(question, &all, NaiveDate::from_ymd_opt(2030, 1, 16).unwrap(), 2)
    }

    fn date(text: &str) -> Option<NaiveDate> {
        text.parse().ok()
    }

    #[test]
    fn who_cancelled_a_membership() {
        for q in ["who cancelled Wren Holt's membership", "Who canceled the membership of Wren Holt?", "who cancelled wren\u{2019}s membership"] {
            let r = of(q);
            assert_eq!((r.asks, r.find.person_id, r.find.what.as_deref()), (Asks::Who, Some(WREN), Some("membership cancel")), "{q}");
            assert!(r.missed.is_empty() && r.unsure.is_empty() && r.find.by.is_none(), "{q}: {:?}", r.missed);
        }
    }

    #[test]
    fn who_gave_access_and_what_someone_did() {
        let r = of("who gave Priya access");
        assert_eq!((r.find.subject_id, r.find.what.as_deref()), (Some(PRIYA), Some("access give")));
        let r = of("What did Noor do yesterday?");
        assert_eq!((r.asks, r.find.by, r.find.from, r.find.to, r.find.what), (Asks::What, Some(NOOR), date("2030-01-15"), date("2030-01-15"), None));
        let r = of("when did Grace Lin cancel Wren Holt's membership");
        assert_eq!((r.asks, r.find.by, r.find.person_id), (Asks::When, Some(GRACE), Some(WREN)));
        let r = of("refunds by Grace at North");
        assert_eq!((r.find.by, r.find.club_id, r.find.what.as_deref()), (Some(GRACE), Some(NORTH), Some("refund")));
    }

    #[test]
    fn amounts_and_days() {
        let r = of("refunds over 100 last week");
        assert_eq!((r.find.at_least_minor, r.find.from, r.find.to), (Some(10_001), date("2030-01-07"), date("2030-01-13")));
        assert!(r.missed.is_empty(), "{:?}", r.missed);
        let r = of("payments of at least $1,250.50 since Dec 3");
        assert_eq!((r.find.at_least_minor, r.find.from, r.find.to), (Some(125_050), date("2029-12-03"), None));
        let r = of("who froze memberships between Dec 30 and Jan 2");
        assert_eq!((r.find.from, r.find.to, r.find.what.as_deref()), (date("2029-12-30"), date("2030-01-02"), Some("membership freeze")));
        assert_eq!(of("bookings on monday").find.from, date("2030-01-14"));
        assert_eq!((of("notes in december").find.from, of("notes in december").find.to), (date("2029-12-01"), date("2029-12-31")));
        assert_eq!(of("prices last 30 days").find.from, date("2029-12-18"));
    }

    #[test]
    fn what_is_not_understood_is_said() {
        let r = of("who cancelled the yoga class");
        assert_eq!((r.missed, r.find.what.as_deref()), (vec!["yoga".to_string()], Some("class cancel")));
        let r = of("who froze Holt's membership");
        assert_eq!((r.find.person_id, r.unsure.len(), r.unsure[0].word.as_str(), r.unsure[0].choices.len()), (None, 1, "Holt", 2));
        // Nobody of that name.
        assert_eq!(of("who cancelled Zelda's membership").missed, ["Zelda's"]);
    }

    #[test]
    fn a_class_of_a_member_is_a_booking() {
        assert_eq!(of("who cancelled Wren Holt's class").find.what.as_deref(), Some("booking cancel"));
        assert_eq!(of("what did the Front door kiosk do").find.by, Some(KIOSK));
    }
}
