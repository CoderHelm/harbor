use std::collections::BTreeSet;

use chrono::{NaiveDate, NaiveTime};
use serde_json::{Value, json};
use uuid::Uuid;

use super::rich::{self, Block};
use super::{Field, FieldType, Kind, Values, Wrong};

const TEXT: usize = 200;
const LONG_TEXT: usize = 5_000;
const MOST: usize = 200;

/// The values with every one of the right type, trimmed, and empty ones left out.
/// Fails on the first value that is not what its field holds.
pub fn shape(kind: &Kind, values: &Values) -> Result<Values, Wrong> {
    fields(&kind.fields, values, "")
}

fn fields(known: &[Field], values: &Values, at: &str) -> Result<Values, Wrong> {
    let mut out = Values::new();
    for (name, value) in values {
        let path = format!("{at}{name}");
        let Some(field) = known.iter().find(|f| f.name == *name) else {
            return Err(Wrong { field: path, message: "There is no such field.".into() });
        };
        if let Some(value) = one(field, value, &path)? {
            out.insert(name.clone(), value);
        }
    }
    Ok(out)
}

/// One value put in order, or nothing when it is empty.
fn one(field: &Field, value: &Value, path: &str) -> Result<Option<Value>, Wrong> {
    let wrong = |message: &str| Wrong { field: path.to_string(), message: message.into() };
    if value.is_null() {
        return Ok(None);
    }
    let text = || value.as_str().map(str::trim).ok_or_else(|| wrong("This is not text."));
    let short = |longest: usize| {
        let t = text()?;
        if t.chars().count() > longest {
            return Err(wrong(&format!("This is longer than {longest} characters.")));
        }
        Ok((!t.is_empty()).then(|| json!(t)))
    };
    let list = || {
        let all = value.as_array().ok_or_else(|| wrong("This is not a list."))?;
        if all.len() > MOST {
            return Err(wrong(&format!("This has more than {MOST} entries.")));
        }
        Ok(all)
    };
    let known = |v: &str| field.options.iter().any(|o| o.value == v);
    let id = |v: &Value| v.as_str().and_then(|v| v.parse::<Uuid>().ok()).ok_or_else(|| wrong("This does not point at anything."));
    // Order says nothing in a list of ids, and one is never in it twice.
    let several = || -> Result<Option<Value>, Wrong> {
        let mut out: Vec<Uuid> = Vec::new();
        for v in list()? {
            let v = id(v)?;
            if !out.contains(&v) {
                out.push(v);
            }
        }
        Ok((!out.is_empty()).then(|| json!(out)))
    };
    match field.kind {
        FieldType::Text | FieldType::Slug => short(TEXT),
        FieldType::LongText => short(LONG_TEXT),
        FieldType::Rich => {
            let blocks: Vec<Block> = serde_json::from_value(value.clone()).map_err(|_| wrong("This text could not be read."))?;
            let blocks = rich::tidy(blocks).map_err(|m| wrong(&m))?;
            Ok(if blocks.is_empty() { None } else { Some(json!(blocks)) })
        }
        FieldType::Number | FieldType::Percent => value.as_i64().map(|n| Some(json!(n))).ok_or_else(|| wrong("This is not a whole number.")),
        FieldType::Money => {
            let (amount, currency) = (value["amount_minor"].as_i64(), value["currency"].as_str());
            match (amount, currency) {
                (Some(a), Some(c)) if c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()) => Ok(Some(json!({ "amount_minor": a, "currency": c }))),
                _ => Err(wrong("This is not an amount with a currency.")),
            }
        }
        FieldType::Date => match text()? {
            "" => Ok(None),
            t => t.parse::<NaiveDate>().map(|d| Some(json!(d))).map_err(|_| wrong("This is not a date like 2030-01-31.")),
        },
        FieldType::Time => match text()? {
            "" => Ok(None),
            t => NaiveTime::parse_from_str(t, "%H:%M").map(|t| Some(json!(t.format("%H:%M").to_string()))).map_err(|_| wrong("This is not a time like 18:30.")),
        },
        FieldType::Choice => match text()? {
            "" => Ok(None),
            t if known(t) => Ok(Some(json!(t))),
            _ => Err(wrong(choose(field))),
        },
        FieldType::Choices => {
            let chosen: BTreeSet<&str> = list()?.iter().filter_map(Value::as_str).collect();
            if let Some(odd) = chosen.iter().find(|c| !known(c)) {
                return Err(wrong(&format!("{odd} is not one of the choices.")));
            }
            // Kept in the order of the choices, so the same choice always reads the same.
            let kept: Vec<&str> = field.options.iter().map(|o| o.value.as_str()).filter(|o| chosen.contains(o)).collect();
            Ok((!kept.is_empty()).then(|| json!(kept)))
        }
        FieldType::YesNo => value.as_bool().map(|b| Some(json!(b))).ok_or_else(|| wrong("This is not a yes or a no.")),
        FieldType::Words => {
            let mut out: Vec<&str> = Vec::new();
            for w in list()? {
                let w = w.as_str().map(str::trim).ok_or_else(|| wrong("This is not text."))?;
                if w.chars().count() > TEXT {
                    return Err(wrong(&format!("An entry is longer than {TEXT} characters.")));
                }
                if !w.is_empty() && !out.contains(&w) {
                    out.push(w);
                }
            }
            Ok((!out.is_empty()).then(|| json!(out)))
        }
        FieldType::Link | FieldType::Image => match value.as_str() {
            Some("") => Ok(None),
            _ => Ok(Some(json!(id(value)?))),
        },
        FieldType::Links | FieldType::Clubs | FieldType::Images => several(),
        FieldType::Lines => {
            let mut out = Vec::new();
            for (n, row) in list()?.iter().enumerate() {
                let row = row.as_object().ok_or_else(|| wrong("This is not a row."))?;
                // An empty row is kept: somebody has just added it.
                out.push(Value::Object(fields(&field.fields, row, &format!("{path}.{n}."))?));
            }
            Ok((!out.is_empty()).then_some(Value::Array(out)))
        }
    }
}

/// Whether a field counts, given what the others say.
pub fn shown(field: &Field, values: &Values) -> bool {
    field.show_when.as_ref().is_none_or(|w| match values.get(&w.field) {
        Some(Value::String(s)) => w.is.contains(s),
        Some(Value::Bool(b)) => w.is.iter().any(|i| i == if *b { "yes" } else { "no" }),
        _ => false,
    })
}

/// Everything about these values alone that has to be put right before they can be published.
/// Expects values that went through [`shape()`].
pub fn problems(kind: &Kind, values: &Values) -> Vec<Wrong> {
    let mut out = Vec::new();
    look(&kind.fields, values, "", &mut out);
    let date = |name: &str| values.get(name).and_then(Value::as_str).and_then(|d| d.parse::<NaiveDate>().ok());
    if let (Some(from), Some(to)) = (date("starts_on"), date("ends_on"))
        && to < from
    {
        out.push(Wrong { field: "ends_on".into(), message: "This is before the first day.".into() });
    }
    for (low, high) in [("min_age", "max_age"), ("member_months_min", "member_months_max"), ("min_days", "max_days")] {
        if let (Some(a), Some(b)) = (values.get(low).and_then(Value::as_i64), values.get(high).and_then(Value::as_i64))
            && b < a
        {
            out.push(Wrong { field: high.into(), message: "This is less than the lowest one.".into() });
        }
    }
    out
}

fn choose(field: &Field) -> &'static str {
    match field.options_from.as_deref() {
        Some("income_accounts") => "Choose an account.",
        Some(_) => "Choose how it is taxed.",
        None => "This is not one of the choices.",
    }
}

fn look(known: &[Field], values: &Values, at: &str, out: &mut Vec<Wrong>) {
    for f in known.iter().filter(|f| shown(f, values)) {
        let field = format!("{at}{}", f.name);
        let Some(value) = values.get(&f.name) else {
            if f.required {
                out.push(Wrong { field, message: "This is needed.".into() });
            }
            continue;
        };
        let mut say = |message: String| out.push(Wrong { field: field.clone(), message });
        let number = match f.kind {
            FieldType::Money => value["amount_minor"].as_i64(),
            _ => value.as_i64(),
        };
        if let Some(n) = number {
            let (min, max) = match f.kind {
                FieldType::Money => (Some(f.min.unwrap_or(0)), f.max),
                FieldType::Percent => (Some(f.min.unwrap_or(0)), Some(f.max.unwrap_or(100))),
                _ => (f.min, f.max),
            };
            match (min, max) {
                (Some(a), _) if n < a && f.kind == FieldType::Money && a == 0 => say("An amount cannot be below zero.".into()),
                (Some(a), Some(b)) if n < a || n > b => say(format!("This has to be between {a} and {b}.")),
                (Some(a), _) if n < a => say(format!("This has to be {a} or more.")),
                (_, Some(b)) if n > b => say(format!("This has to be {b} or less.")),
                _ => {}
            }
        }
        match f.kind {
            // What was written before there was a list to choose from.
            FieldType::Choice if f.options_from.is_some() && !f.options.iter().any(|o| Some(o.value.as_str()) == value.as_str()) => say(choose(f).into()),
            FieldType::Slug if !value.as_str().is_some_and(slug) => {
                say("Use small letters, numbers and single hyphens, such as opening-hours.".into());
            }
            FieldType::Rich | FieldType::Text | FieldType::LongText if !f.fill.is_empty() => {
                let text = if f.kind == FieldType::Rich { rich::plain(value) } else { value.as_str().unwrap_or_default().to_string() };
                for odd in blanks(&text).into_iter().filter(|b| !f.fill.iter().any(|o| o.value == *b)) {
                    say(format!("Harbor does not know what to put for {{{odd}}}."));
                }
            }
            FieldType::Lines => {
                for (n, row) in value.as_array().into_iter().flatten().enumerate() {
                    if let Some(row) = row.as_object() {
                        look(&f.fields, row, &format!("{field}.{n}."), out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn slug(text: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    text.split('/').all(|s| s.split('-').all(part))
}

/// The words in single braces.
fn blanks(text: &str) -> Vec<&str> {
    text.split('{').skip(1).filter_map(|t| t.split_once('}').map(|(b, _)| b)).collect()
}

/// A text with the words in braces filled in.
pub fn fills(text: &str, with: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let Some((word, more)) = after.split_once('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        match with(word) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&format!("{{{word}}}")),
        }
        rest = more;
    }
    out.push_str(rest);
    out
}

/// Every record these values point at, with the field and the kinds it may be.
pub fn links<'a>(kind: &'a Kind, values: &Values) -> Vec<(String, &'a [String], Uuid)> {
    let mut out = Vec::new();
    each(&kind.fields, values, "", &mut |path, f, value| {
        if matches!(f.kind, FieldType::Link | FieldType::Links) {
            out.extend(found(value).into_iter().map(|id| (path.to_string(), f.to.as_slice(), id)));
        }
    });
    out
}

/// Every image these values show, with the field.
pub fn pictures(kind: &Kind, values: &Values) -> Vec<(String, Uuid)> {
    let mut out = Vec::new();
    each(&kind.fields, values, "", &mut |path, f, value| match f.kind {
        FieldType::Image | FieldType::Images => out.extend(found(value).into_iter().map(|id| (path.to_string(), id))),
        FieldType::Rich => out.extend(rich::pictures(value).into_iter().map(|id| (path.to_string(), id))),
        _ => {}
    });
    out
}

fn found(value: &Value) -> Vec<Uuid> {
    match value {
        Value::Array(all) => all.iter().filter_map(|v| v.as_str()?.parse().ok()).collect(),
        Value::String(one) => one.parse().into_iter().collect(),
        _ => Vec::new(),
    }
}

fn each<'a>(known: &'a [Field], values: &Values, at: &str, take: &mut dyn FnMut(&str, &'a Field, &Value)) {
    for f in known.iter().filter(|f| shown(f, values)) {
        let Some(value) = values.get(&f.name) else { continue };
        let path = format!("{at}{}", f.name);
        take(&path, f, value);
        for (n, row) in value.as_array().into_iter().flatten().enumerate() {
            if let (FieldType::Lines, Some(row)) = (f.kind, row.as_object()) {
                each(&f.fields, row, &format!("{path}.{n}."), take);
            }
        }
    }
}
