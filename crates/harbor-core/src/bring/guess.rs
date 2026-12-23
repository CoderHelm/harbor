//! The first recipe: what each file and column most likely is.
//! A heading counts only when the values under it fit, so "State" holding "NY" is never a status.

use std::collections::BTreeMap;

use super::convert::{money, read_date, read_expiry};
use super::fields::{common, plain};
use super::read::{Sketch, SketchColumn};
use super::{DateOrder, Defaults, Field, FieldKind, Recipe, SUBJECTS, Subject, SubjectSpec, TableRecipe, fields};
use crate::check;
use crate::shares::billed::NEVER;

type Columns = BTreeMap<String, String>;

pub fn guess(tables: &[Sketch]) -> Recipe {
    let mut out: Vec<TableRecipe> = tables
        .iter()
        .map(|t| {
            let best = SUBJECTS
                .iter()
                .filter_map(|s| {
                    let columns = assign(t, s.subject);
                    score(t, s, &columns).map(|n| (n, s.subject, columns))
                })
                .max_by_key(|b| b.0);
            let (subject, columns) = best.map_or((Subject::Ignore, Columns::new()), |b| (b.1, b.2));
            TableRecipe { name: t.name.clone(), subject, columns, dates: DateOrder::default() }
        })
        .collect();
    // A lone list of memberships with names on it is also the list of people.
    if !out.iter().any(|t| t.subject == Subject::People)
        && let Some(n) = out.iter().position(|t| t.subject == Subject::Memberships && named(&assign(&tables[index(tables, &t.name)], Subject::People)))
    {
        out[n].subject = Subject::People;
        out[n].columns = assign(&tables[index(tables, &out[n].name)], Subject::People);
    }
    let currency = currency(tables);
    // Where the values do not say, dates are read the way the currency's country writes them.
    let usual = if matches!(currency.as_str(), "" | "USD") { DateOrder::MonthFirst } else { DateOrder::DayFirst };
    for (t, sketch) in out.iter_mut().zip(tables) {
        let dated = |c: &&SketchColumn| t.columns.get(&c.heading).and_then(|f| super::field(t.subject, f)).is_some_and(|f| f.kind == FieldKind::Date);
        t.dates = sketch.columns.iter().filter(dated).find_map(|c| c.dates).unwrap_or(usual);
    }
    Recipe { source: "old-system".into(), defaults: Defaults { currency, ..Default::default() }, tables: out, values: BTreeMap::new() }
}

fn index(tables: &[Sketch], name: &str) -> usize {
    tables.iter().position(|t| t.name == name).unwrap_or_default()
}

fn named(columns: &Columns) -> bool {
    let has = |f: &str| columns.values().any(|v| v == f);
    has("full_name") || (has("first_name") && has("last_name"))
}

/// How well a table fits a subject. None when what the subject needs is not there.
fn score(table: &Sketch, spec: &SubjectSpec, columns: &Columns) -> Option<usize> {
    let has = |f: &str| columns.values().any(|v| v == f);
    let name = plain(table.name.rsplit_once('.').map_or(table.name.as_str(), |n| n.0));
    // For a sheet, its own name counts as well as the file's.
    let sheet = plain(table.name.rsplit_once(", ").map_or("", |n| n.1));
    let called = name.split(' ').chain(sheet.split(' ')).any(|w| spec.words.contains(&w));
    let person = has("person_id") || has("email");
    let base = match spec.subject {
        Subject::People if named(columns) => 50,
        Subject::Memberships if has("plan") && person => 40,
        Subject::Plans if has("name") && (called || has("cadence") || has("commitment_months")) => 20,
        Subject::Clubs if has("name") && (called || has("time_zone")) => 20,
        Subject::Companies if has("name") && called => 20,
        // An amount and a payer are on many lists, so the file has to be called so too.
        Subject::Payers
            if called && has("membership_id") && (person || has("company_id") || has("company")) && (has("pays") || has("amount") || has("percent")) =>
        {
            45
        }
        Subject::Balances if has("balance") && person => 25,
        Subject::Notes if has("body") && person => 25,
        Subject::PaymentMethods if (has("token_ref") || has("payer_ref")) && person && !has_name(columns) => 60,
        Subject::Payments if has("amount") && has("paid_on") && person && (called || has("payment_ref")) => 45,
        Subject::Invoices if has("amount") && has("issued_on") && person && called => 45,
        Subject::PriceChanges if has("membership_id") && has("price") && has("starts_on") && called => 35,
        Subject::Freezes if has("membership_id") && has("starts_on") && called => 35,
        _ => return None,
    };
    Some(base + columns.len() * 5 + if called { 40 } else { 0 })
}

fn has_name(columns: &Columns) -> bool {
    columns.values().any(|v| v == "first_name" || v == "plan")
}

fn assign(table: &Sketch, subject: Subject) -> Columns {
    let mut found: Vec<(usize, usize, &str, &'static Field)> = Vec::new();
    for (n, field) in fields(subject).into_iter().enumerate() {
        for (c, column) in table.columns.iter().enumerate() {
            let points = likeness(&plain(&column.heading), field);
            if points > 0 && fits(table, c, field) {
                found.push((points, n, &column.heading, field));
            }
        }
    }
    // An address is known by its look, whatever its column is called.
    if let Some((n, email)) = fields(subject).into_iter().enumerate().find(|(_, f)| f.name == "email") {
        for (c, column) in table.columns.iter().enumerate() {
            let filled = table.head.iter().filter(|r| !r[c].is_empty()).count();
            let good = table.head.iter().filter(|r| check::email(&r[c]).is_some()).count();
            if filled > 2 && good * 10 >= filled * 9 && !someone_else(&plain(&column.heading)) {
                found.push((10, n, &column.heading, email));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out = Columns::new();
    for (_, _, heading, field) in found {
        if !out.contains_key(heading) && !out.values().any(|f| f == field.name) {
            out.insert(heading.into(), field.name.into());
        }
    }
    let at = |out: &Columns, f: &str| out.iter().find(|c| c.1 == f).map(|c| c.0.clone());
    if at(&out, "first_name").is_some() && at(&out, "last_name").is_some() {
        out.retain(|_, f| f != "full_name");
    }
    // With no membership on the row, a status is the person's.
    if subject == Subject::People
        && at(&out, "plan").is_none()
        && at(&out, "status").is_none()
        && let Some(heading) = at(&out, "state")
    {
        out.insert(heading, "status".into());
    }
    out
}

/// Somebody else's details are never taken for the member's own.
fn someone_else(heading: &str) -> bool {
    heading.split(' ').any(|w| ["emergency", "parent", "guardian", "spouse", "employer", "referred", "staff"].contains(&w))
}

fn likeness(heading: &str, field: &Field) -> usize {
    if let Some(n) = field.words.iter().position(|w| *w == heading) {
        return 100 - n.min(40);
    }
    if someone_else(heading) {
        return 0;
    }
    let words: Vec<&str> = heading.split(' ').collect();
    // The same thing in other words, such as "Acct Bal" for "account balance".
    let theirs = common(heading);
    if let Some(n) = field.words.iter().position(|w| common(w) == theirs) {
        return 85 - n.min(30);
    }
    let all = |w: &&&str| w.contains(' ') && w.split(' ').all(|p| words.contains(&p));
    if field.words.iter().any(|w| all(&w)) { 40 } else { 0 }
}

fn fits(table: &Sketch, column: usize, field: &Field) -> bool {
    let values: Vec<&str> = table.head.iter().map(|r| r[column].as_str()).filter(|v| !v.is_empty() && *v != "hidden").collect();
    if values.is_empty() {
        return true;
    }
    let good = |v: &&&str| match field.kind {
        FieldKind::Date if field.name == "expires_on" => read_expiry(v, DateOrder::MonthFirst).is_some(),
        FieldKind::Date => read_date(v, DateOrder::MonthFirst).is_some() || read_date(v, DateOrder::DayFirst).is_some() || v.eq_ignore_ascii_case(NEVER),
        FieldKind::Money => money(v).is_some(),
        FieldKind::Email => check::email(v).is_some(),
        FieldKind::Phone => check::phone(v).is_some(),
        FieldKind::Choice => super::convert::word(field.name, v).is_some(),
        FieldKind::Text => true,
    };
    let share = if field.kind == FieldKind::Choice { 4 } else { 2 };
    values.iter().filter(good).count() * share >= values.len()
}

fn currency(tables: &[Sketch]) -> String {
    let all = || tables.iter().flat_map(|t| t.head.iter().flatten());
    let found = [('€', "EUR"), ('£', "GBP"), ('$', "USD")].into_iter().find(|(sign, _)| all().any(|v| v.starts_with(*sign) || v.ends_with(*sign)));
    found.map_or_else(String::new, |f| f.1.into())
}

/// Uses what a person settled last time for files of the same shape.
pub fn reuse(old: &Recipe, mut new: Recipe, tables: &[Sketch]) -> Option<Recipe> {
    let stem = |name: &str| plain(name).split(' ').filter(|w| !w.bytes().any(|b| b.is_ascii_digit())).collect::<Vec<_>>().join(" ");
    let mut any = false;
    for (t, sketch) in new.tables.iter_mut().zip(tables) {
        let same = |o: &&TableRecipe| stem(&o.name) == stem(&t.name) && o.columns.keys().all(|c| sketch.columns.iter().any(|s| s.heading == *c));
        if let Some(o) = old.tables.iter().find(same) {
            (t.subject, t.columns, t.dates) = (o.subject, o.columns.clone(), o.dates);
            any |= t.subject != Subject::Ignore;
        }
    }
    any.then(|| Recipe { source: old.source.clone(), defaults: old.defaults.clone(), values: old.values.clone(), ..new })
}
