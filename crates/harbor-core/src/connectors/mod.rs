//! Reading the app a club uses today, over the web. A connector turns what the app gives into the import
//! format and writes nothing anywhere. Nothing here opens a connection.

mod described;
mod gather;
pub mod proof;

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

pub use described::Described;
pub use gather::{Gathered, NOT_GIVEN};

/// An invented app, to try the whole way with.
pub const PRETEND: &str = include_str!("pretend/harbour-cloud.toml");
/// What the invented app answers.
pub const PRETEND_ANSWERS: &str = include_str!("pretend/answers.json");

pub type Later<'a, T> = Pin<Box<dyn Future<Output = Result<T, Stop>> + Send + 'a>>;

/// What a club typed in besides the key. Nothing here is secret.
pub type Settings = BTreeMap<String, String>;

/// Why a read stopped. Each says what to do, and nothing of the read is taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Stop {
    #[error("The app did not accept the key. Make a new one there and type it in again.")]
    Key,
    #[error("The key has no right to read {0}. Give it that right in the app.")]
    NoRight(String),
    #[error("The app asked Harbor to slow down again and again. Harbor tries again at the next read.")]
    TooMany,
    #[error("The app could not answer for {at}. {why}")]
    Broke { at: String, why: String },
    #[error("{at}: {why}")]
    Shape { at: String, why: String },
    #[error("{file}: the app wrote \"{word}\" for {column}, and this connector does not know what that means.")]
    Word { file: String, column: String, word: String },
    #[error("The data changed again and again while Harbor read it. Try at a quieter time.")]
    Moving,
    #[error("{why}")]
    Setting { name: String, why: String },
    #[error("There is no {0} in the app.")]
    NotThere(String),
    #[error("This connector tried to read {0}, which is not in its list. Harbor did not call it.")]
    NotListed(String),
}

impl Stop {
    pub fn shape(at: impl Into<String>, why: impl Into<String>) -> Self {
        Self::Shape { at: at.into(), why: why.into() }
    }

    /// Trying again by itself would not help, and could lock the account there.
    pub fn needs_a_person(&self) -> bool {
        matches!(self, Self::Key | Self::NoRight(_) | Self::Setting { .. })
    }
}

/// How the app is told who asks. The key itself is only ever added by [`Wire`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "way", rename_all = "snake_case")]
pub enum SignIn {
    /// `Authorization: Bearer <key>`
    Bearer,
    /// The key in a header of its own.
    Header { header: String },
    /// A user from the settings, and the key as the password.
    Basic { user: String },
    /// The key and an id from the settings are changed for a token that is good for a while.
    Exchange { path: String, id: String },
}

/// Something the club types in besides the key.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ConnectorAsks)]
pub struct Asks {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub hint: String,
    pub kind: AsksFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ConnectorAsksFor)]
pub enum AsksFor {
    /// Letters, digits, dots, hyphens and underscores.
    Name,
    Currency,
    Country,
    TimeZone,
}

/// Something the app does not give, and why. The move asks for it in another way.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ConnectorLacks)]
pub struct Lacks {
    pub what: String,
    pub why: String,
}

/// A report the app can export, and the headings it is known by.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ConnectorReport)]
pub struct Report {
    pub name: String,
    #[serde(default)]
    pub headings: Vec<String>,
}

/// A path that may be read. `{}` stands for one id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    /// Some apps read with POST. Everything listed has to be a read all the same.
    pub post: bool,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct About {
    /// Small letters, digits and hyphens.
    pub code: String,
    /// The plain name of what it reads from.
    pub name: String,
    /// The files of the import format it brings, each of them whole. Empty when the app is read from its exports.
    pub gives: Vec<String>,
    pub lacks: Vec<Lacks>,
    pub asks: Vec<Asks>,
    /// What the app calls its key.
    pub key: String,
    /// How to get the key, or the exports, step by step.
    pub guide: Vec<String>,
    pub reports: Vec<Report>,
    pub sign_in: SignIn,
    pub paths: Vec<Path>,
    /// Calls in a minute the app writes that it allows.
    pub per_minute: u32,
    /// The month somebody brought a real club over with it, such as `2030-01`.
    pub tried: Option<String>,
    /// It has another half that passes on what people do in Harbor.
    pub acts: bool,
}

impl About {
    /// Whether this call is one of the reads it lists.
    pub fn allows(&self, call: &Call) -> bool {
        self.paths.iter().any(|p| {
            let (mut theirs, mut ours) = (call.path.split('/'), p.path.split('/'));
            p.post == call.post.is_some()
                && loop {
                    match (theirs.next(), ours.next()) {
                        (None, None) => break true,
                        (Some(id), Some("{}")) if plain_id(id) => {}
                        (Some(a), Some(b)) if a == b => {}
                        _ => break false,
                    }
                }
        })
    }
}

/// An id that can stand in a path without changing where it leads.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// One read. The host, the key and the pace are not its business.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub post: Option<Value>,
}

/// Carries a call to the app and brings back its JSON. It adds the key, keeps to the limits, asks again after a
/// broken connection and refuses what [`About::allows`] does not.
pub trait Wire: Send {
    fn ask(&mut self, call: Call) -> Later<'_, Value>;
}

/// One row of a file in the import format, by the names of its columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub file: String,
    pub cells: BTreeMap<String, String>,
}

/// What an app says about the size of a list it is read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub list: String,
    /// How many there are, as this page says.
    pub all: u64,
    /// How many came with this page.
    pub came: u64,
}

#[derive(Debug, Default)]
pub struct Page {
    pub rows: Vec<Row>,
    pub told: Option<Told>,
    /// Where to go on. Nothing when this was the last page.
    pub next: Option<String>,
}

/// What can be read fresh by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Person,
    Membership,
    ClassSession,
    ClassBooking,
}

#[derive(Debug, PartialEq, Eq)]
pub enum One {
    Rows(Vec<Row>),
    NotThere,
    /// The app only gives it as part of a list.
    NotAlone,
}

pub trait Connector: Send + Sync {
    fn about(&self) -> &About;

    /// The only host it calls, made from the settings and never typed in whole.
    fn host(&self, settings: &Settings) -> Result<String, Stop>;

    /// The page at `from`, or the first one. With `since`, only what changed after it where the app can say so.
    fn page<'a>(&'a self, wire: &'a mut dyn Wire, settings: &'a Settings, since: Option<DateTime<Utc>>, from: Option<&'a str>) -> Later<'a, Page>;

    /// One record as it is now.
    fn one<'a>(&'a self, wire: &'a mut dyn Wire, settings: &'a Settings, kind: Kind, id: &'a str) -> Later<'a, One>;
}

impl fmt::Debug for dyn Connector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.about().code)
    }
}

static ALL: RwLock<Vec<Arc<dyn Connector>>> = RwLock::new(Vec::new());

/// Adds a connector to the list, from this program or from outside of it.
pub fn add(it: Arc<dyn Connector>) -> Result<(), String> {
    let about = it.about();
    let good = !about.code.is_empty() && about.code.len() <= 60 && about.code.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !good {
        return Err(format!("\"{}\" cannot be the code of a connector. Use small letters, digits and hyphens.", about.code));
    }
    let mut all = ALL.write().unwrap_or_else(PoisonError::into_inner);
    if all.iter().any(|c| c.about().code == about.code) {
        return Err(format!("There are two connectors called {}.", about.code));
    }
    all.push(it);
    all.sort_by_key(|c| c.about().name.to_lowercase());
    Ok(())
}

pub fn all() -> Vec<Arc<dyn Connector>> {
    ALL.read().unwrap_or_else(PoisonError::into_inner).clone()
}

pub fn find(code: &str) -> Option<Arc<dyn Connector>> {
    all().into_iter().find(|c| c.about().code == code)
}

/// The settings a connector asks for, tidied. Refuses what is missing, too much or not what it should be.
pub fn settle(about: &About, typed: &Settings) -> Result<Settings, Stop> {
    let wrong = |name: &str, why: String| Err(Stop::Setting { name: name.into(), why });
    if let Some(name) = typed.keys().find(|k| about.asks.iter().all(|a| a.name != **k)) {
        return wrong(name, format!("{} does not ask for \"{name}\".", about.name));
    }
    let mut settled = Settings::new();
    for a in &about.asks {
        let text = typed.get(&a.name).map_or("", |t| t.trim());
        let good = match a.kind {
            AsksFor::Name => plain_id(text),
            AsksFor::Currency => text.len() == 3 && text.bytes().all(|b| b.is_ascii_uppercase()),
            AsksFor::Country => text.len() == 2 && text.bytes().all(|b| b.is_ascii_uppercase()),
            AsksFor::TimeZone => text.parse::<crate::zone::Zone>().is_ok(),
        };
        if !good {
            let like = match a.kind {
                AsksFor::Name => "with letters, digits, dots, hyphens and underscores only",
                AsksFor::Currency => "as three letters, such as USD",
                AsksFor::Country => "as two letters, such as US",
                AsksFor::TimeZone => "as the name of a time zone, such as America/New_York",
            };
            return wrong(&a.name, format!("Give \"{}\" {like}.", a.label));
        }
        settled.insert(a.name.clone(), text.into());
    }
    Ok(settled)
}

#[cfg(test)]
mod tests;
