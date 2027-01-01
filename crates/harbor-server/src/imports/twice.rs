//! What keeps a file from making Harbor charge somebody by itself. A day that was billed stays billed, and a
//! new membership at a club that Harbor charges waits for a person, who also says whether it is one Harbor
//! has under another number.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{Datelike, Months, NaiveDate};
use harbor_core::check::{Checked, Row};
use harbor_core::format::HARBOR_SOURCE;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Counts, Import, Links, fetch};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::billing::said_paid;
use crate::change::audit;
use crate::db::lock_key;
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::words::amount;
use crate::moves::handback::pair;
use crate::moves::owner::Reach;

/// A membership that waits at a club that Harbor charges: a new one, or one whose price or terms the files change.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct Arrival {
    /// Its number in the files.
    pub number: String,
    /// The number of one that covers the same person on the same plan and the same days, which may be this one.
    /// Its id in Harbor when it has no number there.
    pub other: Option<String>,
    /// Whom it covers. Empty for a key.
    pub person: String,
    pub plan: String,
    /// What Harbor would charge.
    pub amount_minor: i64,
    pub currency: String,
    /// `monthly`, `yearly` or `once`.
    pub cadence: String,
    pub starts_on: NaiveDate,
    /// The last billed day in the files. Without one Harbor charges from the day it begins.
    pub billed_through: Option<NaiveDate>,
    pub other_starts_on: Option<NaiveDate>,
    /// The other one, when it is in Harbor already.
    pub membership_id: Option<Uuid>,
    /// One of those it covers, to open their page. Missing for a key, and for a new one.
    #[serde(default)]
    pub member_id: Option<Uuid>,
    /// Who pays. Empty for a key, which has the number in `numbers`.
    #[serde(default)]
    pub payer: String,
    #[serde(default)]
    pub ends_on: Option<NaiveDate>,
    /// Prices for a time, or from a day on, that come with it.
    #[serde(default)]
    pub later_prices: Vec<LaterPrice>,
    #[serde(default)]
    pub numbers: ArrivalNumbers,
    /// Who else pays for it after a yes, in the order in which they pay. Whoever pays the rest is the payer.
    #[serde(default)]
    pub shared: Vec<PaidPart>,
    /// What is no longer as it was when somebody answered. An answer holds only for what it was given for.
    #[serde(default)]
    pub changed: Vec<ArrivalChange>,
    /// What the files change of one that Harbor charges already, as it is in Harbor and as the files have it. Empty for a new one.
    #[serde(default)]
    pub differs: Vec<ArrivalChange>,
    /// What Harbor charges for it now. Missing for a new one.
    #[serde(default)]
    pub was: Option<ArrivalPrice>,
    /// The last billed day, when the files call later days paid than Harbor billed and something else changes as well. A yes to the change
    /// says nothing about those days. They are asked about on their own, and `listDaysSaidPaid` has them.
    #[serde(default)]
    pub also_paid: Option<ArrivalChange>,
    /// A person had Harbor bill the days up to here at the price it has now. The change waits until they are billed, whatever somebody answers.
    #[serde(default)]
    pub billed_first_to: Option<NaiveDate>,
    /// Harbor's own last billed day, which stays then.
    #[serde(skip)]
    pub(super) billed_here: Option<NaiveDate>,
    /// What the files have otherwise and a yes does not change: who pays a part, once Harbor billed it or somebody changed that in Harbor.
    #[serde(default)]
    pub stays: Vec<ArrivalChange>,
    /// What each payer pays of the usual price before tax, for the first day that is not billed. Empty when nobody shares it.
    #[serde(default)]
    pub pays: Vec<ArrivalPayer>,
    /// The first day of the new price, when Harbor billed days before it. Those keep the price they were billed at.
    #[serde(default)]
    pub price_from: Option<NaiveDate>,
    /// The last day that Harbor billed, when a freeze loses some of those days. The next bill has them.
    #[serde(default)]
    pub corrects_to: Option<NaiveDate>,
    /// Why nobody can say yes to it, and what to do first.
    #[serde(default)]
    pub cannot: Option<String>,
}

/// What one payer pays, now and after the change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ArrivalPayer {
    /// A person or a company. Empty for a key.
    pub name: String,
    /// The number in the files. Empty for somebody who is only in Harbor.
    pub number: String,
    /// In the currency of `was`.
    pub before_minor: i64,
    pub now_minor: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ArrivalPrice {
    pub amount_minor: i64,
    pub currency: String,
    /// `monthly`, `yearly` or `once`.
    pub cadence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash, ToSchema)]
pub struct LaterPrice {
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub amount_minor: i64,
}

/// What somebody else pays of a membership.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct PaidPart {
    /// A person or a company. Empty for a key.
    pub name: String,
    /// The number of the payer in the files. Empty for somebody who is only in Harbor.
    pub number: String,
    /// For each month, or each year of a plan paid by the year.
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
    /// Such as `33.3333`. Missing together with the amount when they pay the rest.
    pub percent: Option<String>,
    /// Empty when it is the first day of the membership.
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    /// By an agreement with the company, so its part is rounded down.
    #[serde(default)]
    pub agreed: bool,
}

impl PaidPart {
    fn in_words(&self) -> String {
        let pays = match (self.amount_minor, &self.percent) {
            (Some(minor), _) => amount(minor, self.currency.as_deref().unwrap_or_default()),
            (_, Some(percent)) => format!("{percent}%"),
            _ => "the rest".into(),
        };
        let day = |word: &str, d: Option<NaiveDate>| d.map(|d| format!(" {word} {d}")).unwrap_or_default();
        format!("{} {pays}{}{}", self.name, day("from", self.starts_on), day("to", self.ends_on)).trim_start().into()
    }
}

/// Who shares a bill and what they pay, in words.
pub(super) fn shared_in_words(parts: &[PaidPart]) -> String {
    if parts.is_empty() { "nobody".into() } else { parts.iter().map(PaidPart::in_words).collect::<Vec<_>>().join(", ") }
}

/// Millionths as a percentage without zeros at the end.
pub(super) fn percent(ppm: i64) -> String {
    let (whole, rest) = (ppm / 10_000, format!("{:04}", ppm % 10_000));
    let rest = rest.trim_end_matches('0');
    if rest.is_empty() { whole.to_string() } else { format!("{whole}.{rest}") }
}

pub(super) fn ppm(percent: &str) -> i64 {
    let (whole, rest) = percent.split_once('.').unwrap_or((percent, ""));
    format!("{whole}{rest:0<4}").parse().unwrap_or_default()
}

/// Whom and what it is about, by the numbers of the files.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ArrivalNumbers {
    pub club: String,
    pub payer: String,
    pub plan: String,
    /// Everybody it covers.
    pub people: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ArrivalChange {
    /// `price`, `cadence`, `later_prices`, `plan`, `payer`, `shared`, `people`, `club`, `starts_on`, `ends_on`, `freezes` or `billed_through`.
    pub what: String,
    pub before: String,
    pub now: String,
}

impl Arrival {
    /// For a key: numbers, and nobody's name.
    pub(super) fn without_names(&mut self) {
        self.person.clear();
        self.member_id = None;
        self.payer.clear();
        for c in self.changed.iter_mut().filter(|c| c.what == "payer") {
            for who in [&mut c.before, &mut c.now] {
                *who = who.rsplit_once(" (").map(|(_, number)| number.trim_end_matches(')').to_string()).unwrap_or_default();
            }
        }
        self.shared.iter_mut().for_each(|p| p.name.clear());
        self.pays.iter_mut().for_each(|p| p.name.clear());
        self.stays.clear();
        let now = shared_in_words(&self.shared);
        for c in self.changed.iter_mut().chain(&mut self.differs).filter(|c| c.what == "shared") {
            c.before.clear();
            c.now.clone_from(&now);
        }
        // These hold a name alone, which may have brackets of its own.
        for c in self.differs.iter_mut().filter(|c| c.what == "payer") {
            c.before.clear();
            c.now.clone_from(&self.numbers.payer);
        }
    }

    /// What is different from the one somebody answered for.
    pub(super) fn since(&self, was: &Arrival) -> Vec<ArrivalChange> {
        let day = |d: Option<NaiveDate>| d.map_or("none".into(), |d| d.to_string());
        let price = |a: &Arrival| amount(a.amount_minor, &a.currency);
        let later = |a: &Arrival| match a.later_prices.as_slice() {
            [] => "none".to_string(),
            all => all.iter().map(|p| format!("{} from {}", amount(p.amount_minor, &a.currency), p.starts_on)).collect::<Vec<_>>().join(", "),
        };
        // Somebody else can have the same name.
        let who = |name: &str, number: &str| format!("{name} ({number})");
        let all = [
            ("price", (was.amount_minor, &was.currency) != (self.amount_minor, &self.currency), price(was), price(self)),
            ("cadence", was.cadence != self.cadence, was.cadence.clone(), self.cadence.clone()),
            ("later_prices", was.later_prices != self.later_prices, later(was), later(self)),
            ("plan", was.numbers.plan != self.numbers.plan, who(&was.plan, &was.numbers.plan), who(&self.plan, &self.numbers.plan)),
            ("payer", was.numbers.payer != self.numbers.payer, who(&was.payer, &was.numbers.payer), who(&self.payer, &self.numbers.payer)),
            ("shared", was.shared != self.shared, shared_in_words(&was.shared), shared_in_words(&self.shared)),
            ("people", was.numbers.people != self.numbers.people, was.numbers.people.join(", "), self.numbers.people.join(", ")),
            ("club", was.numbers.club != self.numbers.club, was.numbers.club.clone(), self.numbers.club.clone()),
            ("starts_on", was.starts_on != self.starts_on, was.starts_on.to_string(), self.starts_on.to_string()),
            ("ends_on", was.ends_on != self.ends_on, day(was.ends_on), day(self.ends_on)),
            ("billed_through", was.billed_through != self.billed_through, day(was.billed_through), day(self.billed_through)),
            // Once the price is written there is no day to say any more.
            ("price_from", self.price_from.is_some() && was.price_from != self.price_from, day(was.price_from), day(self.price_from)),
        ];
        all.into_iter().filter(|c| c.1).map(|(what, _, before, now)| ArrivalChange { what: what.into(), before, now }).collect()
    }
}

/// For the reason of a refused row.
pub(crate) fn in_words(changed: &[ArrivalChange]) -> String {
    let what = |c: &ArrivalChange| match c.what.as_str() {
        "cadence" => "how often it is paid",
        "later_prices" => "its later prices",
        "payer" => "who pays",
        "shared" => "who pays a part",
        "freezes" => "a freeze",
        "people" => "who is covered",
        "starts_on" => "the first day",
        "ends_on" => "the last day",
        "billed_through" => "the last billed day",
        "price" => "the price",
        "price_from" => "the first day of the new price",
        "plan" => "the plan",
        _ => "the club",
    };
    changed.iter().map(|c| format!("{} was {} and is {} now", what(c), c.before, c.now)).collect::<Vec<_>>().join(", ")
}

/// A membership as the files have it.
pub(super) struct Brief {
    /// Its place in the file.
    pub at: usize,
    pub club: String,
    pub payer: String,
    pub plan: String,
    starts: NaiveDate,
    ends: Option<NaiveDate>,
    pub ended: bool,
    pub billed: Option<NaiveDate>,
    /// The price, or one from `price_changes` when the usual one is nothing.
    amount: i64,
    currency: String,
    /// Everybody it covers.
    pub people: Vec<String>,
    later: Vec<LaterPrice>,
}

impl Brief {
    fn meets(&self, other: &Brief) -> bool {
        !self.ended && !other.ended && self.ends.is_none_or(|e| e >= other.starts) && other.ends.is_none_or(|e| e >= self.starts)
    }
}

/// What a person said about a number.
pub(super) struct Said {
    pub same: bool,
    /// Empty when there was no other one to ask about.
    other: String,
    membership_id: Option<Uuid>,
    /// What it was said about.
    pub of: Arrival,
}

/// The memberships of an import, and what was said about them.
pub(super) struct Listed {
    harbor: bool,
    /// The files have everything there is, so what is missing is gone there.
    pub whole: bool,
    pub rows: HashMap<String, Brief>,
    /// Who is covered, by the number of the row that says so.
    covered: HashMap<String, (String, String)>,
    pub said: HashMap<String, Said>,
    /// Changes of memberships that Harbor charges, as they were shown to whoever said yes to them.
    pub agreed: HashMap<String, Arrival>,
    /// Prices for a time by membership, each with the number of its row, and the rows that could not be read.
    pub later: HashMap<String, Vec<(String, LaterPrice)>>,
    pub unread: HashSet<String>,
    /// Rows of freezes that could not be read.
    pub(super) unread_freezes: HashSet<String>,
    /// Answers that no longer hold, because the files say something else now.
    lapsed: HashMap<String, Vec<ArrivalChange>>,
    /// Who pays a part of each membership in the files.
    pub(super) shared: HashMap<String, Vec<PaidPart>>,
    /// Memberships in Harbor that other people share after these files.
    pub(super) shared_anew: HashSet<Uuid>,
    /// Memberships whose payers stay as Harbor has them, whatever the files say.
    pub(super) shared_kept: HashSet<Uuid>,
    /// Those of them where the files have others, by number.
    pub(super) shared_stays: Vec<String>,
    /// The days of each freeze in the files, by membership and row.
    pub(super) freezes: HashMap<String, HashMap<String, (NaiveDate, Option<NaiveDate>)>>,
    /// Names of people and plans, by file and number.
    pub names: HashMap<(&'static str, String), String>,
}

/// Why a row stays out.
#[derive(Clone)]
pub(super) struct Refusal {
    pub column: &'static str,
    pub message: String,
    /// The same for every row with this reason, without names and numbers.
    pub kind: &'static str,
}

const BILLED: &str = "Harbor billed further than the row says, and would bill those days again. If days were given back, give the member a credit in Harbor.";
const NO_LAST_DAY: &str = "The row has no last billed day, and Harbor would bill days that may be paid. Write the last day that was billed, or the day before the membership began when none was.";
const MAY_BE_ANOTHER: &str =
    "The person has a membership of this plan already. Say on the import whether it is the same one or a second one. Until then it stays out.";
const NEW: &str = "Harbor would charge for a new membership. Say on the import that it should. Until then it stays out.";

/// What is wrong with some rows, by their numbers.
#[derive(Default)]
pub(super) struct Found {
    pub refused: HashMap<String, Refusal>,
    /// The last billed day to write, where the row names an earlier one and a person said it is the same membership.
    pub billed: HashMap<String, NaiveDate>,
    /// Harbor's own last billed day, where a person has to say on its own whether the later days in the row are paid.
    pub apart: HashMap<String, Option<NaiveDate>>,
    pub waiting: Vec<Arrival>,
    /// What a row changes where Harbor does not charge, and the same without names.
    pub told: HashMap<String, (String, Option<&'static str>)>,
}

/// Who pays a part of each membership, as the rows say it.
async fn shared(
    db: &mut PgConnection,
    checked: &Checked,
    rows: &HashMap<String, Brief>,
    names: &HashMap<(&'static str, String), String>,
) -> Result<HashMap<String, Vec<PaidPart>>> {
    let parts = || checked.files.iter().filter(|f| f.spec.name == "membership_payers").flat_map(|f| &f.rows).filter(|r| !super::is_own(r));
    let of = |r: &Row| {
        let person = r.text("person_id").map(|p| ("people", p.to_string()));
        person.or_else(|| r.text("company_id").map(|c| ("companies", c.to_string())))
    };
    let mut wanted: Vec<(&str, String)> = parts().filter_map(of).filter(|k| !names.contains_key(k)).collect();
    wanted.sort();
    wanted.dedup();
    let (files, keys): (Vec<&str>, Vec<String>) = wanted.into_iter().unzip();
    let here: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT r.file, r.source_key, coalesce((SELECT first_name || ' ' || last_name FROM people.person WHERE id = r.target_id), (SELECT name FROM people.company WHERE id = r.target_id))
         FROM platform.import_record r JOIN unnest($2::text[], $3::text[]) k(file, key) ON k.file = r.file AND k.key = r.source_key
         WHERE r.source = $1 AND (EXISTS (SELECT 1 FROM people.person WHERE id = r.target_id) OR EXISTS (SELECT 1 FROM people.company WHERE id = r.target_id))",
    )
    .bind(&checked.source)
    .bind(files)
    .bind(keys)
    .fetch_all(db)
    .await?;
    let here: HashMap<(String, String), String> = here.into_iter().map(|(file, key, name)| ((file, key), name)).collect();
    let mut out: HashMap<String, Vec<PaidPart>> = HashMap::new();
    for r in parts() {
        let (Some(membership), Some(who)) = (r.text("membership_id"), of(r)) else { continue };
        let name = names.get(&who).or_else(|| here.get(&(who.0.to_string(), who.1.clone()))).cloned().unwrap_or_else(|| who.1.clone());
        let number = |column: &str| r.values.get(column).and_then(Value::as_i64);
        let begins = rows.get(membership).map(|m| m.starts);
        out.entry(membership.into()).or_default().push(PaidPart {
            name,
            number: who.1,
            amount_minor: number("amount"),
            currency: number("amount").and_then(|_| r.text("currency").map(Into::into)),
            percent: number("percent").map(percent),
            starts_on: day(r, "starts_on").filter(|d| begins.is_none_or(|b| b != *d)),
            ends_on: day(r, "ends_on"),
            agreed: r.values.get("agreed") == Some(&Value::Bool(true)),
        });
    }
    Ok(out)
}

fn day(row: &Row, column: &str) -> Option<NaiveDate> {
    row.text(column)?.parse().ok()
}

impl Listed {
    pub async fn read(db: &mut PgConnection, checked: &Checked) -> Result<Self> {
        let file = |name: &str| checked.files.iter().find(|f| f.spec.name == name).map(|f| f.rows.as_slice()).unwrap_or_default();
        let text = |r: &Row, column: &str| r.text(column).unwrap_or_default().to_string();
        let mut rows: HashMap<String, Brief> = file("memberships")
            .iter()
            .enumerate()
            .filter_map(|(at, r)| {
                let brief = Brief {
                    at,
                    club: text(r, "club_id"),
                    payer: text(r, "payer_person_id"),
                    plan: text(r, "plan_id"),
                    starts: day(r, "starts_on")?,
                    ends: day(r, "ends_on"),
                    ended: r.text("state") == Some("ended"),
                    billed: day(r, "billed_through"),
                    amount: r.values.get("amount").and_then(Value::as_i64).unwrap_or(0),
                    currency: text(r, "currency"),
                    people: Vec::new(),
                    later: Vec::new(),
                };
                Some((r.id.clone(), brief))
            })
            .collect();
        for r in file("price_changes") {
            let later = r.values.get("amount").and_then(Value::as_i64).unwrap_or(0);
            if let Some(m) = r.text("membership_id").and_then(|m| rows.get_mut(m)).filter(|m| m.amount == 0) {
                m.amount = later;
            }
        }
        let mut covered = HashMap::new();
        for r in file("membership_people") {
            let (membership, person) = (text(r, "membership_id"), text(r, "person_id"));
            if let Some(m) = rows.get_mut(&membership) {
                m.people.push(person.clone());
            }
            covered.insert(r.id.clone(), (membership, person));
        }
        let mut later: Vec<(String, String, LaterPrice)> = Vec::new();
        for r in file("price_changes") {
            let Some((starts_on, amount_minor)) = day(r, "starts_on").zip(r.values.get("amount").and_then(Value::as_i64)) else { continue };
            let price = LaterPrice { starts_on, ends_on: day(r, "ends_on"), amount_minor };
            if let Some(m) = rows.get_mut(&text(r, "membership_id")) {
                m.later.push(price.clone());
            }
            later.push((text(r, "membership_id"), r.id.clone(), price));
        }
        for m in rows.values_mut() {
            m.people.sort();
            m.later.sort();
        }
        let answers: Vec<(String, bool, String, Option<Uuid>, Value, bool)> = sqlx::query_as(
            "SELECT source_key, (settled_by -> 'same')::boolean, coalesce(settled_by ->> 'other', ''), (settled_by ->> 'membership_id')::uuid, values,
               EXISTS (SELECT 1 FROM platform.import_record r WHERE r.source = i.source AND r.file = 'memberships' AND r.source_key = i.source_key)
             FROM platform.incoming_change i WHERE source = $1 AND file = 'memberships' AND fingerprint = $2 AND settled_at IS NOT NULL",
        )
        .bind(&checked.source)
        .bind(SAID)
        .fetch_all(&mut *db)
        .await?;
        let mut names = HashMap::new();
        for (name, from, columns) in [
            ("people", "people", ["first_name", "last_name"].as_slice()),
            ("plans", "plans", ["name"].as_slice()),
            ("cadence", "plans", ["billing_cadence"].as_slice()),
            ("clubs", "clubs", ["name"].as_slice()),
            ("companies", "companies", ["name"].as_slice()),
        ] {
            for r in file(from) {
                names.insert((name, r.id.clone()), columns.iter().filter_map(|c| r.text(c)).collect::<Vec<_>>().join(" "));
            }
        }
        let unread = |file: &str| checked.problems.iter().filter(|p| p.file == file).filter_map(|p| p.old_id.clone()).collect();
        let shared = shared(&mut *db, checked, &rows, &names).await?;
        let agreed: Vec<(String, Value)> = sqlx::query_as(
            "SELECT source_key, values FROM platform.incoming_change WHERE source = $1 AND file = 'memberships' AND fingerprint = $2 AND settled_at IS NOT NULL",
        )
        .bind(&checked.source)
        .bind(AGREED)
        .fetch_all(db)
        .await?;
        let mut freezes: HashMap<String, HashMap<String, _>> = HashMap::new();
        for r in file("freezes") {
            let Some(starts_on) = day(r, "starts_on") else { continue };
            freezes.entry(text(r, "membership_id")).or_default().insert(r.id.clone(), (starts_on, day(r, "ends_on")));
        }
        let agreed = agreed.into_iter().map(|(number, of)| Ok((number, serde_json::from_value(of)?))).collect::<Result<_>>()?;
        let mut out = Self {
            harbor: checked.source == HARBOR_SOURCE,
            whole: false,
            rows,
            covered,
            said: HashMap::new(),
            agreed,
            later: HashMap::new(),
            unread: unread("price_changes"),
            unread_freezes: unread("freezes"),
            lapsed: HashMap::new(),
            shared,
            shared_anew: HashSet::new(),
            shared_kept: HashSet::new(),
            shared_stays: Vec::new(),
            freezes,
            names,
        };
        for (number, same, other, membership_id, of, loaded) in answers {
            let of: Arrival = serde_json::from_value(of)?;
            // Once it is in Harbor the answer was used, and what a file changes then goes by the rules for that.
            let changed = match out.rows.get(&number).filter(|_| !loaded) {
                // An answer from before these were kept cannot be compared.
                Some(_) if of.numbers.payer.is_empty() => Some(Vec::new()),
                Some(b) => Some(out.arrival(&number, b, &of.cadence).since(&of)).filter(|c| !c.is_empty()),
                None => None,
            };
            match changed {
                Some(changed) => {
                    out.lapsed.insert(number, changed);
                }
                None => {
                    out.said.insert(number, Said { same, other, membership_id, of });
                }
            }
        }
        for (membership, row, price) in later {
            let number = out.stands_for(&membership).unwrap_or(&membership).to_string();
            out.later.entry(number).or_default().push((row, price));
        }
        Ok(out)
    }

    /// The number a second one stands for, when both are in the files. Ids of Harbor are never another's number.
    pub fn stands_for<'a>(&'a self, number: &'a str) -> Option<&'a str> {
        let mut at = number;
        // Somebody can have said it of a third one too.
        for _ in 0..self.said.len() {
            match self.said.get(at) {
                Some(s) if s.same && s.other != number && (self.harbor || self.rows.contains_key(&s.other)) => at = &s.other,
                _ => break,
            }
        }
        (at != number).then_some(at)
    }

    /// The club and the payer of a membership in the files.
    pub fn place(&self, number: &str) -> Option<(&str, Option<&str>)> {
        self.rows.get(number).map(|b| (b.club.as_str(), Some(b.payer.as_str())))
    }

    /// Leaves out what is said a second time, and lets what points at it find the one it stands for.
    pub fn leave_out(&self, checked: &Checked, reach: &mut Reach, links: &mut Links) {
        for f in checked.files.iter().filter(|f| ["memberships", "membership_people", "membership_payers", "freezes", "price_changes"].contains(&f.spec.name)) {
            for r in &f.rows {
                let of = if f.spec.name == "memberships" { Some(r.id.as_str()) } else { r.text("membership_id") };
                if let Some(other) = of.and_then(|m| self.stands_for(m)) {
                    reach.leave_out(f.spec.name, r.id.clone());
                    if f.spec.name == "memberships" {
                        links.1.insert(r.id.clone(), other.to_string());
                    }
                }
            }
        }
    }

    /// Gives a membership in Harbor its new number, when a person said it is the same one and the files no longer have the old number.
    pub async fn renumber(&self, db: &mut PgConnection, source: &str, batch: Uuid, links: &mut Links) -> Result<()> {
        if self.harbor {
            return Ok(());
        }
        let listed: Vec<&String> = self.covered.keys().collect();
        for (number, said) in &self.said {
            if !said.same || !self.rows.contains_key(number) || self.rows.contains_key(&said.other) || links.find("memberships", number).is_some() {
                continue;
            }
            let Some(membership) = links.find("memberships", &said.other).or(said.membership_id) else { continue };
            let moved = sqlx::query(
                "UPDATE platform.import_record SET source_key = $3, gone_at = NULL, updated_at = now() WHERE source = $1 AND file = 'memberships' AND source_key = $2",
            )
            .bind(source)
            .bind(&said.other)
            .bind(number)
            .execute(&mut *db)
            .await?;
            if moved.rows_affected() == 0 {
                pair(db, source, "memberships", number, membership, batch).await?;
            }
            links.add("memberships", number.clone(), membership);
            for (row, (_, person)) in self.covered.iter().filter(|(_, c)| c.0 == *number) {
                let Some(person) = links.find("people", person) else { continue };
                let there: Option<(Uuid, Option<String>)> = sqlx::query_as(
                    "SELECT p.id, r.source_key FROM memberships.membership_person p LEFT JOIN platform.import_record r ON r.source = $1 AND r.file = 'membership_people' AND r.target_id = p.id
                     WHERE p.membership_id = $2 AND p.person_id = $3 AND p.ends_on IS NULL AND (r.source_key IS NULL OR r.source_key <> ALL($4))
                       AND NOT EXISTS (SELECT 1 FROM platform.import_record k WHERE k.source = $1 AND k.file = 'membership_people' AND k.source_key = $5) LIMIT 1",
                )
                .bind(source)
                .bind(membership)
                .bind(person)
                .bind(&listed)
                .bind(row)
                .fetch_optional(&mut *db)
                .await?;
                match there {
                    Some((_, Some(old))) => {
                        sqlx::query("UPDATE platform.import_record SET source_key = $3, gone_at = NULL, updated_at = now() WHERE source = $1 AND file = 'membership_people' AND source_key = $2")
                            .bind(source)
                            .bind(old)
                            .bind(row)
                            .execute(&mut *db)
                            .await?;
                    }
                    Some((id, None)) => pair(db, source, "membership_people", row, id, batch).await?,
                    None => {}
                }
            }
        }
        Ok(())
    }

    /// The last billed day a row names, or a later one of a row that is the same membership.
    fn billed(&self, number: &str) -> (Option<NaiveDate>, bool) {
        let own = self.rows.get(number).and_then(|r| r.billed);
        let other = self.said.keys().filter(|k| self.stands_for(k) == Some(number)).filter_map(|k| self.rows.get(k)?.billed).max();
        (own.max(other), other > own)
    }

    /// Looks at rows that are about to be written: their number, and what it is in Harbor when it is known.
    pub async fn look(&self, db: &mut PgConnection, source: &str, batch: Option<Uuid>, links: &Links, rows: &[(&str, Option<Uuid>)]) -> Result<Found> {
        let mut found = Found::default();
        let brief = |number: &str| self.rows.get(number);
        let told: Vec<Value> = rows
            .iter()
            .filter_map(|(number, id)| {
                let b = brief(number)?;
                let person = |p: &String| links.find("people", p);
                Some(json!({ "number": number, "id": id, "club_id": links.find("clubs", &b.club), "payer": person(&b.payer), "plan_id": links.find("plans", &b.plan),
                    "starts_on": b.starts, "ends_on": b.ends, "ended": b.ended, "people": b.people.iter().filter_map(person).collect::<Vec<_>>() }))
            })
            .collect();
        let told = Value::Array(told);

        let known: Vec<(String, Option<String>, NaiveDate, Option<NaiveDate>, Uuid)> = sqlx::query_as(
            "SELECT * FROM (
               SELECT r.number, (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id), greatest(m.billed_through, (SELECT max(last_day) FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL),
                 t.day) AS known, coalesce(greatest(t.day, h.since - 1, (SELECT max(last_day) FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL AND billed_by <> 'harbor')),
                 CASE WHEN h.since IS NULL THEN m.billed_through END) AS theirs, m.id
               FROM jsonb_to_recordset($1) r(number text, id uuid, club_id uuid, payer uuid) JOIN memberships.membership m ON m.id = r.id JOIN billing.account a ON a.id = m.account_id
                 CROSS JOIN LATERAL (SELECT greatest((SELECT max(period_to) FROM billing.old_invoice WHERE membership_id = m.id), (SELECT max(period_to) FROM billing.old_payment WHERE membership_id = m.id),
                   (SELECT max(nullif(i.values ->> 'billed_through', '')::date) FROM platform.incoming_change i WHERE i.source = $2 AND i.file = 'memberships' AND i.source_key = r.number AND i.fingerprint <> $3)) AS day) t
                 CROSS JOIN LATERAL (SELECT min(first_day) AS since FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL AND billed_by = 'harbor') h
               WHERE platform.billed_by_harbor(m.club_id, a.person_id) OR r.club_id IS NOT NULL AND platform.billed_by_harbor(r.club_id, r.payer)) x
             WHERE known IS NOT NULL",
        )
        .bind(&told)
        .bind(source)
        .bind(AGREED)
        .fetch_all(&mut *db)
        .await?;
        let later: Vec<(Uuid, NaiveDate)> = known.iter().filter_map(|k| Some((k.4, self.billed(&k.0).0.filter(|s| *s > k.2)?))).collect();
        let not_paid = if later.is_empty() { Default::default() } else { said_paid::harbor_is_right(db, source, &later).await? };
        for (number, payer, known, theirs, id) in known {
            let (says, raised) = self.billed(&number);
            // Harbor has billed since, which is no news, or somebody said that nobody has paid for the later days.
            let as_in_harbor = says.is_some_and(|s| s < known && theirs.is_some_and(|t| s >= t)) || not_paid.contains(&id);
            if as_in_harbor {
                found.billed.insert(number, known);
            } else if says.is_some_and(|s| s >= known) {
                found.billed.extend(says.filter(|_| raised).map(|s| (number, s)));
            } else if self.said.get(&number).is_some_and(|s| s.same) {
                found.billed.insert(number, known);
            } else {
                let says = says.map_or("no last billed day".into(), |d| d.to_string());
                let message = format!(
                    "The membership of {} is billed up to {known}, and the row says {says}. Harbor would bill those days again. If days were given back, give the member a credit in Harbor.",
                    payer.as_deref().unwrap_or("a company")
                );
                found.refused.insert(number, Refusal { column: "billed_through", message, kind: BILLED });
            }
        }

        // Where Harbor has nothing to charge yet, the system the files come from still does, until somebody says otherwise.
        let charged: Vec<Charged> = sqlx::query_as(
            "SELECT r.number, platform.today(r.club_id) AS today, (SELECT string_agg(first_name || ' ' || last_name, ', ' ORDER BY id) FROM people.person WHERE id = ANY(r.people)) AS people,
               (SELECT first_name || ' ' || last_name FROM people.person WHERE id = r.payer) AS payer, p.name AS plan, p.billing_cadence AS cadence,
               -- A plan that was changed in Harbor stays as it is there. Any other one becomes what the files say.
               coalesce((SELECT i.target_version IS DISTINCT FROM p.version FROM platform.import_record i WHERE i.source = $3 AND i.file = 'plans' AND i.target_id = p.id LIMIT 1), true) AS plan_kept
             FROM jsonb_to_recordset($1) r(number text, id uuid, club_id uuid, payer uuid, plan_id uuid, people uuid[]) LEFT JOIN catalog.plan p ON p.id = r.plan_id
             WHERE r.id IS NULL AND r.club_id IS NOT NULL AND platform.billed_by_harbor(r.club_id, r.payer)
               AND (EXISTS (SELECT 1 FROM platform.run_by b WHERE b.club_id = r.club_id AND b.area = 'payments') OR billing.charged_here(r.club_id, $2))",
        )
        .bind(&told)
        .bind(batch)
        .bind(source)
        .fetch_all(&mut *db)
        .await?;
        if charged.is_empty() {
            return Ok(found);
        }
        for Charged { number, today, .. } in &charged {
            let Some(b) = brief(number) else { continue };
            let (says, raised) = self.billed(number);
            // A run looks one month back and no further.
            let first = today.with_day(1).unwrap_or(*today) - Months::new(1);
            if says.is_none() && b.amount > 0 && b.starts < *today && b.ends.is_none_or(|e| e >= first) {
                let message = format!(
                    "The membership of {} began on {}, and the row has no last billed day. Harbor would bill days that may be paid. Write the last day that was billed, or the day before it began when none was.",
                    self.name("people", &b.payer),
                    b.starts
                );
                found.refused.insert(number.clone(), Refusal { column: "billed_through", message, kind: NO_LAST_DAY });
            }
            found.billed.extend(says.filter(|_| raised).map(|s| (number.clone(), s)));
        }

        let charged: HashMap<String, Charged> = charged.into_iter().map(|c| (c.number.clone(), c)).collect();
        let here: Vec<(String, Uuid, String, String, NaiveDate)> = sqlx::query_as(
            "SELECT DISTINCT ON (r.number, m.id) r.number, m.id, coalesce(x.source_key, m.id::text), h.first_name || ' ' || h.last_name, m.starts_on
             FROM jsonb_to_recordset($1) r(number text, plan_id uuid, starts_on date, ends_on date, ended boolean, people uuid[])
             JOIN memberships.membership_person p ON p.person_id = ANY(r.people) AND (p.ends_on IS NULL OR p.ends_on >= r.starts_on) AND (r.ends_on IS NULL OR p.starts_on <= r.ends_on)
             JOIN memberships.membership m ON m.id = p.membership_id AND m.plan_id = r.plan_id AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= r.starts_on)
             JOIN people.person h ON h.id = p.person_id
             LEFT JOIN platform.import_record x ON x.source = $2 AND x.file = 'memberships' AND x.target_id = m.id
             WHERE r.number = ANY($3) AND NOT r.ended ORDER BY r.number, m.id, p.starts_on",
        )
        .bind(&told)
        .bind(source)
        .bind(charged.keys().cloned().collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
        let mut waiting: Vec<Arrival> = here
            .into_iter()
            // The files may say that the other one ends before this one begins.
            .filter(|(number, _, other, ..)| brief(other).zip(brief(number)).is_none_or(|(o, n)| o.meets(n)))
            .filter_map(|(number, id, other, person, day)| {
                Some(Arrival { other: Some(other), person, other_starts_on: Some(day), membership_id: Some(id), ..self.waiting(charged.get(&number)?)? })
            })
            .collect();
        waiting.extend(self.inside(&charged, links));
        // One that may be another is asked about as that. The rest only wait for somebody to say that Harbor charges them.
        waiting.extend(charged.values().filter_map(|c| self.waiting(c)));
        for mut d in waiting {
            let answer = self.said.get(&d.number).filter(|s| match &d.other {
                Some(other) => s.other == *other || s.membership_id.is_some() && s.membership_id == d.membership_id,
                None => true,
            });
            // How often it is paid is known only here, where the plan is known.
            let changed = answer.map(|s| d.since(&s.of));
            if changed.as_ref().is_some_and(Vec::is_empty) || found.waiting.iter().any(|f| f.number == d.number) || found.refused.contains_key(&d.number) {
                continue;
            }
            d.changed = changed.or_else(|| self.lapsed.get(&d.number).cloned()).unwrap_or_default();
            let mut message = match d.other.as_ref().zip(d.other_starts_on) {
                Some((other, day)) => format!(
                    "{} has {} already, as {other} from {day}. Say on this import whether {} is the same membership or a second one. Until then it stays out.",
                    d.person, d.plan, d.number
                ),
                None => format!("Harbor would charge for {} of {}. Say on this import that it should. Until then it stays out.", d.plan, d.person),
            };
            if !d.changed.is_empty() {
                message = format!("Somebody answered for this before it changed: {}. {message}", in_words(&d.changed));
            }
            found.refused.insert(d.number.clone(), Refusal { column: "id", message, kind: if d.other.is_some() { MAY_BE_ANOTHER } else { NEW } });
            found.waiting.push(d);
        }
        // In the order of the file.
        found.waiting.sort_by_key(|d| brief(&d.number).map(|b| b.at));
        Ok(found)
    }

    pub fn name(&self, file: &'static str, id: &str) -> String {
        self.names.get(&(file, id.to_string())).cloned().unwrap_or_else(|| id.into())
    }

    /// A new membership that Harbor would charge for, before anything else is known of it.
    fn waiting(&self, c: &Charged) -> Option<Arrival> {
        let b = self.rows.get(&c.number).filter(|b| !b.ended && (b.amount > 0 || b.later.iter().any(|l| l.amount_minor > 0)))?;
        let known = b.people.iter().all(|p| self.names.contains_key(&("people", p.clone())));
        let ours = c.cadence.clone().filter(|_| c.plan_kept || !self.names.contains_key(&("cadence", b.plan.clone())));
        let mut out = self.arrival(&c.number, b, &ours.unwrap_or_else(|| self.name("cadence", &b.plan)));
        if let Some(people) = c.people.clone().filter(|_| !known) {
            out.person = people;
        }
        if let Some(plan) = c.plan.clone() {
            out.plan = plan;
        }
        if let Some(payer) = c.payer.clone() {
            out.payer = payer;
        }
        Some(out)
    }

    /// A membership as the files have it.
    pub fn arrival(&self, number: &str, b: &Brief, cadence: &str) -> Arrival {
        Arrival {
            number: number.into(),
            other: None,
            person: b.people.iter().map(|p| self.name("people", p)).collect::<Vec<_>>().join(", "),
            plan: self.name("plans", &b.plan),
            amount_minor: b.amount,
            currency: b.currency.clone(),
            cadence: cadence.into(),
            starts_on: b.starts,
            billed_through: b.billed.filter(|d| *d >= b.starts),
            other_starts_on: None,
            membership_id: None,
            payer: self.name("people", &b.payer),
            ends_on: b.ends,
            later_prices: b.later.clone(),
            shared: self.shared.get(number).cloned().unwrap_or_default(),
            numbers: ArrivalNumbers { club: b.club.clone(), payer: b.payer.clone(), plan: b.plan.clone(), people: b.people.clone() },
            changed: Vec::new(),
            ..Arrival::default()
        }
    }

    /// The same inside the files, where neither has to be in Harbor yet. The later one of two is asked about.
    fn inside(&self, charged: &HashMap<String, Charged>, links: &Links) -> Vec<Arrival> {
        let mut by: HashMap<(&str, &str), Vec<&String>> = HashMap::new();
        for (number, b) in &self.rows {
            for person in &b.people {
                by.entry((person, &b.plan)).or_default().push(number);
            }
        }
        let mut out = Vec::new();
        for ((person, _), mut numbers) in by {
            numbers.sort_by_key(|n| self.rows[*n].at);
            for (n, number) in numbers.iter().enumerate().filter(|(_, n)| charged.contains_key(**n) && self.stands_for(n).is_none()) {
                let b = &self.rows[*number];
                let before = numbers[..n].iter().find(|o| **o != *number && self.stands_for(o).is_none() && self.rows[**o].meets(b));
                if let Some((other, waiting)) = before.zip(self.waiting(&charged[*number])) {
                    out.push(Arrival {
                        other: Some((*other).clone()),
                        person: self.name("people", person),
                        other_starts_on: Some(self.rows[*other].starts),
                        membership_id: links.find("memberships", other),
                        ..waiting
                    });
                }
            }
        }
        out.sort_by(|a, b| a.number.cmp(&b.number));
        out
    }
}

/// A new row at a club that Harbor charges, with what Harbor knows of its people and its plan.
#[derive(sqlx::FromRow)]
struct Charged {
    number: String,
    today: NaiveDate,
    people: Option<String>,
    payer: Option<String>,
    plan: Option<String>,
    cadence: Option<String>,
    plan_kept: bool,
}

/// Stands where a change that was set aside has its fingerprint, so there is one answer for each number.
const SAID: &str = "same or second";
/// The same for a change of one that Harbor charges.
pub(super) const AGREED: &str = "changed by the files";

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ArrivalChoice {
    pub number: String,
    /// The other number, when one was named.
    pub other: Option<String>,
    /// False when Harbor may charge for it, or for a change when Harbor may charge what the files say. True when both are one membership. The old number then takes the new one, and the later last billed day stays.
    pub same: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ArrivalChoices {
    /// The `files_sum` of the import you looked at. When it is sent, answers for other files are refused.
    pub files_sum: Option<String>,
    pub choices: Vec<ArrivalChoice>,
}

/// Say that Harbor charges for new memberships, that one is the same as another under a new number, or that a change of one it charges is right. Then the files are checked again.
#[utoipa::path(post, path = "/v1/imports/{id}/arrivals", operation_id = "settleArrivals", tag = "Moving data", params(("id" = Uuid, Path)), request_body = ArrivalChoices,
    responses((status = 202, body = Import), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<ArrivalChoices>) -> Result<(StatusCode, Json<Import>)> {
    caller.need("imports.run")?;
    // It says whom Harbor charges.
    caller.proved_person()?;
    let Json(body) = body?;
    let import = fetch(&app, id).await?;
    let Some(source) = import.source.clone().filter(|_| ["ready", "done", "failed"].contains(&import.state.as_str())) else {
        return Err(Error::conflict("Check the files first."));
    };
    let asked: Vec<Arrival> = import.counts.iter().chain(import.preview.iter().flatten()).flat_map(|c: &Counts| c.waiting.clone()).collect();
    if body.files_sum.is_some() && body.files_sum != import.files_sum {
        return Err(Error::conflict("The files changed since you looked at them. Look at them again."));
    }
    if body.choices.is_empty() {
        return Err(Error::invalid("choices", "Say it for one membership at least."));
    }
    let mut tx = app.pool.begin().await?;
    // A load goes by what was said when it began.
    if !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_xact_lock($1)").bind(lock_key(&format!("import {source}"))).fetch_one(&mut *tx).await? {
        return Err(Error::conflict("An import from this source is loading now. Wait for it to finish."));
    }
    for c in &body.choices {
        let Some(d) = asked.iter().find(|d| d.number == c.number && d.other == c.other) else {
            return Err(Error::invalid("choices", format!("{} is not waiting in this import.", c.number)));
        };
        if let Some(why) = &d.cannot {
            return Err(Error::conflict(format!("{}: {why}", c.number)));
        }
        if c.same && c.other.is_none() {
            return Err(Error::invalid("choices", format!("There is no other membership that {} could be.", c.number)));
        }
        let mut by = caller.actor();
        for (key, value) in [("same", json!(c.same)), ("other", json!(c.other)), ("membership_id", json!(d.membership_id))] {
            by[key] = value;
        }
        sqlx::query(
            "INSERT INTO platform.incoming_change AS i (id, source, file, source_key, values, fingerprint, batch_id, settled_at, settled_by) VALUES ($1, $2, 'memberships', $3, $4, $5, $6, now(), $7)
             ON CONFLICT (source, file, source_key, fingerprint) DO UPDATE SET values = excluded.values, batch_id = excluded.batch_id, settled_at = now(), settled_by = excluded.settled_by",
        )
        .bind(Uuid::now_v7())
        .bind(&source)
        .bind(&c.number)
        .bind(json!(d))
        .bind(if d.differs.is_empty() { SAID } else { AGREED })
        .bind(id)
        .bind(by)
        .execute(&mut *tx)
        .await?;
        // What was said the other way round no longer counts.
        sqlx::query("UPDATE platform.incoming_change SET settled_at = NULL WHERE source = $1 AND file = 'memberships' AND source_key = $2 AND fingerprint = $3 AND settled_by ->> 'other' = $4")
            .bind(&source)
            .bind(&c.other)
            .bind(SAID)
            .bind(&c.number)
            .execute(&mut *tx)
            .await?;
        let action = match c.same {
            true => "import.same_membership",
            false if d.differs.is_empty() => "import.membership_allowed",
            false => "import.change_allowed",
        };
        let after = json!({ "differs": d.differs, "source": source, "number": d.number, "other": d.other, "with_id": d.membership_id, "amount_minor": d.amount_minor, "currency": d.currency });
        audit(&mut tx, &caller.actor(), action, ("import", id), None, None, Some(after)).await?;
    }
    let again = sqlx::query("UPDATE platform.import_batch SET state = 'checking', failure = NULL, updated_at = now() WHERE id = $1 AND (state = 'ready' OR state = 'failed' AND rows_done = 0)")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    if again > 0 {
        app.start(Job::Check(id)).await?;
    }
    Ok((StatusCode::ACCEPTED, Json(fetch(&app, id).await?)))
}
