//! What a club sells, the rules for selling it, and what it says.
//!
//! A [`Kind`] is a row in the database and not code: it lists typed fields. The form, the checks,
//! the API and the words in the history all come from that list, so a new field or a new kind
//! needs no new screen.
//!
//! [`shape()`] refuses a value of the wrong type. [`problems()`] says what still has to be put
//! right before publishing, so a half finished draft can be kept.

mod check;
mod rich;
mod words;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

pub use check::{fills, links, pictures, problems, shape, shown};
pub use rich::{Block, Span, Text, html, plain};
pub use words::{Change, Names, changes, say};

/// The values of one record, by field name. A field with nothing in it is left out.
pub type Values = Map<String, Value>;

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = ContentKind)]
pub struct Kind {
    pub code: String,
    /// One of them, such as "Plan".
    pub name: String,
    pub plural: String,
    pub about: String,
    /// The part of the content area it is listed under.
    pub section: String,
    /// Whether a second person has to approve a change before it can go out.
    pub needs_review: bool,
    /// Whether the published record is answered to a club's website and apps.
    pub public: bool,
    /// The field a record is called by.
    pub title_from: String,
    /// The fields that tell one record from the next in a list.
    pub summary_from: Vec<String>,
    /// Whether it can be sold, so it needs a price, a revenue account and a tax category.
    pub sold: bool,
    /// It is written somewhere else now. What is here can be read and no longer changed.
    #[serde(default)]
    pub ended: bool,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ContentFieldType)]
pub enum FieldType {
    Text,
    LongText,
    /// Headings, paragraphs, lists and images, stored as blocks and never as HTML.
    Rich,
    Number,
    Percent,
    /// `{"amount_minor": 12900, "currency": "USD"}`
    Money,
    Date,
    /// `HH:MM`
    Time,
    Choice,
    Choices,
    YesNo,
    /// Short texts, such as tags.
    Words,
    /// The id of another record.
    Link,
    Links,
    /// Ids of clubs. None is every club.
    Clubs,
    /// The id of an image in the library.
    Image,
    Images,
    /// Rows with fields of their own.
    Lines,
    /// The end of a web address.
    Slug,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = ContentPick)]
pub struct Pick {
    pub value: String,
    pub label: String,
}

/// Shown only while another field has one of these values.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = ContentShowWhen)]
pub struct ShowWhen {
    pub field: String,
    pub is: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = ContentField)]
pub struct Field {
    pub name: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// The heading it is shown under in the form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// The word after a number, such as "days".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Pick>,
    /// The list of the organization that the options are, `income_accounts` or `tax_categories`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_from: Option<String>,
    /// The kinds a link may point at.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    /// Words like {member_name} that are filled in for each person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fill: Vec<Pick>,
    /// For staff only, so left out of public answers.
    #[serde(default)]
    pub private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_when: Option<ShowWhen>,
    /// What a new record starts with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    pub start: Option<Value>,
    /// The fields of a row, for `lines`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(no_recursion)]
    pub fields: Vec<Field>,
}

/// Something to put right, and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = ContentWrong)]
pub struct Wrong {
    /// The field, or a row's field such as `steps.0.after_days`.
    pub field: String,
    pub message: String,
}

impl Kind {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// What a new record starts with.
    pub fn start(&self) -> Values {
        self.fields.iter().filter_map(|f| f.start.clone().map(|v| (f.name.clone(), v))).collect()
    }

    /// The values a club's website may see.
    pub fn public_values(&self, values: &Values) -> Values {
        values.iter().filter(|(k, _)| self.field(k).is_some_and(|f| !f.private)).map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}

/// The clubs a record is for. Empty is every club.
pub fn clubs(values: &Values) -> Vec<Uuid> {
    ids(values, "clubs")
}

/// The ids in a link, a list of links or a list of clubs.
pub fn ids(values: &Values, field: &str) -> Vec<Uuid> {
    match values.get(field) {
        Some(Value::Array(all)) => all.iter().filter_map(|v| v.as_str()?.parse().ok()).collect(),
        Some(Value::String(one)) => one.parse().into_iter().collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
