//! From somebody else's tables to a folder in Harbor's format, and what is still to be settled.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Datelike, Months, NaiveDate, NaiveTime, SecondsFormat, TimeZone, Utc};
use serde::Serialize;

use super::read::{Sketch, parts};
use super::{BalanceMeans, DateOrder, FieldKind, Recipe, SKIP, Subject, Table, TableRecipe, choices, field};
use crate::check::Folder;
use crate::format::{self, FILES};
use crate::paying;
use crate::shares::{Listed, Unbilled};
use crate::zone::Zone;

/// Where a row came from: the table and the line in it.
type Place = (String, u64);

pub struct Converted {
    pub folder: Folder,
    /// Where each line of each file came from.
    pub places: HashMap<(String, u64), Place>,
    /// Rows a person chose to leave behind, with the reason.
    pub left: Vec<(Place, String)>,
    /// The same rows, to count them and to see which were paid for.
    pub skipped: Vec<Skipped>,
    /// Rows that say something else about a person than the first one, which is the one kept.
    /// The second sentence names nobody and no value.
    pub differing: Vec<(Place, String, String)>,
}

/// A row that was left behind, because of a word somebody said to leave out.
#[derive(Debug, Clone)]
pub struct Skipped {
    pub place: Place,
    /// What the column is, such as `membership status`.
    pub what: String,
    pub value: String,
    /// What it cost, where the row says so.
    pub price: Option<i64>,
    pub currency: String,
    /// When it has a price and no last day that has passed.
    pub paid: Option<Unbilled>,
}

struct Line {
    cells: BTreeMap<&'static str, String>,
    place: Option<Place>,
}

#[derive(Default)]
struct Sheet {
    lines: Vec<Line>,
    ids: HashMap<String, usize>,
}

struct Club {
    id: String,
    currency: String,
    zone: String,
}

struct Making<'a> {
    recipe: &'a Recipe,
    today: NaiveDate,
    out: HashMap<&'static str, Sheet>,
    /// Clubs by their id and by their name in lower case.
    clubs: HashMap<String, Club>,
    /// Plans by their id and by their name in lower case.
    plans: HashMap<String, String>,
    /// Companies by their id and by their name in lower case.
    companies: HashMap<String, String>,
    /// People by email.
    emails: HashMap<String, Vec<String>>,
    left: Vec<(Place, String)>,
    skipped: Vec<Skipped>,
    differing: Vec<(Place, String, String)>,
}

/// One of their rows, read through the recipe.
struct Their<'a> {
    table: &'a TableRecipe,
    at: &'a HashMap<&'a str, usize>,
    row: &'a [String],
    line: u64,
}

fn nothing(v: &str) -> bool {
    matches!(v.to_lowercase().as_str(), "" | "n/a" | "na" | "null" | "none" | "-" | "--" | "nan" | "#n/a" | "unknown")
}

impl Their<'_> {
    fn raw(&self, field: &str) -> &str {
        self.at.get(field).map_or("", |n| self.row[*n].trim())
    }
    /// A value where words such as "N/A" mean empty.
    fn get(&self, field: &str) -> &str {
        let v = self.raw(field);
        if nothing(v) { "" } else { v }
    }
    fn has(&self, field: &str) -> bool {
        self.at.contains_key(field)
    }
    /// A date as Harbor writes it. One that cannot be read is passed on as it is, and refused with a reason.
    fn date(&self, field: &str) -> String {
        let v = self.get(field);
        match read_date(v, self.table.dates) {
            // How some systems write "never" and "not known".
            Some(d) if d.year() >= 2999 || d.year() < 1800 => String::new(),
            Some(d) => d.to_string(),
            None if v.starts_with("0000") => String::new(),
            None => v.into(),
        }
    }
    /// A day in the club, however its time was written. With `exact`, a time that stands for no
    /// day is passed on as it is and refused, because a guess could be a day off.
    fn day(&self, field: &str, zone: &str, exact: bool) -> String {
        let v = self.get(field);
        // Without its zone a moment is no day. It is passed on as it is and refused.
        let Ok(zone) = zone.parse::<Zone>() else {
            return if DateTime::parse_from_rfc3339(&v.replacen(' ', "T", 1)).is_ok() { v.into() } else { self.date(field) };
        };
        match paying::day(v, zone) {
            Some(Ok(d)) if (1800..2999).contains(&d.year()) => d.to_string(),
            Some(Err(_)) if exact => v.into(),
            Some(Err(_)) => match DateTime::parse_from_rfc3339(&v.replacen(' ', "T", 1)) {
                Ok(t) => t.with_timezone(&zone).date_naive().to_string(),
                Err(_) => self.date(field),
            },
            _ => self.date(field),
        }
    }
    fn money(&self, field: &str) -> String {
        let v = self.get(field);
        money(v).unwrap_or_else(|| v.into())
    }
    fn place(&self) -> Place {
        (self.table.name.clone(), self.line)
    }
}

pub fn convert(tables: &[Table], recipe: &Recipe, today: NaiveDate) -> Converted {
    let mut m = Making {
        recipe,
        today,
        out: HashMap::new(),
        clubs: HashMap::new(),
        plans: HashMap::new(),
        companies: HashMap::new(),
        emails: HashMap::new(),
        left: Vec::new(),
        skipped: Vec::new(),
        differing: Vec::new(),
    };
    // What others point at comes first.
    for subject in [
        Subject::Clubs,
        Subject::Plans,
        Subject::Companies,
        Subject::People,
        Subject::Memberships,
        Subject::PriceChanges,
        Subject::Freezes,
        Subject::Payers,
        Subject::PaymentMethods,
        Subject::Balances,
        Subject::Invoices,
        Subject::Payments,
        Subject::Notes,
    ] {
        for t in recipe.tables.iter().filter(|t| t.subject == subject) {
            let Some(table) = tables.iter().find(|x| x.name == t.name) else { continue };
            let at: HashMap<&str, usize> =
                t.columns.iter().filter_map(|(h, f)| Some((field(subject, f)?.name, table.headings.iter().position(|x| x == h)?))).collect();
            for (line, row) in &table.rows {
                let r = Their { table: t, at: &at, row, line: *line };
                match subject {
                    Subject::Clubs => m.club_row(&r),
                    Subject::Plans => m.plan_row(&r),
                    Subject::People => m.person_row(&r),
                    Subject::Memberships => {
                        let person = m.who(&r);
                        m.membership(&r, &person);
                    }
                    Subject::Companies => m.company_row(&r),
                    Subject::Payers => m.payer(&r),
                    Subject::Balances => {
                        let person = m.who(&r);
                        m.balance(&r, &person);
                    }
                    Subject::Notes => m.note(&r),
                    Subject::PaymentMethods => m.payment_method(&r),
                    Subject::Payments => m.payment(&r),
                    Subject::Invoices => m.invoice(&r),
                    Subject::PriceChanges => m.price_change(&r),
                    Subject::Freezes => m.freeze(&r),
                    Subject::Ignore => {}
                }
            }
        }
    }
    m.households();
    m.finish()
}

/// Files where a second row about the same thing has to say exactly the same, blanks too.
const EXACT: &[&str] = &["payment_methods", "balances", "payments", "invoices", "price_changes", "freezes"];

impl Making<'_> {
    /// Adds a row, or fills the blanks of the one already there with the same id.
    /// A row that says something else is kept beside it, and the check refuses it.
    /// False when the row told nothing that was not known.
    fn add(&mut self, file: &'static str, cells: &[(&'static str, &str)], place: Option<Place>, own: bool) -> bool {
        let sheet = self.out.entry(file).or_default();
        let id = cells[0].1.to_string();
        if let Some(n) = sheet.ids.get(&id).filter(|_| !id.is_empty()) {
            let here = &mut sheet.lines[*n];
            // For these, only some values have to agree: a member listed once for each pass is one member.
            let telling: Option<&[&str]> = match file {
                "people" => Some(&["first_name", "last_name", "birth_date"]),
                _ => None,
            };
            let differs = |c: &(&str, &str)| {
                let old = here.cells.get(c.0).map_or("", String::as_str);
                if EXACT.contains(&file) {
                    return old != c.1;
                }
                telling.is_none_or(|t| t.contains(&c.0)) && !old.is_empty() && !c.1.is_empty() && !old.eq_ignore_ascii_case(c.1)
            };
            // One row that ends and one that goes on are not the same agreement. Filled in, it would be billed too long or not at all.
            let ends = |of: &dyn Fn(&str) -> bool| ["starts_on", "ends_on", "billed_through"].into_iter().any(of).then(|| of("ends_on"));
            let given = |c: &str| cells.iter().any(|(k, v)| *k == c && !v.is_empty());
            let had = |c: &str| here.cells.get(c).is_some_and(|v| !v.is_empty());
            let open = file == "memberships" && ends(&given).zip(ends(&had)).is_some_and(|(a, b)| a != b);
            if own && !open && !cells.iter().any(differs) {
                let mut news = false;
                for (c, v) in cells {
                    if !v.is_empty() && here.cells.get(c).is_none_or(String::is_empty) {
                        here.cells.insert(c, (*v).into());
                        news = true;
                    }
                }
                return news;
            }
        } else {
            sheet.ids.insert(id, sheet.lines.len());
        }
        sheet.lines.push(Line { cells: cells.iter().map(|(c, v)| (*c, (*v).to_string())).collect(), place });
        true
    }

    /// Names a row that only repeats an earlier one, so that every row sent is accounted for.
    fn repeated(&mut self, r: &Their) {
        self.left.push((r.place(), "Says the same as an earlier row, so it was not needed.".into()));
    }

    fn lines(&self, file: &str) -> usize {
        self.out.get(file).map_or(0, |s| s.lines.len())
    }

    /// Says what a further row of somebody says that the first one does not.
    fn differs_from_first(&mut self, person: &str, said: [(&str, &str, &str); 3], place: &Place) {
        let line = |file: &str, id: &str| self.out.get(file).and_then(|s| Some(&s.lines[*s.ids.get(id)?].cells));
        let Some(first) = line("people", person) else { return };
        let shown =
            |column: &str, v: &str| if column == "home_club_id" { line("clubs", v).map_or(v, |c| c["name"].as_str()).to_string() } else { v.to_string() };
        let (other, what): (Vec<String>, Vec<&str>) = said
            .iter()
            .filter(|(_, column, v)| !v.is_empty() && !first[*column].eq_ignore_ascii_case(v))
            .map(|(name, column, v)| (format!("the {name} {} and not {}", shown(column, v), shown(column, &first[*column])), *name))
            .unzip();
        if !other.is_empty() {
            let name = format!("{} {}", first["first_name"], first["last_name"]);
            let why = format!("{} is on an earlier row too, and that one is kept. This row has {}.", name.trim(), other.join(", "));
            let plain = format!("This person is on an earlier row too, and that one is kept. This row has another {}.", what.join(", "));
            self.differing.push((place.clone(), why, plain));
        }
    }

    fn choice(&mut self, r: &Their, name: &'static str) -> Option<String> {
        let v = r.raw(name);
        if v.is_empty() {
            return Some(String::new());
        }
        let chosen = self.recipe.values.get(name).and_then(|m| m.get(&v.to_lowercase())).map(String::as_str);
        if chosen == Some(SKIP) {
            let what = field(r.table.subject, name).map_or(name, |f| f.label).to_lowercase();
            self.left.push((r.place(), format!("Left out, because {what} is \"{v}\".")));
            let skipped = self.skip(r, what, v);
            self.skipped.push(skipped);
            return None;
        }
        Some(chosen.or_else(|| word(name, v)).unwrap_or(v).into())
    }

    /// Whether somebody without a plan still has a price. The check refuses that as a membership, so that it is on the list
    /// of those nobody would bill.
    fn pays_for_nothing(&self, r: &Their) -> bool {
        let price = r.money("price");
        let state = r.raw("state");
        let ours = self.recipe.values.get("state").and_then(|m| m.get(&state.to_lowercase())).map(String::as_str).or_else(|| word("state", state));
        let over = ours.unwrap_or(state).eq_ignore_ascii_case("ended") || r.date("ends_on").parse::<NaiveDate>().is_ok_and(|last| last < self.today);
        !price.is_empty() && price.parse::<f64>() != Ok(0.0) && !over
    }

    fn skip(&self, r: &Their, what: String, value: &str) -> Skipped {
        let named = if r.get("club").is_empty() { self.recipe.defaults.club.trim() } else { r.get("club") };
        let (club, currency) = match self.clubs.get(&named.to_lowercase()) {
            Some(c) => (c.id.clone(), c.currency.clone()),
            None => (slug(named), self.recipe.defaults.currency.to_uppercase()),
        };
        // The price of a plan is nobody's bill.
        let text = if matches!(r.table.subject, Subject::Memberships | Subject::People) { r.money("price") } else { String::new() };
        let price = crate::money::parse(&text, &currency).ok();
        let on = |field: &str| r.date(field).parse::<NaiveDate>().ok();
        let (starts, ends, billed) = (on("starts_on"), on("ends_on"), on("billed_through"));
        let over = ends.is_some_and(|last| last < self.today || billed.is_some_and(|b| last <= b));
        let paid = (!text.is_empty() && price != Some(0) && !over).then(|| {
            let person = if r.table.subject == Subject::People { r.get("person_id").to_string() } else { self.who(r) };
            let plan = self.plans.get(&r.get("plan").to_lowercase()).cloned().unwrap_or_else(|| r.get("plan").into());
            let id = if r.get("membership_id").is_empty() { slug(&format!("{person} {plan} {}", r.date("starts_on"))) } else { r.get("membership_id").into() };
            let payer = if r.get("payer_id").is_empty() { person.clone() } else { r.get("payer_id").into() };
            Unbilled {
                id,
                lines: Vec::new(),
                cause: None,
                club,
                plan,
                currency: currency.clone(),
                prices: price.into_iter().collect(),
                payers: Some(payer).filter(|p| !p.is_empty()).map(|key| Listed { file: "people".into(), key }).into_iter().collect(),
                covers: Some(person).filter(|p| !p.is_empty()).into_iter().collect(),
                from: billed.and_then(|d| d.succ_opt()).max(starts),
            }
        });
        Skipped { place: r.place(), value: value.into(), what, price, currency, paid }
    }

    fn club_row(&mut self, r: &Their) {
        let d = &self.recipe.defaults;
        let or = |v: &str, usual: &str| if v.is_empty() { usual.to_string() } else { v.to_string() };
        let name = r.get("name").to_string();
        let id = or(r.get("club_id"), &slug(&name));
        let (zone, currency) = (or(r.get("time_zone"), &d.time_zone), or(r.get("currency"), &d.currency).to_uppercase());
        let country = or(&country(r.get("country")), &d.country);
        self.add("clubs", &[("id", &id), ("name", &name), ("time_zone", &zone), ("currency", &currency), ("country", &country)], Some(r.place()), true);
        for key in [id.to_lowercase(), name.to_lowercase()] {
            self.clubs.entry(key).or_insert(Club { id: id.clone(), currency: currency.clone(), zone: zone.clone() });
        }
    }

    fn zone(&self, club: &str) -> String {
        self.clubs.values().find(|c| c.id == club).map_or_else(|| self.recipe.defaults.time_zone.clone(), |c| c.zone.clone())
    }

    /// The club a row names, made from its name when there is no list of clubs.
    fn club(&mut self, value: &str) -> (String, String) {
        let d = &self.recipe.defaults;
        let value = if value.is_empty() { d.club.trim() } else { value };
        if value.is_empty() {
            let mut all: Vec<_> = self.clubs.values().map(|c| (c.id.clone(), c.currency.clone())).collect();
            all.sort();
            all.dedup();
            return if all.len() == 1 { all.remove(0) } else { (String::new(), d.currency.clone()) };
        }
        if let Some(c) = self.clubs.get(&value.to_lowercase()) {
            return (c.id.clone(), c.currency.clone());
        }
        let (id, name, zone, currency, country) = (slug(value), value.to_string(), d.time_zone.clone(), d.currency.to_uppercase(), d.country.to_uppercase());
        self.add("clubs", &[("id", &id), ("name", &name), ("time_zone", &zone), ("currency", &currency), ("country", &country)], None, true);
        self.clubs.insert(name.to_lowercase(), Club { id: id.clone(), currency: currency.clone(), zone });
        (id, currency)
    }

    fn plan_row(&mut self, r: &Their) {
        let Some(mut cadence) = self.choice(r, "cadence") else { return };
        if cadence.is_empty() {
            cadence = self.recipe.defaults.cadence.clone();
        }
        let name = r.get("name").to_string();
        let id = if r.get("plan_id").is_empty() { slug(&name) } else { r.get("plan_id").to_string() };
        let whole = |f| r.get(f).split_whitespace().next().unwrap_or_default().to_string();
        let (months, notice, covered) = (whole("commitment_months"), whole("notice_days"), whole("people_covered"));
        self.add(
            "plans",
            &[
                ("id", &id),
                ("name", &name),
                ("description", r.get("description")),
                ("billing_cadence", &cadence),
                ("commitment_months", &months),
                ("notice_days", &notice),
                ("people_covered", &covered),
            ],
            Some(r.place()),
            true,
        );
        for key in [id.to_lowercase(), name.to_lowercase()] {
            self.plans.entry(key).or_insert(id.clone());
        }
    }

    fn plan(&mut self, name: &str, cadence: &str) -> String {
        if let Some(id) = self.plans.get(&name.to_lowercase()) {
            return id.clone();
        }
        let cadence = if cadence.is_empty() { self.recipe.defaults.cadence.clone() } else { cadence.to_string() };
        // One name billed two ways is two plans.
        let id = format!("{}-{}", slug(name), slug(&cadence));
        self.add("plans", &[("id", &id), ("name", name), ("billing_cadence", &cadence)], None, true);
        id
    }

    fn person_row(&mut self, r: &Their) {
        let Some(status) = self.choice(r, "status") else { return };
        let Some(role) = self.choice(r, "family_role") else { return };
        let (mut first, mut last) = (r.raw("first_name").to_string(), r.raw("last_name").to_string());
        if first.is_empty() && last.is_empty() {
            (first, last) = split_name(r.raw("full_name"));
        }
        let mut birth = r.date("birth_date");
        // Two digits of a year can only be in the past for a birth.
        if let Ok(d) = birth.parse::<NaiveDate>()
            && d > self.today
            && parts(r.get("birth_date")).is_some()
        {
            birth = d.with_year(d.year() - 100).map_or(birth, |d| d.to_string());
        }
        let emails: Vec<String> =
            ["email", "email_2"].iter().flat_map(|f| r.get(f).split([';', ',', ' '])).filter(|e| !e.is_empty()).map(str::to_lowercase).collect();
        // With no number of their own, people are known by name, birth date and email.
        let known = r.has("person_id");
        let id = if known {
            r.get("person_id").to_string()
        } else {
            slug(&[first.as_str(), last.as_str(), birth.as_str(), emails.first().map_or("", String::as_str)].join(" "))
        };
        // Two people with only the same name are not taken for one.
        let sure = known || !birth.is_empty() || !emails.is_empty();
        let place = r.place();
        let club = if r.get("club").is_empty() && self.recipe.defaults.club.is_empty() { String::new() } else { self.club(r.get("club")).0 };
        let joined = r.date("joined_on");
        let people = self.lines("people");
        self.add(
            "people",
            &[
                ("id", &id),
                ("first_name", &first),
                ("last_name", &last),
                ("preferred_name", r.get("preferred_name")),
                ("birth_date", &birth),
                ("category", r.get("category")),
                ("home_club_id", &club),
                ("status", &status),
                ("joined_on", &joined),
            ],
            Some(place.clone()),
            sure,
        );
        if self.lines("people") == people {
            // A row that names no club says nothing about it, whatever the usual one is.
            let club = if r.get("club").is_empty() { "" } else { club.as_str() };
            self.differs_from_first(&id, [("home club", "home_club_id", club), ("status", "status", &status), ("joining day", "joined_on", &joined)], &place);
        }
        if id.is_empty() {
            return;
        }
        for (n, email) in emails.iter().enumerate() {
            let who = self.emails.entry(email.clone()).or_default();
            if !who.contains(&id) {
                who.push(id.clone());
            }
            let key = if n == 0 { format!("{id}-email") } else { format!("{id}-email-{}", n + 1) };
            self.contact(&key, &id, "email", email, if n == 0 { "true" } else { "" }, "", &place);
        }
        let mut first_phone = "true";
        for (field, label) in [("mobile", "mobile"), ("phone", "home"), ("work_phone", "work")] {
            let v = r.get(field);
            let own = |f: &str| f != field && digits(r.get(f)) == digits(v);
            // The same number in two columns is one number.
            if v.is_empty() || (field != "mobile" && own("mobile")) || (field == "work_phone" && own("phone")) {
                continue;
            }
            self.contact(&format!("{id}-{field}"), &id, "phone", v, first_phone, label, &place);
            first_phone = "";
        }
        if !r.get("line1").is_empty() || !r.get("city").is_empty() {
            let (key, country) = (format!("{id}-address"), country(r.get("country")));
            self.add(
                "contacts",
                &[
                    ("id", &key),
                    ("person_id", &id),
                    ("kind", "address"),
                    ("line1", r.get("line1")),
                    ("line2", r.get("line2")),
                    ("city", r.get("city")),
                    ("region", r.get("region")),
                    ("postal_code", r.get("postal_code")),
                    ("country", &country),
                    ("is_primary", "true"),
                ],
                Some(place.clone()),
                true,
            );
        }
        let card = r.get("card_number");
        if !card.is_empty() {
            self.add("old_ids", &[("id", &format!("{id}-card-{card}")), ("person_id", &id), ("system", "card"), ("value", card)], Some(place.clone()), true);
        }
        let family = r.get("family_id");
        if !family.is_empty() {
            self.add(
                "household_members",
                &[("id", &format!("{family}-{id}")), ("household_id", family), ("person_id", &id), ("role", &role)],
                Some(place.clone()),
                true,
            );
            let name = if r.get("family_name").is_empty() { format!("{last} family") } else { r.get("family_name").to_string() };
            // The head of the family is settled when everyone has been read.
            let known = self.out.get("households").is_some_and(|h| h.ids.contains_key(family));
            if !known {
                self.add("households", &[("id", family), ("name", &name), ("primary_person_id", &id)], Some(place.clone()), true);
            }
        }
        let guardian = r.get("guardian_id");
        if !guardian.is_empty() && guardian != id {
            let key = format!("{guardian}-{id}-guardian");
            self.add("relationships", &[("id", &key), ("from_person_id", guardian), ("to_person_id", &id), ("kind", "guardian")], Some(place.clone()), true);
        }
        if !r.get("plan").is_empty() || self.pays_for_nothing(r) {
            self.membership(r, &id);
        }
        if !r.get("balance").is_empty() {
            self.balance(r, &id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn contact(&mut self, id: &str, person: &str, kind: &str, value: &str, primary: &str, label: &str, place: &Place) {
        self.add(
            "contacts",
            &[("id", id), ("person_id", person), ("kind", kind), ("value", value), ("label", label), ("is_primary", primary)],
            Some(place.clone()),
            true,
        );
    }

    /// The person a row is about: by their number, or by an email only one person has.
    fn who(&self, r: &Their) -> String {
        let (id, email) = (r.get("person_id"), r.get("email").to_lowercase());
        if !id.is_empty() {
            return id.into();
        }
        match self.emails.get(&email).map(Vec::as_slice) {
            Some([one]) => one.clone(),
            Some([_, _, ..]) => format!("{email}, which several people share"),
            _ => email,
        }
    }

    fn membership(&mut self, r: &Their, person: &str) {
        let Some(mut state) = self.choice(r, "state") else { return };
        let Some(cadence) = self.choice(r, "cadence") else { return };
        let plan = if r.get("plan").is_empty() { String::new() } else { self.plan(r.get("plan"), &cadence) };
        let (club, currency) = self.club(r.get("club"));
        let zone = self.zone(&club);
        let (starts, ends) = (r.day("starts_on", &zone, false), r.day("ends_on", &zone, false));
        if state.is_empty() {
            let today = self.today.to_string();
            state = if !ends.is_empty() && ends < today {
                "ended"
            } else if starts > today {
                "pending"
            } else {
                "active"
            }
            .into();
        }
        let id = if r.get("membership_id").is_empty() { slug(&format!("{person} {plan} {starts}")) } else { r.get("membership_id").to_string() };
        let (commitment, billed, price) = (r.day("commitment_ends_on", &zone, false), r.day("billed_through", &zone, true), r.money("price"));
        // Only days are understood. Anything else stays as it is and is refused, so that 1 month is never one day.
        let notice = match r.get("notice_days").to_lowercase().split_whitespace().collect::<Vec<_>>()[..] {
            [n, "day" | "days"] => n.to_string(),
            _ => r.get("notice_days").to_string(),
        };
        let place = r.place();
        // The first person listed on a shared membership holds it.
        let holder = !self.out.get("memberships").is_some_and(|m| m.ids.contains_key(&id));
        // Whoever holds it pays, unless a row names somebody else.
        let payer = if r.get("payer_id").is_empty() && holder { person } else { r.get("payer_id") };
        let mut news = self.add(
            "memberships",
            &[
                ("id", &id),
                ("plan_id", &plan),
                ("club_id", &club),
                ("payer_person_id", payer),
                ("state", &state),
                ("starts_on", &starts),
                ("ends_on", &ends),
                ("commitment_ends_on", &commitment),
                ("notice_days", &notice),
                ("billed_through", &billed),
                ("amount", &price),
                ("currency", &currency),
                ("payment_method_id", r.get("method_id")),
            ],
            Some(place.clone()),
            true,
        );
        let role = if holder { "holder" } else { "covered" };
        let on_it = format!("{id}-{person}");
        // Listed on it already, and then as what they were first.
        if !self.out.get("membership_people").is_some_and(|m| m.ids.contains_key(&on_it)) {
            news |= self.add("membership_people", &[("id", &on_it), ("membership_id", &id), ("person_id", person), ("role", role)], Some(place.clone()), true);
        }
        let (from, to) = (r.day("frozen_from", &zone, true), r.day("frozen_to", &zone, true));
        if !from.is_empty() {
            news |= self.add("freezes", &[("id", &format!("{id}-{from}")), ("membership_id", &id), ("starts_on", &from), ("ends_on", &to)], Some(place), true);
        }
        if !news && r.table.subject == Subject::Memberships {
            self.repeated(r);
        }
    }

    fn company_row(&mut self, r: &Their) {
        let name = r.get("name").to_string();
        let id = if r.get("company_id").is_empty() { slug(&name) } else { r.get("company_id").to_string() };
        self.add(
            "companies",
            &[
                ("id", &id),
                ("name", &name),
                ("tax_number", r.get("tax_number")),
                ("address", r.get("address")),
                ("contact_name", r.get("contact_name")),
                ("contact_email", r.get("email")),
                ("bill_email", r.get("bill_email")),
                ("terms_days", r.get("terms_days")),
                ("po_number", r.get("po_number")),
            ],
            Some(r.place()),
            true,
        );
        for key in [id.to_lowercase(), name.to_lowercase()] {
            self.companies.entry(key).or_insert(id.clone());
        }
    }

    /// The company a row names, made from its name when there is no list of companies.
    fn company(&mut self, r: &Their) -> String {
        let (id, name) = (r.get("company_id"), r.get("company"));
        if !id.is_empty() {
            return id.into();
        }
        if name.is_empty() {
            return String::new();
        }
        if let Some(id) = self.companies.get(&name.to_lowercase()) {
            return id.clone();
        }
        let id = slug(name);
        self.add("companies", &[("id", &id), ("name", name)], None, true);
        self.companies.insert(name.to_lowercase(), id.clone());
        id
    }

    fn payer(&mut self, r: &Their) {
        let Some(mut pays) = self.choice(r, "pays") else { return };
        let membership = r.get("membership_id").to_string();
        let company = self.company(r);
        // A row about a company can still say which member it is for.
        let person = if company.is_empty() { self.who(r) } else { String::new() };
        let (amount, percent) = (r.money("amount"), r.get("percent").trim_end_matches('%').trim().replace(',', "."));
        // Never guessed that somebody pays the rest: a blank row would then get most of a bill.
        if pays.is_empty() {
            pays = match (amount.is_empty(), percent.is_empty()) {
                (false, true) => "amount",
                (true, false) => "percent",
                _ => "",
            }
            .into();
        }
        let (starts, ends) = (r.date("starts_on"), r.date("ends_on"));
        let sold = self.out.get("memberships").and_then(|m| m.lines[*m.ids.get(&membership)?].cells.get("currency").cloned());
        let currency = sold.unwrap_or_else(|| self.recipe.defaults.currency.to_uppercase());
        let id = if r.get("payer_row_id").is_empty() { slug(&format!("{membership} {company} {person} {starts}")) } else { r.get("payer_row_id").to_string() };
        self.add(
            "membership_payers",
            &[
                ("id", &id),
                ("membership_id", &membership),
                ("person_id", &person),
                ("company_id", &company),
                ("pays", &pays),
                ("amount", if pays == "amount" { &amount } else { "" }),
                ("currency", if pays == "amount" { &currency } else { "" }),
                ("percent", if pays == "percent" { &percent } else { "" }),
                ("starts_on", &starts),
                ("ends_on", &ends),
                ("note", r.get("note")),
            ],
            Some(r.place()),
            true,
        );
    }

    fn balance(&mut self, r: &Their, person: &str) {
        let (club, currency) = self.club(r.get("club"));
        let mut amount = r.money("balance");
        if self.recipe.defaults.balance_means == Some(BalanceMeans::Credit) && amount.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
            amount = amount.strip_prefix('-').map_or_else(|| format!("-{amount}"), Into::into);
        }
        let as_of = Some(r.date("as_of")).filter(|d| !d.is_empty()).unwrap_or_else(|| self.today.to_string());
        // On a list of people the same balance stands on each row of a person. On a list of
        // balances two rows may be two amounts.
        let same = r.table.subject != Subject::Balances;
        self.add(
            "balances",
            &[("id", &format!("{person}-{club}")), ("person_id", person), ("club_id", &club), ("amount", &amount), ("currency", &currency), ("as_of", &as_of)],
            Some(r.place()),
            same,
        );
    }

    /// The time zone and currency of the club a membership is billed at.
    fn of_membership(&self, id: &str) -> (String, String) {
        let club = self.out.get("memberships").and_then(|m| Some(m.lines[*m.ids.get(id)?].cells["club_id"].clone())).unwrap_or_default();
        let currency = self.clubs.values().find(|c| c.id == club).map_or_else(|| self.recipe.defaults.currency.clone(), |c| c.currency.clone());
        (self.zone(&club), currency.to_uppercase())
    }

    fn price_change(&mut self, r: &Their) {
        let membership = r.get("membership_id");
        let (zone, currency) = self.of_membership(membership);
        let (from, to, price) = (r.day("starts_on", &zone, true), r.day("ends_on", &zone, true), r.money("price"));
        let id = if r.get("change_id").is_empty() { format!("{membership}-{from}") } else { r.get("change_id").to_string() };
        let news = self.add(
            "price_changes",
            &[
                ("id", &id),
                ("membership_id", membership),
                ("starts_on", &from),
                ("ends_on", &to),
                ("amount", &price),
                ("currency", &currency),
                ("reason", r.get("reason")),
            ],
            Some(r.place()),
            true,
        );
        if !news {
            self.repeated(r);
        }
    }

    fn freeze(&mut self, r: &Their) {
        let membership = r.get("membership_id");
        let (zone, _) = self.of_membership(membership);
        let (from, to) = (r.day("starts_on", &zone, true), r.day("ends_on", &zone, true));
        let id = if r.get("freeze_id").is_empty() { format!("{membership}-{from}") } else { r.get("freeze_id").to_string() };
        let news = self.add(
            "freezes",
            &[("id", &id), ("membership_id", membership), ("starts_on", &from), ("ends_on", &to), ("reason", r.get("reason"))],
            Some(r.place()),
            true,
        );
        if !news {
            self.repeated(r);
        }
    }

    fn provider(&self, r: &Their) -> String {
        let theirs = r.get("provider");
        if theirs.is_empty() { &self.recipe.defaults.provider } else { theirs }.trim().to_lowercase()
    }

    fn payment_method(&mut self, r: &Their) {
        let Some(mut kind) = self.choice(r, "method_kind") else { return };
        let Some(usual) = self.choice(r, "is_default") else { return };
        let person = self.who(r);
        let (club, _) = self.club(r.get("club"));
        let zone = self.zone(&club);
        let expires = read_expiry(r.get("expires_on"), r.table.dates).map_or_else(|| r.get("expires_on").to_string(), |d| d.to_string());
        if kind.is_empty() && !expires.is_empty() {
            // Only a card runs out.
            kind = "card".into();
        }
        let four: String = digits(r.get("last_four"));
        let four = format!("{:0>4}", &four[four.len().saturating_sub(4)..]);
        let four = if r.get("last_four").is_empty() { "" } else { &four };
        // Without the provider's reference the old system's own number stands in. Proving the
        // method finds no such reference and offers what the provider really holds.
        let token = [r.get("token_ref"), r.get("method_id")].into_iter().find(|v| !v.is_empty()).unwrap_or_default();
        let id = if r.get("method_id").is_empty() { token } else { r.get("method_id") };
        let label = match (r.get("label"), four) {
            (brand, "") => brand.to_string(),
            ("", four) => format!("Ending {four}"),
            (brand, four) => format!("{brand} ending {four}"),
        };
        let (agreed, ended, provider) = (r.day("agreed_on", &zone, false), r.day("ended_on", &zone, false), self.provider(r));
        let news = self.add(
            "payment_methods",
            &[
                ("id", id),
                ("payer_person_id", &person),
                ("club_id", &club),
                ("provider", &provider),
                ("token_ref", token),
                ("payer_ref", r.get("payer_ref")),
                ("kind", &kind),
                ("label", &label),
                ("expires_on", &expires),
                ("is_default", &usual),
                ("last_four", four),
                ("agreed_on", &agreed),
                ("ended_on", &ended),
                ("merchant_account", r.get("merchant_account")),
            ],
            Some(r.place()),
            true,
        );
        if !news {
            self.repeated(r);
        }
    }

    fn payment(&mut self, r: &Their) {
        let Some(kind) = self.choice(r, "method_kind") else { return };
        let Some(cause) = self.choice(r, "cause") else { return };
        let Some(result) = self.choice(r, "result") else { return };
        let Some(dispute) = self.choice(r, "dispute") else { return };
        let person = self.who(r);
        let (club, currency) = self.club(r.get("club"));
        let zone = self.zone(&club);
        let (on, from, to) = (r.day("paid_on", &zone, false), r.day("period_from", &zone, true), r.day("period_to", &zone, true));
        let (amount, back) = (r.money("amount"), r.money("refunded"));
        let id = [r.get("payment_id"), r.get("payment_ref")]
            .into_iter()
            .find(|v| !v.is_empty())
            .map_or_else(|| slug(&format!("{person} {} {on} {from} {amount}", r.get("membership_id"))), Into::into);
        // Two that look the same and have no number may well be two.
        let numbered = !r.get("payment_id").is_empty() || !r.get("payment_ref").is_empty();
        let provider = if r.get("payment_ref").is_empty() { r.get("provider").to_lowercase() } else { self.provider(r) };
        let news = self.add(
            "payments",
            &[
                ("id", &id),
                ("payer_person_id", &person),
                ("club_id", &club),
                ("membership_id", r.get("membership_id")),
                ("invoice_id", r.get("invoice_id")),
                ("paid_on", &on),
                ("period_from", &from),
                ("period_to", &to),
                ("kind", if kind.is_empty() { "other" } else { &kind }),
                ("cause", &cause),
                ("result", &result),
                ("amount", &amount),
                ("refunded", &back),
                ("currency", &currency),
                ("payment_method_id", r.get("method_id")),
                ("provider", &provider),
                ("payment_ref", r.get("payment_ref")),
                ("merchant_account", r.get("merchant_account")),
                ("dispute", if dispute == "none" { "" } else { &dispute }),
            ],
            Some(r.place()),
            numbered,
        );
        if !news {
            self.repeated(r);
        }
    }

    fn invoice(&mut self, r: &Their) {
        let person = self.who(r);
        let (club, currency) = self.club(r.get("club"));
        let zone = self.zone(&club);
        let (issued, due) = (r.day("issued_on", &zone, false), r.day("due_on", &zone, false));
        let (from, to) = (r.day("period_from", &zone, true), r.day("period_to", &zone, true));
        let (amount, open) = (r.money("amount"), r.money("open"));
        let numbered = !r.get("invoice_id").is_empty();
        let id = if !numbered { slug(&format!("{person} {} {issued} {due} {amount}", r.get("description"))) } else { r.get("invoice_id").into() };
        let news = self.add(
            "invoices",
            &[
                ("id", &id),
                ("payer_person_id", &person),
                ("club_id", &club),
                ("membership_id", r.get("membership_id")),
                ("number", r.get("invoice_id")),
                ("description", r.get("description")),
                ("issued_on", &issued),
                ("due_on", &due),
                ("period_from", &from),
                ("period_to", &to),
                ("amount", &amount),
                ("open", &open),
                ("currency", &currency),
            ],
            Some(r.place()),
            numbered,
        );
        if !news {
            self.repeated(r);
        }
    }

    fn note(&mut self, r: &Their) {
        let (person, body) = (self.who(r), r.raw("body"));
        if body.is_empty() {
            self.left.push((r.place(), "Left out, because the note is empty.".into()));
            return;
        }
        let when = read_time(r.get("written_at"), r.table.dates, &self.recipe.defaults.time_zone);
        let id = if r.get("note_id").is_empty() {
            slug(&format!("{person} {when} {}", body.chars().take(60).collect::<String>()))
        } else {
            r.get("note_id").to_string()
        };
        let news = self.add(
            "notes",
            &[("id", &id), ("person_id", &person), ("body", body), ("author", r.get("author")), ("written_at", &when)],
            Some(r.place()),
            true,
        );
        if !news {
            self.repeated(r);
        }
    }

    /// The head of each family: whoever is marked so, or whose own number is the family's, or the first listed.
    fn households(&mut self) {
        let Some(members) = self.out.get("household_members") else { return };
        let mut heads: HashMap<String, String> = HashMap::new();
        for m in &members.lines {
            let (family, person) = (&m.cells["household_id"], &m.cells["person_id"]);
            if m.cells["role"] == "primary" || family == person {
                heads.entry(family.clone()).or_insert_with(|| person.clone());
            }
        }
        if let Some(h) = self.out.get_mut("households") {
            for line in &mut h.lines {
                if let Some(head) = heads.get(&line.cells["id"]) {
                    line.cells.insert("primary_person_id", head.clone());
                }
            }
        }
        let firsts: HashMap<String, String> = self
            .out
            .get("households")
            .map(|h| h.lines.iter().map(|l| (l.cells["id"].clone(), l.cells["primary_person_id"].clone())).collect())
            .unwrap_or_default();
        if let Some(m) = self.out.get_mut("household_members") {
            for line in &mut m.lines {
                let head = firsts.get(&line.cells["household_id"]) == Some(&line.cells["person_id"]);
                let role = &line.cells["role"];
                // Parents may both be marked as head. A family has one.
                let role = if head {
                    "primary"
                } else if role == "primary" {
                    "partner"
                } else {
                    role.as_str()
                }
                .to_string();
                line.cells.insert("role", role);
            }
        }
    }

    fn finish(self) -> Converted {
        let mut folder = Folder::from([(format::MANIFEST.to_string(), format::manifest(&self.recipe.source).into_bytes())]);
        let mut places = HashMap::new();
        for spec in FILES {
            let Some(sheet) = self.out.get(spec.name) else { continue };
            let mut csv = csv::Writer::from_writer(spec.header().into_bytes());
            let mut at = 2;
            for line in &sheet.lines {
                let row: Vec<String> =
                    spec.columns.iter().map(|c| line.cells.get(c.name).map_or_else(String::new, |v| v.replace("\r\n", "\n").replace('\r', "\n"))).collect();
                if let Some(place) = &line.place {
                    places.insert((spec.name.to_string(), at), place.clone());
                }
                at += 1 + row.iter().map(|v| v.matches('\n').count() as u64).sum::<u64>();
                // Writing to memory does not fail.
                let _ = csv.write_record(&row);
            }
            folder.insert(format!("{}.csv", spec.name), csv.into_inner().unwrap_or_default());
        }
        Converted { folder, places, left: self.left, skipped: self.skipped, differing: self.differing }
    }
}

// ------------------------------------------------------------------- values

/// Their word for one of ours, when it is one everybody uses.
pub(super) fn word(field: &str, value: &str) -> Option<&'static str> {
    let v = super::fields::plain(value);
    choices(field).iter().find(|c| c.0 == v || c.2.contains(&v.as_str())).map(|c| c.0)
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(200).collect()
}

fn digits(v: &str) -> String {
    v.chars().filter(char::is_ascii_digit).collect()
}

/// "Moss, Ada" and "Ada Moss" are the same person.
fn split_name(name: &str) -> (String, String) {
    let tidy = |v: &str| v.split_whitespace().collect::<Vec<_>>().join(" ");
    match name.split_once(',') {
        Some((last, first)) => (tidy(first), tidy(last)),
        None => name.trim().rsplit_once(' ').map_or_else(|| (tidy(name), String::new()), |(first, last)| (tidy(first), tidy(last))),
    }
}

/// "$1,234.50", "(45.00)" and "1.234,50 €" as Harbor writes them.
pub(super) fn money(text: &str) -> Option<String> {
    let mut v: String = text.chars().filter(|c| !c.is_whitespace() && !"$€£".contains(*c)).collect();
    let letters = v.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if letters == 3 {
        v.retain(|c| !c.is_ascii_alphabetic());
    }
    let mut negative = false;
    if let Some(inside) = v.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        (negative, v) = (true, inside.into());
    } else if let Some(rest) = v.strip_prefix('-').or_else(|| v.strip_suffix('-')) {
        (negative, v) = (true, rest.into());
    }
    let cents = match (v.rfind('.'), v.rfind(',')) {
        (Some(p), Some(c)) => Some(p.max(c)),
        (Some(p), None) => (v.matches('.').count() == 1).then_some(p),
        (None, Some(c)) => (v.matches(',').count() == 1 && v.len() - c <= 3).then_some(c),
        (None, None) => None,
    };
    let (whole, cents) = cents.map_or((v.as_str(), ""), |n| (&v[..n], &v[n + 1..]));
    let whole: String = whole.chars().filter(|c| !".,'".contains(*c)).collect();
    if (whole.is_empty() && cents.is_empty()) || !whole.bytes().chain(cents.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole = if whole.is_empty() { "0" } else { &whole };
    Some(format!("{}{whole}{}{cents}", if negative { "-" } else { "" }, if cents.is_empty() { "" } else { "." }))
}

pub(super) fn read_date(text: &str, order: DateOrder) -> Option<NaiveDate> {
    let v = text.trim();
    if v.is_ascii() && v.len() >= 10 && v[..4].bytes().all(|b| b.is_ascii_digit()) {
        let day = v[..10].replace('/', "-");
        return NaiveDate::parse_from_str(&day, "%Y-%m-%d").ok();
    }
    if v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDate::parse_from_str(v, "%Y%m%d").ok();
    }
    if let Some((a, b)) = parts(v) {
        let year = v.split_whitespace().next()?.rsplit(['/', '-', '.']).next()?;
        let year: i32 = match (year.len(), year.parse::<i32>().ok()?) {
            (2, y) => y + if y < 70 { 2000 } else { 1900 },
            (4, y) => y,
            _ => return None,
        };
        let (month, day) = if order == DateOrder::MonthFirst { (a, b) } else { (b, a) };
        return NaiveDate::from_ymd_opt(year, month, day);
    }
    let words = v.replace(['-', ','], " ").split_whitespace().take(3).collect::<Vec<_>>().join(" ");
    ["%b %d %Y", "%B %d %Y", "%d %b %Y", "%d %B %Y"].iter().find_map(|f| NaiveDate::parse_from_str(&words, f).ok())
}

/// `03/31`, `03/2031` and `2031-03` are the last day of that month.
pub(super) fn read_expiry(text: &str, order: DateOrder) -> Option<NaiveDate> {
    let v = text.trim();
    let pieces: Vec<&str> = v.split(['/', '-', ' ']).filter(|p| !p.is_empty()).collect();
    let [a, b] = pieces.as_slice() else { return read_date(v, order) };
    let (month, year) = if a.len() == 4 { (b, a) } else { (a, b) };
    let year = year.parse::<i32>().ok()?;
    let first = NaiveDate::from_ymd_opt(if year < 100 { 2000 + year } else { year }, month.parse().ok()?, 1)?;
    first.checked_add_months(Months::new(1))?.pred_opt()
}

/// A time in the club's own zone when it names none.
fn read_time(text: &str, order: DateOrder, zone: &str) -> String {
    let out = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Secs, true);
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return out(t.with_timezone(&Utc));
    }
    let Some(day) = read_date(text, order) else { return text.into() };
    let clock = text.split_once([' ', 'T']).map_or("", |c| c.1).trim().to_uppercase();
    let clock = clock.split('.').next().unwrap_or_default();
    let time =
        ["%H:%M:%S", "%H:%M", "%I:%M:%S %p", "%I:%M %p", "%I:%M%p"].iter().find_map(|f| NaiveTime::parse_from_str(clock, f).ok()).unwrap_or(NaiveTime::MIN);
    let Ok(zone) = zone.parse::<Zone>() else { return text.into() };
    zone.from_local_datetime(&day.and_time(time)).earliest().map_or_else(|| text.into(), |t| out(t.with_timezone(&Utc)))
}

fn country(v: &str) -> String {
    let known = match v.trim().to_lowercase().trim_end_matches('.') {
        "usa" | "u.s.a" | "u.s" | "united states" | "united states of america" | "america" => "US",
        "canada" | "can" => "CA",
        "mexico" | "méxico" => "MX",
        "united kingdom" | "uk" | "great britain" | "england" | "scotland" | "wales" => "GB",
        "ireland" => "IE",
        "france" => "FR",
        "germany" | "deutschland" => "DE",
        "spain" | "españa" => "ES",
        "portugal" => "PT",
        "italy" | "italia" => "IT",
        "netherlands" | "the netherlands" | "holland" => "NL",
        "belgium" => "BE",
        "switzerland" => "CH",
        "austria" => "AT",
        "denmark" => "DK",
        "sweden" => "SE",
        "norway" => "NO",
        "finland" => "FI",
        "poland" => "PL",
        "australia" => "AU",
        "new zealand" => "NZ",
        "brazil" | "brasil" => "BR",
        "india" => "IN",
        "japan" => "JP",
        "china" => "CN",
        "singapore" => "SG",
        "south africa" => "ZA",
        "israel" => "IL",
        "united arab emirates" => "AE",
        _ => return v.trim().into(),
    };
    known.into()
}

// ------------------------------------------------------------------- review

/// Something still to be settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct Need {
    /// The table it is about. Empty for the whole move.
    pub table: String,
    /// The field or the setting.
    pub field: String,
    pub message: String,
    /// Nothing can be checked before this is settled.
    pub must: bool,
}

/// One of their words that Harbor does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct Unknown {
    pub field: String,
    pub value: String,
    pub rows: usize,
}

/// A person as they will be in Harbor.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Example {
    pub name: String,
    pub details: Vec<Detail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct Detail {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Review {
    pub needs: Vec<Need>,
    pub unknown: Vec<Unknown>,
    pub examples: Vec<Example>,
}

/// Tries a recipe on the first rows of each table, without the files.
pub fn review(sketches: &[Sketch], recipe: &Recipe, today: NaiveDate) -> Review {
    let mut needs = Vec::new();
    let mut need = |table: &str, field: &str, must: bool, message: &str| {
        needs.push(Need { table: table.into(), field: field.into(), message: message.into(), must });
    };
    let mut unknown: Vec<Unknown> = Vec::new();
    let used: Vec<(&TableRecipe, &Sketch)> =
        recipe.tables.iter().filter(|t| t.subject != Subject::Ignore).filter_map(|t| Some((t, sketches.iter().find(|s| s.name == t.name)?))).collect();
    let has = |t: &TableRecipe, f: &str| t.columns.values().any(|v| v == f);
    let any = |s: Subject| used.iter().any(|(t, _)| t.subject == s);

    let source = &recipe.source;
    if source.is_empty() || source == "harbor" || source.len() > 60 || !source.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        need("", "source", true, "Say what you call the old system.");
    }
    if used.is_empty() {
        need("", "tables", true, "Say what at least one of the files is.");
    }
    let (mut selling, mut owing, mut clubs_named) = (false, false, true);
    for (t, sketch) in &used {
        let mut ask = |field: &str, message: &str| {
            if !has(t, field) {
                need(&t.name, field, true, message);
            }
        };
        let sells = t.subject == Subject::Memberships || (t.subject == Subject::People && has(t, "plan"));
        match t.subject {
            Subject::People if !has(t, "full_name") => {
                ask("first_name", "Which column is the first name?");
                ask("last_name", "Which column is the last name?");
            }
            Subject::Payers => {
                ask("membership_id", "Which column is the membership number?");
                if !has(t, "pays") && !has(t, "percent") {
                    ask("amount", "Which column says how much they pay?");
                }
            }
            Subject::Plans | Subject::Clubs | Subject::Companies => ask("name", "Which column is the name?"),
            Subject::Balances => ask("balance", "Which column is the balance?"),
            Subject::PaymentMethods => {
                if !has(t, "token_ref") {
                    ask("payer_ref", "Which column is the provider's reference for the card or for the payer?");
                }
            }
            Subject::Payments => {
                ask("paid_on", "Which column is the day it was paid?");
                ask("amount", "Which column is the amount?");
                ask("result", "Which column says whether it was paid or turned down?");
            }
            Subject::Invoices => {
                ask("issued_on", "Which column is the date of the bill?");
                ask("amount", "Which column is the amount?");
            }
            Subject::PriceChanges | Subject::Freezes => {
                ask("membership_id", "Which column is the number of the membership?");
                ask("starts_on", "Which column is the first day?");
                if t.subject == Subject::PriceChanges {
                    ask("price", "Which column is the price in that time?");
                }
            }
            Subject::Notes => {
                ask("body", "Which column is the note?");
                ask("written_at", "Which column says when it was written?");
            }
            _ => {}
        }
        if sells {
            ask("plan", "Which column is the plan?");
            ask("starts_on", "Which column is the day a membership started?");
            ask("price", "Which column is the price?");
            if !has(t, "billed_through") {
                need(
                    &t.name,
                    "billed_through",
                    false,
                    "Which column is the last day already billed? Without it Harbor cannot know what was paid, and refuses every membership that costs something.",
                );
            }
        }
        if t.subject == Subject::People && !has(t, "person_id") {
            need(
                &t.name,
                "person_id",
                false,
                "No column is a member number, so people are told apart by name, birth date and email. If one of these changes, the next import sees a new person.",
            );
        }
        if t.subject == Subject::PaymentMethods && !has(t, "provider") && recipe.defaults.provider.trim().is_empty() {
            need("", "provider", true, "Which payment provider holds the cards and bank accounts?");
        }
        if t.subject == Subject::PaymentMethods && has(t, "token_ref") && !has(t, "payer_ref") {
            need(&t.name, "payer_ref", false, "No column is the provider's reference for the payer. Some providers need it to charge.");
        }
        if t.subject == Subject::Payments && !(has(t, "membership_id") && has(t, "period_from")) {
            need(
                &t.name,
                "membership_id",
                false,
                "Without the membership and the days each payment was for, Harbor can compare less, and a payment taken twice is harder to see.",
            );
        }
        if matches!(t.subject, Subject::Memberships | Subject::Balances | Subject::Notes | Subject::PaymentMethods | Subject::Payments | Subject::Invoices)
            && !has(t, "person_id")
            && !has(t, "email")
        {
            need(&t.name, "person_id", true, "Which column says whose it is? A member number is best, and an email works too.");
        }
        if t.subject == Subject::Payers && !["person_id", "email", "company_id", "company"].iter().any(|f| has(t, f)) {
            need(&t.name, "person_id", true, "Which column says who pays? A member number, an email or a company.");
        }
        selling |= sells && !has(t, "cadence") && !used.iter().any(|(p, _)| p.subject == Subject::Plans && has(p, "cadence"));
        owing |= has(t, "balance");
        clubs_named &= has(t, "club") || !(sells || has(t, "balance"));
        for (column, name) in &t.columns {
            let (Some(field), Some(c)) = (field(t.subject, name), sketch.columns.iter().find(|c| c.heading == *column)) else { continue };
            if field.kind == FieldKind::Choice {
                let settled = recipe.values.get(name);
                for (value, rows) in &c.few {
                    if settled.is_some_and(|s| s.contains_key(&value.to_lowercase())) || word(name, value).is_some() {
                        continue;
                    }
                    match unknown.iter_mut().find(|u| u.field == *name && u.value.eq_ignore_ascii_case(value)) {
                        Some(u) => u.rows += rows,
                        None => unknown.push(Unknown { field: name.clone(), value: value.clone(), rows: *rows }),
                    }
                }
            }
            let numbers = |r: &Vec<String>| sketch.columns.iter().position(|x| x.heading == *column).is_some_and(|n| parts(&r[n]).is_some());
            if field.kind == FieldKind::Date && c.dates.is_none() && sketch.head.iter().any(numbers) && !needs_has(&t.name, sketch, t) {
                need(&t.name, "dates", false, "Nothing in this file proves whether the day or the month comes first. Look at the dates in the example.");
            }
        }
    }
    let d = &recipe.defaults;
    let lists = |f: &str| used.iter().any(|(t, _)| t.subject == Subject::Clubs && has(t, f));
    if used.iter().any(|(t, _)| t.subject != Subject::Clubs) || any(Subject::Clubs) {
        if d.club.is_empty() && !clubs_named && !any(Subject::Clubs) {
            need("", "club", true, "What is your club called?");
        }
        if !lists("time_zone") && d.time_zone.parse::<Zone>().is_err() {
            need("", "time_zone", true, "Which time zone are you in?");
        }
        if !lists("currency") && !(d.currency.len() == 3 && d.currency.bytes().all(|b| b.is_ascii_alphabetic())) {
            need("", "currency", true, "Which currency do you charge in?");
        }
        if !lists("country") && !(d.country.len() == 2 && d.country.bytes().all(|b| b.is_ascii_alphabetic())) {
            need("", "country", true, "Which country are you in?");
        }
    }
    if selling && !["once", "monthly", "yearly"].contains(&d.cadence.as_str()) {
        need("", "cadence", true, "How often are memberships billed? The files do not say.");
    }
    if owing && d.balance_means.is_none() {
        need("", "balance_means", true, "Does a balance of 50.00 mean the member owes you, or that they have credit?");
    }
    // Each table is asked about its dates once.
    let mut seen = HashSet::new();
    needs.retain(|n| seen.insert((n.table.clone(), n.field.clone())));
    unknown.sort_by(|a, b| a.field.cmp(&b.field).then(b.rows.cmp(&a.rows)));
    Review { needs, unknown, examples: examples(sketches, recipe, today) }
}

fn needs_has(_: &str, sketch: &Sketch, t: &TableRecipe) -> bool {
    // Another date column of the same file may prove the order for all of them.
    sketch.columns.iter().any(|c| c.dates.is_some() && t.columns.get(&c.heading).and_then(|f| field(t.subject, f)).is_some_and(|f| f.kind == FieldKind::Date))
}

fn examples(sketches: &[Sketch], recipe: &Recipe, today: NaiveDate) -> Vec<Example> {
    let tables: Vec<Table> = sketches
        .iter()
        .map(|s| Table {
            name: s.name.clone(),
            headings: s.columns.iter().map(|c| c.heading.clone()).collect(),
            rows: s.head.iter().enumerate().map(|(n, r)| (n as u64, r.clone())).collect(),
        })
        .collect();
    let made = convert(&tables, recipe, today);
    let rows = |file: &str| -> Vec<HashMap<String, String>> {
        made.folder
            .get(&format!("{file}.csv"))
            .map(|b| csv::Reader::from_reader(b.as_slice()).deserialize().filter_map(Result::ok).collect())
            .unwrap_or_default()
    };
    let (contacts, memberships, covered, plans, clubs, balances) =
        (rows("contacts"), rows("memberships"), rows("membership_people"), rows("plans"), rows("clubs"), rows("balances"));
    let ways = rows("payment_methods");
    let (families, homes, ties) = (rows("household_members"), rows("households"), rows("relationships"));
    let people = rows("people");
    let name_of = |all: &[HashMap<String, String>], id: &str| all.iter().find(|r| r["id"] == id).map_or_else(|| id.to_string(), |r| r["name"].clone());
    let person_of = |id: &str| people.iter().find(|r| r["id"] == id).map_or_else(|| id.to_string(), |p| format!("{} {}", p["first_name"], p["last_name"]));
    let numbered = recipe.tables.iter().any(|t| t.subject == Subject::People && t.columns.values().any(|f| f == "person_id"));
    let mut out: Vec<Example> = people
        .iter()
        .map(|p| {
            let id = &p["id"];
            let mut details: Vec<Detail> = Vec::new();
            let mut say = |label: &str, value: String| {
                if !value.is_empty() {
                    details.push(Detail { label: label.into(), value });
                }
            };
            // One made up from a name would only puzzle people.
            if numbered {
                say("Member number", id.clone());
            }
            say("Birth date", p["birth_date"].clone());
            say("Joined", p["joined_on"].clone());
            say("Club", if p["home_club_id"].is_empty() { String::new() } else { name_of(&clubs, &p["home_club_id"]) });
            for c in contacts.iter().filter(|c| c["person_id"] == *id) {
                match c["kind"].as_str() {
                    "email" => say("Email", c["value"].clone()),
                    "phone" => say("Phone", c["value"].clone()),
                    _ => say(
                        "Address",
                        ["line1", "line2", "city", "region", "postal_code"]
                            .iter()
                            .map(|k| c[*k].as_str())
                            .filter(|v| !v.is_empty())
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                }
            }
            for f in families.iter().filter(|f| f["person_id"] == *id) {
                say("Family", name_of(&homes, &f["household_id"]));
            }
            for t in ties.iter().filter(|t| t["to_person_id"] == *id) {
                say("Parent", person_of(&t["from_person_id"]));
            }
            for m in memberships.iter().filter(|m| covered.iter().any(|c| c["membership_id"] == m["id"] && c["person_id"] == *id)) {
                say("Membership", name_of(&plans, &m["plan_id"]));
                say("Status", choices("state").iter().find(|c| c.0 == m["state"]).map_or_else(|| m["state"].clone(), |c| c.1.to_string()));
                say("From", m["starts_on"].clone());
                say("To", m["ends_on"].clone());
                say("Paid through", m["billed_through"].clone());
                say("Price", format!("{} {}", m["amount"], m["currency"]).trim().to_string());
            }
            for w in ways.iter().filter(|w| w["payer_person_id"] == *id) {
                say("Pays with", if w["label"].is_empty() { w["kind"].clone() } else { w["label"].clone() });
            }
            for b in balances.iter().filter(|b| b["person_id"] == *id) {
                match b["amount"].strip_prefix('-') {
                    Some(credit) => say("In credit", format!("{credit} {}", b["currency"])),
                    None => say("Owes", format!("{} {}", b["amount"], b["currency"])),
                }
            }
            Example { name: person_of(id), details }
        })
        .collect();
    // The fullest ones show the most.
    out.sort_by_key(|e| std::cmp::Reverse(e.details.len()));
    out.truncate(5);
    out
}
