//! Bringing data in: receive files, check them, preview, load, and prove the load.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::bring::{self, Converted};
use harbor_core::check::{self, Checked, Folder, Known, Row, Severity};
use harbor_core::format::{self, Column, FILES, File, HARBOR_SOURCE, Kind};
use harbor_core::zone::day_of_import;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, Row as _};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::{App, Job};
use crate::asks;
use crate::auth::Caller;
use crate::billing::closed::{self, ClosedBalance};
use crate::change::{self, Answer, Begin, Secret, audit, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::files::Upload;
use crate::hosted;
use crate::moves::choose::Chosen;
use crate::moves::classes;
use crate::moves::handback::{Merge, Open, entered};
use crate::moves::owner::{Reach, Stand, keep_incoming, reach};
use crate::moves::{self, feeds};
use crate::schedule::outside::Ref;

mod changed;
pub(crate) mod program;
pub mod twice;
mod whose;

use twice::{Listed, Refusal};

/// The most a folder may hold, unpacked.
pub const MAX_BYTES: usize = 150 * 1024 * 1024;
const CHUNK: usize = 500;
/// How many problems are kept for one import. The counts are always complete.
const MAX_PROBLEMS: usize = 10_000;
/// How many refused rows are listed. With more than that, no club goes on.
const MAX_REFUSED: usize = 100_000;

// ------------------------------------------------------------ reading folders

/// Reads a zip into a folder. Files may sit in one folder inside it.
pub fn unzip(bytes: &[u8], folder: &mut Folder) -> Result<()> {
    unzip_up_to(bytes, folder, MAX_BYTES)
}

fn too_large(most: usize) -> Error {
    Error::invalid("files", format!("The files are larger than {} MB together. Send them in more than one import.", most / 1024 / 1024))
}

fn unzip_up_to(bytes: &[u8], folder: &mut Folder, most: usize) -> Result<()> {
    let bad = |_| Error::invalid("files", "The zip could not be read. Make it again and send it once more.");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(bad)?;
    let mut left = most as u64;
    for n in 0..zip.len() {
        let file = zip.by_index(n).map_err(bad)?;
        let path = file.name().map_err(bad)?.replace('\\', "/");
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        if file.is_dir() || name.is_empty() || name.starts_with('.') || path.starts_with("__MACOSX") {
            continue;
        }
        let mut data = Vec::new();
        // The size a zip claims can be a lie, so what comes out is counted.
        file.take(left + 1).read_to_end(&mut data).map_err(|_| bad(zip::result::ZipError::FileNotFound))?;
        if data.len() as u64 > left {
            return Err(too_large(most));
        }
        left -= data.len() as u64;
        if folder.insert(name.clone(), data).is_some() {
            return Err(Error::invalid("files", format!("There are two files named {name}.")));
        }
    }
    Ok(())
}

pub fn read_folder(path: &std::path::Path) -> anyhow::Result<Folder> {
    let mut folder = Folder::new();
    if path.is_file() {
        unzip(&std::fs::read(path)?, &mut folder)?;
        return Ok(folder);
    }
    for entry in std::fs::read_dir(path).with_context(|| format!("could not open {}", path.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type()?.is_file() && !name.starts_with('.') {
            folder.insert(name, std::fs::read(entry.path())?);
        }
    }
    Ok(folder)
}

/// A folder in Harbor's own format, made with the mapping.json beside the files when they are not.
/// With it comes what is worth knowing about rows that are not in it as they were.
pub fn read_own(path: &std::path::Path) -> anyhow::Result<(Folder, Vec<String>)> {
    let mut folder = read_folder(path)?;
    let Some(recipe) = folder.get(bring::RECIPE_FILE).filter(|_| !folder.contains_key(format::MANIFEST)) else { return Ok((folder, Vec::new())) };
    let recipe: bring::Recipe = serde_json::from_slice(recipe).with_context(|| format!("{} could not be read", bring::RECIPE_FILE))?;
    let day = day_of_import(&recipe.defaults.time_zone, Utc::now());
    let own = bring::own(&mut folder);
    let mut made = bring::convert(&bring::read(&folder)?, &recipe, day);
    made.folder.extend(own);
    let told = made.left.iter().chain(&made.differing).map(|((file, line), why)| format!("{file} line {line}: warning: {why}")).collect();
    Ok((made.folder, told))
}

/// What is loaded has to be what was checked, so a check keeps a hash of each file and a load compares it.
#[derive(Clone, Copy, PartialEq)]
enum Reading {
    Check,
    Load,
}

async fn stored_folder(app: &App, batch: Uuid, reading: Reading) -> Result<Folder> {
    let files: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT name, object_key, hash FROM platform.import_file WHERE batch_id = $1 ORDER BY name").bind(batch).fetch_all(&app.pool).await?;
    let most = if app.place.is_some() { hosted::UNPACKED_BYTES } else { MAX_BYTES };
    let mut folder = Folder::new();
    for (name, key, checked) in files {
        let bytes = app.files.get(&key).await?.ok_or_else(|| Error::conflict(format!("{name} did not arrive. Send the files again.")))?;
        let hash = hex::encode(Sha256::digest(&bytes));
        if reading == Reading::Check {
            sqlx::query("UPDATE platform.import_file SET hash = $2 WHERE object_key = $1").bind(&key).bind(&hash).execute(&app.pool).await?;
        } else if checked.is_some_and(|c| c != hash) {
            return Err(Error::conflict(format!("{name} is not the file that was checked. Send the files again.")));
        }
        if name.to_lowercase().ends_with(".zip") {
            unzip_up_to(&bytes, &mut folder, most)?;
        } else {
            folder.insert(name, bytes);
        }
    }
    if folder.values().map(Vec::len).sum::<usize>() > most {
        return Err(too_large(most));
    }
    Ok(folder)
}

// ------------------------------------------------------- what is here already

pub(crate) fn table(file: &str) -> &'static str {
    match file {
        "clubs" => "platform.club",
        "people" => "people.person",
        "old_ids" => "people.person_external_ref",
        "contacts" => "people.person_contact",
        "households" => "people.household",
        "household_members" => "people.household_member",
        "relationships" => "people.relationship",
        "plans" => "catalog.plan",
        "memberships" => "memberships.membership",
        "membership_people" => "memberships.membership_person",
        "freezes" => "memberships.membership_freeze",
        "payment_methods" => "billing.payment_method",
        "balances" => "billing.opening_balance",
        "price_changes" => "memberships.brought_price",
        "invoices" => "billing.old_invoice",
        "payments" => "billing.old_payment",
        "notes" => "people.person_note",
        "class_types" => "bookings.activity",
        "rooms" => "bookings.space",
        "coaches" => "bookings.instructor",
        "class_series" => "bookings.pattern",
        "class_sessions" => "bookings.session",
        "class_bookings" => "bookings.booking",
        other => unreachable!("{other} is not in the format"),
    }
}

/// Says that this transaction writes what another system sent. The database then lets it change
/// only what that system still runs.
pub(crate) async fn follow(db: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(db).await?;
    Ok(())
}

/// Old ids that rows can point at, and what they are here. Then the numbers of memberships that stand for another one.
struct Links(HashMap<&'static str, HashMap<String, Uuid>>, HashMap<String, String>);

impl Links {
    /// Whom a column of this row is about.
    fn person(&self, column: &Column, row: &Row) -> Option<Uuid> {
        if !matches!(column.kind, Kind::Ref("people")) {
            return None;
        }
        self.0.get("people")?.get(row.text(column.name)?).copied()
    }

    async fn read(db: &mut PgConnection, source: &str) -> Result<Self> {
        let mut out: HashMap<&'static str, HashMap<String, Uuid>> = HashMap::new();
        let targets: HashSet<&'static str> =
            FILES.iter().flat_map(|f| f.columns).filter_map(|c| if let Kind::Ref(to) = c.kind { Some(to) } else { None }).collect();
        for file in targets {
            let mut rows: Vec<(String, Uuid)> = Vec::new();
            if source == HARBOR_SOURCE {
                rows = sqlx::query_as(fixed(format!("SELECT id::text, id FROM {}", table(file)))).fetch_all(&mut *db).await?;
            }
            // Classes get new ids here, so an export of another Harbor is followed by its records like any other.
            if source != HARBOR_SOURCE || classes::kind(file).is_some() {
                let loaded: Vec<(String, Uuid)> = sqlx::query_as("SELECT source_key, target_id FROM platform.import_record WHERE source = $1 AND file = $2")
                    .bind(source)
                    .bind(file)
                    .fetch_all(&mut *db)
                    .await?;
                rows.extend(loaded);
            }
            out.insert(file, rows.into_iter().collect());
        }
        let removed: Vec<(String, Uuid)> = sqlx::query_as(
            "SELECT id::text, id FROM billing.payment_method WHERE ended_at IS NOT NULL AND $1 = $2
             UNION ALL SELECT r.source_key, p.id FROM platform.import_record r JOIN billing.payment_method p ON p.id = r.target_id
             WHERE r.source = $1 AND r.file = 'payment_methods' AND p.ended_at IS NOT NULL AND $1 <> $2",
        )
        .bind(source)
        .bind(HARBOR_SOURCE)
        .fetch_all(db)
        .await?;
        out.insert(check::REMOVED, removed.into_iter().collect());
        Ok(Self(out, HashMap::new()))
    }

    fn find(&self, file: &str, key: &str) -> Option<Uuid> {
        let key = if file == "memberships" { self.1.get(key).map_or(key, String::as_str) } else { key };
        self.0.get(file)?.get(key).copied()
    }

    /// Whoever was made one with somebody else is that person from now on, for every row that names them. Says whether
    /// anybody was.
    async fn follow_people(&mut self, db: &mut PgConnection, named: &[Uuid]) -> Result<bool> {
        Ok(self.follow(
            sqlx::query_as("SELECT id, merged_into FROM people.person WHERE id = ANY($1) AND merged_into IS NOT NULL").bind(named).fetch_all(db).await?,
        ))
    }

    /// The same for everybody the files can name, so that a look at the files compares them with whom Harbor kept.
    async fn follow_everybody(&mut self, db: &mut PgConnection) -> Result<()> {
        self.follow(sqlx::query_as("SELECT id, merged_into FROM people.person WHERE merged_into IS NOT NULL").fetch_all(db).await?);
        Ok(())
    }

    fn follow(&mut self, gone: Vec<(Uuid, Uuid)>) -> bool {
        if gone.is_empty() {
            return false;
        }
        let gone: HashMap<Uuid, Uuid> = gone.into_iter().collect();
        for id in self.0.get_mut("people").into_iter().flat_map(HashMap::values_mut) {
            if let Some(kept) = gone.get(id) {
                *id = *kept;
            }
        }
        true
    }

    fn add(&mut self, file: &str, key: String, id: Uuid) {
        if let Some(m) = self.0.get_mut(file) {
            m.insert(key, id);
        }
    }

    fn known(&self) -> Known {
        self.0.iter().map(|(f, ids)| ((*f).to_string(), ids.keys().cloned().collect())).collect()
    }
}

struct Here {
    target: Uuid,
    fingerprint: Option<String>,
    /// Changed in Harbor since it was loaded, or never loaded from this source.
    edited: bool,
    /// The last complete export no longer had it.
    gone: bool,
    /// Harbor holds more about it now than a file can say, so a file never replaces it.
    settled: bool,
    /// It lies on a record that was made one with another, where nobody looks for it.
    stray: bool,
    /// The day of the load, when staff ended this right while the files did not have it and nothing took its place.
    ended: Option<NaiveDate>,
}

impl Here {
    /// The files give it again. They say what they said before, so it stays ended until something in them changes.
    fn given_again(&self, row: &Row) -> bool {
        self.ended.is_some_and(|today| row.text("ends_on").and_then(|d| d.parse::<NaiveDate>().ok()).is_none_or(|last| last >= today))
    }
}

async fn here(db: &mut PgConnection, source: &str, file: &str, keys: &[&str], lock: bool) -> Result<HashMap<String, Here>> {
    let table = table(file);
    let lock = if lock { "FOR UPDATE OF t" } else { "" };
    let sql = if source == HARBOR_SOURCE && classes::kind(file).is_some() {
        format!(
            "SELECT k.key, t.id, r.fingerprint, r.target_version, t.version, r.gone_at IS NOT NULL AS gone FROM unnest($3::text[]) k(key)
             LEFT JOIN platform.import_record r ON r.source = $1 AND r.file = $2 AND r.source_key = k.key
             JOIN {table} t ON t.id::text = coalesce(r.target_id::text, k.key) {lock}"
        )
    } else if source == HARBOR_SOURCE {
        format!(
            "SELECT t.id::text AS key, t.id, r.fingerprint, r.target_version, t.version, r.gone_at IS NOT NULL AS gone FROM {table} t
             LEFT JOIN platform.import_record r ON r.source = $1 AND r.file = $2 AND r.source_key = t.id::text
             WHERE t.id = ANY(SELECT unnest($3::text[])::uuid) {lock}"
        )
    } else {
        format!(
            "SELECT r.source_key AS key, t.id, r.fingerprint, r.target_version, t.version, r.gone_at IS NOT NULL AS gone FROM platform.import_record r
             JOIN {table} t ON t.id = r.target_id WHERE r.source = $1 AND r.file = $2 AND r.source_key = ANY($3::text[]) {lock}"
        )
    };
    let rows = sqlx::query(fixed(sql)).bind(source).bind(file).bind(keys).fetch_all(&mut *db).await?;
    let mut found: HashMap<String, Here> = rows
        .iter()
        .map(|r| {
            let loaded: Option<i32> = r.get("target_version");
            let here = Here {
                target: r.get("id"),
                fingerprint: r.get("fingerprint"),
                edited: loaded != Some(r.get("version")),
                gone: r.get("gone"),
                settled: false,
                stray: false,
                ended: None,
            };
            (r.get("key"), here)
        })
        .collect();
    if file == "price_changes" {
        // Going back puts these away, because Harbor's own price came after them. The same row in the
        // next file says nothing new, and must not win over that price. One that changed there does.
        let away: Vec<(String, Uuid, String)> = sqlx::query_as(
            "SELECT r.source_key, r.target_id, r.fingerprint FROM platform.import_record r WHERE r.source = $1 AND r.file = $2 AND r.source_key = ANY($3::text[])
               AND r.gone_at IS NULL AND r.fingerprint IS NOT NULL AND NOT EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.id = r.target_id)",
        )
        .bind(source)
        .bind(file)
        .bind(keys)
        .fetch_all(db)
        .await?;
        for (key, target, fingerprint) in away {
            found.entry(key).or_insert(Here { target, fingerprint: Some(fingerprint), edited: false, gone: false, settled: false, stray: false, ended: None });
        }
    }
    Ok(found)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    New,
    Changed,
    Same,
    /// Changed in the file and in Harbor. Harbor's is kept.
    Kept,
}

fn fate(source: &str, file: &str, here: Option<&Here>, fingerprint: &str, overwrite: bool) -> Fate {
    let class = source != HARBOR_SOURCE && classes::kind(file).is_some();
    match here {
        None => Fate::New,
        Some(_) if classes::once(file) => Fate::Same,
        // It was taken back when it went missing, and here it is again.
        Some(h) if class && h.gone => Fate::Changed,
        // The same row again, written to the record that was kept.
        Some(h) if h.stray && !h.settled && !class && (!h.edited || overwrite) => Fate::Changed,
        Some(h) if h.fingerprint.as_deref() == Some(fingerprint) => Fate::Same,
        // Nobody can edit a class here while another system runs it.
        Some(h) if h.settled || (h.edited && !overwrite && !class) => Fate::Kept,
        Some(_) => Fate::Changed,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct Counts {
    pub file: String,
    /// Rows in the file.
    pub rows: i64,
    pub created: i64,
    pub updated: i64,
    pub same: i64,
    /// Changed in Harbor since, so left alone.
    pub kept: i64,
    pub refused: i64,
    /// Loaded before and not in this file. Nothing is done about them.
    pub missing: i64,
    /// Harbor runs these now, or the club waits for its last import. Left alone.
    #[serde(default)]
    pub held: i64,
    /// Not about anyone who was chosen, or the same membership under a second number.
    #[serde(default)]
    pub left: i64,
    /// New memberships that Harbor would charge for, and changes of those it charges already. They wait until a person says yes.
    /// One can stand in more than one file, and one answer counts for all of them.
    #[serde(default)]
    pub waiting: Vec<twice::Arrival>,
    /// Clubs Harbor charges where these rows change what somebody pays. A program cannot load them.
    #[serde(default)]
    pub needs_person: BTreeSet<String>,
}

impl Counts {
    fn add(&mut self, fate: Fate) {
        match fate {
            Fate::New => self.created += 1,
            Fate::Changed => self.updated += 1,
            Fate::Same => self.same += 1,
            Fate::Kept => self.kept += 1,
        }
    }
}

/// People who were made one from two records, ways to pay that were removed, and memberships with
/// changes of their own. For the people, freezes and prices of a membership, that membership counts.
async fn mark_settled(db: &mut PgConnection, file: &str, here: &mut HashMap<String, Here>) -> Result<()> {
    let sql = match file {
        "people" => "SELECT kept_id FROM people.person_merge WHERE kept_id = ANY($1)",
        "memberships" => "SELECT membership_id FROM memberships.membership_start WHERE membership_id = ANY($1)",
        "membership_people" => {
            "SELECT p.id FROM memberships.membership_person p JOIN memberships.membership_start s USING (membership_id) WHERE p.id = ANY($1)"
        }
        "freezes" => "SELECT f.id FROM memberships.membership_freeze f JOIN memberships.membership_start s USING (membership_id) WHERE f.id = ANY($1)",
        "price_changes" => "SELECT b.id FROM memberships.brought_price b JOIN memberships.membership_start s USING (membership_id) WHERE b.id = ANY($1)",
        "payment_methods" => "SELECT id FROM billing.payment_method WHERE id = ANY($1) AND ended_at IS NOT NULL",
        _ => return Ok(()),
    };
    let ids: Vec<Uuid> = here.values().map(|h| h.target).collect();
    let settled: Vec<(Uuid,)> = sqlx::query_as(sql).bind(ids).fetch_all(db).await?;
    let settled: HashSet<Uuid> = settled.into_iter().map(|s| s.0).collect();
    here.values_mut().for_each(|h| h.settled = settled.contains(&h.target));
    Ok(())
}

/// While another system runs a club, nobody changes here what its files say about a right. Two records made one can have
/// written it again before that, and then its files count all the same.
async fn mark_theirs(db: &mut PgConnection, file: &str, here: &mut HashMap<String, Here>) -> Result<()> {
    let ids: Vec<Uuid> = here.values().filter(|h| h.edited).map(|h| h.target).collect();
    if file != "relationships" || ids.is_empty() {
        return Ok(());
    }
    let sql = "SELECT r.id, CASE WHEN r.rights = '{}' AND NOT EXISTS (SELECT 1 FROM people.relationship o WHERE o.from_person_id = r.from_person_id AND o.to_person_id = r.to_person_id AND o.kind = r.kind
         AND o.rights <> '{}' AND (o.ends_on IS NULL OR o.ends_on >= platform.today(NULL))) THEN platform.today(NULL) END
       FROM people.relationship r WHERE r.id = ANY($1) AND platform.person_runner(r.to_person_id, 'people') = 'there'";
    let theirs: HashMap<Uuid, Option<NaiveDate>> = sqlx::query_as(sql).bind(ids).fetch_all(db).await?.into_iter().collect();
    for h in here.values_mut() {
        if let Some(ended) = theirs.get(&h.target) {
            (h.edited, h.ended) = (false, *ended);
        }
    }
    Ok(())
}

/// Rows that came in for somebody while their record was made one with another. A tie between the two stays behind on purpose.
async fn mark_stray(db: &mut PgConnection, file: &str, here: &mut HashMap<String, Here>) -> Result<()> {
    let sql = match file {
        "memberships" | "payment_methods" | "balances" => format!(
            "SELECT t.id FROM {} t JOIN billing.account a ON a.id = t.account_id JOIN people.person p ON p.id = a.person_id
             WHERE t.id = ANY($1) AND a.merged_into IS NULL AND p.merged_into IS NOT NULL",
            table(file)
        ),
        "households" => {
            "SELECT t.id FROM people.household t JOIN people.person p ON p.id = t.primary_person_id WHERE t.id = ANY($1) AND p.merged_into IS NOT NULL".into()
        }
        "old_ids" | "contacts" | "household_members" | "membership_people" | "notes" | "class_bookings" => {
            format!("SELECT t.id FROM {} t JOIN people.person p ON p.id = t.person_id WHERE t.id = ANY($1) AND p.merged_into IS NOT NULL", table(file))
        }
        _ => return Ok(()),
    };
    let ids: Vec<Uuid> = here.values().map(|h| h.target).collect();
    let stray: HashSet<Uuid> = sqlx::query_scalar(fixed(sql)).bind(ids).fetch_all(db).await?.into_iter().collect();
    here.values_mut().for_each(|h| h.stray = stray.contains(&h.target));
    Ok(())
}

/// What a load has to respect besides the files.
struct Around {
    reach: Reach,
    open: Open,
    whole: bool,
    listed: Listed,
}

/// Files whose rows can change what Harbor charges for a membership.
const ASKED: [&str; 3] = ["plans", "memberships", "price_changes"];

/// About prices for a time that the files no longer have, so there is no line to name.
fn gone_prices(severity: &str, all: impl IntoIterator<Item = (String, String, Option<&'static str>)>) -> Vec<Value> {
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort();
    all.into_iter()
        .map(|(id, message, kind)| json!({ "severity": severity, "file": "price_changes", "old_id": id, "message": message, "kind": kind, "value": kind.map(|_| &id) }))
        .collect()
}

/// What a load would do. Writes nothing.
async fn preview(db: &mut PgConnection, checked: &Checked, overwrite: bool, around: &Around, links: &Links) -> Result<(Vec<Counts>, Vec<Value>)> {
    let mut out = Vec::new();
    let (mut refused, mut told) = (Vec::new(), Vec::new());
    for file in &checked.files {
        let mut counts = Counts { file: file.spec.name.into(), rows: file.total as i64, refused: (file.total - file.rows.len()) as i64, ..Default::default() };
        for chunk in file.rows.chunks(5_000) {
            let keys: Vec<&str> = chunk.iter().map(|r| r.id.as_str()).collect();
            let mut here = here(db, &checked.source, file.spec.name, &keys, false).await?;
            mark_settled(db, file.spec.name, &mut here).await?;
            mark_stray(db, file.spec.name, &mut here).await?;
            mark_theirs(db, file.spec.name, &mut here).await?;
            let mut written = Vec::new();
            let mut touched = Vec::new();
            for row in chunk {
                let found = here.get(&row.id);
                let mut what = fate(&checked.source, file.spec.name, found, &row.fingerprint(), overwrite);
                if what == Fate::Same && found.is_some_and(|h| h.given_again(row)) {
                    what = Fate::Kept;
                }
                let stand = around.reach.of(file.spec.name, &row.id);
                if stand == Stand::Take && matches!(what, Fate::New | Fate::Changed) {
                    touched.push((row, here.get(&row.id).map(|h| h.target)));
                }
                match stand {
                    Stand::NotChosen => counts.left += 1,
                    Stand::Here | Stand::Frozen if what != Fate::Same => counts.held += 1,
                    _ if ASKED.contains(&file.spec.name) && matches!(what, Fate::New | Fate::Changed) => written.push((row, what)),
                    _ => counts.add(what),
                }
            }
            counts.needs_person.append(&mut program::clubs(db, &around.listed, links, file.spec.name, &touched).await?);
            if !written.is_empty() {
                let rows: Vec<_> = written.iter().map(|(r, _)| (*r, here.get(&r.id).map(|h| h.target))).collect();
                let mut found = around.listed.look_at(db, &checked.source, None, links, file.spec.name, &rows).await?;
                counts.waiting.append(&mut found.waiting);
                for (row, what) in written {
                    if let Some(message) = found.told.remove(&row.id) {
                        told.push(json!({ "severity": "warning", "file": file.spec.name, "line": row.line, "old_id": row.id, "message": message }));
                    }
                    match found.refused.remove(&row.id) {
                        Some(Refusal { column, message, kind }) => {
                            counts.refused += 1;
                            refused.push(json!({ "severity": "refused", "file": file.spec.name, "line": row.line, "old_id": row.id, "column": column, "message": message, "kind": kind, "value": row.id }));
                        }
                        None => counts.add(what),
                    }
                }
            }
        }
        if around.whole {
            counts.missing = missing(db, checked, file.spec.name, &file.rows).await?;
            counts.needs_person.append(&mut program::gone(db, checked, file.spec.name).await?);
            if file.spec.name == "price_changes" {
                let (_, mut found) = around.listed.look_at_gone(db, checked, None, links).await?;
                counts.waiting.append(&mut found.waiting);
                refused.extend(gone_prices("refused", found.refused.into_iter().map(|(id, r)| (id, r.message, Some(r.kind)))));
                told.extend(gone_prices("warning", found.told.into_iter().map(|(id, message)| (id, message, None))));
            }
        }
        out.push(counts);
    }
    // Refusals first, so the limit never hides one behind the rest.
    refused.append(&mut told);
    Ok((out, refused))
}

/// Rows loaded before that this file no longer has. A refused row still counts as gone from what was accepted.
async fn missing(db: &mut PgConnection, checked: &Checked, file: &str, rows: &[Row]) -> Result<i64> {
    let refused: Vec<&str> =
        checked.problems.iter().filter(|p| p.file == file && p.severity == Severity::Refused).filter_map(|p| p.old_id.as_deref()).collect();
    let keys: Vec<&str> = rows.iter().map(|r| r.id.as_str()).chain(refused).collect();
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM platform.import_record r WHERE source = $1 AND file = $2
         AND NOT EXISTS (SELECT 1 FROM unnest($3::text[]) k WHERE k = r.source_key)",
    )
    .bind(&checked.source)
    .bind(file)
    .bind(keys)
    .fetch_one(db)
    .await?;
    Ok(n)
}

/// Marks what a complete export no longer has, and what is in it again. The records stay as they are.
async fn mark_gone(db: &mut PgConnection, checked: &Checked, file: &str, rows: &[Row], stay: &BTreeSet<String>) -> Result<()> {
    let keys: Vec<&str> = rows
        .iter()
        .map(|r| r.id.as_str())
        .chain(stay.iter().map(String::as_str))
        .chain(checked.problems.iter().filter(|p| p.file == file).filter_map(|p| p.old_id.as_deref()))
        .collect();
    sqlx::query(
        "UPDATE platform.import_record r SET gone_at = CASE WHEN k.key IS NULL THEN now() END
         FROM platform.import_record x LEFT JOIN (SELECT DISTINCT unnest($3::text[]) AS key) k ON k.key = x.source_key
         WHERE r.source = $1 AND r.file = $2 AND x.source = r.source AND x.file = r.file AND x.source_key = r.source_key AND (r.gone_at IS NULL) = (k.key IS NULL)",
    )
    .bind(&checked.source)
    .bind(file)
    .bind(keys)
    .execute(db)
    .await?;
    Ok(())
}

// -------------------------------------------------------------------- writing

/// The statements that write a chunk of one file. Each takes the rows as JSON.
/// The last one returns the id and version of every row written.
pub(crate) fn statements(file: &str) -> &'static [&'static str] {
    match file {
        "clubs" => &["INSERT INTO platform.club AS t (id, name, time_zone, currency, country)
            SELECT id, name, time_zone, currency, country FROM jsonb_to_recordset($1) r(id uuid, name text, time_zone text, currency text, country text)
            ON CONFLICT (id) DO UPDATE SET name = excluded.name, time_zone = excluded.time_zone, currency = excluded.currency, country = excluded.country,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        "people" => &["INSERT INTO people.person AS t (id, first_name, last_name, preferred_name, birth_date, adult_said, category, home_club_id, status, joined_on)
            SELECT id, first_name, last_name, preferred_name, birth_date, adult_said, category, home_club_id, coalesce(status, 'active'), joined_on
            FROM jsonb_to_recordset($1) r(id uuid, first_name text, last_name text, preferred_name text, birth_date date, adult_said boolean, category text, home_club_id uuid, status text, joined_on date)
            ON CONFLICT (id) DO UPDATE SET first_name = excluded.first_name, last_name = excluded.last_name, preferred_name = excluded.preferred_name,
              -- files that do not have it take nothing back
              birth_date = excluded.birth_date, adult_said = coalesce(excluded.adult_said, t.adult_said), category = excluded.category, home_club_id = excluded.home_club_id, status = excluded.status, joined_on = excluded.joined_on,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        "old_ids" => &["INSERT INTO people.person_external_ref AS t (id, person_id, system, value)
            SELECT id, person_id, system, value FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, system text, value text)
            ON CONFLICT (id) DO UPDATE SET person_id = excluded.person_id, system = excluded.system, value = excluded.value,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        "contacts" => &[
            // A row that becomes somebody else's, or says something else, leaves behind the email it was, so that it still
            // counts as one they had.
            "INSERT INTO people.person_contact (id, person_id, kind, value, label, ended_at, created_at)
             SELECT gen_random_uuid(), c.person_id, c.kind, c.value, c.label, now(), c.created_at FROM people.person_contact c
             JOIN jsonb_to_recordset($1) r(id uuid, person_id uuid, kind text, value text) ON r.id = c.id
             WHERE c.kind = 'email' AND c.ended_at IS NULL AND (r.person_id <> c.person_id OR r.kind <> c.kind OR lower(r.value) IS DISTINCT FROM lower(c.value))",
            // A new primary takes over from the old one before it is written.
            "UPDATE people.person_contact c SET is_primary = false FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, kind text, is_primary boolean)
             WHERE r.is_primary AND c.person_id = r.person_id AND c.kind = r.kind AND c.is_primary AND c.id <> r.id",
            // One that waits for a person is over from the moment it is written, and begins when it is written without waiting.
            "INSERT INTO people.person_contact AS t (id, person_id, kind, value, label, line1, line2, city, region, postal_code, country, is_primary, ended_at)
             SELECT id, person_id, kind, value, label, line1, line2, city, region, postal_code, country, coalesce(is_primary, false), CASE WHEN waits THEN now() END
             FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, kind text, value text, label text, line1 text, line2 text, city text, region text, postal_code text, country text, is_primary boolean, waits boolean)
             ORDER BY coalesce(is_primary, false)
             ON CONFLICT (id) DO UPDATE SET person_id = excluded.person_id, kind = excluded.kind, value = excluded.value, label = excluded.label, line1 = excluded.line1,
               line2 = excluded.line2, city = excluded.city, region = excluded.region, postal_code = excluded.postal_code, country = excluded.country,
               is_primary = excluded.is_primary, ended_at = CASE WHEN t.ended_at > t.created_at OR excluded.ended_at IS NOT NULL THEN t.ended_at END,
               version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "households" => &["INSERT INTO people.household AS t (id, name, primary_person_id)
            SELECT id, name, primary_person_id FROM jsonb_to_recordset($1) r(id uuid, name text, primary_person_id uuid)
            ON CONFLICT (id) DO UPDATE SET name = excluded.name, primary_person_id = excluded.primary_person_id,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        // Rows that have ended go first, so someone can leave and come back in one import.
        "household_members" => &["INSERT INTO people.household_member AS t (id, household_id, person_id, role, joined_on, left_on)
            SELECT id, household_id, person_id, coalesce(role, 'other'), joined_on, left_on
            FROM jsonb_to_recordset($1) r(id uuid, household_id uuid, person_id uuid, role text, joined_on date, left_on date) ORDER BY left_on NULLS LAST
            ON CONFLICT (id) DO UPDATE SET household_id = excluded.household_id, person_id = excluded.person_id, role = excluded.role, joined_on = excluded.joined_on,
              left_on = excluded.left_on, version = t.version + 1, updated_at = now() RETURNING id, version"],
        "relationships" => &["INSERT INTO people.relationship AS t (id, from_person_id, to_person_id, kind, rights, starts_on, ends_on)
            SELECT r.id, from_person_id, to_person_id, kind, coalesce(rights, k.default_rights), starts_on, ends_on
            FROM jsonb_to_recordset($1) r(id uuid, from_person_id uuid, to_person_id uuid, kind text, rights text[], starts_on date, ends_on date)
            JOIN people.relationship_kind k ON k.code = r.kind
            ON CONFLICT (id) DO UPDATE SET from_person_id = excluded.from_person_id, to_person_id = excluded.to_person_id, kind = excluded.kind, rights = excluded.rights,
              starts_on = excluded.starts_on, ends_on = excluded.ends_on, version = t.version + 1, updated_at = now() RETURNING id, version"],
        "plans" => &["INSERT INTO catalog.plan AS t (id, name, description, billing_cadence, commitment_months, notice_days, people_covered)
            SELECT id, name, description, billing_cadence, commitment_months, notice_days, coalesce(people_covered, 1)
            FROM jsonb_to_recordset($1) r(id uuid, name text, description text, billing_cadence text, commitment_months int, notice_days int, people_covered int)
            ON CONFLICT (id) DO UPDATE SET name = excluded.name, description = excluded.description, billing_cadence = excluded.billing_cadence,
              commitment_months = excluded.commitment_months, notice_days = excluded.notice_days, people_covered = excluded.people_covered,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        "memberships" => &[
            "INSERT INTO billing.account (id, person_id, club_id, currency)
             SELECT gen_random_uuid(), payer_person_id, club_id, currency FROM jsonb_to_recordset($1) r(payer_person_id uuid, club_id uuid, currency text)
             GROUP BY 2, 3, 4 ON CONFLICT DO NOTHING",
            "INSERT INTO memberships.membership AS t (id, account_id, plan_id, club_id, state, starts_on, ends_on, commitment_ends_on, billed_through, payment_method_was)
             SELECT r.id, a.id, plan_id, r.club_id, state, starts_on, ends_on, commitment_ends_on, billed_through, payment_method_id
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, club_id uuid, currency text, plan_id uuid, state text, starts_on date, ends_on date, commitment_ends_on date, billed_through date, payment_method_id text)
             JOIN billing.account a ON a.person_id = r.payer_person_id AND a.club_id = r.club_id AND a.currency = r.currency
             ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, plan_id = excluded.plan_id, club_id = excluded.club_id, state = excluded.state, starts_on = excluded.starts_on,
               ends_on = excluded.ends_on, void_from = CASE WHEN excluded.state = 'ended' THEN t.void_from END, commitment_ends_on = excluded.commitment_ends_on, billed_through = excluded.billed_through, payment_method_was = excluded.payment_method_was, next_on = NULL, version = t.version + 1, updated_at = now()",
            "DELETE FROM memberships.membership_price_line l USING jsonb_to_recordset($1) r(id uuid) WHERE l.membership_id = r.id AND l.reason <> 'imported'",
            "INSERT INTO memberships.membership_price_line AS t (id, membership_id, amount_minor, currency, reason, starts_on)
             SELECT gen_random_uuid(), id, amount, currency, 'imported', starts_on FROM jsonb_to_recordset($1) r(id uuid, amount bigint, currency text, starts_on date)
             ON CONFLICT (membership_id) WHERE reason = 'imported' DO UPDATE SET amount_minor = excluded.amount_minor, currency = excluded.currency, starts_on = excluded.starts_on, ends_on = NULL",
            "SELECT m.id, m.version FROM memberships.membership m JOIN jsonb_to_recordset($1) r(id uuid) ON r.id = m.id",
        ],
        "membership_people" => &["INSERT INTO memberships.membership_person AS t (id, membership_id, person_id, role, starts_on, ends_on)
            SELECT r.id, membership_id, person_id, coalesce(role, 'holder'), coalesce(r.starts_on, m.starts_on), r.ends_on
            FROM jsonb_to_recordset($1) r(id uuid, membership_id uuid, person_id uuid, role text, starts_on date, ends_on date)
            JOIN memberships.membership m ON m.id = r.membership_id ORDER BY r.ends_on NULLS LAST
            ON CONFLICT (id) DO UPDATE SET membership_id = excluded.membership_id, person_id = excluded.person_id, role = excluded.role, starts_on = excluded.starts_on,
              ends_on = excluded.ends_on, version = t.version + 1, updated_at = now() RETURNING id, version"],
        "freezes" => &[
            "UPDATE memberships.membership m SET next_on = least(m.next_on, platform.today(m.club_id)) FROM jsonb_to_recordset($1) r(membership_id uuid) WHERE m.id = r.membership_id",
            "DELETE FROM memberships.membership_freeze f USING jsonb_to_recordset($1) r(membership_id uuid) WHERE f.membership_id = r.membership_id AND f.undated",
            "INSERT INTO memberships.membership_freeze AS t (id, membership_id, starts_on, ends_on, reason)
            SELECT id, membership_id, starts_on, ends_on, reason FROM jsonb_to_recordset($1) r(id uuid, membership_id uuid, starts_on date, ends_on date, reason text)
            ON CONFLICT (id) DO UPDATE SET membership_id = excluded.membership_id, starts_on = excluded.starts_on, ends_on = excluded.ends_on, reason = excluded.reason,
              version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "payment_methods" => &[
            "INSERT INTO billing.account (id, person_id, club_id, currency)
             SELECT gen_random_uuid(), payer_person_id, club_id, c.currency FROM jsonb_to_recordset($1) r(payer_person_id uuid, club_id uuid) JOIN platform.club c ON c.id = r.club_id
             GROUP BY 2, 3, 4 ON CONFLICT DO NOTHING",
            "UPDATE billing.payment_method p SET is_default = false
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, club_id uuid, is_default boolean), platform.club c, billing.account a
             WHERE r.is_default AND c.id = r.club_id AND a.person_id = r.payer_person_id AND a.club_id = c.id AND a.currency = c.currency
               AND p.account_id = a.id AND p.is_default AND p.id <> r.id",
            "INSERT INTO billing.payment_method AS t (id, account_id, provider, token_ref, payer_ref, kind, label, expires_on, is_default, last_four, agreed_on, ended_on, merchant_account, said_default)
             SELECT r.id, a.id, provider, token_ref, payer_ref, kind, label, expires_on, coalesce(is_default, false), last_four, agreed_on, ended_on, merchant_account, coalesce(said_default, false)
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, club_id uuid, provider text, token_ref text, payer_ref text, kind text, label text, expires_on date, is_default boolean,
               last_four text, agreed_on date, ended_on date, merchant_account text, said_default boolean)
             JOIN platform.club c ON c.id = r.club_id JOIN billing.account a ON a.person_id = r.payer_person_id AND a.club_id = c.id AND a.currency = c.currency
             ORDER BY coalesce(is_default, false)
             ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, provider = excluded.provider, token_ref = excluded.token_ref, payer_ref = excluded.payer_ref,
               kind = excluded.kind, label = excluded.label, expires_on = excluded.expires_on, is_default = excluded.is_default,
               last_four = excluded.last_four, agreed_on = excluded.agreed_on, ended_on = excluded.ended_on, merchant_account = excluded.merchant_account, said_default = excluded.said_default,
               -- What was proved holds for as long as it is about the same thing.
               proof = CASE WHEN (t.token_ref, t.payer_ref, t.kind, t.last_four, t.merchant_account) IS NOT DISTINCT FROM (excluded.token_ref, excluded.payer_ref, excluded.kind, excluded.last_four, excluded.merchant_account) THEN t.proof END,
               version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "balances" => &[
            "INSERT INTO billing.account (id, person_id, club_id, currency)
             SELECT gen_random_uuid(), person_id, club_id, currency FROM jsonb_to_recordset($1) r(person_id uuid, club_id uuid, currency text)
             GROUP BY 2, 3, 4 ON CONFLICT DO NOTHING",
            // What was posted before for this row is taken back in full, on the account it was posted to, or the one that took it over.
            "WITH old AS (SELECT gen_random_uuid() AS txn, coalesce(a.merged_into, a.id) AS account_id, o.amount_minor, a.currency, r.as_of, r.actor
               FROM jsonb_to_recordset($1) r(id uuid, as_of date, actor jsonb) JOIN billing.opening_balance o ON o.id = r.id JOIN billing.account a ON a.id = o.account_id
               WHERE o.amount_minor <> 0)
             INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor)
             SELECT gen_random_uuid(), txn, as_of, side.code, CASE side.code WHEN 'receivable' THEN account_id END, side.sign * amount_minor, currency, 'Opening balance replaced', actor
             FROM old, (VALUES ('receivable', -1), ('opening', 1)) side(code, sign)",
            "WITH new AS (SELECT gen_random_uuid() AS txn, a.id AS account_id, r.amount, r.currency, r.as_of, r.actor
               FROM jsonb_to_recordset($1) r(person_id uuid, club_id uuid, currency text, amount bigint, as_of date, actor jsonb)
               JOIN billing.account a ON a.person_id = r.person_id AND a.club_id = r.club_id AND a.currency = r.currency WHERE r.amount <> 0)
             INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor)
             SELECT gen_random_uuid(), txn, as_of, side.code, CASE side.code WHEN 'receivable' THEN account_id END, side.sign * amount, currency, 'Opening balance', actor
             FROM new, (VALUES ('receivable', 1), ('opening', -1)) side(code, sign)",
            "INSERT INTO billing.opening_balance AS t (id, account_id, amount_minor, as_of)
             SELECT r.id, a.id, amount, as_of FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, club_id uuid, currency text, amount bigint, as_of date)
             JOIN billing.account a ON a.person_id = r.person_id AND a.club_id = r.club_id AND a.currency = r.currency
             ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, amount_minor = excluded.amount_minor, as_of = excluded.as_of,
               version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "price_changes" => &[
            "UPDATE memberships.membership m SET next_on = least(m.next_on, platform.today(m.club_id)) FROM jsonb_to_recordset($1) r(membership_id uuid) WHERE m.id = r.membership_id",
            "INSERT INTO memberships.brought_price AS t (id, membership_id, starts_on, ends_on, amount_minor, reason)
            SELECT id, membership_id, starts_on, ends_on, amount, reason
            FROM jsonb_to_recordset($1) r(id uuid, membership_id uuid, starts_on date, ends_on date, amount bigint, reason text)
            ON CONFLICT (id) DO UPDATE SET membership_id = excluded.membership_id, starts_on = excluded.starts_on, ends_on = excluded.ends_on, amount_minor = excluded.amount_minor,
              reason = excluded.reason, version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "invoices" => &[
            "INSERT INTO billing.account (id, person_id, club_id, currency)
             SELECT gen_random_uuid(), payer_person_id, club_id, currency FROM jsonb_to_recordset($1) r(payer_person_id uuid, club_id uuid, currency text)
             GROUP BY 2, 3, 4 ON CONFLICT DO NOTHING",
            "INSERT INTO billing.old_invoice AS t (id, account_id, membership_id, number, description, issued_on, due_on, period_from, period_to, amount_minor, open_minor)
             SELECT r.id, a.id, membership_id, number, description, issued_on, due_on, period_from, period_to, amount, coalesce(open, 0)
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, club_id uuid, membership_id uuid, number text, description text, issued_on date, due_on date,
               period_from date, period_to date, amount bigint, open bigint, currency text)
             JOIN billing.account a ON a.person_id = r.payer_person_id AND a.club_id = r.club_id AND a.currency = r.currency
             ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, membership_id = excluded.membership_id, number = excluded.number, description = excluded.description,
               issued_on = excluded.issued_on, due_on = excluded.due_on, period_from = excluded.period_from, period_to = excluded.period_to, amount_minor = excluded.amount_minor,
               open_minor = excluded.open_minor, version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "payments" => &[
            "INSERT INTO billing.account (id, person_id, club_id, currency)
             SELECT gen_random_uuid(), payer_person_id, club_id, currency FROM jsonb_to_recordset($1) r(payer_person_id uuid, club_id uuid, currency text)
             GROUP BY 2, 3, 4 ON CONFLICT DO NOTHING",
            // The provider may have told of it before the file came. It is one payment.
            "UPDATE billing.old_payment p SET id = r.id, heard_by = 'file' FROM jsonb_to_recordset($1) r(id uuid, provider text, payment_ref text)
             WHERE p.provider = r.provider AND p.payment_ref = r.payment_ref AND p.heard_by = 'notice' AND p.id <> r.id",
            "INSERT INTO billing.old_payment AS t (id, account_id, membership_id, invoice_id, paid_on, period_from, period_to, kind, cause, result, amount_minor, refunded_minor,
               method_was, provider, payment_ref, merchant_account, dispute)
             SELECT r.id, a.id, membership_id, invoice_id, paid_on, period_from, period_to, kind, coalesce(cause, 'other'), result, amount, coalesce(refunded, 0),
               payment_method_id, provider, payment_ref, merchant_account, dispute
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, club_id uuid, membership_id uuid, invoice_id uuid, paid_on date, period_from date, period_to date, kind text,
               cause text, result text, amount bigint, refunded bigint, currency text, payment_method_id text, provider text, payment_ref text, merchant_account text, dispute text)
             JOIN billing.account a ON a.person_id = r.payer_person_id AND a.club_id = r.club_id AND a.currency = r.currency
             ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, membership_id = excluded.membership_id, invoice_id = excluded.invoice_id, paid_on = excluded.paid_on,
               period_from = excluded.period_from, period_to = excluded.period_to, kind = excluded.kind, cause = excluded.cause,
               result = CASE excluded.result WHEN 'pending' THEN t.result ELSE excluded.result END, amount_minor = excluded.amount_minor,
               refunded_minor = greatest(excluded.refunded_minor, least(t.refunded_minor, excluded.amount_minor)), method_was = excluded.method_was, provider = excluded.provider,
               payment_ref = excluded.payment_ref, merchant_account = excluded.merchant_account, dispute = coalesce(excluded.dispute, t.dispute),
               version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "notes" => &["INSERT INTO people.person_note AS t (id, person_id, body, author, written_at)
            SELECT id, person_id, body, author, written_at FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, body text, author text, written_at timestamptz)
            ON CONFLICT (id) DO UPDATE SET person_id = excluded.person_id, body = excluded.body, author = excluded.author, written_at = excluded.written_at,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        other => unreachable!("{other} is not in the format"),
    }
}

/// Writes a contact as a load would, and gives back its version.
pub(crate) async fn write_contact(db: &mut PgConnection, row: &Value) -> Result<i32> {
    let all = statements("contacts");
    let data = Value::Array(vec![row.clone()]);
    let mut version = 0;
    for (n, sql) in all.iter().enumerate() {
        if n + 1 < all.len() {
            sqlx::query(*sql).bind(&data).execute(&mut *db).await?;
        } else {
            (_, version) = sqlx::query_as::<_, (Uuid, i32)>(*sql).bind(&data).fetch_one(&mut *db).await?;
        }
    }
    Ok(version)
}

struct Writing<'a> {
    /// A person allowed it.
    allowed: bool,
    batch: Uuid,
    source: &'a str,
    spec: &'static File,
    actor: &'a Value,
    /// Who decides about rights, emails and birth dates with this load. Without anybody, those wait.
    decided_by: Option<&'a Value>,
}

/// A row on its way in, with its id here and its links resolved.
struct Ready<'a> {
    row: &'a Row,
    target: Uuid,
    fingerprint: String,
    values: Value,
}

impl Writing<'_> {
    /// Turns old ids into ids here. Fails when a row it points at was refused while loading.
    fn resolve(&self, row: &Row, target: Uuid, links: &Links) -> std::result::Result<Value, (&'static str, String)> {
        let mut values = row.values.clone();
        for c in self.spec.columns {
            if let (Kind::Ref(to), Some(old)) = (c.kind, row.text(c.name)) {
                let id = links.find(to, old).ok_or_else(|| (c.name, format!("{} points at a row in {to}.csv that was refused.", c.name)))?;
                values.insert(c.name.into(), json!(id));
            }
        }
        values.insert("id".into(), json!(target));
        if self.spec.name == "balances" {
            values.insert("actor".into(), self.actor.clone());
        }
        Ok(Value::Object(values))
    }

    async fn write(&self, db: &mut PgConnection, rows: &[Ready<'_>]) -> std::result::Result<(), sqlx::Error> {
        if rows.is_empty() {
            return Ok(());
        }
        let data = Value::Array(rows.iter().map(|r| r.values.clone()).collect());
        let all = statements(self.spec.name);
        let (last, before) = all.split_last().ok_or(sqlx::Error::RowNotFound)?;
        for sql in before {
            sqlx::query(*sql).bind(&data).execute(&mut *db).await?;
        }
        let written: Vec<(Uuid, i32)> = sqlx::query_as(*last).bind(&data).fetch_all(&mut *db).await?;
        let versions: HashMap<Uuid, i32> = written.into_iter().collect();
        if versions.len() != rows.len() {
            // Every row must come back. Anything else is a fault here, never something to pass over.
            return Err(sqlx::Error::Protocol(format!("{} of {} rows were written to {}", versions.len(), rows.len(), self.spec.name)));
        }
        self.remember(db, rows, &versions).await?;
        Ok(())
    }

    /// Notes what each row became here, so that the next import knows it again.
    async fn remember(&self, db: &mut PgConnection, rows: &[Ready<'_>], versions: &HashMap<Uuid, i32>) -> std::result::Result<(), sqlx::Error> {
        if self.spec.name == "people" && self.source != HARBOR_SOURCE {
            sqlx::query(
                "INSERT INTO people.person_external_ref (id, person_id, system, value)
                 SELECT gen_random_uuid(), p, $1, v FROM unnest($2::uuid[], $3::text[]) x(p, v) ON CONFLICT (system, value) DO NOTHING",
            )
            .bind(self.source)
            .bind(rows.iter().map(|r| r.target).collect::<Vec<_>>())
            .bind(rows.iter().map(|r| r.row.id.as_str()).collect::<Vec<_>>())
            .execute(&mut *db)
            .await?;
        }
        sqlx::query(
            "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
             SELECT $1, $2, k, f, t, v, $3 FROM unnest($4::text[], $5::text[], $6::uuid[], $7::int[]) x(k, f, t, v)
             ON CONFLICT (source, file, source_key) DO UPDATE SET fingerprint = excluded.fingerprint, target_id = excluded.target_id,
               target_version = excluded.target_version, batch_id = excluded.batch_id, updated_at = now()",
        )
        .bind(self.source)
        .bind(self.spec.name)
        .bind(self.batch)
        .bind(rows.iter().map(|r| r.row.id.as_str()).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.fingerprint.as_str()).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.target).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| versions.get(&r.target).copied().unwrap_or(1)).collect::<Vec<_>>())
        .execute(&mut *db)
        .await?;
        Ok(())
    }
}

/// Why the database refused a row, for the person fixing the file. Anything that is not about the row is not caught.
fn refusal(e: &sqlx::Error) -> Option<String> {
    let e = e.as_database_error()?;
    let code = e.code()?;
    if code == "HB013" {
        return Some("It belongs to somebody whose club Harbor runs now, so an import cannot change it.".into());
    }
    if !code.starts_with("23") && !code.starts_with("22") {
        return None;
    }
    Some(match e.constraint().unwrap_or_default() {
        "person_external_ref_system_value_key" => "This key already belongs to another person in Harbor.".into(),
        "one_payer_of_a_card" => "This payment reference is already stored in Harbor under another row.".into(),
        "one_place_of_a_card" => {
            "This card or account is stored for the same payer at a club that collects in another account at the provider. It is good only there, so a card is needed at this club.".into()
        }
        "opening_balance_account_id_key" => "This payer already has an opening balance at this club, loaded from another row.".into(),
        "household_member_live" => "This person is already in this household in Harbor.".into(),
        "membership_person_live" => "This person is already covered by this membership in Harbor.".into(),
        "old_payment_provider_payment_ref_key" => "Another row has the same provider reference for its payment.".into(),
        "brought_price_once" | "brought_price_from_once" => "Another change of this membership's price is in Harbor for the same days.".into(),
        "membership_person_once" => "This person is covered by this membership twice at the same time.".into(),
        "membership_freeze_once" => "This membership has another freeze on some of these days.".into(),
        "billed_days_stay" => "This membership is billed further than the row says. Harbor would bill those days again.".into(),
        "" => "Harbor could not store one of the values in this row.".into(),
        other => format!("This row breaks a rule Harbor keeps ({other})."),
    })
}

/// Whom and what a row is about, for listing it when it is not applied.
fn about(row: &Row, fingerprint: &str) -> Value {
    let person = ["person_id", "payer_person_id", "to_person_id", "primary_person_id"].iter().find_map(|c| row.text(c));
    let person = person.or(row.text("first_name").map(|_| row.id.as_str()));
    let club = row.text("club_id").or(row.text("home_club_id"));
    json!({ "key": row.id, "club": club, "person": person, "membership": row.text("membership_id"), "session": row.text("session_id"), "values": row.values, "fingerprint": fingerprint })
}

/// Something worth knowing about a row that is loaded all the same.
struct Told {
    line: u64,
    id: String,
    message: String,
}

struct Refused {
    line: u64,
    id: String,
    column: Option<&'static str>,
    message: String,
    /// The same sentence for every row that waits for this, when `message` names somebody.
    kind: Option<&'static str>,
}

/// The rows here that these keys became, in one order.
async fn targets(db: &mut PgConnection, w: &Writing<'_>, keys: &[&str]) -> Result<Vec<Uuid>> {
    let mut all: Vec<Uuid> = here(db, w.source, w.spec.name, keys, false).await?.into_values().map(|h| h.target).collect();
    all.sort_unstable();
    Ok(all)
}

/// Keeps everybody these rows name from being made one with somebody else until they are written. Accounts and classes come
/// before people everywhere, and what is written later comes after them.
async fn hold_named(db: &mut PgConnection, w: &Writing<'_>, chunk: &[Row], links: &Links, named: &[Uuid], there: &[Uuid]) -> Result<()> {
    if named.is_empty() {
        return Ok(());
    }
    if classes::kind(w.spec.name).is_some() {
        let of = links.0.get("class_sessions");
        let sessions: Vec<Uuid> = chunk.iter().filter_map(|row| of?.get(row.text("session_id")?).copied()).collect();
        let clubs: Vec<Uuid> =
            sqlx::query_scalar("SELECT DISTINCT club_id FROM bookings.session WHERE id = ANY($1) ORDER BY 1").bind(&sessions).fetch_all(&mut *db).await?;
        for club in clubs {
            crate::schedule::lock_schedule(db, club).await?;
        }
        sqlx::query("SELECT 1 FROM bookings.session WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(sessions).execute(&mut *db).await?;
    }
    if ["memberships", "payment_methods", "balances"].contains(&w.spec.name) {
        let sql = format!(
            "SELECT 1 FROM billing.account WHERE person_id = ANY($1) OR id IN (SELECT unnest(ARRAY[a.id, a.merged_into]) FROM {} t JOIN billing.account a ON a.id = t.account_id WHERE t.id = ANY($2))
             ORDER BY id FOR KEY SHARE",
            table(w.spec.name)
        );
        sqlx::query(fixed(sql)).bind(named).bind(there).execute(&mut *db).await?;
    }
    sqlx::query("SELECT 1 FROM people.person WHERE id = ANY($1) ORDER BY id FOR KEY SHARE").bind(named).execute(db).await?;
    Ok(())
}

/// Loads one chunk in one transaction, together with the count of what was done.
async fn load_chunk(
    db: &mut PgConnection,
    w: &Writing<'_>,
    chunk: &[Row],
    links: &mut Links,
    counts: &mut Counts,
    overwrite: bool,
    around: &Around,
) -> Result<(Vec<Refused>, Vec<Told>)> {
    use sqlx::Connection;
    let keys: Vec<&str> = chunk.iter().map(|r| r.id.as_str()).collect();
    // Two records can be made one while this waits for them. Then the rows are about the one that was kept.
    loop {
        let named: Vec<Uuid> = chunk.iter().flat_map(|row| w.spec.columns.iter().filter_map(|c| links.person(c, row))).collect();
        let there = targets(db, w, &keys).await?;
        let mut same = true;
        if asks::ASKED.contains(&w.spec.name) {
            asks::hold_people_of(db, w.spec.name, &named, &there).await?;
            same = targets(db, w, &keys).await? == there;
        } else {
            hold_named(db, w, chunk, links, &named, &there).await?;
        }
        if !links.follow_people(db, &named).await? && same {
            break;
        }
    }
    let mut here = here(db, w.source, w.spec.name, &keys, true).await?;
    mark_settled(db, w.spec.name, &mut here).await?;
    mark_stray(db, w.spec.name, &mut here).await?;
    mark_theirs(db, w.spec.name, &mut here).await?;
    let mut refused = Vec::new();
    let mut told = Vec::new();
    let mut ready = Vec::new();
    let mut incoming = Vec::new();
    let mut arrived = Vec::new();
    // Whoever decides about the files decides about the emails and rights in them, also about those that are there already.
    let mut said = asks::Said { own: w.source == HARBOR_SOURCE, ..Default::default() };
    let mut says = |row: &Row, target: Uuid, links: &Links| match (w.spec.name, w.decided_by, row.text("value")) {
        ("contacts", Some(_), Some(email)) => {
            said.emails.extend(w.spec.columns.iter().find_map(|c| links.person(c, row)).map(|whose| (target, whose, email.to_lowercase())));
        }
        ("relationships", Some(_), _) => said.ties.extend(w.resolve(row, target, links).ok().map(|values| (target, values))),
        _ => {}
    };
    let merged: Vec<Option<(Row, bool)>> = chunk
        .iter()
        .map(|row| match around.open.merge(w.spec.name, row)? {
            Merge::Take { change } => {
                arrived.push(change);
                Some((row.clone(), true))
            }
            Merge::Leave => Some((row.clone(), false)),
            Merge::Keep { columns, tell } => {
                told.extend(tell.map(|message| Told { line: row.line, id: row.id.clone(), message }));
                let mut row = row.clone();
                row.values.extend(columns);
                Some((row, true))
            }
        })
        .collect();
    for (sent, merged) in chunk.iter().zip(&merged) {
        let row = sent;
        let fingerprint = row.fingerprint();
        let found = here.get(&row.id);
        let mut what = fate(w.source, w.spec.name, found, &fingerprint, overwrite);
        let mut stays = |what: Fate| {
            if found.is_some_and(|h| h.stray) && matches!(what, Fate::Same | Fate::Kept) {
                let message = "It is still on a closed record that was made one with another. This load left it there, because it was changed in Harbor or a file cannot move it.";
                told.push(Told { line: sent.line, id: sent.id.clone(), message: message.into() });
            }
        };
        match around.reach.of(w.spec.name, &row.id) {
            Stand::NotChosen => {
                counts.left += 1;
                continue;
            }
            Stand::Here | Stand::Frozen if what == Fate::Same => {}
            stand @ (Stand::Here | Stand::Frozen) => {
                stays(Fate::Kept);
                counts.held += 1;
                if stand == Stand::Here {
                    incoming.push(about(row, &fingerprint));
                }
                continue;
            }
            Stand::Take => {}
        }
        let row = match merged {
            // Harbor's own changes were set beside the export, so what comes out is written.
            Some((row, true)) if found.is_some_and(|h| !h.settled) => {
                what = Fate::Changed;
                row
            }
            Some((_, false)) => {
                stays(Fate::Same);
                if let Some(h) = found {
                    says(sent, h.target, links);
                }
                counts.same += 1;
                continue;
            }
            _ => row,
        };
        if matches!(what, Fate::Same | Fate::Kept) {
            stays(what);
            if what == Fate::Same && found.is_some_and(|h| h.given_again(row)) {
                what = Fate::Kept;
                let message = "This right was ended in Harbor, and the files give it again. It stays ended. To give it back, change something about it in your current system, such as its last day, and load the next export.";
                told.push(Told { line: sent.line, id: sent.id.clone(), message: message.into() });
            }
            if let Some(h) = found {
                says(sent, h.target, links);
            }
            counts.add(what);
            continue;
        }
        let target = match found {
            Some(h) => h.target,
            None if w.source == HARBOR_SOURCE => row.id.parse().map_err(|e: uuid::Error| Error::Broken(e.into()))?,
            None => Uuid::now_v7(),
        };
        says(sent, target, links);
        match w.resolve(row, target, links) {
            Ok(values) => ready.push((what, Ready { row, target, fingerprint, values })),
            Err((column, message)) => refused.push(Refused { line: row.line, id: row.id.clone(), column: Some(column), message, kind: None }),
        }
    }
    ready.retain(|(what, r)| {
        let ask = matches!(what, Fate::New) && around.open.may_be(w.spec.name, &r.values);
        if ask {
            let what = if w.spec.name == "freezes" { "freeze of this membership" } else { "membership of this payer on the same plan" };
            let message = format!(
                "A {what} was added in Harbor and may be this one. Under Changed in Harbor, write this number beside it, or say that it is only in Harbor."
            );
            refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some("id"), message, kind: None });
        }
        !ask
    });
    if program::matters(w.spec.name) && !ready.is_empty() {
        // Who charges a club stays as it is until these rows are written.
        sqlx::query("SELECT platform.steady()").execute(&mut *db).await?;
        if !w.allowed {
            let rows: Vec<_> = ready.iter().map(|(what, r)| (r.row, (!matches!(what, Fate::New)).then_some(r.target))).collect();
            let clubs = program::clubs(db, &around.listed, links, w.spec.name, &rows).await?;
            if !clubs.is_empty() {
                return Err(program::needs_person(&clubs));
            }
        }
    }
    if ASKED.contains(&w.spec.name) && !ready.is_empty() {
        let rows: Vec<_> = ready.iter().map(|(what, r)| (r.row, (!matches!(what, Fate::New)).then_some(r.target))).collect();
        let mut found = around.listed.look_at(db, w.source, Some(w.batch), links, w.spec.name, &rows).await?;
        counts.waiting.append(&mut found.waiting);
        ready.retain_mut(|(_, r)| {
            if let Some(Refusal { column, message, kind }) = found.refused.remove(&r.row.id) {
                refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some(column), message, kind: Some(kind) });
                return false;
            }
            if let Some(message) = found.told.remove(&r.row.id) {
                told.push(Told { line: r.row.line, id: r.row.id.clone(), message });
            }
            if let Some(day) = found.billed.remove(&r.row.id) {
                r.values["billed_through"] = json!(day);
            }
            true
        });
    }
    if ["membership_people", "freezes", "price_changes"].contains(&w.spec.name) {
        // A membership that was changed here is worked out from those changes, so a new row from a file would be lost.
        let of = |r: &Ready| r.values["membership_id"].as_str().and_then(|m| m.parse::<Uuid>().ok());
        let ids: Vec<Uuid> = ready.iter().filter_map(|r| of(&r.1)).collect();
        let changed: Vec<(Uuid,)> =
            sqlx::query_as("SELECT membership_id FROM memberships.membership_start WHERE membership_id = ANY($1)").bind(ids).fetch_all(&mut *db).await?;
        let changed: HashSet<Uuid> = changed.into_iter().map(|c| c.0).collect();
        ready.retain(|(_, r)| {
            let held = of(r).is_some_and(|m| changed.contains(&m));
            if held {
                let message = "This membership was changed in Harbor since. Make this change there.".into();
                refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some("membership_id"), message, kind: None });
            }
            !held
        });
    }
    if w.spec.name == "price_changes" {
        let of = |r: &Ready| r.values["membership_id"].as_str().and_then(|m| m.parse::<Uuid>().ok());
        let ids: Vec<Uuid> = ready.iter().filter_map(|r| of(&r.1)).collect();
        let currencies: HashMap<Uuid, String> =
            sqlx::query_as("SELECT m.id, a.currency::text FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = ANY($1)")
                .bind(ids)
                .fetch_all(&mut *db)
                .await?
                .into_iter()
                .collect();
        ready.retain(|(_, r)| {
            let Some(theirs) = of(r).and_then(|m| currencies.get(&m)) else { return true };
            let same = r.values["currency"].as_str() == Some(theirs);
            if !same {
                let message = format!("This membership is paid in {theirs}.");
                refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some("currency"), message, kind: None });
            }
            same
        });
    }
    let (fates, mut ready): (Vec<Fate>, Vec<Ready>) = ready.into_iter().unzip();
    if classes::kind(w.spec.name).is_some() {
        let written = write_classes(db, w, &mut ready, &mut refused).await?;
        settle(w, links, counts, &ready, fates, written);
        counts.refused += refused.len() as i64;
        keep_incoming(db, w.source, w.spec.name, w.batch, &incoming).await?;
        entered(db, &arrived).await?;
        return Ok((refused, told));
    }
    let rows = ready.iter_mut().map(|r| (r.target, &mut r.values)).collect();
    let held = asks::hold_back(db, w.batch, w.spec.name, rows, said, w.decided_by).await?;
    let mut together = db.begin().await?;
    let written: Vec<bool> = match w.write(&mut together, &ready).await {
        Ok(()) => {
            together.commit().await?;
            vec![true; ready.len()]
        }
        Err(e) if refusal(&e).is_some() => {
            together.rollback().await?;
            // One bad row must not hold back the rest, so they go in one at a time.
            let mut written = Vec::with_capacity(ready.len());
            for one in ready.chunks(1) {
                let mut alone = db.begin().await?;
                match w.write(&mut alone, one).await {
                    Ok(()) => {
                        alone.commit().await?;
                        written.push(true);
                    }
                    Err(e) => {
                        alone.rollback().await?;
                        let Some(message) = refusal(&e) else { return Err(e.into()) };
                        refused.push(Refused { line: one[0].row.line, id: one[0].row.id.clone(), column: None, message, kind: None });
                        written.push(false);
                    }
                }
            }
            written
        }
        Err(e) => return Err(e.into()),
    };
    let kept: Vec<(Uuid, &Value)> = ready.iter().zip(&written).filter(|(_, ok)| **ok).map(|(r, _)| (r.target, &r.values)).collect();
    held.keep(db, w.batch, w.spec.name, &kept, w.actor, w.decided_by).await?;
    settle(w, links, counts, &ready, fates, written);
    counts.refused += refused.len() as i64;
    keep_incoming(db, w.source, w.spec.name, w.batch, &incoming).await?;
    entered(db, &arrived).await?;
    Ok((refused, told))
}

/// Counts what was written and lets later rows point at it.
fn settle(w: &Writing<'_>, links: &mut Links, counts: &mut Counts, ready: &[Ready<'_>], fates: Vec<Fate>, written: Vec<bool>) {
    for ((row, fate), _) in ready.iter().zip(fates).zip(written).filter(|(_, ok)| *ok) {
        counts.add(fate);
        links.add(w.spec.name, row.row.id.clone(), row.target);
    }
}

/// Classes go in one at a time, because a room or a coach may be taken. Two that swap a room both fit
/// once the other has moved, so what was refused is tried again for as long as that helps.
async fn write_classes(db: &mut PgConnection, w: &Writing<'_>, ready: &mut [Ready<'_>], refused: &mut Vec<Refused>) -> Result<Vec<bool>> {
    let sites = classes::hold(db, &ready.iter().map(|r| &r.values).collect::<Vec<_>>()).await?;
    let by = classes::quiet(w.actor);
    let mut written = vec![false; ready.len()];
    let mut why: HashMap<usize, String> = HashMap::new();
    let mut left: Vec<usize> = (0..ready.len()).collect();
    while !left.is_empty() {
        let before = left.len();
        let mut again = Vec::new();
        for n in left {
            let row = &mut ready[n];
            let key = Ref { system: w.source, value: &row.row.id };
            match classes::put(db, &by, &sites, w.spec.name, key, &row.values).await {
                Ok((id, version)) => {
                    row.target = id;
                    w.remember(db, std::slice::from_ref(row), &HashMap::from([(id, version)])).await?;
                    written[n] = true;
                }
                Err(Error::Told(p)) => {
                    why.insert(n, p.detail);
                    again.push(n);
                }
                Err(e) => return Err(e),
            }
        }
        if again.len() == before {
            left = again;
            break;
        }
        left = again;
    }
    for n in left {
        let row = ready[n].row;
        refused.push(Refused { line: row.line, id: row.id.clone(), column: None, message: why.remove(&n).unwrap_or_default(), kind: None });
    }
    Ok(written)
}

// ----------------------------------------------------------------------- jobs

/// Keeps their order, because the first problem of a line is the cause of the others.
async fn save_problems(db: &mut PgConnection, batch: Uuid, problems: &[Value]) -> Result<()> {
    for chunk in problems.chunks(1_000) {
        sqlx::query(
            "INSERT INTO platform.import_problem (batch_id, severity, file, line, source_key, column_name, message, their_file, their_line, kind, value)
             SELECT $1, severity, file, line, old_id, \"column\", message, their_file, their_line, kind, value
             FROM ROWS FROM (jsonb_to_recordset($2) AS (severity text, file text, line bigint, old_id text, \"column\" text, message text, their_file text, their_line bigint, kind text, value text))
               WITH ORDINALITY r(severity, file, line, old_id, \"column\", message, their_file, their_line, kind, value, place)
             WHERE NOT EXISTS (SELECT 1 FROM platform.import_problem p WHERE p.batch_id = $1 AND (p.file, p.severity, p.source_key, p.message) = (r.file, r.severity, r.old_id, r.message))
             ORDER BY r.place",
        )
        .bind(batch)
        .bind(Value::Array(chunk.to_vec()))
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// Marks the import failed with a reason a person can act on.
async fn fail(app: &App, batch: Uuid, e: Error) -> Result<()> {
    let told = match &e {
        Error::Told(p) => p.detail.clone(),
        Error::Broken(e) => {
            tracing::error!(error = %format!("{e:#}"), %batch, "an import stopped");
            "Something went wrong in Harbor. What was loaded so far is safe. Try again to carry on from there.".into()
        }
    };
    sqlx::query("UPDATE platform.import_batch SET state = 'failed', failure = $2, updated_at = now() WHERE id = $1")
        .bind(batch)
        .bind(told)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Reads and checks the files, and works out what a load would do.
pub async fn check(app: &App, batch: Uuid) -> Result<()> {
    match check_now(app, batch).await {
        Ok(()) => Ok(()),
        Err(e) => fail(app, batch, e).await,
    }
}

/// What the files of an import turned out to be.
enum Found {
    Rows(Box<Checked>, Links, Origin, String),
    /// Another system's files, which a person has to look at first.
    Theirs(Vec<bring::Sketch>),
}

/// Where rows were in the files that were sent. Empty when those were in Harbor's own format.
#[derive(Default)]
struct Origin {
    places: HashMap<(String, u64), (String, u64)>,
    /// Rows left out or not kept, with the reason.
    told: Vec<((String, u64), String)>,
}

impl Origin {
    fn mark(&self, mut problem: Value) -> Value {
        let line = problem["line"].as_u64().unwrap_or_default();
        if let Some((file, line)) = self.places.get(&(problem["file"].as_str().unwrap_or_default().to_string(), line)) {
            problem["their_file"] = json!(file);
            problem["their_line"] = json!(line);
        }
        problem
    }
}

async fn read_and_check(app: &App, batch: Uuid, reading: Reading) -> Result<Found> {
    let told = |e: check::Unreadable| Error::invalid("files", e.0);
    let mut folder = stored_folder(app, batch, reading).await?;
    let mut origin = Origin::default();
    let mut sum = program::sum(&folder, None);
    if !folder.contains_key(format::MANIFEST) {
        let beside = bring::own(&mut folder);
        let (recipe, made_at): (Option<Value>, DateTime<Utc>) =
            sqlx::query_as("SELECT recipe, created_at FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&app.pool).await?;
        let recipe: Option<bring::Recipe> = match (recipe, folder.get(bring::RECIPE_FILE)) {
            (Some(r), _) => Some(serde_json::from_value(r)?),
            (None, Some(file)) => {
                Some(serde_json::from_slice(file).map_err(|e| Error::invalid("files", format!("{} could not be read: {e}.", bring::RECIPE_FILE)))?)
            }
            (None, None) => feeds::recipe(app, batch, &folder).await?,
        };
        sum = program::sum(&folder, recipe.as_ref().map(|r| json!(r)).as_ref());
        // The day the import was made, so that a check and a load after midnight agree.
        let made = tokio::task::spawn_blocking(move || {
            let tables = bring::read(&folder)?;
            Ok(match recipe {
                Some(r) => {
                    let day = day_of_import(&r.defaults.time_zone, made_at);
                    Ok(bring::convert(&tables, &r, day))
                }
                None => Err(tables.iter().map(bring::sketch).collect()),
            })
        });
        match made.await.map_err(|e| Error::Broken(e.into()))?.map_err(told)? {
            Ok(Converted { folder: own, places, left, differing }) => {
                (folder, origin) = (own, Origin { places, told: [left, differing].concat() });
                folder.extend(beside);
            }
            Err(sketches) => return Ok(Found::Theirs(sketches)),
        }
    }
    let source = check::source_name(&folder).map_err(told)?;
    let mut db = app.pool.acquire().await?;
    let links = Links::read(&mut db, &source).await?;
    let known = links.known();
    // Reading a large folder is all processor work, so it is kept off the request threads.
    let checked = tokio::task::spawn_blocking(move || check::check(&folder, &known)).await.map_err(|e| Error::Broken(e.into()))?.map_err(told)?;
    Ok(Found::Rows(Box::new(checked), links, origin, sum))
}

async fn check_now(app: &App, batch: Uuid) -> Result<()> {
    let (checked, mut links, origin, files_sum) = match read_and_check(app, batch, Reading::Check).await? {
        Found::Rows(checked, links, origin, sum) => (checked, links, origin, sum),
        Found::Theirs(sketches) => return crate::mapping::ask(app, batch, sketches).await,
    };
    let mut tx = app.pool.begin().await?;
    let mut around = around(&mut tx, batch, &checked, &mut links).await?;
    // Finding rows that were typed in there since is part of a load, so here it is undone again.
    sqlx::query("SAVEPOINT look").execute(&mut *tx).await?;
    around.open.adopt(&mut tx, &checked, batch).await?;
    around.listed.renumber(&mut tx, &checked.source, batch, &mut links).await?;
    let (preview, twice) = Box::pin(preview(&mut tx, &checked, false, &around, &links)).await?;
    sqlx::query("ROLLBACK TO SAVEPOINT look").execute(&mut *tx).await?;
    sqlx::query("DELETE FROM platform.import_problem WHERE batch_id = $1").bind(batch).execute(&mut *tx).await?;
    // Refusals first, so the limit never hides one behind a warning.
    let mut problems: Vec<_> = checked.problems.iter().collect();
    problems.sort_by_key(|p| p.severity == Severity::Warning);
    let refused = problems.partition_point(|p| p.severity == Severity::Refused);
    let mut problems = problems
        .into_iter()
        .take(refused.clamp(MAX_PROBLEMS, MAX_REFUSED))
        .map(|p| Ok(origin.mark(serde_json::to_value(p)?)))
        .collect::<std::result::Result<Vec<_>, serde_json::Error>>()?;
    problems.extend(twice.into_iter().take(MAX_PROBLEMS.saturating_sub(problems.len())).map(|p| origin.mark(p)));
    let told = origin.told.iter().take(MAX_PROBLEMS.saturating_sub(problems.len()));
    problems.extend(
        told.map(|((file, line), why)| json!({ "severity": "warning", "file": file, "line": line, "message": why, "their_file": file, "their_line": line })),
    );
    save_problems(&mut tx, batch, &problems).await?;
    let total: usize = checked.files.iter().map(|f| f.rows.len()).sum();
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'ready', source = $2, preview = $3, rows_total = $4, rows_done = 0, counts = '[]', reconcile = NULL,
           files_sum = $5, more_refused = $6, failure = NULL, updated_at = now() WHERE id = $1 AND state = 'checking'",
    )
    .bind(batch)
    .bind(&checked.source)
    .bind(json!(preview))
    .bind(total as i32)
    .bind(&files_sum)
    .bind(refused > MAX_REFUSED)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    feeds::arrived(app, batch).await
}

async fn around(db: &mut PgConnection, batch: Uuid, checked: &Checked, links: &mut Links) -> Result<Around> {
    let (whole, last_for, chosen): (bool, Option<Uuid>, Option<Value>) =
        sqlx::query_as("SELECT whole, last_for, chosen FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&mut *db).await?;
    let chosen: Option<Chosen> = chosen.map(serde_json::from_value).transpose()?;
    // Leaving people out is not the same as their being gone.
    let whole = whole && chosen.as_ref().is_none_or(Chosen::is_empty);
    let mut reach = reach(db, checked, last_for, chosen.as_ref()).await?;
    let mut listed = Listed::read(db, checked).await?;
    listed.whole = whole;
    listed.leave_out(checked, &mut reach, links);
    links.follow_everybody(db).await?;
    Ok(Around { reach, open: Open::read(db, &checked.source).await?, whole, listed })
}

/// Loads what was checked. Returns false when time ran out and there is more to do.
/// Safe to run again after a stop: it carries on after the last chunk that was saved.
pub async fn load(app: &App, batch: Uuid, deadline: Option<Instant>) -> Result<bool> {
    match load_now(app, batch, deadline).await {
        Ok(done) => Ok(done),
        Err(e) if program::is_for_a_person(&e) => hold(app, batch, e).await.map(|()| true),
        Err(e) => fail(app, batch, e).await.map(|()| true),
    }
}

/// Puts a load that only a person may do back to where one can look at it. One that wrote rows already says that it stopped.
async fn hold(app: &App, batch: Uuid, e: Error) -> Result<()> {
    let why = e.to_string();
    let mut tx = app.pool.begin().await?;
    let actor: Option<Value> = sqlx::query_scalar(
        "UPDATE platform.import_batch SET state = CASE rows_done WHEN 0 THEN 'ready' ELSE 'failed' END, held_why = ARRAY[$2],
           failure = CASE rows_done WHEN 0 THEN NULL ELSE $2 END, updated_at = now() WHERE id = $1 AND state = 'loading' RETURNING started_by",
    )
    .bind(batch)
    .bind(why)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(actor) = actor {
        event(&mut tx, &actor, "import.held", ("import", batch), 1, json!({ "reasons": 1 })).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// How long a turn waits for another that holds the source before it hands the job back.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Loads while holding the source, so two loads from one source never run together.
async fn load_now(app: &App, batch: Uuid, deadline: Option<Instant>) -> Result<bool> {
    use sqlx::Connection;
    let row = sqlx::query("SELECT source, state FROM platform.import_batch WHERE id = $1")
        .bind(batch)
        .fetch_optional(&app.pool)
        .await?
        .ok_or_else(|| Error::not_found("import"))?;
    if row.get::<String, _>("state") != "loading" {
        return Ok(true);
    }
    let source: String = row.get("source");
    let key = crate::db::lock_key(&format!("import {source}"));
    // Held by this connection, so it is freed even when this program is stopped half way.
    let mut lock = app.pool.acquire().await?.detach();
    let asked = Instant::now();
    while !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut lock).await? {
        // The holder may have been stopped and its connection not cleared yet. That is not the
        // same as done, so the job goes back in the queue. With no deadline there is no queue.
        if deadline.is_some() && asked.elapsed() >= LOCK_WAIT {
            tracing::warn!(%batch, "another load from this source is still running");
            lock.close().await?;
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ended = load_held(app, batch, &source, deadline).await;
    // Freed before this turn ends, because the next one may start at once.
    crate::db::let_go(lock, key).await?;
    ended
}

async fn load_held(app: &App, batch: Uuid, source: &str, deadline: Option<Instant>) -> Result<bool> {
    // Read only now that nobody else is loading. It may have been finished in the meantime.
    let Some(row) = sqlx::query(
        "SELECT overwrite, rows_done, counts, started_by, decided_by, allowed_by, files_sum FROM platform.import_batch WHERE id = $1 AND state = 'loading'",
    )
    .bind(batch)
    .fetch_optional(&app.pool)
    .await?
    else {
        return Ok(true);
    };
    let overwrite: bool = row.get("overwrite");
    let allowed_by: Option<Value> = row.get("allowed_by");
    let allowed = allowed_by.is_some();
    // Whoever allowed it stands for what comes in.
    let actor: Value = allowed_by.unwrap_or_else(|| row.get("started_by"));
    let files_sum: Option<String> = row.get("files_sum");
    let decided_by: Option<Value> = row.get("decided_by");
    let done: i32 = row.get("rows_done");
    let counts: Value = row.get("counts");
    let mut done = done as usize;
    let mut all: Vec<Counts> = serde_json::from_value(counts)?;

    let Found::Rows(checked, mut links, origin, sum) = read_and_check(app, batch, Reading::Load).await? else {
        return Err(Error::conflict("Say what the files are before loading them."));
    };
    if checked.source != source || files_sum.is_some_and(|s| s != sum) {
        return Err(Error::conflict("The files changed since they were checked. Check them again."));
    }
    let mut tx = app.pool.begin().await?;
    let mut around = around(&mut tx, batch, &checked, &mut links).await?;
    for (file, key, id) in around.open.adopt(&mut tx, &checked, batch).await? {
        links.add(file, key, id);
    }
    around.listed.renumber(&mut tx, source, batch, &mut links).await?;
    if !allowed && done == 0 {
        // As a whole, so nothing of it is in Harbor when a person has to look first.
        let (counts, _) = Box::pin(preview(&mut tx, &checked, overwrite, &around, &links)).await?;
        let clubs: BTreeSet<String> = counts.into_iter().flat_map(|c| c.needs_person).collect();
        if !clubs.is_empty() {
            return Err(program::needs_person(&clubs));
        }
    }
    tx.commit().await?;
    let mut start = 0;
    let mut moved = false;
    for file in &checked.files {
        let end = start + file.rows.len();
        let at = all.iter().position(|c| c.file == file.spec.name).unwrap_or_else(|| {
            all.push(Counts { file: file.spec.name.into(), rows: file.total as i64, refused: (file.total - file.rows.len()) as i64, ..Default::default() });
            all.len() - 1
        });
        while done < end {
            // Each turn saves at least one chunk, so a load always gets to the end.
            if moved && deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(false);
            }
            moved = true;
            let from = done - start;
            let chunk = &file.rows[from..(from + CHUNK).min(file.rows.len())];
            let writing = Writing { allowed, batch, source, spec: file.spec, actor: &actor, decided_by: decided_by.as_ref() };
            let mut tx = app.pool.begin().await?;
            follow(&mut tx).await?;
            let (refused, told) = Box::pin(load_chunk(&mut tx, &writing, chunk, &mut links, &mut all[at], overwrite, &around)).await?;
            let told = told.into_iter().map(|t| json!({ "severity": "warning", "file": file.spec.name, "line": t.line, "old_id": t.id, "message": t.message }));
            let told: Vec<Value> = told.map(|p| origin.mark(p)).collect();
            save_problems(&mut tx, batch, &told).await?;
            let refused: Vec<Value> = refused
                .into_iter()
                .map(|r| json!({ "severity": "refused", "file": file.spec.name, "line": r.line, "old_id": r.id, "column": r.column, "message": r.message, "kind": r.kind, "value": r.kind.map(|_| &r.id) }))
                .map(|p| origin.mark(p))
                .collect();
            save_problems(&mut tx, batch, &refused).await?;
            done += chunk.len();
            sqlx::query("UPDATE platform.import_batch SET rows_done = $2, counts = $3, updated_at = now() WHERE id = $1")
                .bind(batch)
                .bind(done as i32)
                .bind(json!(all))
                .execute(&mut *tx)
                .await?;
            crate::billing::payments::stop_what_is_wrong(app, &mut tx, None).await?;
            tx.commit().await?;
        }
        start = end;
    }
    if !crate::moving_payments::settling::settle(app, source, deadline).await? {
        return Ok(false);
    }

    let mut tx = app.pool.begin().await?;
    if around.whole {
        if !allowed {
            sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
        }
        for file in &checked.files {
            let clubs = if allowed { BTreeSet::new() } else { program::gone(&mut tx, &checked, file.spec.name).await? };
            if !clubs.is_empty() {
                return Err(program::needs_person(&clubs));
            }
            let n = missing(&mut tx, &checked, file.spec.name, &file.rows).await?;
            let mut stay = BTreeSet::new();
            if file.spec.name == "price_changes" {
                let (keys, mut found) = around.listed.look_at_gone(&mut tx, &checked, Some(batch), &links).await?;
                stay = keys;
                let mut told = gone_prices("refused", found.refused.into_iter().map(|(id, r)| (id, r.message, Some(r.kind))));
                told.extend(gone_prices("warning", found.told.into_iter().map(|(id, message)| (id, message, None))));
                save_problems(&mut tx, batch, &told).await?;
                if let Some(c) = all.iter_mut().find(|c| c.file == file.spec.name) {
                    c.waiting.append(&mut found.waiting);
                }
            }
            mark_gone(&mut tx, &checked, file.spec.name, &file.rows, &stay).await?;
            // An empty file says nothing about what is still on.
            if !file.rows.is_empty() {
                follow(&mut tx).await?;
                classes::gone(&mut tx, &classes::quiet(&actor), file.spec.name, source).await?;
                crate::moving_payments::settling::taken_back(&mut tx, file.spec.name, source).await?;
            }
            if let Some(c) = all.iter_mut().find(|c| c.file == file.spec.name) {
                c.missing = n;
            }
        }
        around.open.seen_gone(&mut tx, &checked).await?;
    }
    asks::drop_idle(&mut tx, batch).await?;
    // An answer was for this load. The next change is asked about again.
    sqlx::query("UPDATE platform.incoming_change SET settled_at = NULL WHERE source = $1 AND file = 'memberships' AND fingerprint = $2")
        .bind(source)
        .bind(twice::AGREED)
        .execute(&mut *tx)
        .await?;
    Box::pin(whose::note(&mut tx, batch, &checked)).await?;
    let proof = reconcile(&mut tx, &checked, &around.reach).await?;
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'done', counts = $2, reconcile = $3, failure = NULL, finished_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(batch)
    .bind(json!(all))
    .bind(json!(proof))
    .execute(&mut *tx)
    .await?;
    let sum = |f: fn(&Counts) -> i64| all.iter().map(f).sum::<i64>();
    let told = json!({
        "source": source, "created": sum(|c| c.created), "updated": sum(|c| c.updated), "same": sum(|c| c.same),
        "kept": sum(|c| c.kept), "refused": sum(|c| c.refused), "held": sum(|c| c.held), "reconciled": proof.agrees,
        "decided_by": decided_by.as_ref().map(|by| json!({ "kind": by["kind"], "id": by["id"] })),
    });
    moves::loaded(&mut tx, batch, source).await?;
    audit(&mut tx, &actor, "import.finished", ("import", batch), None, None, Some(told.clone())).await?;
    event(&mut tx, &actor, "import.finished", ("import", batch), 1, told).await?;
    crate::billing::payments::stop_what_is_wrong(app, &mut tx, None).await?;
    tx.commit().await?;
    Ok(true)
}

// ------------------------------------------------------------------ reconcile

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileProof {
    pub file: String,
    pub rows: i64,
    /// In Harbor with exactly this content.
    pub loaded: i64,
    /// In Harbor with a change made there since.
    pub kept: i64,
    pub refused: i64,
    /// Neither loaded nor refused. Anything but zero is a fault.
    pub unaccounted: i64,
    /// Not this import's to write: Harbor runs them, or nobody chose them.
    #[serde(default)]
    pub left: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MoneyProof {
    /// `memberships` for prices, `balances` for what is owed, `invoices` and `payments` for what was before.
    pub file: String,
    pub club: String,
    pub currency: String,
    pub files_minor: i64,
    pub harbor_minor: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Reconcile {
    /// Every row is accounted for and all money agrees.
    pub agrees: bool,
    pub files: Vec<FileProof>,
    pub money: Vec<MoneyProof>,
    /// Closed accounts at these clubs that still have something on them. What the payer of the kept account owes is wrong by
    /// that much, until a person moves it with `moveRest`.
    #[serde(default)]
    pub left_over: Vec<ClosedBalance>,
}

/// Compares the files with what Harbor holds now, reading Harbor's own tables.
pub async fn reconcile(db: &mut PgConnection, checked: &Checked, reach: &Reach) -> Result<Reconcile> {
    let mut files = Vec::new();
    let mut money = Vec::new();
    let mut left_over = Vec::new();
    for file in &checked.files {
        let name = file.spec.name;
        let mut proof = FileProof {
            file: name.into(),
            rows: file.total as i64,
            loaded: 0,
            kept: 0,
            refused: (file.total - file.rows.len()) as i64,
            unaccounted: 0,
            left: 0,
        };
        let mut expected: HashMap<(String, String), i64> = HashMap::new();
        let mut targets: Vec<Uuid> = Vec::new();
        // Rows that passed the check and were refused by the database while loading.
        // The latest load may also have refused a change to a row that is here.
        let refused: Vec<(String, bool)> = sqlx::query_as(
            "SELECT p.source_key, bool_or(b.id = (SELECT id FROM platform.import_batch WHERE source = $1 AND state IN ('loading', 'done') ORDER BY updated_at DESC LIMIT 1)) FROM platform.import_problem p JOIN platform.import_batch b ON b.id = p.batch_id
             WHERE b.source = $1 AND p.file = $2 AND p.severity = 'refused' AND p.source_key IS NOT NULL GROUP BY 1",
        )
        .bind(&checked.source)
        .bind(name)
        .fetch_all(&mut *db)
        .await?;
        let refused: HashMap<String, bool> = refused.into_iter().collect();
        for chunk in file.rows.chunks(5_000) {
            let keys: Vec<&str> = chunk.iter().map(|r| r.id.as_str()).collect();
            let here = here(db, &checked.source, name, &keys, false).await?;
            for row in chunk {
                if reach.of(name, &row.id) != Stand::Take {
                    proof.left += 1;
                    continue;
                }
                match here.get(&row.id) {
                    None if refused.contains_key(&row.id) => {
                        proof.refused += 1;
                        continue;
                    }
                    Some(h) => {
                        let same = h.fingerprint.as_deref() == Some(&row.fingerprint());
                        if !same && refused.get(&row.id) == Some(&true) {
                            proof.refused += 1;
                            continue;
                        }
                        if same && !h.edited {
                            proof.loaded += 1
                        } else {
                            proof.kept += 1
                        }
                        targets.push(h.target);
                    }
                    None => proof.unaccounted += 1,
                }
                if let (Some(amount), Some(club), Some(currency)) =
                    (row.values.get("amount").and_then(Value::as_i64), row.text("club_id"), row.text("currency"))
                {
                    *expected.entry((club.into(), currency.into())).or_default() += amount;
                }
            }
        }
        if matches!(name, "memberships" | "balances" | "invoices" | "payments") {
            let sql = if name == "invoices" {
                "SELECT a.club_id, a.currency::text, sum(i.amount_minor)::bigint FROM billing.old_invoice i JOIN billing.account a ON a.id = i.account_id WHERE i.id = ANY($1) GROUP BY 1, 2"
            } else if name == "payments" {
                "SELECT a.club_id, a.currency::text, sum(p.amount_minor)::bigint FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE p.id = ANY($1) GROUP BY 1, 2"
            } else if name == "memberships" {
                "SELECT m.club_id, l.currency::text, sum(l.amount_minor)::bigint FROM memberships.membership m
                 JOIN memberships.membership_price_line l ON l.membership_id = m.id AND l.reason = 'imported' WHERE m.id = ANY($1) GROUP BY 1, 2"
            } else {
                // Two accounts made one keep what was posted before on the old one, and what replaces it is on the one that was kept.
                "WITH own AS (SELECT account_id AS id FROM billing.opening_balance WHERE id = ANY($1)),
                 of AS (SELECT id FROM own UNION SELECT a.id FROM billing.account a JOIN own ON own.id = a.merged_into
                   WHERE NOT EXISTS (SELECT 1 FROM billing.opening_balance o WHERE o.account_id = a.id))
                 SELECT a.club_id, l.currency::text, sum(l.amount_minor)::bigint FROM of JOIN billing.account a ON a.id = of.id
                 JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable'
                 WHERE EXISTS (SELECT 1 FROM billing.ledger_entry s WHERE s.txn_id = l.txn_id AND s.ledger_code = 'opening') GROUP BY 1, 2"
            };
            let sums: Vec<(Uuid, String, i64)> = sqlx::query_as(sql).bind(&targets).fetch_all(&mut *db).await?;
            let held: HashMap<(Uuid, String), i64> = sums.into_iter().map(|(c, u, n)| ((c, u), n)).collect();
            let clubs: Vec<&str> = expected.keys().map(|k| k.0.as_str()).collect();
            let club_ids = here_ids(db, &checked.source, "clubs", &clubs).await?;
            if name == "balances" {
                left_over = closed::left_over(db, &club_ids.values().copied().collect::<Vec<_>>()).await?;
            }
            let names: HashMap<Uuid, String> = sqlx::query_as("SELECT id, name FROM platform.club").fetch_all(&mut *db).await?.into_iter().collect();
            let mut lines: Vec<MoneyProof> = expected
                .into_iter()
                .map(|((club, currency), files_minor)| {
                    let id = club_ids.get(&club);
                    MoneyProof {
                        file: name.into(),
                        club: id.and_then(|i| names.get(i)).cloned().unwrap_or(club),
                        files_minor,
                        harbor_minor: id.and_then(|i| held.get(&(*i, currency.clone()))).copied().unwrap_or(0),
                        currency,
                    }
                })
                .collect();
            lines.sort_by(|a, b| (&a.club, &a.currency).cmp(&(&b.club, &b.currency)));
            money.append(&mut lines);
        }
        files.push(proof);
    }
    let agrees = files.iter().all(|f| f.unaccounted == 0) && money.iter().all(|m| m.files_minor == m.harbor_minor) && left_over.is_empty();
    Ok(Reconcile { agrees, files, money, left_over })
}

async fn here_ids(db: &mut PgConnection, source: &str, file: &str, keys: &[&str]) -> Result<HashMap<String, Uuid>> {
    Ok(here(db, source, file, keys, false).await?.into_iter().map(|(k, h)| (k, h.target)).collect())
}

/// Reconciles a folder that is not stored, for the command line.
pub async fn reconcile_folder(app: &App, folder: &Folder) -> Result<Reconcile> {
    let (checked, mut links) = check_folder(app, folder).await?;
    let mut db = app.pool.acquire().await?;
    let mut reach = reach(&mut db, &checked, None, None).await?;
    Listed::read(&mut db, &checked).await?.leave_out(&checked, &mut reach, &mut links);
    reconcile(&mut db, &checked, &reach).await
}

async fn check_folder(app: &App, folder: &Folder) -> Result<(Checked, Links)> {
    let told = |e: check::Unreadable| Error::invalid("files", e.0);
    let source = check::source_name(folder).map_err(told)?;
    let mut db = app.pool.acquire().await?;
    let links = Links::read(&mut db, &source).await?;
    Ok((check::check(folder, &links.known()).map_err(told)?, links))
}

pub async fn preview_folder(app: &App, folder: &Folder, overwrite: bool) -> Result<(Checked, Vec<Counts>)> {
    let (checked, mut links) = check_folder(app, folder).await?;
    let mut db = app.pool.acquire().await?;
    let mut reach = reach(&mut db, &checked, None, None).await?;
    let mut listed = Listed::read(&mut db, &checked).await?;
    listed.whole = true;
    listed.leave_out(&checked, &mut reach, &mut links);
    links.follow_everybody(&mut db).await?;
    let around = Around { reach, open: Open::read(&mut db, &checked.source).await?, whole: true, listed };
    let (counts, _) = Box::pin(preview(&mut db, &checked, overwrite, &around, &links)).await?;
    Ok((checked, counts))
}

/// Brings in a folder for somebody who looked at it, with every right and birth date in it.
pub async fn run_folder(app: &App, folder: &Folder, name: &str, overwrite: bool, actor: &Value) -> Result<Import> {
    bring_folder(app, folder, name, overwrite, actor, true).await
}

/// Checks and loads a folder the way the back office does, waiting for the end.
pub async fn bring_folder(app: &App, folder: &Folder, name: &str, overwrite: bool, actor: &Value, allow_rights: bool) -> Result<Import> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.import_batch (id, name, state, overwrite, started_by, counts) VALUES ($1, $2, 'checking', $3, $4, '[]')")
        .bind(id)
        .bind(name)
        .bind(overwrite)
        .bind(actor)
        .execute(&app.pool)
        .await?;
    for (n, (file, bytes)) in folder.iter().enumerate() {
        let key = format!("imports/{id}/{n}");
        app.files.put(&key, bytes.clone()).await?;
        sqlx::query("INSERT INTO platform.import_file (batch_id, name, object_key, size_bytes) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(file)
            .bind(key)
            .bind(bytes.len() as i64)
            .execute(&app.pool)
            .await?;
    }
    check(app, id).await?;
    let state = fetch(app, id).await?.state;
    if state == "mapping" {
        return Err(Error::conflict(
            "These files are in another system's shape. Send them once in the back office, under Move data, to say what each column is. Then save its mapping.json beside the files.",
        ));
    }
    if state == "ready" {
        begin_load(&mut *app.pool.acquire().await?, id, &LoadChoice { overwrite, ..Default::default() }, Some(actor), allow_rights).await?;
        app.run(Job::Load(id), None).await?;
    }
    fetch(app, id).await
}

/// Whether two entries of the log are about the same person, key or program.
fn same(a: &Value, b: &Value) -> bool {
    a["kind"] == b["kind"] && a["id"] == b["id"]
}

/// `by` is the person who loads it, or nobody when a program does. With `decides` they also decide about the rights, emails
/// and birth dates in it. That counts only for files that they sent and matched themselves, since nobody else's have been
/// seen by them.
pub(crate) async fn begin_load(db: &mut PgConnection, id: Uuid, choice: &LoadChoice, by: Option<&Value>, decides: bool) -> Result<()> {
    use sqlx::Connection;
    let mut tx = db.begin().await?;
    let row = sqlx::query(
        "SELECT source, state, started_by, mapped_by, recipe IS NOT NULL AS matched, files_sum, preview FROM platform.import_batch WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::not_found("import"))?;
    let source: Option<String> = row.get("source");
    let (state, Some(source)) = (row.get::<String, _>("state"), source) else {
        return Err(Error::conflict("Check the files before loading them."));
    };
    if !matches!(state.as_str(), "ready" | "failed") {
        return Err(Error::conflict("This import is not waiting to be loaded."));
    }
    let files_sum: Option<String> = row.get("files_sum");
    let seen: Vec<Counts> = row.get::<Option<Value>, _>("preview").map(serde_json::from_value).transpose()?.unwrap_or_default();
    let clubs: BTreeSet<String> = seen.into_iter().flat_map(|c| c.needs_person).collect();
    let sent_by = row.get::<Value, _>("started_by");
    match by {
        None if choice.overwrite => return Err(Error::forbidden("Only a person who signed in can replace what was changed in Harbor. A key cannot.")),
        None if !clubs.is_empty() => return Err(program::needs_person(&clubs)),
        // They allow the files they saw, and not what a program sent since.
        Some(_) if choice.files_sum.is_some() && choice.files_sum != files_sum => {
            return Err(Error::conflict("The files changed since you looked at them. Look at them again."));
        }
        Some(_) if choice.files_sum.is_none() && files_sum.is_some() && !clubs.is_empty() && program::is_program(&sent_by) => {
            return Err(Error::invalid(
                "files_sum",
                "A program sent these files, and they change what members pay. Send the files_sum of the import you looked at.",
            ));
        }
        _ => {}
    }
    let matcher: Option<Value> = row.get("mapped_by");
    let decided_by = by.filter(|who| decides && same(&sent_by, who) && matcher.map_or(!row.get::<bool, _>("matched"), |m| same(&m, who)));
    moves::before_load(&mut tx, id, &source, choice.last_for).await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("start {source}"))).execute(&mut *tx).await?;
    let busy: Option<(String,)> =
        sqlx::query_as("SELECT name FROM platform.import_batch WHERE source = $1 AND state = 'loading' LIMIT 1").bind(&source).fetch_optional(&mut *tx).await?;
    if let Some((name,)) = busy {
        return Err(Error::conflict(format!("Another import from this source is loading now: {name}. Wait for it to finish.")));
    }
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'loading', overwrite = $2, last_for = coalesce($3, last_for), chosen = coalesce($4, chosen), held_why = '{}', failure = NULL,
           allowed_by = $5, decided_by = $6, updated_at = now() WHERE id = $1",
    )
        .bind(id)
        .bind(choice.overwrite)
        .bind(choice.last_for)
        .bind(choice.chosen.as_ref().map(|c| json!(c)))
        .bind(by)
        .bind(decided_by)
        .execute(&mut *tx)
        .await?;
    if let Some(by) = by.filter(|_| program::is_program(&sent_by)) {
        let after = json!({ "source": source, "files_sum": files_sum, "clubs": clubs });
        audit(&mut tx, by, "import.allowed", ("import", id), None, None, Some(after)).await?;
    }
    tx.commit().await?;
    Ok(())
}

// --------------------------------------------------------------------- routes

#[derive(Serialize, ToSchema)]
pub struct Import {
    pub id: Uuid,
    pub name: String,
    /// The old system, from harbor.json.
    pub source: Option<String>,
    /// `receiving`, `checking`, `mapping` (say what the files are), `ready`, `loading`, `done` or `failed`.
    pub state: String,
    pub started_by: String,
    /// An API key or a regular delivery sent it, and no person.
    pub sent_by_program: bool,
    pub overwrite: bool,
    pub preview: Option<Vec<Counts>>,
    pub counts: Vec<Counts>,
    pub rows_total: i32,
    pub rows_done: i32,
    pub reconcile: Option<Reconcile>,
    pub failure: Option<String>,
    pub warnings: i64,
    /// Rights over somebody, emails of those who hold them, and birth dates that wait for a person to allow them.
    pub waiting: i64,
    /// Who allowed those that came with it, when that was whoever sent the files.
    pub decided_by: Option<String>,
    /// The files were in another system's shape, so there is a mapping to look at.
    pub mapped: bool,
    /// Everything there was, or only what changed since the delivery before.
    pub whole: bool,
    /// When the export was made in the other system.
    pub taken_at: Option<DateTime<Utc>>,
    /// Why this waits for a person. Nothing of it was loaded.
    pub held_why: Vec<String>,
    /// Clubs Harbor charges where this changes what somebody pays. Only a person can load it.
    pub needs_person: BTreeSet<String>,
    /// Stands for exactly these files, as they were checked. Send it with the load.
    pub files_sum: Option<String>,
    /// The person who loaded what a program sent.
    pub allowed_by: Option<String>,
    pub chosen: Option<Chosen>,
    pub last_for: Option<Uuid>,
    /// Clubs of this source where Harbor charges nobody, because the system before still does until somebody switches.
    pub charged_there: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str =
    "SELECT b.*, (SELECT count(*) FROM platform.import_problem WHERE batch_id = b.id AND severity = 'warning') AS warnings,
       (SELECT count(*) FROM platform.import_ask WHERE batch_id = b.id AND settled_at IS NULL) AS waiting,
       ARRAY(SELECT c.name FROM platform.import_record r JOIN platform.club c ON c.id = r.target_id JOIN platform.run_by p ON p.club_id = c.id AND p.area = 'payments' AND p.runner = 'there'
         WHERE r.file = 'clubs' AND r.source = b.source AND b.state = 'done' ORDER BY 1) AS charged_there FROM platform.import_batch b";

pub(crate) fn import(r: &sqlx::postgres::PgRow) -> Result<Import> {
    let counts: Value = r.get("counts");
    let preview: Option<Vec<Counts>> = r.get::<Option<Value>, _>("preview").map(serde_json::from_value).transpose()?;
    let (started_by, allowed_by): (Value, Option<Value>) = (r.get("started_by"), r.get("allowed_by"));
    Ok(Import {
        id: r.get("id"),
        name: r.get("name"),
        source: r.get("source"),
        state: r.get("state"),
        sent_by_program: program::is_program(&started_by),
        started_by: started_by["name"].as_str().unwrap_or("Harbor").into(),
        needs_person: preview.iter().flatten().flat_map(|c| c.needs_person.clone()).collect(),
        files_sum: r.get("files_sum"),
        allowed_by: allowed_by.filter(|_| program::is_program(&started_by)).and_then(|a| a["name"].as_str().map(Into::into)),
        overwrite: r.get("overwrite"),
        preview,
        counts: if counts.is_array() { serde_json::from_value(counts)? } else { Vec::new() },
        rows_total: r.get("rows_total"),
        rows_done: r.get("rows_done"),
        reconcile: r.get::<Option<Value>, _>("reconcile").map(serde_json::from_value).transpose()?,
        failure: r.get("failure"),
        warnings: r.get("warnings"),
        waiting: r.get("waiting"),
        decided_by: r.get::<Option<Value>, _>("decided_by").and_then(|by| by["name"].as_str().map(String::from)),
        mapped: r.get::<Option<Value>, _>("sketch").is_some(),
        whole: r.get("whole"),
        taken_at: r.get("taken_at"),
        held_why: r.get("held_why"),
        chosen: r.get::<Option<Value>, _>("chosen").map(serde_json::from_value).transpose()?,
        last_for: r.get("last_for"),
        charged_there: r.get("charged_there"),
        created_at: r.get("created_at"),
        finished_at: r.get("finished_at"),
    })
}

pub(crate) async fn fetch(app: &App, id: Uuid) -> Result<Import> {
    let row = sqlx::query(fixed(format!("{COLUMNS} WHERE b.id = $1"))).bind(id).fetch_optional(&app.pool).await?;
    import(&row.ok_or_else(|| Error::not_found("import"))?)
}

pub(crate) async fn of_feed(app: &App, source: &str) -> Result<Vec<Import>> {
    let sql = format!("{COLUMNS} JOIN platform.feed f ON f.id = b.feed_id WHERE f.source = $1 AND b.state <> 'receiving' ORDER BY b.created_at DESC LIMIT 100");
    sqlx::query(fixed(sql)).bind(source).fetch_all(&app.pool).await?.iter().map(import).collect()
}

/// The latest imports.
#[utoipa::path(get, path = "/v1/imports", operation_id = "listImports", tag = "Moving data", responses((status = 200, body = [Import])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Import>>> {
    caller.need("imports.run")?;
    let rows = sqlx::query(fixed(format!("{COLUMNS} WHERE b.state <> 'receiving' ORDER BY b.created_at DESC LIMIT 50"))).fetch_all(&app.pool).await?;
    Ok(Json(rows.iter().map(import).collect::<Result<_>>()?))
}

#[utoipa::path(get, path = "/v1/imports/{id}", operation_id = "readImport", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Import), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Import>> {
    caller.need("imports.run")?;
    Ok(Json(fetch(&app, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewImportFile {
    pub name: String,
    pub size: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewImport {
    /// Spreadsheets as your old system exports them, files in Harbor's format with harbor.json, or one zip of either.
    pub files: Vec<NewImportFile>,
    /// For exports that come again and again. Harbor then loads them by itself when nothing is odd about them.
    pub delivery: Option<Delivery>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[schema(as = FeedDelivery)]
pub struct Delivery {
    /// The short name of the system, as in its earlier imports.
    pub source: String,
    /// False when the files hold only what changed since the delivery before.
    #[serde(default = "yes")]
    pub whole: bool,
    /// When the export was made. An older one than the last is never loaded.
    pub taken_at: Option<DateTime<Utc>>,
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SendTo {
    pub name: String,
    /// Send the file here with PUT within 15 minutes. None when the request is repeated: start another import then.
    pub url: Option<Secret>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Receiving {
    pub id: Uuid,
    pub files: Vec<SendTo>,
}

/// Start an import. Answers with where to send each file.
#[utoipa::path(post, path = "/v1/imports", operation_id = "newImport", tag = "Moving data", request_body = NewImport, responses((status = 201, body = Receiving), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewImport>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    if body.files.is_empty() || body.files.len() > 40 {
        return Err(Error::invalid("files", "Choose the spreadsheets from your old system, or one zip of them."));
    }
    let total: i64 = body.files.iter().map(|f| f.size.max(0)).fold(0, i64::saturating_add);
    if total > MAX_BYTES as i64 {
        return Err(too_large(MAX_BYTES));
    }
    let mut names = HashSet::new();
    for f in &body.files {
        let ok = !f.name.is_empty() && f.name.len() <= 200 && !f.name.contains(['/', '\\', '\0']) && f.size >= 0;
        if !ok || !names.insert(&f.name) {
            return Err(Error::invalid("files", "Each file needs its own plain name."));
        }
    }
    let name = match body.files.iter().find(|f| f.name.to_lowercase().ends_with(".zip")) {
        Some(zip) => zip.name.clone(),
        None if body.files.len() == 1 => body.files[0].name.clone(),
        None => format!("{} files", body.files.len()),
    };
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/imports").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    if let Some(place) = &app.place {
        place.allow_import(tx, body.files.len(), total).await?;
    }
    let id = Uuid::now_v7();
    let actor = caller.actor();
    sqlx::query("INSERT INTO platform.import_batch (id, name, state, started_by, counts) VALUES ($1, $2, 'receiving', $3, '[]')")
        .bind(id)
        .bind(&name)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    if let Some(delivery) = &body.delivery {
        feeds::deliver(tx, id, delivery).await?;
    }
    let mut files = Vec::new();
    for (n, f) in body.files.iter().enumerate() {
        let key = format!("imports/{id}/{n}");
        sqlx::query("INSERT INTO platform.import_file (batch_id, name, object_key, size_bytes) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(&f.name)
            .bind(&key)
            .bind(f.size)
            .execute(&mut **tx)
            .await?;
        let url = match app.files.upload(&key, f.size).await? {
            Upload::Url(url) => url,
            Upload::Here => format!("/v1/imports/{id}/files/{n}"),
        };
        files.push(SendTo { name: f.name.clone(), url: Some(Secret(url)) });
    }
    audit(tx, &actor, "import.started", ("import", id), None, None, Some(json!({ "files": body.files.len() }))).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &Receiving { id, files })?;
    change.finish(&app, answer).await
}

/// Takes a file on a local server, from whoever started the import.
pub async fn receive(State(app): State<App>, caller: Caller, Path((id, n)): Path<(Uuid, usize)>, bytes: Bytes) -> Result<StatusCode> {
    caller.need("imports.run")?;
    let key = format!("imports/{id}/{n}");
    let expected: Option<(i64,)> = sqlx::query_as(
        "SELECT f.size_bytes FROM platform.import_file f JOIN platform.import_batch b ON b.id = f.batch_id WHERE f.object_key = $1 AND b.state = 'receiving' AND b.started_by ->> 'id' = $2",
    )
    .bind(&key)
    .bind(caller.id().to_string())
    .fetch_optional(&app.pool)
    .await?;
    let (size,) = expected.ok_or_else(|| Error::not_found("file waiting"))?;
    if size != bytes.len() as i64 {
        return Err(Error::invalid("files", "The file is not the size that was announced. Send it again."));
    }
    if !matches!(app.files.upload(&key, size).await?, Upload::Here) {
        return Err(Error::not_found("page"));
    }
    app.files.put(&key, bytes.to_vec()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Check the files that were sent. Writes no data. Read the import again until it is `ready`.
#[utoipa::path(post, path = "/v1/imports/{id}/check", operation_id = "checkImport", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 202, body = Import), (status = 409, body = Problem)))]
pub async fn start_check(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<(StatusCode, Json<Import>)> {
    caller.need("imports.run")?;
    let moved = sqlx::query("UPDATE platform.import_batch SET state = 'checking', failure = NULL, updated_at = now() WHERE id = $1 AND state IN ('receiving', 'ready') OR id = $1 AND state = 'failed' AND rows_done = 0")
        .bind(id).execute(&app.pool).await?.rows_affected();
    let now = fetch(&app, id).await?;
    if moved == 0 {
        return Err(Error::conflict("This import cannot be checked now."));
    }
    app.start(Job::Check(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(now)))
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
pub struct LoadChoice {
    /// Replace records that were changed in Harbor since they were loaded. Never taken from a key.
    #[serde(default)]
    pub overwrite: bool,
    /// The move for which this is the last import before the switch.
    pub last_for: Option<Uuid>,
    /// Bring only these people, with everyone who has to come with them.
    pub chosen: Option<Chosen>,
    /// The `files_sum` of the import you looked at. Needed when a program sent the files and they change what members pay.
    pub files_sum: Option<String>,
}

/// Whether this caller decides about the rights, emails and birth dates in the files. A person at every club does for
/// files they sent themselves, right after signing in.
async fn decides(app: &App, caller: &Caller, id: Uuid) -> Result<bool> {
    let who = caller.actor();
    let started_by: Option<Value> = sqlx::query_scalar("SELECT started_by FROM platform.import_batch WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    if caller.person().is_err() || !matches!(caller.clubs("people.write"), Ok(None)) || !started_by.is_some_and(|s| same(&s, &who)) {
        return Ok(false);
    }
    let brings = |c: &Counts| asks::ASKED.contains(&c.file.as_str()) && c.rows > c.refused + c.same;
    if fetch(app, id).await?.preview.iter().flatten().any(brings) {
        caller.just_proved()?;
    }
    Ok(caller.just_proved().is_ok())
}

/// Load what was checked. Read the import again until it is `done`. Rights over somebody, another email for whoever holds
/// such rights, a birth date in place of another, and whatever makes an adult of a child or a child of somebody who can
/// sign in are loaded for a person who sent these files, looks after people at every club and signed in within the last
/// ten minutes. For anybody else, such as a key, the rest is loaded and these wait. See `importWaiting`.
/// A key cannot load what changes what somebody pays at a club that Harbor charges, and never sends `overwrite`.
#[utoipa::path(post, path = "/v1/imports/{id}/load", operation_id = "loadImport", tag = "Moving data", params(("id" = Uuid, Path)), request_body = LoadChoice, responses((status = 202, body = Import), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn start_load(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<LoadChoice>) -> Result<(StatusCode, Json<Import>)> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    let mut db = app.pool.acquire().await?;
    let cards: Option<bool> =
        sqlx::query_scalar("SELECT coalesce(preview, '[]') @> '[{\"file\": \"payment_methods\"}]' FROM platform.import_batch WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    drop(db);
    // Which card is charged for whom is said by a person who has just signed in.
    if cards == Some(true) {
        caller.proved_person()?;
    }
    let person = (!caller.is_key()).then(|| caller.actor());
    let decides = decides(&app, &caller, id).await?;
    begin_load(&mut *app.pool.acquire().await?, id, &body, person.as_ref(), decides).await?;
    app.start(Job::Load(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(fetch(&app, id).await?)))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ImportProblem {
    pub id: i64,
    /// `refused` or `warning`.
    pub severity: String,
    pub file: String,
    pub line: Option<i64>,
    pub old_id: Option<String>,
    pub column: Option<String>,
    pub message: String,
    /// Where the row is in the file you sent, when that was not in Harbor's format.
    pub their_file: Option<String>,
    pub their_line: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ProblemFind {
    pub file: Option<String>,
    /// The id of the last one you have.
    pub after: Option<i64>,
}

const PROBLEMS: &str =
    "SELECT id, severity, file, line, source_key AS old_id, column_name AS \"column\", message, their_file, their_line FROM platform.import_problem";

/// What was refused or is worth knowing, 100 at a time.
#[utoipa::path(get, path = "/v1/imports/{id}/problems", operation_id = "importProblems", tag = "Moving data", params(("id" = Uuid, Path), ProblemFind), responses((status = 200, body = [ImportProblem])))]
pub async fn problems(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ProblemFind>) -> Result<Json<Vec<ImportProblem>>> {
    caller.need("imports.run")?;
    let sql = format!("{PROBLEMS} WHERE batch_id = $1 AND id > $2 AND ($3::text IS NULL OR file = $3) ORDER BY id LIMIT 100");
    Ok(Json(sqlx::query_as(fixed(sql)).bind(id).bind(q.after.unwrap_or(0)).bind(q.file).fetch_all(&app.pool).await?))
}

/// The same list as a spreadsheet file.
#[utoipa::path(get, path = "/v1/imports/{id}/problems.csv", operation_id = "importProblemsFile", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn problems_file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need("imports.run")?;
    let all: Vec<ImportProblem> =
        sqlx::query_as(fixed(format!("{PROBLEMS} WHERE batch_id = $1 ORDER BY file, line, id"))).bind(id).fetch_all(&app.pool).await?;
    let mut out = csv::Writer::from_writer(Vec::new());
    let broken = |e: csv::Error| Error::Broken(e.into());
    out.write_record(["file", "line", "id", "column", "result", "reason"]).map_err(broken)?;
    for p in all {
        // A value starting like a formula would run when the file is opened in a spreadsheet.
        let plain = |v: String| if v.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{v}") } else { v };
        out.write_record([
            plain(p.their_file.unwrap_or(p.file)),
            p.their_line.or(p.line).map(|l| l.to_string()).unwrap_or_default(),
            plain(p.old_id.unwrap_or_default()),
            plain(p.column.unwrap_or_default()),
            p.severity,
            plain(p.message),
        ])
        .map_err(broken)?;
    }
    let bytes = out.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"import-problems.csv\"")], bytes)
        .into_response())
}

/// Blank files with the right headings.
pub fn blank() -> Folder {
    let mut folder: Folder = FILES.iter().map(|f| (format!("{}.csv", f.name), f.header().into_bytes())).collect();
    folder.insert(format::MANIFEST.into(), format::manifest("old-system").into_bytes());
    folder
}

pub fn zip_up(folder: &Folder) -> anyhow::Result<Vec<u8>> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in folder {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())?;
        zip.write_all(bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// Blank files to fill in, as a zip.
#[utoipa::path(get, path = "/v1/imports/template", operation_id = "importTemplate", tag = "Moving data", responses((status = 200, content_type = "application/zip", body = Vec<u8>)))]
pub async fn template(caller: Caller) -> Result<Response> {
    caller.need("imports.run")?;
    Ok(([(header::CONTENT_TYPE, "application/zip"), (header::CONTENT_DISPOSITION, "attachment; filename=\"harbor-blank-files.zip\"")], zip_up(&blank())?)
        .into_response())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[sqlx::test(migrator = "crate::db::MIGRATIONS")]
    async fn problems_keep_their_order_and_are_said_once(pool: sqlx::PgPool) {
        let mut db = pool.acquire().await.unwrap();
        // Enough of another import for the database to choose its own way through them.
        let batch = |n: u128| Uuid::from_u128(n);
        for n in 1..=2 {
            sqlx::query("INSERT INTO platform.import_batch (id, name, state, started_by, counts) VALUES ($1, 'Old', 'checking', '{}', '[]')")
                .bind(batch(n))
                .execute(&mut *db)
                .await
                .unwrap();
        }
        let all: Vec<Value> = (0..3_000)
            .map(|n| json!({ "severity": "refused", "file": "people", "line": n, "old_id": format!("P{n}"), "message": format!("Row {n} is wrong.") }))
            .collect();
        save_problems(&mut db, batch(1), &all).await.unwrap();
        sqlx::query("ANALYZE platform.import_problem").execute(&mut *db).await.unwrap();
        for _ in 0..2 {
            save_problems(&mut db, batch(2), &all[..300]).await.unwrap();
            let lines: Vec<i64> = sqlx::query_scalar("SELECT line FROM platform.import_problem WHERE batch_id = $1 ORDER BY id")
                .bind(batch(2))
                .fetch_all(&mut *db)
                .await
                .unwrap();
            assert_eq!(lines, (0..300).collect::<Vec<_>>());
        }
    }
}
