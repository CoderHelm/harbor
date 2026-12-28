//! One read of an app, for the function outside the network.

use std::time::Duration;

use chrono::{DateTime, Utc};
use harbor_core::acting::faults::Other;
use harbor_core::acting::pretend::System;
use harbor_core::acting::{self, Ask, Ended, Place, Word};
use harbor_core::check::{Checked, Folder, Known, Problem, Severity, check};
use harbor_core::connectors::proof::{Pretend, Recorded};
use harbor_core::connectors::{Connector, Gathered, PRETEND_ANSWERS, Settings, Stop, Wire};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

use super::wire::Web;
use super::{PRETEND_CODE, PRETEND_KEY, PRETEND_LESS_KEY};
use crate::files::Files;
use crate::moves::feeds::{self, Ready};
use crate::reader::Secret;

/// How often a read begins again because the data changed in the middle of it.
const TRIES: u32 = 3;
/// A change can be written down there a little after it happened.
const LOOK_BACK: chrono::Duration = chrono::Duration::days(1);
/// How many problems of a trial are shown. The import lists them all.
const SHOWN: usize = 5;

/// What a read of an app found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AppFound {
    /// When the read began. No app here says how old its data is.
    pub at: DateTime<Utc>,
    pub whole: bool,
    pub files: Vec<AppFoundFile>,
    /// The first rows that the import would refuse, and why.
    pub problems: Vec<String>,
    /// The clubs that are there, to say which of them is which club here.
    #[serde(default)]
    pub clubs: Vec<AppFoundClub>,
    /// How long the read took, in milliseconds.
    #[serde(default)]
    pub took_ms: u64,
    /// The rights the key still needs for work in Harbor. Null when the app does not say.
    #[serde(default)]
    pub lacks: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AppFoundClub {
    /// Its id there.
    pub id: String,
    pub name: String,
    pub time_zone: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AppFoundFile {
    pub file: String,
    pub rows: u64,
    /// How many of them the import would refuse.
    pub refused: u64,
}

/// A read that was stopped because its time was over.
#[derive(Serialize, Deserialize)]
struct Kept {
    /// Which connector, address and account it belongs to.
    place: String,
    at: DateTime<Utc>,
    since: Option<DateTime<Utc>>,
    tries: u32,
    so_far: Gathered,
}

fn kept_at(connection: Uuid) -> String {
    format!("reading/partial/{connection}.json")
}

pub(crate) async fn forget_part(files: &Files, connection: Uuid) -> anyhow::Result<()> {
    files.remove(&kept_at(connection)).await
}

pub(crate) struct Asked<'a> {
    pub connection: Uuid,
    pub it: &'a dyn Connector,
    pub settings: &'a Settings,
    pub place: String,
    pub since: Option<DateTime<Utc>>,
    /// Goes on with a read that was stopped before.
    pub go_on: bool,
    /// When to stop and keep what there is.
    pub until: Option<Instant>,
}

enum Went {
    Done {
        at: DateTime<Utc>,
        whole: bool,
        so_far: Gathered,
    },
    /// There is more, and it is kept for the next time.
    More,
}

impl Asked<'_> {
    /// Reads and says what was found, or that there is more. With a source, what came is left as a delivery of it,
    /// and its files are named.
    pub async fn answer(&self, files: &Files, key: &Secret, source: Option<&str>) -> anyhow::Result<Result<(Option<AppFound>, bool, Vec<String>), Stop>> {
        let began = Instant::now();
        let recorded = recorded(&self.it.about().code)?;
        let mut wire = match way(self.it, self.settings, key, &recorded) {
            Ok(wire) => wire,
            Err(stop) => return Ok(Err(stop)),
        };
        let (at, whole, so_far) = match self.read(files, &mut *wire).await? {
            Ok(Went::Done { at, whole, so_far }) => (at, whole, so_far),
            Ok(Went::More) => return Ok(Ok((None, true, Vec::new()))),
            Err(stop) => return Ok(Err(stop)),
        };
        let rows = so_far.counts();
        let folder = match so_far.folder(self.it, source.unwrap_or("trial"), whole) {
            Ok(folder) => folder,
            Err(stop) => return Ok(Err(stop)),
        };
        let mut found = found(at, whole, &folder, rows)?;
        found.took_ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        found.lacks = lacks(&self.it.about().code, key).await;
        let left = match source {
            Some(source) => deliver(files, source, at, whole, folder).await?,
            None => Vec::new(),
        };
        Ok(Ok((Some(found), false, left)))
    }

    async fn read(&self, files: &Files, wire: &mut dyn Wire) -> anyhow::Result<Result<Went, Stop>> {
        // Without a time to stop there is never a part, and a visitor's copy has no place for one.
        let parts = self.go_on || self.until.is_some();
        let before = match self.go_on {
            true => files.get(&kept_at(self.connection)).await?.map(|k| serde_json::from_slice::<Kept>(&k)).transpose()?.filter(|k| k.place == self.place),
            false => None,
        };
        let mut now = before.unwrap_or_else(|| Kept { place: self.place.clone(), at: Utc::now(), since: self.since, tries: 1, so_far: Gathered::default() });
        while !now.so_far.done() {
            if self.until.is_some_and(|until| Instant::now() >= until) {
                files.put(&kept_at(self.connection), serde_json::to_vec(&now)?).await?;
                return Ok(Ok(Went::More));
            }
            match now.so_far.step(self.it, wire, self.settings, now.since.map(|s| s - LOOK_BACK)).await {
                Ok(()) => {}
                Err(Stop::Moving) if now.tries < TRIES => {
                    now = Kept { place: now.place, at: Utc::now(), since: now.since, tries: now.tries + 1, so_far: Gathered::default() };
                }
                Err(stop) => {
                    if parts {
                        forget_part(files, self.connection).await?;
                    }
                    return Ok(Err(stop));
                }
            }
        }
        if parts {
            forget_part(files, self.connection).await?;
        }
        Ok(Ok(Went::Done { at: now.at, whole: now.since.is_none(), so_far: now.so_far }))
    }
}

/// The way to the app. The invented one answers from this program.
fn way<'a>(it: &'a dyn Connector, settings: &'a Settings, key: &'a Secret, recorded: &'a Option<Recorded>) -> Result<Box<dyn Wire + 'a>, Stop> {
    match recorded {
        Some(recorded) if [PRETEND_KEY, PRETEND_LESS_KEY].contains(&key.open()) => Ok(Box::new(Pretend::new(it, recorded))),
        Some(_) => Err(Stop::Key),
        None => Ok(Box::new(Web::new(it, settings, key)?)),
    }
}

/// Which rights the key does not have, as the acting half of the connector asks. Only the invented app says it.
async fn lacks(code: &str, key: &Secret) -> Option<Vec<String>> {
    let it = acting::find(code).filter(|it| code == PRETEND_CODE && it.about().knows_rights)?;
    let mut system = System::default();
    if key.open() == PRETEND_LESS_KEY {
        system.lacks.push("Freeze memberships".into());
    }
    let (settings, mark) = (Settings::new(), String::new());
    let said = acting::talk(
        |heard| it.ask(Place { settings: &settings, mark: &mark, time_zone: "" }, &Ask::Rights, heard),
        |call| {
            let reply = system.answer(&call, Utc::now());
            async move { Ok(reply) }
        },
    );
    if let Ended::Said(Word::Lacks(all)) = said.await { Some(all) } else { None }
}

fn recorded(code: &str) -> anyhow::Result<Option<Recorded>> {
    (code == PRETEND_CODE).then(|| Ok(serde_json::from_str(PRETEND_ANSWERS)?)).transpose()
}

/// Counts what came and checks it as an import would. Only a whole read can be checked by itself.
fn found(at: DateTime<Utc>, whole: bool, folder: &Folder, rows: Vec<(String, u64)>) -> anyhow::Result<AppFound> {
    let checked = whole.then(|| check(folder, &Known::new())).transpose()?;
    let refused = |file: &str| {
        let count = |c: &Checked| c.files.iter().find(|f| f.spec.name == file).map(|f| (f.total - f.rows.len()) as u64);
        checked.as_ref().and_then(count).unwrap_or_default()
    };
    let files = rows.into_iter().map(|(file, rows)| AppFoundFile { refused: refused(&file), rows, file }).collect();
    let problems = checked.iter().flat_map(|c| &c.problems).filter(|p| p.severity == Severity::Refused).take(SHOWN);
    let problems = problems.map(in_words).collect();
    let clubs = checked.iter().flat_map(|c| &c.files).filter(|f| f.spec.name == "clubs").flat_map(|f| &f.rows).map(|r| AppFoundClub {
        id: r.id.clone(),
        name: r.text("name").unwrap_or_default().into(),
        time_zone: r.text("time_zone").unwrap_or_default().into(),
    });
    Ok(AppFound { at, whole, files, problems, clubs: clubs.collect(), took_ms: 0, lacks: None })
}

/// A refusal for somebody who never saw the files, because Harbor made them.
fn in_words(p: &Problem) -> String {
    let words = |file: &str| if file == "membership_people" { "people on memberships".into() } else { file.replace('_', " ") };
    let file = words(&p.file);
    let file = file.get(..1).map(str::to_uppercase).unwrap_or_default() + file.get(1..).unwrap_or_default();
    let what = p.old_id.as_ref().map_or_else(|| file.clone(), |id| format!("{file}, {id}"));
    let no_day = p.column.as_deref() == Some("billed_through") && p.message.contains("is not a date");
    if no_day {
        return format!("{what}: The app does not say until which day this is paid.");
    }
    let needs = p.message.split_once(" points at \"").and_then(|(_, rest)| rest.split_once("\", which is not in "));
    match needs.and_then(|(id, rest)| Some((id, rest.split_once(".csv")?.0))) {
        Some((id, of)) => format!("{what}: It needs {id} from {}, which would not come.", words(of)),
        None => format!("{what}: {}", p.message),
    }
}

async fn deliver(files: &Files, source: &str, at: DateTime<Utc>, whole: bool, folder: Folder) -> anyhow::Result<Vec<String>> {
    let name = format!("{}-{}", at.format("%Y%m%dT%H%M%S%3fZ"), Uuid::new_v4().simple());
    let mut left = Vec::new();
    for (file, bytes) in folder {
        let key = feeds::key(source, &name, &file);
        files.put(&key, bytes).await?;
        left.push(key);
    }
    left.push(feeds::ready(files, source, &name, &Ready { whole, taken_at: Some(at), refreshed: false }).await?);
    Ok(left)
}

/// What is left for pages, when a read has `time` for everything.
pub(crate) fn until(time: Option<Duration>) -> Option<Instant> {
    // The last page may take a while, and what was read has to be written down after it.
    time.map(|t| Instant::now() + t.mul_f32(0.6))
}
