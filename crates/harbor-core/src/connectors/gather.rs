//! Puts the pages of one read together, and says when they do not fit each other.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{Connector, Settings, Stop, Wire};
use crate::check::Folder;
use crate::format::{self, MANIFEST, manifest};

/// Written where a date has to be and the app gave none. It is no date, so the import refuses the row and says why.
pub const NOT_GIVEN: &str = "not given";

/// A read so far. It can be kept and gone on with later.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Gathered {
    files: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
    /// What each list says it holds, and what came of it.
    lists: BTreeMap<String, (u64, u64)>,
    been: BTreeSet<String>,
    next: Option<String>,
    done: bool,
}

impl Gathered {
    pub fn done(&self) -> bool {
        self.done
    }

    /// Reads one page more. The pages have to fit together: [`Stop::Moving`] means that it has to begin again.
    pub async fn step(&mut self, it: &dyn Connector, wire: &mut dyn Wire, settings: &Settings, since: Option<DateTime<Utc>>) -> Result<(), Stop> {
        if self.done {
            return Ok(());
        }
        let page = it.page(wire, settings, since, self.next.as_deref()).await?;
        for row in page.rows {
            let at = row.file.clone();
            let file = format::file(&row.file).filter(|_| it.about().gives.contains(&row.file));
            let Some(file) = file else { return Err(Stop::shape(at, "the connector does not say that it brings this file")) };
            if let Some(odd) = row.cells.keys().find(|k| file.columns.iter().all(|c| c.name != **k)) {
                return Err(Stop::shape(at, format!("\"{odd}\" is not a column of this file")));
            }
            let Some(id) = row.cells.get("id").filter(|id| !id.is_empty()).cloned() else { return Err(Stop::shape(at, "a row came without its id")) };
            let rows = self.files.entry(row.file).or_default();
            if rows.get(&id).is_some_and(|had| *had != row.cells) {
                return Err(Stop::Moving);
            }
            rows.insert(id, row.cells);
        }
        if let Some(told) = page.told {
            let (all, came) = self.lists.entry(told.list).or_insert((told.all, 0));
            if *all != told.all {
                return Err(Stop::Moving);
            }
            *came += told.came;
        }
        match page.next {
            Some(next) if !self.been.insert(next.clone()) => return Err(Stop::shape("The list", "the app sent Harbor to a page it had already read")),
            Some(next) => self.next = Some(next),
            None if self.lists.values().any(|(all, came)| all != came) => return Err(Stop::Moving),
            None => self.done = true,
        }
        Ok(())
    }

    /// The rows of each file, in the order they are loaded.
    pub fn counts(&self) -> Vec<(String, u64)> {
        format::FILES.iter().filter_map(|f| Some((f.name.to_string(), self.files.get(f.name)?.len() as u64))).collect()
    }

    /// The folder in the import format. A part of a read never becomes one.
    pub fn folder(mut self, it: &dyn Connector, source: &str, whole: bool) -> Result<Folder, Stop> {
        if !self.done {
            return Err(Stop::shape("The read", "it is not finished"));
        }
        self.open_days();
        let mut folder = Folder::from([(MANIFEST.to_string(), manifest(source).into_bytes())]);
        for name in &it.about().gives {
            let rows = self.files.remove(name).unwrap_or_default();
            let Some(file) = format::file(name).filter(|_| whole || !rows.is_empty()) else { continue };
            let mut csv = csv::Writer::from_writer(Vec::new());
            let wrong = |e: String| Stop::shape(name.clone(), e);
            csv.write_record(file.columns.iter().map(|c| c.name)).map_err(|e| wrong(e.to_string()))?;
            for row in rows.values() {
                csv.write_record(file.columns.iter().map(|c| row.get(c.name).map_or("", String::as_str))).map_err(|e| wrong(e.to_string()))?;
            }
            folder.insert(format!("{name}.csv"), csv.into_inner().map_err(|e| wrong(e.to_string()))?);
        }
        Ok(folder)
    }

    /// Harbor bills a membership from the day after the last one billed, and from its first day when there is none.
    /// So a running membership without that day must not get through.
    fn open_days(&mut self) {
        let once: BTreeSet<_> = self
            .files
            .get("plans")
            .into_iter()
            .flatten()
            .filter(|(_, p)| p.get("billing_cadence").is_some_and(|c| c == "once"))
            .map(|(id, _)| id.clone())
            .collect();
        for row in self.files.get_mut("memberships").into_iter().flat_map(BTreeMap::values_mut) {
            let is = |column: &str, of: &[&str]| row.get(column).is_some_and(|v| of.contains(&v.as_str()));
            let runs = is("state", &["active", "frozen"]) && !row.get("plan_id").is_some_and(|p| once.contains(p));
            if runs && row.get("billed_through").is_none_or(String::is_empty) {
                row.insert("billed_through".into(), NOT_GIVEN.into());
            }
        }
    }
}
