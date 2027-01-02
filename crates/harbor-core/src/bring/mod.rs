//! Bringing in files as another system wrote them.
//!
//! Any spreadsheet is read into a [`Table`]. A [`Recipe`] says what each table and column is.
//! [`guess()`] writes the first recipe, a person corrects it, and [`convert()`] turns the tables
//! into a folder in Harbor's own format, which is then checked and loaded like any other.
//! Nothing is filled in quietly: what the files do not say is asked, or refused with a reason.

mod bank;
mod convert;
mod fields;
mod guess;
mod own;
mod read;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use bank::{bank_column, bank_numbers};
pub use convert::{Converted, Example, Need, Review, Skipped, Unknown, convert, review};
pub use fields::{Field, FieldKind, SUBJECTS, Subject, SubjectSpec, choices, field, fields};
pub use guess::{guess, reuse};
pub use own::own;
pub use read::{Sketch, SketchColumn, Table, read, sketch};

/// A recipe kept beside the files, for a move that runs by itself.
pub const RECIPE_FILE: &str = "mapping.json";

/// The order a date such as 03/04/2030 is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateOrder {
    #[default]
    MonthFirst,
    DayFirst,
}

/// What a positive number in a balance column means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BalanceMeans {
    Owed,
    Credit,
}

/// What the files do not say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, utoipa::ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Defaults {
    /// The club of rows that name none.
    pub club: String,
    pub time_zone: String,
    pub currency: String,
    pub country: String,
    /// How often memberships are billed.
    pub cadence: String,
    pub balance_means: Option<BalanceMeans>,
    /// Who holds the stored cards and bank accounts.
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TableRecipe {
    pub name: String,
    pub subject: Subject,
    /// What each of their columns is, by its heading. A column left out is not brought over.
    #[serde(default)]
    pub columns: BTreeMap<String, String>,
    #[serde(default)]
    pub dates: DateOrder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// A short name for the old system. Use the same one every time.
    pub source: String,
    #[serde(default)]
    pub defaults: Defaults,
    pub tables: Vec<TableRecipe>,
    /// Their words for ours, by field: `{"state": {"paused": "frozen"}}`. `skip` leaves the row out.
    #[serde(default)]
    pub values: BTreeMap<String, BTreeMap<String, String>>,
}

/// The word that leaves a row out.
pub const SKIP: &str = "skip";

#[cfg(test)]
mod tests;
