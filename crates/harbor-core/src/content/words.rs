//! Values and changes as a person would say them.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{Field, FieldType, Kind, Values, rich, shown};
use crate::money;

/// What ids are called: records, clubs and images.
pub type Names = HashMap<Uuid, String>;

/// One field that is not the same as before. Dates read like 2030-01-31 and money like 129.00 USD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = ContentChange)]
pub struct Change {
    pub field: String,
    pub label: String,
    /// Missing when there was nothing before.
    pub before: Option<String>,
    /// Missing when it was taken out.
    pub after: Option<String>,
    /// Whether it is running text, best shown with its changed words marked.
    pub long: bool,
}

/// A value in words. Nothing for an empty one.
pub fn say(field: &Field, value: Option<&Value>, names: &Names) -> Option<String> {
    let Some(value) = value else {
        // Leaving clubs out is a choice in itself.
        return (field.kind == FieldType::Clubs).then(|| "Every club".into());
    };
    let choice = |v: &Value| v.as_str().map(|v| field.options.iter().find(|o| o.value == v).map_or(v, |o| o.label.as_str()).to_string());
    let name = |v: &Value| v.as_str().and_then(|v| v.parse::<Uuid>().ok()).map(|id| names.get(&id).cloned().unwrap_or_else(|| "something removed".into()));
    let list = |f: &dyn Fn(&Value) -> Option<String>| value.as_array().map(|all| all.iter().filter_map(f).collect::<Vec<_>>().join(", "));
    match field.kind {
        FieldType::Text | FieldType::LongText | FieldType::Date | FieldType::Time => value.as_str().map(Into::into),
        FieldType::Slug => value.as_str().map(|path| format!("/{path}")),
        FieldType::Rich => Some(rich::plain(value)),
        FieldType::Number => value.as_i64().map(|n| match field.unit.as_deref() {
            Some(unit) if n == 1 => format!("1 {}", unit.strip_suffix('s').unwrap_or(unit)),
            Some(unit) => format!("{n} {unit}"),
            None => n.to_string(),
        }),
        FieldType::Percent => value.as_i64().map(|n| format!("{n}%")),
        FieldType::Money => {
            let currency = value["currency"].as_str()?;
            Some(format!("{} {currency}", money::format(value["amount_minor"].as_i64()?, currency)))
        }
        FieldType::YesNo => value.as_bool().map(|b| if b { "Yes" } else { "No" }.into()),
        FieldType::Choice => choice(value),
        FieldType::Choices => list(&choice),
        FieldType::Words => list(&|v| v.as_str().map(Into::into)),
        FieldType::Link | FieldType::Image => name(value),
        FieldType::Links | FieldType::Clubs | FieldType::Images => list(&name),
        FieldType::Lines => Some(
            value
                .as_array()?
                .iter()
                .filter_map(Value::as_object)
                .map(|row| {
                    let says = |f: &Field| {
                        let text = say(f, Some(row.get(&f.name)?), names)?;
                        // A number or a yes means nothing without its label.
                        Some(if matches!(f.kind, FieldType::Number | FieldType::YesNo) { format!("{} {}", f.label, text.to_lowercase()) } else { text })
                    };
                    field.fields.iter().filter(|f| shown(f, row)).filter_map(says).collect::<Vec<_>>().join(", ")
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

/// What differs, field by field, in the order of the form.
pub fn changes(kind: &Kind, before: Option<&Values>, after: &Values, names: &Names) -> Vec<Change> {
    let none = Values::new();
    let old = before.unwrap_or(&none);
    let pick = |f: &Field, v: &Values| v.get(&f.name).filter(|_| shown(f, v)).cloned();
    kind.fields
        .iter()
        .filter_map(|f| {
            let (a, b) = (pick(f, old), pick(f, after));
            if a == b {
                return None;
            }
            let long = matches!(f.kind, FieldType::Rich | FieldType::LongText | FieldType::Lines);
            let was = if before.is_some() { say(f, a.as_ref(), names) } else { None };
            Some(Change { field: f.name.clone(), label: f.label.clone(), before: was, after: say(f, b.as_ref(), names), long })
        })
        .collect()
}
