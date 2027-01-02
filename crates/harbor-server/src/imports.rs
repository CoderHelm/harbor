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
use harbor_core::bring::{self, Converted, Skipped};
use harbor_core::check::{self, Checked, Folder, Known, Row, Severity};
use harbor_core::format::{self, FILES, File, HARBOR_SOURCE, Kind};
use harbor_core::shares::{self, Owing, Part, Payer, Pays, Prices, Unbilled, billed};
use harbor_core::zone::day_of_import;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, Row as _};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::Caller;
use crate::billing::owed::opened_by_import;
use crate::billing::said_paid;
use crate::change::{self, Answer, Begin, Secret, audit, begin_change, event};
use crate::db::{Held, fixed};
use crate::error::{Error, Problem, Result, Sent};
use crate::files::Upload;
use crate::hosted;
use crate::moves::balances::{self, Lost};
use crate::moves::choose::Chosen;
use crate::moves::classes;
use crate::moves::handback::{Merge, Open, entered};
use crate::moves::owner::{Reach, Stand, ids, keep_incoming, reach};
use crate::moves::payers::{LeftOut, SentRow, SkippedRows, SkippedSum, still_billed};
use crate::moves::{self, feeds};
use crate::schedule::outside::Ref;

mod changed;
mod currency;
pub(crate) mod prices;
pub(crate) mod program;
pub mod twice;
mod whose;

pub use currency::OtherCurrency;
use twice::{Arrival, Listed, Refusal};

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
    let told = made
        .left
        .iter()
        .map(|(at, why)| (at, why))
        .chain(made.differing.iter().map(|(at, why, _)| (at, why)))
        .map(|((file, line), why)| format!("{file} line {line}: warning: {why}"))
        .collect();
    Ok((made.folder, told))
}

pub(crate) async fn stored_folder(app: &App, batch: Uuid) -> Result<Folder> {
    let files: Vec<(String, String)> =
        sqlx::query_as("SELECT name, object_key FROM platform.import_file WHERE batch_id = $1 ORDER BY name").bind(batch).fetch_all(&app.pool).await?;
    let most = if app.place.is_some() { hosted::UNPACKED_BYTES } else { MAX_BYTES };
    let mut folder = Folder::new();
    for (name, key) in files {
        let bytes = app.files.get(&key).await?.ok_or_else(|| Error::conflict(format!("{name} did not arrive. Send the files again.")))?;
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
        "companies" => "people.company",
        // What pays a part is a split, an agreement with a company, or the membership itself when its own payer has the rest.
        "membership_payers" => {
            "(SELECT id, version FROM billing.split UNION ALL SELECT id, 1 FROM memberships.membership_share UNION ALL SELECT id, 1 FROM memberships.membership)"
        }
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
pub(crate) struct Links(HashMap<&'static str, HashMap<String, Uuid>>, HashMap<String, String>);

impl Links {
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
        .fetch_all(&mut *db)
        .await?;
        out.insert(check::REMOVED, removed.into_iter().collect());
        // A part that somebody replaced in Harbor is not the one a file brought, so what the last complete files said counts too.
        let shared: Vec<(String, Uuid, bool)> = sqlx::query_as(
            "WITH p AS (SELECT id, membership_id FROM billing.split WHERE ends_on IS NULL OR ends_on >= platform.today(NULL)
               UNION ALL SELECT id, membership_id FROM memberships.membership_share WHERE ends_on IS NULL OR ends_on >= platform.today(NULL)),
             m AS (SELECT membership_id AS id, bool_or(EXISTS (SELECT 1 FROM platform.import_record r WHERE r.source = $1 AND r.file = 'membership_payers' AND r.target_id = p.id)) AS brought
               FROM p GROUP BY 1),
             k AS (SELECT id::text AS key, id, brought FROM m WHERE $1 = $2
               UNION ALL SELECT r.source_key, m.id, m.brought FROM platform.import_record r JOIN m ON m.id = r.target_id WHERE r.source = $1 AND r.file = 'memberships' AND $1 <> $2)
             SELECT k.key, k.id, k.brought OR EXISTS (SELECT 1 FROM platform.payers_told t CROSS JOIN LATERAL jsonb_array_elements(t.told -> 'parts') x
               WHERE t.source = $1 AND t.membership_key = k.key AND x -> 'who' <> t.told -> 'own' AND (x ->> 'to' IS NULL OR (x ->> 'to')::date >= platform.today(NULL))) FROM k",
        )
        .bind(source)
        .bind(HARBOR_SOURCE)
        .fetch_all(&mut *db)
        .await?;
        out.insert(shares::SHARED, shared.iter().filter(|s| s.2).map(|s| (s.0.clone(), s.1)).collect());
        out.insert(shares::SHARED_HERE, shared.into_iter().map(|s| (s.0, s.1)).collect());
        let never: Vec<(String, NaiveDate, Uuid)> =
            sqlx::query_as("SELECT source_key, starts_on, id FROM platform.never_billed WHERE source = $1").bind(source).fetch_all(&mut *db).await?;
        let billed: Vec<(String, Uuid)> = sqlx::query_as(
            "SELECT r.source_key, m.id FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id WHERE r.source = $1 AND r.file = 'memberships'
               AND (m.billed_through >= m.starts_on OR EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL))",
        )
        .bind(source)
        .fetch_all(&mut *db)
        .await?;
        out.insert(billed::BILLED, billed.into_iter().collect());
        out.insert(billed::ANSWERED, never.into_iter().map(|(key, starts_on, id)| (billed::answer(&key, starts_on), id)).collect());
        Ok(Self(out, HashMap::new()))
    }

    fn find(&self, file: &str, key: &str) -> Option<Uuid> {
        let key = if file == "memberships" { self.1.get(key).map_or(key, String::as_str) } else { key };
        self.0.get(file)?.get(key).copied()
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
    /// Harbor had it changed in the other system after these files were taken from it, so they are older.
    older: bool,
    /// Of a membership with changes of its own, how far its plan is billed.
    billed: Option<BilledTo>,
}

/// How far the plan of a membership is billed that was changed in Harbor.
#[derive(Clone, Copy)]
enum BilledTo {
    /// Harbor has billed no day of it. This is what a file said last.
    There(Option<NaiveDate>),
    /// Harbor bills it, so far up to `last`, and began after `before`. Somebody may have said that it is paid up to a later day, `paid`.
    Here { last: NaiveDate, before: Option<NaiveDate>, paid: Option<NaiveDate> },
}

impl Here {
    /// The last billed day a file gives although all else stays as Harbor has it. What else was sold or changed here bills no day of
    /// the plan, so until Harbor does, only the other system knows that day.
    fn last_day(&self, file: &str, row: &Row) -> Option<NaiveDate> {
        let Some(BilledTo::There(known)) = self.billed.filter(|_| file == "memberships") else { return None };
        billed_day(row).filter(|day| known.is_none_or(|known| *day > known))
    }

    /// Another last billed day in a file, once Harbor has billed.
    fn other_day(&self, file: &str, row: &Row) -> Option<OtherDay> {
        let Some(BilledTo::Here { last, before, paid }) = self.billed.filter(|_| file == "memberships") else { return None };
        let day = billed_day(row).filter(|day| *day < last && Some(*day) != before || *day > paid.unwrap_or(last).max(last))?;
        Some(OtherDay { day, last })
    }
}

/// A last billed day in a file that Harbor does not follow, because Harbor billed the plan up to `last`.
#[derive(Clone, Copy)]
struct OtherDay {
    day: NaiveDate,
    last: NaiveDate,
}

impl OtherDay {
    fn why(&self) -> String {
        format!(
            "Harbor billed this membership up to {}, so the last billed day in this row, {}, isn't followed. If the same days were billed twice, give the member a credit in Harbor.",
            self.last, self.day
        )
    }
}

fn billed_day(row: &Row) -> Option<NaiveDate> {
    row.text("billed_through").and_then(|d| d.parse().ok())
}

async fn here(db: &mut PgConnection, source: &str, file: &str, keys: &[&str], lock: bool) -> Result<HashMap<String, Here>> {
    let table = table(file);
    // Rows of several tables together cannot be held, and the load holds the source anyway.
    let lock = if lock && file != "membership_payers" { "FOR UPDATE OF t" } else { "" };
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
                older: false,
                billed: None,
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
            found.entry(key).or_insert(Here { target, fingerprint: Some(fingerprint), edited: false, gone: false, settled: false, older: false, billed: None });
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
    let class = source != HARBOR_SOURCE && (classes::kind(file).is_some() || file == "old_ids");
    match here {
        None => Fate::New,
        Some(_) if classes::once(file) => Fate::Same,
        Some(h) if h.older => Fate::Same,
        // It was taken back when it went missing, and here it is again.
        Some(h) if class && h.gone => Fate::Changed,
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
    pub waiting: Vec<Arrival>,
    /// Clubs where these rows change what somebody pays, unless another system charges there. A program cannot load them.
    #[serde(default)]
    pub needs_person: BTreeSet<String>,
    /// Those of them where nobody has said yet who charges, such as a new club.
    #[serde(default)]
    pub nobody_said: BTreeSet<String>,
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

/// Of these memberships, the ones that Harbor bills.
async fn charged_here(db: &mut PgConnection, ids: Vec<Uuid>) -> Result<HashSet<Uuid>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = ANY($1) AND platform.billed_by_harbor(m.club_id, a.person_id)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// What Harbor had changed in the other system after these files were taken from it.
async fn mark_older(db: &mut PgConnection, file: &str, here: &mut HashMap<String, Here>, taken: DateTime<Utc>) -> Result<()> {
    let ids: Vec<Uuid> = here.values().map(|h| h.target).collect();
    let later: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.target_id FROM platform.import_record r JOIN platform.command c ON c.id = r.command_id WHERE r.file = $1 AND r.target_id = ANY($2) AND c.decided_at > $3",
    )
    .bind(file)
    .bind(ids)
    .bind(taken)
    .fetch_all(db)
    .await?;
    let later: HashSet<Uuid> = later.into_iter().collect();
    here.values_mut().for_each(|h| h.older = later.contains(&h.target));
    Ok(())
}

/// Notes what a change that Harbor passed on became here, so that the next import knows it again and an older one
/// leaves it alone.
pub(crate) async fn made_there(db: &mut PgConnection, source: &str, file: &str, key: &str, id: Uuid, command: Uuid) -> Result<()> {
    let sql = format!(
        "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, command_id)
         SELECT $1, $2, $3, '', t.id, t.version, $5 FROM {} t WHERE t.id = $4
         ON CONFLICT (source, file, source_key) DO UPDATE SET fingerprint = '', target_id = excluded.target_id, target_version = excluded.target_version,
           command_id = excluded.command_id, gone_at = NULL, updated_at = now()",
        table(file)
    );
    sqlx::query(fixed(sql)).bind(source).bind(file).bind(key).bind(id).bind(command).execute(db).await?;
    Ok(())
}

/// People who were made one from two records, ways to pay that were removed, and memberships with
/// changes of their own. For the people, freezes and prices of a membership, that membership counts.
async fn mark_settled(db: &mut PgConnection, source: &str, file: &str, here: &mut HashMap<String, Here>) -> Result<()> {
    let sql = match file {
        "people" => "SELECT kept_id FROM people.person_merge WHERE kept_id = ANY($1)",
        // What Harbor billed stays with whom it billed, as long as those days can still be corrected. Where Harbor
        // is the one that bills, a person is asked about the change instead.
        "memberships" => {
            "SELECT membership_id FROM memberships.membership_start WHERE membership_id = ANY($1)
             UNION SELECT d.membership_id FROM billing.days_to_settle d JOIN memberships.membership m ON m.id = d.membership_id JOIN billing.account a ON a.id = m.account_id
               WHERE d.membership_id = ANY($1) AND NOT platform.billed_by_harbor(m.club_id, a.person_id)"
        }
        "membership_people" => {
            "SELECT p.id FROM memberships.membership_person p JOIN memberships.membership_start s USING (membership_id) WHERE p.id = ANY($1)"
        }
        "freezes" => "SELECT f.id FROM memberships.membership_freeze f JOIN memberships.membership_start s USING (membership_id) WHERE f.id = ANY($1)",
        "membership_payers" => {
            "SELECT x.id FROM (SELECT id, membership_id FROM billing.split UNION ALL SELECT id, membership_id FROM memberships.membership_share) x
             JOIN memberships.membership_start s USING (membership_id) WHERE x.id = ANY($1)"
        }
        "price_changes" => "SELECT b.id FROM memberships.brought_price b JOIN memberships.membership_start s USING (membership_id) WHERE b.id = ANY($1)",
        "payment_methods" => "SELECT id FROM billing.payment_method WHERE id = ANY($1) AND ended_at IS NOT NULL",
        _ => return Ok(()),
    };
    let ids: Vec<Uuid> = here.values().map(|h| h.target).collect();
    let settled: Vec<(Uuid,)> = sqlx::query_as(sql).bind(ids).fetch_all(&mut *db).await?;
    let settled: HashSet<Uuid> = settled.into_iter().map(|s| s.0).collect();
    here.values_mut().for_each(|h| h.settled = settled.contains(&h.target));
    if file == "memberships" && source != HARBOR_SOURCE {
        // What somebody changes in Harbor is settled above. Harbor's own billing is no such change.
        let charged = charged_here(db, here.values().filter(|h| h.edited && !h.settled).map(|h| h.target).collect()).await?;
        here.values_mut().filter(|h| !h.settled && charged.contains(&h.target)).for_each(|h| h.edited = false);
    }
    if file == "memberships" && !settled.is_empty() {
        let billed: Vec<(Uuid, Option<NaiveDate>, Option<NaiveDate>, Option<NaiveDate>)> = sqlx::query_as(
            "SELECT m.id, m.billed_through, d.last, d.before FROM memberships.membership m JOIN memberships.membership_start s ON s.membership_id = m.id
             CROSS JOIN LATERAL (SELECT max(b.last_day) AS last, max(b.there_until) AS before FROM billing.days_to_settle t JOIN billing.billed_days b ON b.id = t.id
               WHERE t.membership_id = m.id AND t.addon_id IS NULL) d
             WHERE m.id = ANY($1)",
        )
        .bind(settled.iter().copied().collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
        let billed: HashMap<Uuid, BilledTo> =
            billed.into_iter().map(|(id, to, last, before)| (id, last.map_or(BilledTo::There(to), |last| BilledTo::Here { last, before, paid: to }))).collect();
        here.values_mut().for_each(|h| h.billed = billed.get(&h.target).copied());
    }
    Ok(())
}

/// What a load has to respect besides the files.
struct Around {
    stands: Stands,
    open: Open,
    whole: bool,
    /// When these files were taken from the other system.
    taken: DateTime<Utc>,
    listed: Listed,
    parts: NewParts,
}

/// Memberships whose shared bill is written anew by the files, by their numbers.
struct NewParts {
    /// The files have a list of who shares, and it is the whole one.
    all: bool,
    shared: HashSet<String>,
    /// With a fixed amount in a currency that the row names.
    named: HashSet<(String, String)>,
}

impl NewParts {
    fn read(checked: &Checked, whole: bool) -> Self {
        let rows = rows_of(checked, "membership_payers");
        let of = |r: &Row| r.text("membership_id").map(str::to_string);
        Self {
            all: whole && checked.files.iter().any(|f| f.spec.name == "membership_payers" && f.total > 0),
            shared: rows.iter().filter_map(of).collect(),
            named: rows.iter().filter_map(|r| Some((of(r)?, r.text("currency")?.to_string()))).collect(),
        }
    }

    /// Whether what Harbor holds of a membership in another currency goes away with this load.
    fn replace(&self, membership: &str, currency: &str) -> bool {
        if self.shared.contains(membership) { self.named.contains(&(membership.into(), currency.into())) } else { self.all }
    }
}

/// What a load has to leave alone. The parts of a bill go with their membership, and what belongs to a
/// company goes with the clubs it pays at, because no person says who runs it.
pub struct Stands {
    reach: Reach,
    /// Clubs whose payments are not this source's to write.
    clubs: HashMap<String, Stand>,
    /// Memberships at those clubs. Who pays for them is not this source's to change either.
    memberships: HashMap<String, Stand>,
    /// Companies that pay at a club Harbor runs.
    companies: HashSet<String>,
}

impl Stands {
    async fn read(db: &mut PgConnection, checked: &Checked, batch: Option<Uuid>, last_for: Option<Uuid>, chosen: Option<&Chosen>) -> Result<Self> {
        let reach = reach(db, checked, batch, last_for, chosen).await?;
        let runs: Vec<(Uuid, bool, bool)> = sqlx::query_as(
            "SELECT r.club_id, r.runner = 'here' OR EXISTS (SELECT 1 FROM platform.move o WHERE o.club_id = r.club_id AND o.state IN ('preparing', 'switched') AND o.source <> $2),
               EXISTS (SELECT 1 FROM platform.move m WHERE m.club_id = r.club_id AND m.state = 'preparing' AND m.frozen_at IS NOT NULL AND m.id IS DISTINCT FROM $1)
             FROM platform.run_by r WHERE r.activity_id IS NULL AND r.area = 'payments'",
        )
        .bind(last_for)
        .bind(&checked.source)
        .fetch_all(&mut *db)
        .await?;
        let runs: HashMap<Uuid, Stand> = runs
            .into_iter()
            .filter(|(_, here, frozen)| *here || *frozen)
            .map(|(club, here, _)| (club, if here { Stand::Here } else { Stand::Frozen }))
            .collect();
        let (mut clubs, mut memberships, mut companies) = (HashMap::new(), HashMap::new(), HashSet::new());
        if !runs.is_empty() {
            clubs = keys(db, checked, "clubs").await?.into_iter().filter_map(|(k, id)| Some((k, *runs.get(&id)?))).collect();
            // Where a membership is now goes before where the files put it.
            let known = keys(db, checked, "memberships").await?;
            let now: Vec<(Uuid, Uuid)> = sqlx::query_as("SELECT id, club_id FROM memberships.membership WHERE id = ANY($1) AND club_id = ANY($2)")
                .bind(known.values().copied().collect::<Vec<_>>())
                .bind(runs.keys().copied().collect::<Vec<_>>())
                .fetch_all(&mut *db)
                .await?;
            let now: HashMap<Uuid, Uuid> = now.into_iter().collect();
            memberships = rows_of(checked, "memberships")
                .iter()
                .filter_map(|r| {
                    let held = known.get(&r.id).and_then(|m| now.get(m)).and_then(|c| runs.get(c));
                    Some((r.id.clone(), *held.or_else(|| clubs.get(r.text("club_id")?))?))
                })
                .collect();
            let here: Vec<Uuid> = runs.iter().filter(|r| *r.1 == Stand::Here).map(|r| *r.0).collect();
            let paying: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT company_id FROM billing.account WHERE company_id IS NOT NULL AND club_id = ANY($1)")
                .bind(here)
                .fetch_all(&mut *db)
                .await?;
            companies = keys(db, checked, "companies").await?.into_iter().filter(|(_, id)| paying.contains(id)).map(|(k, _)| k).collect();
        }
        Ok(Self { reach, clubs, memberships, companies })
    }

    /// Whether this source says who pays for a membership.
    fn payers(&self, membership: &str) -> Stand {
        match self.reach.of("memberships", membership) {
            Stand::Take => self.memberships.get(membership).copied().unwrap_or(Stand::Take),
            stand => stand,
        }
    }

    fn of(&self, file: &str, row: &Row) -> Stand {
        let club = || row.text("club_id").and_then(|c| self.clubs.get(c)).copied().unwrap_or(Stand::Take);
        match file {
            "membership_payers" => self.payers(row.text("membership_id").unwrap_or_default()),
            "companies" if self.companies.contains(&row.id) => Stand::Here,
            "companies" => Stand::Take,
            "payment_methods" if row.text("payer_company_id").is_some() => match self.reach.of(file, &row.id) {
                Stand::Take => club(),
                stand => stand,
            },
            "balances" if row.text("company_id").is_some() => club(),
            _ => self.reach.of(file, &row.id),
        }
    }
}

/// What the keys of a file are here.
async fn keys(db: &mut PgConnection, checked: &Checked, file: &str) -> Result<HashMap<String, Uuid>> {
    if checked.source != HARBOR_SOURCE {
        return ids(db, &checked.source, file).await;
    }
    Ok(rows_of(checked, file).iter().filter_map(|r| Some((r.id.clone(), r.id.parse().ok()?))).collect())
}

fn rows_of<'a>(checked: &'a Checked, file: &str) -> &'a [Row] {
    checked.files.iter().find(|f| f.spec.name == file).map(|f| f.rows.as_slice()).unwrap_or_default()
}

/// Files whose rows can change what Harbor charges for a membership.
const ASKED: [&str; 5] = ["plans", "memberships", "membership_people", "freezes", "price_changes"];

/// Files whose rows wait together with the membership they belong to.
const OF_A_MEMBERSHIP: [&str; 3] = ["membership_payers", "membership_people", "freezes"];

/// The changes of memberships that nobody has said yes to, by number.
type Waits = HashMap<String, Arrival>;

/// Found in the files so far. A new membership that waits is not in Harbor, so nothing can be written beside it.
fn waits(all: &[Counts]) -> Waits {
    all.iter().flat_map(|c| &c.waiting).filter(|d| !d.differs.is_empty()).map(|d| (d.number.clone(), d.clone())).collect()
}

/// Says why others pay a part as before, for those memberships that have no row in the file to say it for.
fn parts_wait(checked: &Checked, asked: &[Arrival]) -> Vec<Value> {
    let named: HashSet<&str> = rows_of(checked, "membership_payers").iter().filter_map(|r| r.text("membership_id")).collect();
    let gone = asked.iter().filter(|d| !named.contains(d.number.as_str()));
    gone.map(
        |d| json!({ "severity": "refused", "file": "memberships", "old_id": d.number, "message": changed::why(d), "kind": changed::kind(d), "value": d.number }),
    )
    .collect()
}

/// About prices for a time and freezes that the files no longer have, so there is no line to name.
fn gone_rows(file: &str, severity: &str, all: impl IntoIterator<Item = (String, String, Option<&'static str>)>) -> Vec<Value> {
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort();
    all.into_iter()
        .map(|(id, message, kind)| json!({ "severity": severity, "file": file, "old_id": id, "message": message, "kind": kind, "value": kind.map(|_| &id) }))
        .collect()
}

/// What a load would do. Writes nothing.
async fn preview(db: &mut PgConnection, checked: &Checked, overwrite: bool, around: &Around, links: &Links) -> Result<(Vec<Counts>, Vec<Value>)> {
    let mut out = Vec::new();
    let (mut refused, mut told) = (Vec::new(), Vec::new());
    for file in &checked.files {
        let mut counts = Counts { file: file.spec.name.into(), rows: file.total as i64, refused: (file.total - file.rows.len()) as i64, ..Default::default() };
        let mut waiting = waits(&out);
        if file.spec.name == "membership_payers" {
            let asked = around.listed.shares_that_wait(db, &checked.source, None, links).await?;
            refused.append(&mut parts_wait(checked, &asked));
            told.append(&mut parts_stay(&around.listed.shared_stays));
            waiting.extend(asked.iter().map(|d| (d.number.clone(), d.clone())));
            counts.waiting.extend(asked);
        }
        for chunk in file.rows.chunks(5_000) {
            let keys: Vec<&str> = chunk.iter().map(|r| r.id.as_str()).collect();
            let mut here = here(db, &checked.source, file.spec.name, &keys, false).await?;
            mark_settled(db, &checked.source, file.spec.name, &mut here).await?;
            mark_older(db, file.spec.name, &mut here, around.taken).await?;
            let mut written = Vec::new();
            let mut touched = Vec::new();
            let mut kept = Vec::new();
            for row in chunk {
                let found = here.get(&row.id);
                let mut what = fate(&checked.source, file.spec.name, found, &row.fingerprint(), overwrite);
                let stand = around.stands.of(file.spec.name, row);
                if what == Fate::Kept
                    && let Some(h) = found.filter(|h| h.last_day(file.spec.name, row).is_some())
                {
                    what = Fate::Changed;
                    if stand == Stand::Take {
                        kept.push(NotFollowed { row, target: h.target, day: None, rest: true });
                    }
                }
                if stand == Stand::Take && matches!(what, Fate::New | Fate::Changed) {
                    touched.push((row, here.get(&row.id).map(|h| h.target)));
                }
                match stand {
                    Stand::NotChosen => counts.left += 1,
                    Stand::Here | Stand::Frozen if what != Fate::Same => counts.held += 1,
                    _ if (ASKED.contains(&file.spec.name) || file.spec.name == "membership_payers") && matches!(what, Fate::New | Fate::Changed) => {
                        written.push((row, what))
                    }
                    _ if what == Fate::Kept
                        && let Some(h) = here.get(&row.id) =>
                    {
                        kept.push(NotFollowed { row, target: h.target, day: h.other_day(file.spec.name, row), rest: false })
                    }
                    _ => counts.add(what),
                }
            }
            let (mut no, mut tell) = (Vec::new(), Vec::new());
            keep(db, &checked.source, None, file.spec.name, &kept, links, around, &mut counts, &mut no, &mut tell).await?;
            counts.refused += no.len() as i64;
            refused.extend(no.into_iter().map(|r| {
                json!({ "severity": "refused", "file": file.spec.name, "line": r.line, "old_id": r.id, "column": r.column, "message": r.message, "kind": r.kind, "value": r.id })
            }));
            told.extend(
                tell.into_iter()
                    .map(|t| json!({ "severity": "warning", "file": file.spec.name, "line": t.line, "old_id": t.id, "message": t.message, "kind": t.kind })),
            );
            program::clubs(db, &around.listed, links, file.spec.name, &touched).await?.count(&mut counts);
            if !written.is_empty() {
                let rows: Vec<_> = written.iter().map(|(r, _)| (*r, here.get(&r.id).map(|h| h.target))).collect();
                let mut found = around.listed.look_at(db, &checked.source, None, links, file.spec.name, &rows).await?;
                counts.waiting.append(&mut found.waiting);
                for (row, _) in written.iter().filter(|_| OF_A_MEMBERSHIP.contains(&file.spec.name)) {
                    if let Some(d) = row.text("membership_id").and_then(|m| waiting.get(m)) {
                        found.refused.insert(row.id.clone(), Refusal { column: "membership_id", message: changed::why(d), kind: changed::kind(d) });
                    }
                }
                for (row, what) in written {
                    if let Some((message, kind)) = found.told.remove(&row.id) {
                        told.push(
                            json!({ "severity": "warning", "file": file.spec.name, "line": row.line, "old_id": row.id, "message": message, "kind": kind }),
                        );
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
            counts.missing = missing(db, checked, file.spec.name, &file.rows, around.taken).await?;
            program::gone(db, checked, file.spec.name).await?.count(&mut counts);
            if ["freezes", "price_changes"].contains(&file.spec.name) {
                let (_, mut found) = around.listed.look_at_gone(db, checked, None, links, file.spec.name).await?;
                counts.waiting.append(&mut found.waiting);
                refused.extend(gone_rows(file.spec.name, "refused", found.refused.into_iter().map(|(id, r)| (id, r.message, Some(r.kind)))));
                told.extend(gone_rows(file.spec.name, "warning", found.told.into_iter().map(|(id, (message, kind))| (id, message, kind))));
            }
        }
        out.push(counts);
    }
    // Refusals first, so the limit never hides one behind the rest.
    refused.append(&mut told);
    Ok((out, refused))
}

/// Rows loaded before that this file no longer has. A refused row still counts as gone from what was accepted.
async fn missing(db: &mut PgConnection, checked: &Checked, file: &str, rows: &[Row], taken: DateTime<Utc>) -> Result<i64> {
    let refused: Vec<&str> =
        checked.problems.iter().filter(|p| p.file == file && p.severity == Severity::Refused).filter_map(|p| p.old_id.as_deref()).collect();
    let keys: Vec<&str> = rows.iter().map(|r| r.id.as_str()).chain(refused).collect();
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM platform.import_record r WHERE source = $1 AND file = $2
         AND NOT EXISTS (SELECT 1 FROM unnest($3::text[]) k WHERE k = r.source_key)
         AND NOT EXISTS (SELECT 1 FROM platform.command c WHERE c.id = r.command_id AND c.decided_at > $4)",
    )
    .bind(&checked.source)
    .bind(file)
    .bind(keys)
    .bind(taken)
    .fetch_one(db)
    .await?;
    Ok(n)
}

/// Marks what a complete export no longer has, and what is in it again. The records stay as they are.
async fn mark_gone(db: &mut PgConnection, checked: &Checked, file: &str, rows: &[Row], taken: DateTime<Utc>, stay: &BTreeSet<String>) -> Result<()> {
    let keys: Vec<&str> = rows
        .iter()
        .map(|r| r.id.as_str())
        .chain(stay.iter().map(String::as_str))
        .chain(checked.problems.iter().filter(|p| p.file == file).filter_map(|p| p.old_id.as_deref()))
        .collect();
    sqlx::query(
        "UPDATE platform.import_record r SET gone_at = CASE WHEN k.key IS NULL THEN now() END
         FROM platform.import_record x LEFT JOIN (SELECT DISTINCT unnest($3::text[]) AS key) k ON k.key = x.source_key
         WHERE r.source = $1 AND r.file = $2 AND x.source = r.source AND x.file = r.file AND x.source_key = r.source_key AND (r.gone_at IS NULL) = (k.key IS NULL)
           AND NOT EXISTS (SELECT 1 FROM platform.command c WHERE c.id = r.command_id AND c.decided_at > $4)",
    )
    .bind(&checked.source)
    .bind(file)
    .bind(keys)
    .bind(taken)
    .execute(db)
    .await?;
    Ok(())
}

/// Marks the bookings that are missing from classes of which an update has every booking. A refused row is still a booking.
async fn gone_from_classes(db: &mut PgConnection, checked: &Checked, taken: DateTime<Utc>) -> Result<bool> {
    let read: Vec<&str> =
        rows_of(checked, "class_sessions").iter().filter(|r| r.values.get("all_bookings") == Some(&json!(true))).map(|r| r.id.as_str()).collect();
    let refused: Vec<Option<&str>> =
        checked.problems.iter().filter(|p| p.file == "class_bookings" && p.severity == Severity::Refused).map(|p| p.old_id.as_deref()).collect();
    // A booking that came without its number can be any of them.
    if read.is_empty() || refused.contains(&None) {
        return Ok(false);
    }
    let there: Vec<&str> = rows_of(checked, "class_bookings").iter().map(|r| r.id.as_str()).chain(refused.into_iter().flatten()).collect();
    let gone = sqlx::query(
        "UPDATE platform.import_record r SET gone_at = now() FROM bookings.booking b JOIN platform.import_record s ON s.target_id = b.session_id AND s.file = 'class_sessions'
         WHERE r.source = $1 AND r.file = 'class_bookings' AND r.target_id = b.id AND r.gone_at IS NULL AND s.source = $1 AND s.source_key = ANY($2)
           AND NOT EXISTS (SELECT 1 FROM unnest($3::text[]) k WHERE k = r.source_key)
           AND NOT EXISTS (SELECT 1 FROM platform.command c WHERE c.id = r.command_id AND c.decided_at > $4)",
    )
    .bind(&checked.source)
    .bind(read)
    .bind(there)
    .bind(taken)
    .execute(db)
    .await?
    .rows_affected();
    Ok(gone > 0)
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
        "companies" => &["INSERT INTO people.company AS t (id, name, tax_number, address, contact_name, contact_email, bill_email)
            SELECT id, name, tax_number, address, contact_name, contact_email, bill_email
            FROM jsonb_to_recordset($1) r(id uuid, name text, tax_number text, address text, contact_name text, contact_email text, bill_email text)
            ON CONFLICT (id) DO UPDATE SET name = excluded.name, tax_number = excluded.tax_number, address = excluded.address, contact_name = excluded.contact_name,
              contact_email = excluded.contact_email, bill_email = excluded.bill_email, version = t.version + 1, updated_at = now() RETURNING id, version"],
        "old_ids" => &["INSERT INTO people.person_external_ref AS t (id, person_id, system, value)
            SELECT id, person_id, system, value FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, system text, value text)
            ON CONFLICT (id) DO UPDATE SET person_id = excluded.person_id, system = excluded.system, value = excluded.value,
              version = t.version + 1, updated_at = now() RETURNING id, version"],
        "contacts" => &[
            // A new primary takes over from the old one before it is written.
            "UPDATE people.person_contact c SET is_primary = false FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, kind text, is_primary boolean)
             WHERE r.is_primary AND c.person_id = r.person_id AND c.kind = r.kind AND c.is_primary AND c.id <> r.id",
            "INSERT INTO people.person_contact AS t (id, person_id, kind, value, label, line1, line2, city, region, postal_code, country, is_primary)
             SELECT id, person_id, kind, value, label, line1, line2, city, region, postal_code, country, coalesce(is_primary, false)
             FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, kind text, value text, label text, line1 text, line2 text, city text, region text, postal_code text, country text, is_primary boolean)
             ORDER BY coalesce(is_primary, false)
             ON CONFLICT (id) DO UPDATE SET person_id = excluded.person_id, kind = excluded.kind, value = excluded.value, label = excluded.label, line1 = excluded.line1,
               line2 = excluded.line2, city = excluded.city, region = excluded.region, postal_code = excluded.postal_code, country = excluded.country,
               is_primary = excluded.is_primary, version = t.version + 1, updated_at = now() RETURNING id, version",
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
        "membership_payers" => &[
            "UPDATE memberships.membership m SET next_on = least(m.next_on, platform.today(m.club_id)) FROM jsonb_to_recordset($1) r(membership_id uuid) WHERE m.id = r.membership_id",
            "INSERT INTO billing.account (id, person_id, company_id, club_id, currency, collect)
             SELECT gen_random_uuid(), x.* FROM (SELECT DISTINCT r.person_id, r.company_id, m.club_id, a.currency, CASE WHEN r.company_id IS NULL THEN 'charge' ELSE 'invoice' END
               FROM jsonb_to_recordset($1) r(membership_id uuid, person_id uuid, company_id uuid) JOIN memberships.membership m ON m.id = r.membership_id
               JOIN billing.account a ON a.id = m.account_id) x ON CONFLICT DO NOTHING",
            "INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, basis_points, starts_on)
             SELECT gen_random_uuid(), r.company_id, 'Moved in, ' || trim_scale(r.percent / 10000.0) || ' percent', 'Only the memberships that were moved in with it', r.percent / 100,
               min(coalesce(r.starts_on, m.starts_on))
             FROM jsonb_to_recordset($1) r(membership_id uuid, company_id uuid, percent int, starts_on date, agreed boolean) JOIN memberships.membership m ON m.id = r.membership_id
             WHERE r.agreed AND NOT EXISTS (SELECT 1 FROM people.company_agreement g WHERE g.company_id = r.company_id AND g.basis_points = r.percent / 100 AND g.plan_id IS NULL AND g.ends_on IS NULL)
             GROUP BY r.company_id, r.percent",
            "INSERT INTO memberships.membership_share AS t (id, membership_id, agreement_id, company_id, basis_points, starts_on, ends_on)
             SELECT r.id, r.membership_id, (SELECT id FROM people.company_agreement g WHERE g.company_id = r.company_id AND g.basis_points = r.percent / 100 AND g.plan_id IS NULL AND g.ends_on IS NULL
                 ORDER BY created_at, id LIMIT 1), r.company_id, r.percent / 100, coalesce(r.starts_on, m.starts_on), r.ends_on
             FROM jsonb_to_recordset($1) r(id uuid, membership_id uuid, company_id uuid, percent int, starts_on date, ends_on date, agreed boolean) JOIN memberships.membership m ON m.id = r.membership_id
             WHERE r.agreed ON CONFLICT (id) DO UPDATE SET agreement_id = excluded.agreement_id, company_id = excluded.company_id, basis_points = excluded.basis_points, starts_on = excluded.starts_on,
               ends_on = excluded.ends_on",
            "INSERT INTO billing.split AS t (id, membership_id, account_id, share_ppm, amount_minor, rest, starts_on, ends_on, note)
             SELECT r.id, r.membership_id, a.id, CASE r.pays WHEN 'percent' THEN r.percent WHEN 'rest' THEN 1000000 END, r.amount, r.pays = 'rest', coalesce(r.starts_on, m.starts_on), r.ends_on, r.note
             FROM jsonb_to_recordset($1) r(id uuid, membership_id uuid, person_id uuid, company_id uuid, pays text, amount bigint, percent int, starts_on date, ends_on date, note text, own boolean, agreed boolean)
             JOIN memberships.membership m ON m.id = r.membership_id JOIN billing.account o ON o.id = m.account_id
             JOIN billing.account a ON (a.person_id = r.person_id OR a.company_id = r.company_id) AND a.club_id = m.club_id AND a.currency = o.currency
             WHERE NOT r.own AND NOT r.agreed ON CONFLICT (id) DO UPDATE SET membership_id = excluded.membership_id, account_id = excluded.account_id, share_ppm = excluded.share_ppm,
               amount_minor = excluded.amount_minor, rest = excluded.rest, starts_on = excluded.starts_on, ends_on = excluded.ends_on, note = excluded.note, version = t.version + 1",
            "SELECT s.id, s.version FROM billing.split s JOIN jsonb_to_recordset($1) r(id uuid) ON r.id = s.id
             UNION ALL SELECT s.id, 1 FROM memberships.membership_share s JOIN jsonb_to_recordset($1) r(id uuid) ON r.id = s.id
             UNION ALL SELECT DISTINCT m.id, 1 FROM memberships.membership m JOIN jsonb_to_recordset($1) r(id uuid, own boolean) ON r.id = m.id WHERE r.own",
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
            "INSERT INTO billing.account (id, person_id, company_id, club_id, currency, collect)
             SELECT gen_random_uuid(), payer_person_id, payer_company_id, club_id, c.currency, CASE WHEN payer_company_id IS NULL THEN 'charge' ELSE 'invoice' END
             FROM jsonb_to_recordset($1) r(payer_person_id uuid, payer_company_id uuid, club_id uuid) JOIN platform.club c ON c.id = r.club_id
             GROUP BY 2, 3, 4, 5 ON CONFLICT DO NOTHING",
            "UPDATE billing.payment_method p SET is_default = false
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, payer_company_id uuid, club_id uuid, is_default boolean), platform.club c, billing.account a
             WHERE r.is_default AND c.id = r.club_id AND (a.person_id = r.payer_person_id OR a.company_id = r.payer_company_id) AND a.club_id = c.id AND a.currency = c.currency
               AND p.account_id = a.id AND p.is_default AND p.id <> r.id",
            "INSERT INTO billing.payment_method AS t (id, account_id, provider, token_ref, payer_ref, kind, label, expires_on, is_default, last_four, agreed_on, ended_on, merchant_account, said_default)
             SELECT r.id, a.id, provider, token_ref, payer_ref, kind, label, expires_on, coalesce(is_default, false), last_four, agreed_on, ended_on, merchant_account, coalesce(said_default, false)
             FROM jsonb_to_recordset($1) r(id uuid, payer_person_id uuid, payer_company_id uuid, club_id uuid, provider text, token_ref text, payer_ref text, kind text, label text, expires_on date, is_default boolean,
               last_four text, agreed_on date, ended_on date, merchant_account text, said_default boolean)
             JOIN platform.club c ON c.id = r.club_id JOIN billing.account a ON (a.person_id = r.payer_person_id OR a.company_id = r.payer_company_id) AND a.club_id = c.id AND a.currency = c.currency
             ORDER BY coalesce(is_default, false)
             ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, provider = excluded.provider, token_ref = excluded.token_ref, payer_ref = excluded.payer_ref,
               kind = excluded.kind, label = excluded.label, expires_on = excluded.expires_on, is_default = excluded.is_default,
               last_four = excluded.last_four, agreed_on = excluded.agreed_on, ended_on = excluded.ended_on, merchant_account = excluded.merchant_account, said_default = excluded.said_default,
               -- What was proved holds for as long as it is about the same thing.
               proof = CASE WHEN (t.token_ref, t.payer_ref, t.kind, t.last_four, t.merchant_account) IS NOT DISTINCT FROM (excluded.token_ref, excluded.payer_ref, excluded.kind, excluded.last_four, excluded.merchant_account) THEN t.proof END,
               version = t.version + 1, updated_at = now() RETURNING id, version",
        ],
        "balances" => &[
            "INSERT INTO billing.account (id, person_id, company_id, club_id, currency, collect)
             SELECT gen_random_uuid(), person_id, company_id, club_id, currency, CASE WHEN company_id IS NULL THEN 'charge' ELSE 'invoice' END
             FROM jsonb_to_recordset($1) r(person_id uuid, company_id uuid, club_id uuid, currency text) GROUP BY 2, 3, 4, 5 ON CONFLICT DO NOTHING",
            // What was posted before for this row is taken back in full, on the account it was posted to.
            "WITH old AS (SELECT gen_random_uuid() AS txn, o.account_id, o.amount_minor, a.currency, r.as_of, r.actor
               FROM jsonb_to_recordset($1) r(id uuid, as_of date, actor jsonb) JOIN billing.opening_balance o ON o.id = r.id JOIN billing.account a ON a.id = o.account_id
               WHERE o.amount_minor <> 0)
             INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor)
             SELECT gen_random_uuid(), txn, as_of, side.code, CASE side.code WHEN 'receivable' THEN account_id END, side.sign * amount_minor, currency, 'Opening balance replaced', actor
             FROM old, (VALUES ('receivable', -1), ('opening', 1)) side(code, sign)",
            "WITH new AS (SELECT gen_random_uuid() AS txn, a.id AS account_id, r.amount, r.currency, r.as_of, r.actor
               FROM jsonb_to_recordset($1) r(person_id uuid, company_id uuid, club_id uuid, currency text, amount bigint, as_of date, actor jsonb)
               JOIN billing.account a ON (a.person_id = r.person_id OR a.company_id = r.company_id) AND a.club_id = r.club_id AND a.currency = r.currency WHERE r.amount <> 0)
             INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor)
             SELECT gen_random_uuid(), txn, as_of, side.code, CASE side.code WHEN 'receivable' THEN account_id END, side.sign * amount, currency, 'Opening balance', actor
             FROM new, (VALUES ('receivable', 1), ('opening', -1)) side(code, sign)",
            "INSERT INTO billing.opening_balance AS t (id, account_id, amount_minor, as_of)
             SELECT r.id, a.id, amount, as_of FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, company_id uuid, club_id uuid, currency text, amount bigint, as_of date)
             JOIN billing.account a ON (a.person_id = r.person_id OR a.company_id = r.company_id) AND a.club_id = r.club_id AND a.currency = r.currency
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

struct Writing<'a> {
    /// A person allowed it.
    allowed: bool,
    batch: Uuid,
    source: &'a str,
    spec: &'static File,
    actor: &'a Value,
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
        prices::before(db, self.spec.name, &data).await?;
        let all = statements(self.spec.name);
        let (last, before) = all.split_last().ok_or(sqlx::Error::RowNotFound)?;
        for sql in before {
            sqlx::query(*sql).bind(&data).execute(&mut *db).await?;
        }
        let written: Vec<(Uuid, i32)> = sqlx::query_as(*last).bind(&data).fetch_all(&mut *db).await?;
        let versions: HashMap<Uuid, i32> = written.into_iter().collect();
        if versions.len() != rows.iter().map(|r| r.target).collect::<HashSet<_>>().len() {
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
               target_version = excluded.target_version, batch_id = excluded.batch_id, updated_at = now(),
               -- a card that is there again is good again, and a booking that is there again can be cancelled again
               gone_at = CASE WHEN excluded.file NOT IN ('old_ids', 'class_bookings') THEN import_record.gone_at END",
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
        "company_name" => "There is another company with this name in Harbor. If it is the same one, take this row out or rename one of them.".into(),
        "shared_one_way" => "Somebody pays a part of this membership in Harbor already, in another way.".into(),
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
    /// The same without names, when `message` names somebody.
    kind: Option<&'static str>,
}

struct Refused {
    line: u64,
    id: String,
    column: Option<&'static str>,
    message: String,
    /// The same sentence for every row that waits for this, when `message` names somebody.
    kind: Option<&'static str>,
}

/// Loads one chunk in one transaction, together with the count of what was done.
#[allow(clippy::too_many_arguments)]
async fn load_chunk(
    db: &mut PgConnection,
    w: &Writing<'_>,
    chunk: &[Row],
    links: &mut Links,
    counts: &mut Counts,
    overwrite: bool,
    around: &Around,
    waits: &Waits,
) -> Result<(Vec<Refused>, Vec<Told>)> {
    use sqlx::Connection;
    let keys: Vec<&str> = chunk.iter().map(|r| r.id.as_str()).collect();
    let mut here = here(db, w.source, w.spec.name, &keys, true).await?;
    mark_settled(db, w.source, w.spec.name, &mut here).await?;
    mark_older(db, w.spec.name, &mut here, around.taken).await?;
    // A part that was taken away to be written anew is still known by what it was.
    let before = if w.spec.name == "membership_payers" { remembered(db, w.source, w.spec.name, &keys).await? } else { HashMap::new() };
    let mut refused = Vec::new();
    let mut told = Vec::new();
    let mut ready = Vec::new();
    let mut incoming = Vec::new();
    let mut arrived = Vec::new();
    let mut kept: Vec<NotFollowed> = Vec::new();
    let mut only_days: HashSet<Uuid> = HashSet::new();
    let merged: Vec<Option<(Row, bool)>> = chunk
        .iter()
        .map(|row| match around.open.merge(w.spec.name, row)? {
            Merge::Take { change } => {
                arrived.push(change);
                Some((row.clone(), true))
            }
            Merge::Leave => Some((row.clone(), false)),
            Merge::Keep { columns, tell } => {
                told.extend(tell.map(|message| Told { line: row.line, id: row.id.clone(), message, kind: None }));
                let mut row = row.clone();
                row.values.extend(columns);
                Some((row, true))
            }
        })
        .collect();
    for (row, merged) in chunk.iter().zip(&merged) {
        let fingerprint = row.fingerprint();
        // Whoever pays what is left has no part of their own, so the membership stands for the row.
        let membership = row.text("membership_id").and_then(|m| links.find("memberships", m));
        let own = is_own(row);
        // Once the membership has another payer, the same row needs a part of its own. And that the membership is here does
        // not mean that this row came before.
        let same_part = |h: &&Here| own == (Some(h.target) == membership) && !(own && h.fingerprint.is_none());
        let found = here.get(&row.id).filter(|h| w.spec.name != "membership_payers" || same_part(h));
        let mut what = fate(w.source, w.spec.name, found, &fingerprint, overwrite);
        match around.stands.of(w.spec.name, row) {
            Stand::NotChosen => {
                counts.left += 1;
                continue;
            }
            Stand::Here | Stand::Frozen if what == Fate::Same => {}
            stand @ (Stand::Here | Stand::Frozen) => {
                counts.held += 1;
                if stand == Stand::Here {
                    incoming.push(about(row, &fingerprint));
                    if w.spec.name == "payment_methods" && around.stands.reach.always_ours(&row.id) {
                        let message = "Harbor charges the payers of this club, so an import does not add or change a way to pay. Nothing was changed. If this one is right, set it in Harbor with the payer.";
                        told.push(Told { line: row.line, id: row.id.clone(), message: message.into(), kind: None });
                    }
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
                counts.same += 1;
                continue;
            }
            _ => row,
        };
        if let Some((h, day)) = found.filter(|_| what == Fate::Kept).and_then(|h| Some((h, h.last_day(w.spec.name, row)?))) {
            only_days.insert(h.target);
            ready.push((Fate::Changed, Ready { row, target: h.target, fingerprint, values: json!({ "billed_through": day }) }));
            kept.push(NotFollowed { row, target: h.target, day: None, rest: true });
            continue;
        }
        if what == Fate::Kept
            && let Some(h) = found
        {
            kept.push(NotFollowed { row, target: h.target, day: h.other_day(w.spec.name, row), rest: false });
            continue;
        }
        if what == Fate::Same {
            counts.add(what);
            continue;
        }
        let target = match found {
            _ if own && membership.is_some() => membership.unwrap_or_default(),
            Some(h) => h.target,
            None if w.source == HARBOR_SOURCE => row.id.parse().map_err(|e: uuid::Error| Error::Broken(e.into()))?,
            None => Uuid::now_v7(),
        };
        match w.resolve(row, target, links) {
            Ok(values) => {
                let what = match before.get(&row.id).filter(|_| found.is_none()) {
                    Some(old) if *old == fingerprint => Fate::Same,
                    Some(_) => Fate::Changed,
                    None => what,
                };
                ready.push((what, Ready { row, target, fingerprint, values }));
            }
            Err((column, message)) => refused.push(Refused { line: row.line, id: row.id.clone(), column: Some(column), message, kind: None }),
        }
    }
    ready.retain(|(what, r)| {
        let ask = matches!(what, Fate::New) && around.open.may_be(w.spec.name, &r.values);
        if ask {
            let what = if w.spec.name == "freezes" { "freeze of this membership" } else { "membership of this payer on the same plan" };
            let message = format!(
                "A {what} was added in Harbor and may be this one. Under Changes to enter, write this number beside it, or say that it is only in Harbor."
            );
            refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some("id"), message, kind: None });
        }
        !ask
    });
    if OF_A_MEMBERSHIP.contains(&w.spec.name) {
        ready.retain(|(_, r)| {
            let Some(d) = r.row.text("membership_id").and_then(|m| waits.get(m)) else { return true };
            let (column, message, kind) = (Some("membership_id"), changed::why(d), Some(changed::kind(d)));
            refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column, message, kind });
            false
        });
    }
    if w.spec.name == "membership_payers" {
        let of = |r: &Ready| r.values["membership_id"].as_str().and_then(|m| m.parse::<Uuid>().ok());
        let ids: Vec<Uuid> = ready.iter().filter_map(|r| of(&r.1)).collect();
        let touched = touched(db, w.source, &ids, overwrite).await?;
        let shared: Vec<Uuid> = sqlx::query_scalar(
            "SELECT membership_id FROM billing.split WHERE membership_id = ANY($1) UNION SELECT membership_id FROM memberships.membership_share WHERE membership_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&mut *db)
        .await?;
        ready.retain(|(_, r)| {
            // That the own payer pays what is left changes nothing where nobody else pays.
            let held = of(r).is_some_and(|m| touched.contains(&m) && (!is_own(r.row) || shared.contains(&m)));
            if held {
                let message = "Harbor billed this membership, or somebody changed here who pays for it. Make this change in Harbor.".into();
                refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some("membership_id"), message, kind: None });
            }
            !held
        });
    }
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
    let mut differ = Vec::new();
    if ASKED.contains(&w.spec.name) && !ready.is_empty() {
        let rows: Vec<_> = ready.iter().map(|(what, r)| (r.row, (!matches!(what, Fate::New)).then_some(r.target))).collect();
        let mut found = around.listed.look_at(db, w.source, Some(w.batch), links, w.spec.name, &rows).await?;
        differ = said_paid::besides(&found.waiting);
        counts.waiting.append(&mut found.waiting);
        ready.retain_mut(|(_, r)| {
            if let Some(Refusal { column, message, kind }) = found.refused.remove(&r.row.id) {
                refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some(column), message, kind: Some(kind) });
                return false;
            }
            if let Some((message, kind)) = found.told.remove(&r.row.id) {
                told.push(Told { line: r.row.line, id: r.row.id.clone(), message, kind });
            }
            if let Some(day) = found.billed.remove(&r.row.id) {
                r.values["billed_through"] = json!(day);
            }
            if let Some(day) = found.apart.remove(&r.row.id) {
                r.values["billed_through"] = json!(day);
            }
            true
        });
    }
    if !only_days.is_empty() {
        let (days, rest): (Vec<_>, Vec<_>) = ready.into_iter().partition(|(_, r)| only_days.contains(&r.target));
        ready = rest;
        let days: Vec<Ready> = days.into_iter().map(|d| d.1).collect();
        last_days(db, &days).await?;
        open_days(db, w.spec.name, &days).await?;
        days.iter().for_each(|_| counts.add(Fate::Changed));
    }
    if w.spec.name == "memberships" {
        // A fixed amount is in the currency it was agreed on in, and is never read as the same number in another.
        let there: Vec<Uuid> = ready.iter().filter(|(what, _)| !matches!(what, Fate::New)).map(|r| r.1.target).collect();
        let fixed: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT s.membership_id, a.currency::text FROM billing.split s JOIN billing.account a ON a.id = s.account_id JOIN memberships.membership m ON m.id = s.membership_id
             WHERE s.membership_id = ANY($1) AND s.amount_minor IS NOT NULL AND (s.ends_on IS NULL OR s.ends_on >= platform.today(m.club_id))",
        )
        .bind(there)
        .fetch_all(&mut *db)
        .await?;
        let theirs = |r: &Ready| fixed.iter().find(|(m, currency)| *m == r.target && Some(currency.as_str()) != r.values["currency"].as_str());
        let other: Vec<Uuid> = ready.iter().filter(|(_, r)| theirs(r).is_some()).map(|(_, r)| r.target).collect();
        let stay = if other.is_empty() { HashSet::new() } else { touched(db, w.source, &other, overwrite).await? };
        ready.retain(|(_, r)| {
            let Some((_, agreed)) = theirs(r) else { return true };
            let says = r.values["currency"].as_str().unwrap_or_default();
            if around.parts.replace(&r.row.id, says) && !stay.contains(&r.target) {
                return true;
            }
            let message = if stay.contains(&r.target) {
                format!("Someone pays a fixed amount in {agreed} for this membership, and this row is in {says}. End their part in Harbor first.")
            } else {
                format!("Someone pays a fixed amount in {agreed} for this membership, and this row is in {says}. Send their part too, with its amount in {says} and the currency beside it.")
            };
            refused.push(Refused { line: r.row.line, id: r.row.id.clone(), column: Some("currency"), message, kind: None });
            false
        });
    }
    keep(db, w.source, Some(w.batch), w.spec.name, &kept, links, around, counts, &mut refused, &mut told).await?;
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
        let ids: Vec<Uuid> = ready.iter().filter_map(|r| of(&r.1)).collect();
        let billed = prices::billed_to(db, &ids).await?;
        for (_, r) in &mut ready {
            let Some(last) = of(r).and_then(|m| billed.get(&m)).copied() else { continue };
            let day = |name: &str| r.row.text(name).and_then(|d| d.parse::<NaiveDate>().ok());
            let (Some(from), Some(to)) = (day("starts_on"), day("ends_on")) else { continue };
            if from <= last && to > last {
                r.values["starts_on"] = json!(last.succ_opt());
            }
        }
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
    let mut together = db.begin().await?;
    let written: Vec<bool> = match w.write(&mut together, &ready).await {
        Ok(()) => {
            open_days(&mut together, w.spec.name, &ready).await?;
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
                        open_days(&mut alone, w.spec.name, one).await?;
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
    settle(w, links, counts, &ready, fates, written);
    counts.refused += refused.len() as i64;
    keep_incoming(db, w.source, w.spec.name, w.batch, &incoming).await?;
    entered(db, &arrived).await?;
    if w.spec.name == "memberships" && w.source != HARBOR_SOURCE {
        // Whatever becomes of a row, and also of one that Harbor runs, nobody pays again for what it calls paid.
        let said: Vec<(Uuid, Option<NaiveDate>)> = chunk
            .iter()
            .filter(|r| around.stands.of(w.spec.name, r) != Stand::NotChosen)
            .filter_map(|r| {
                let target = here.get(&r.id).map(|h| h.target).or_else(|| links.find("memberships", &r.id))?;
                Some((target, r.text("billed_through").and_then(|d| d.parse().ok())))
            })
            .collect();
        if !said.is_empty() {
            said_paid::note(db, w.source, w.batch, &said).await?;
            said_paid::settled_besides(db, w.source, &said).await?;
        }
    }
    said_paid::differs_besides(db, w.source, &differ).await?;
    Ok((refused, told))
}

/// A row of the files that Harbor does not follow, because somebody changed it in Harbor.
struct NotFollowed<'a> {
    row: &'a Row,
    target: Uuid,
    /// The row names another last billed day.
    day: Option<OtherDay>,
    /// Its last billed day is followed, and only the rest of it is not.
    rest: bool,
}

const CHANGED_HERE: &str = "The files say something else about this membership. It was changed in Harbor, so make this change there if the files are right.";

/// Counts what Harbor keeps although the files say something else. Where Harbor charges, a person hears of it when it is about money.
#[allow(clippy::too_many_arguments)]
async fn keep(
    db: &mut PgConnection,
    source: &str,
    batch: Option<Uuid>,
    file: &str,
    kept: &[NotFollowed<'_>],
    links: &Links,
    around: &Around,
    counts: &mut Counts,
    refused: &mut Vec<Refused>,
    told: &mut Vec<Told>,
) -> Result<()> {
    // Later days than Harbor billed are asked about on their own, and an answer stays an answer.
    let days: Vec<_> = kept.iter().filter_map(|k| k.day.map(|d| (k.target, d.day, d.day > d.last))).collect();
    let heard = said_paid::heard(db, source, source != HARBOR_SOURCE, &days).await?;
    let another = |k: &NotFollowed| k.day.filter(|d| !heard.contains(&(k.target, d.day))).map(|d| d.why());
    let say = |k: &NotFollowed, message: String| Told { line: k.row.line, id: k.row.id.clone(), message, kind: None };
    let all = kept.iter().filter(|k| !k.rest).count() as i64;
    if source == HARBOR_SOURCE || !["memberships", "freezes", "price_changes"].contains(&file) {
        counts.kept += all;
        told.extend(kept.iter().filter_map(|k| Some(say(k, another(k)?))));
        return Ok(());
    }
    let of = |k: &NotFollowed| if file == "memberships" { Some(k.target) } else { links.find("memberships", k.row.text("membership_id")?) };
    let charged = charged_here(db, kept.iter().filter_map(of).collect()).await?;
    let (asked, rest): (Vec<&NotFollowed>, Vec<&NotFollowed>) = kept.iter().partition(|k| of(k).is_some_and(|m| charged.contains(&m)));
    counts.kept += rest.iter().filter(|k| !k.rest).count() as i64;
    told.extend(rest.iter().filter_map(|k| Some(say(k, another(k)?))));
    if asked.is_empty() {
        return Ok(());
    }
    if file != "memberships" {
        counts.kept += asked.len() as i64;
        let what = if file == "freezes" { "freeze" } else { "price" };
        let message =
            format!("The files say something else about this {what}. The membership was changed in Harbor, so make this change there if the files are right.");
        told.extend(asked.iter().map(|k| say(k, message.clone())));
        return Ok(());
    }
    let rows: Vec<_> = asked.iter().map(|k| (k.row, k.target, k.day.is_some() || k.rest)).collect();
    let (mut no, mut others) = around.listed.beside(db, source, batch, links, &rows).await?;
    let ends: Vec<(Uuid, Option<NaiveDate>)> = sqlx::query_as("SELECT id, ends_on FROM memberships.membership WHERE id = ANY($1) AND state <> 'ended'")
        .bind(asked.iter().map(|k| k.target).collect::<Vec<_>>())
        .fetch_all(db)
        .await?;
    let ends: HashMap<Uuid, Option<NaiveDate>> = ends.into_iter().collect();
    let ends_on = |r: &Row| r.text("ends_on").and_then(|d| d.parse::<NaiveDate>().ok());
    for k in asked {
        let id = &k.row.id;
        let mut differs = others.remove(id).unwrap_or_default();
        if let Some((theirs, before)) = ends.get(&k.target).and_then(|here| Some((ends_on(k.row)?, *here))).filter(|(e, here)| here.is_none_or(|h| *e < h)) {
            let (what, before) = ("ends_on".into(), before.map_or("none".into(), |d| d.to_string()));
            differs.push(twice::ArrivalChange { what, before, now: theirs.to_string() });
        }
        let another = another(k);
        if !differs.is_empty() {
            let mut message = format!("{CHANGED_HERE} In the files {}.", twice::in_words(&differs));
            if k.rest {
                told.push(Told { kind: Some(CHANGED_HERE), ..say(k, message) });
                continue;
            }
            if let Some(another) = another {
                message += &format!(" {another}");
            }
            refused.push(Refused { line: k.row.line, id: id.clone(), column: None, message, kind: Some(CHANGED_HERE) });
        } else if let Some(Refusal { column, message, kind }) = no.remove(id) {
            refused.push(Refused { line: k.row.line, id: id.clone(), column: Some(column), message, kind: Some(kind) });
        } else if !k.rest {
            counts.kept += 1;
            told.extend(another.map(|message| say(k, message)));
        }
    }
    Ok(())
}

/// Writes only the last billed day of memberships that were changed in Harbor. Their rows are not remembered as loaded, since nothing
/// else in them was.
async fn last_days(db: &mut PgConnection, rows: &[Ready<'_>]) -> Result<()> {
    let days: Vec<Value> = rows.iter().map(|r| json!({ "id": r.target, "day": r.values["billed_through"] })).collect();
    sqlx::query(
        "UPDATE memberships.membership m SET billed_through = r.day, version = m.version + 1, updated_at = now()
         FROM jsonb_to_recordset($1) r(id uuid, day date) WHERE m.id = r.id AND (m.billed_through IS NULL OR m.billed_through < r.day)",
    )
    .bind(json!(days))
    .execute(db)
    .await?;
    Ok(())
}

/// Days these rows leave open in months whose run is over are listed at once.
async fn open_days(db: &mut PgConnection, file: &str, ready: &[Ready<'_>]) -> Result<()> {
    let ids: Vec<Uuid> = match file {
        "memberships" => ready.iter().map(|r| r.target).collect(),
        "freezes" | "price_changes" => ready.iter().filter_map(|r| r.values["membership_id"].as_str()?.parse().ok()).collect(),
        _ => return Ok(()),
    };
    opened_by_import(db, &ids).await
}

fn is_own(row: &Row) -> bool {
    row.values.get("own") == Some(&json!(true))
}

/// The fingerprints under which rows were loaded, by their keys.
async fn remembered(db: &mut PgConnection, source: &str, file: &str, keys: &[&str]) -> Result<HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT source_key, fingerprint FROM platform.import_record WHERE source = $1 AND file = $2 AND source_key = ANY($3) AND fingerprint IS NOT NULL",
    )
    .bind(source)
    .bind(file)
    .bind(keys)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Memberships whose parts are Harbor's own business now: the membership has changes of its own, a part was added
/// or ended here, or Harbor billed it. Days that were billed are corrected by who pays for them, so other parts
/// would move what one person owes or has paid to somebody else. Days from before the club went back to its other
/// system are never corrected, so they hold nothing back.
async fn touched(db: &mut PgConnection, source: &str, memberships: &[Uuid], overwrite: bool) -> Result<HashSet<Uuid>> {
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT membership_id FROM memberships.membership_start WHERE membership_id = ANY($1)
         UNION SELECT membership_id FROM billing.days_to_settle WHERE membership_id = ANY($1)
         UNION SELECT p.membership_id FROM (SELECT id, membership_id, version FROM billing.split WHERE membership_id = ANY($1)
             UNION ALL SELECT id, membership_id, 1 FROM memberships.membership_share WHERE membership_id = ANY($1)) p
           WHERE NOT EXISTS (SELECT 1 FROM platform.import_record r WHERE r.source = $2 AND r.file = 'membership_payers' AND r.target_id = p.id AND (r.target_version = p.version OR $3))",
    )
    .bind(memberships)
    .bind(source)
    .bind(overwrite)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Takes away the parts of every membership whose payers are not what they were in the last import, before the
/// new ones are written. All of them go together, because the order in which they pay counts, and because days
/// that move from one to another would meet. What Harbor changed itself or billed stays, and those memberships
/// are given back by their old ids. What waits for a person stays too.
async fn clear_parts(
    db: &mut PgConnection,
    checked: &Checked,
    stands: &Stands,
    links: &Links,
    whole: bool,
    overwrite: bool,
    waits: &Waits,
) -> Result<Vec<String>> {
    let Some(here) = links.0.get("memberships") else { return Ok(Vec::new()) };
    let (kept, mut differ) = parts_differ(db, checked, stands, links, whole, overwrite).await?;
    let waiting: HashSet<Uuid> = waits.keys().filter_map(|number| here.get(number)).copied().collect();
    differ.retain(|m| !waiting.contains(m));
    for sql in ["DELETE FROM billing.split WHERE membership_id = ANY($1)", "DELETE FROM memberships.membership_share WHERE membership_id = ANY($1)"] {
        sqlx::query(sql).bind(&differ).execute(&mut *db).await?;
    }
    Ok(kept.by_number(here))
}

/// Memberships whose payers stay as Harbor has them.
#[derive(Default)]
struct Kept {
    all: HashSet<Uuid>,
    /// Those where the files have other ones than in the last import.
    differ: Vec<Uuid>,
}

impl Kept {
    fn by_number(&self, here: &HashMap<String, Uuid>) -> Vec<String> {
        let mut numbers: Vec<String> = here.iter().filter(|(_, id)| self.differ.contains(id)).map(|(key, _)| key.clone()).collect();
        numbers.sort();
        numbers
    }
}

/// Memberships whose payers are not what they were in the last import: those that Harbor keeps as they are, and the others.
async fn parts_differ(db: &mut PgConnection, checked: &Checked, stands: &Stands, links: &Links, whole: bool, overwrite: bool) -> Result<(Kept, Vec<Uuid>)> {
    let Some(here) = links.0.get("memberships") else { return Ok(Default::default()) };
    let file = "membership_payers";
    let (mut keys, mut of, mut prints, mut kinds) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut named: HashSet<Uuid> = HashSet::new();
    for r in rows_of(checked, file).iter().filter(|r| stands.of(file, r) == Stand::Take) {
        let Some(id) = r.text("membership_id").and_then(|m| here.get(m)).copied() else { continue };
        named.insert(id);
        if !is_own(r) {
            keys.push(r.id.as_str());
            of.push(id);
            prints.push(r.fingerprint());
            kinds.push(r.values.get("agreed") == Some(&json!(true)));
        }
    }
    if whole {
        let all = rows_of(checked, "memberships").iter().filter(|r| stands.payers(&r.id) == Stand::Take);
        named.extend(all.filter_map(|r| here.get(&r.id)));
    }
    let named: Vec<Uuid> = named.into_iter().collect();
    let kept = touched(db, &checked.source, &named, overwrite).await?;
    let differ: Vec<Uuid> = sqlx::query_scalar(
        // Agreements never meet, so only the order of the other parts counts.
        "WITH held AS (
           SELECT membership_id, array_agg(part ORDER BY made_at NULLS FIRST, by) AS parts FROM (
             SELECT s.membership_id, 'part ' || r.source_key || ' ' || r.fingerprint AS part, s.created_at AS made_at, s.id::text AS by FROM billing.split s
               JOIN platform.import_record r ON r.source = $1 AND r.file = 'membership_payers' AND r.target_id = s.id WHERE s.membership_id = ANY($2)
             UNION ALL
             SELECT s.membership_id, 'agreed ' || r.source_key || ' ' || r.fingerprint, NULL, r.source_key FROM memberships.membership_share s
               JOIN platform.import_record r ON r.source = $1 AND r.file = 'membership_payers' AND r.target_id = s.id WHERE s.membership_id = ANY($2)
           ) x GROUP BY membership_id),
         sent AS (
           SELECT membership_id, array_agg((CASE WHEN agreed THEN 'agreed ' ELSE 'part ' END) || key || ' ' || fingerprint ORDER BY CASE WHEN NOT agreed THEN n END, key) AS parts
           FROM unnest($3::text[], $4::uuid[], $5::text[], $6::boolean[]) WITH ORDINALITY x(key, membership_id, fingerprint, agreed, n) WHERE membership_id = ANY($2) GROUP BY membership_id)
         SELECT coalesce(h.membership_id, x.membership_id) FROM held h FULL JOIN sent x ON x.membership_id = h.membership_id WHERE h.parts IS DISTINCT FROM x.parts",
    )
    .bind(&checked.source)
    .bind(&named)
    .bind(keys)
    .bind(of)
    .bind(prints)
    .bind(kinds)
    .fetch_all(&mut *db)
    .await?;
    let (stay, anew) = differ.into_iter().partition(|m| kept.contains(m));
    Ok((Kept { all: kept, differ: stay }, anew))
}

/// Finds the memberships whose payers a load would change, and those that keep them. Files without a list of who shares say nothing about it.
async fn who_shares(db: &mut PgConnection, listed: &mut Listed, checked: &Checked, stands: &Stands, links: &Links, whole: bool, overwrite: bool) -> Result<()> {
    if checked.files.iter().any(|f| f.spec.name == "membership_payers" && f.total > 0) {
        let (kept, anew) = parts_differ(db, checked, stands, links, whole, overwrite).await?;
        listed.shared_anew = anew.into_iter().collect();
        listed.shared_stays = links.0.get("memberships").map(|here| kept.by_number(here)).unwrap_or_default();
        listed.shared_kept = kept.all;
    }
    Ok(())
}

/// Says for which memberships the files name other payers than Harbor keeps.
fn parts_stay(memberships: &[String]) -> Vec<Value> {
    let message = "The files say something else about who pays for this membership. Harbor billed it, or somebody changed here who pays, so nothing was changed. Look at it in Harbor.";
    memberships.iter().map(|m| json!({ "severity": "warning", "file": "memberships", "old_id": m, "message": message })).collect()
}

/// How a company pays is kept with its account at each club, and those are only there once something is owed.
/// An account that somebody changed in Harbor stays as it is.
async fn company_terms(db: &mut PgConnection, checked: &Checked, stands: &Stands, links: &Links) -> Result<()> {
    let Some(here) = links.0.get("companies") else { return Ok(()) };
    let rows = rows_of(checked, "companies").iter().filter(|r| stands.of("companies", r) == Stand::Take);
    let terms = rows.filter_map(|r| {
        Some(json!({ "id": here.get(&r.id)?, "collect": r.values["collect"], "terms_days": r.values["terms_days"], "po_number": r.values["po_number"] }))
    });
    sqlx::query(
        "UPDATE billing.account a SET collect = coalesce(r.collect, 'invoice'), terms_days = r.terms_days, po_number = r.po_number
         FROM jsonb_to_recordset($1) r(id uuid, collect text, terms_days int, po_number text)
         WHERE a.company_id = r.id AND a.version = 1 AND (a.collect, a.terms_days, a.po_number) IS DISTINCT FROM (coalesce(r.collect, 'invoice'), r.terms_days, r.po_number)
           AND NOT EXISTS (SELECT 1 FROM platform.run_by b WHERE b.club_id = a.club_id AND b.area = 'payments' AND b.activity_id IS NULL AND b.runner = 'here')",
    )
    .bind(Value::Array(terms.collect()))
    .execute(db)
    .await?;
    Ok(())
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

/// Marks the import failed with a reason a person can act on, unless another turn has brought it further in the meantime.
async fn fail(app: &App, batch: Uuid, doing: &str, e: Error) -> Result<()> {
    let told = match &e {
        Error::Told(p) => p.detail.clone(),
        Error::Broken(e) => {
            tracing::error!(error = %format!("{e:#}"), %batch, "an import stopped");
            "Something went wrong in Harbor. What was loaded so far is safe. Try again to carry on from there.".into()
        }
    };
    sqlx::query("UPDATE platform.import_batch SET state = 'failed', failure = $2, updated_at = now() WHERE id = $1 AND state = $3")
        .bind(batch)
        .bind(told)
        .bind(doing)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Reads and checks the files, and works out what a load would do.
pub async fn check(app: &App, batch: Uuid) -> Result<()> {
    // Whoever holds it is doing this very check.
    let Some(lock) = Held::take(&app.pool, check_key(batch), Some(Duration::ZERO)).await? else { return Ok(()) };
    let ended = match check_now(app, batch).await {
        Ok(()) => Ok(()),
        Err(e) => fail(app, batch, "checking", e).await,
    };
    lock.let_go().await;
    ended
}

/// How long an import may stand still before the regular work looks whether anybody is at it. A job of the
/// worker that was cut off comes back sooner than this.
pub const STILL: Duration = Duration::from_secs(20 * 60);
/// The first time counts too. Every step forward starts the count again.
const TRIES: i16 = 3;

/// Begins checks and loads again that nobody holds any more, because the program stopped or the job was lost.
pub async fn take_up(app: &App, still: Duration) -> Result<()> {
    let left: Vec<(Uuid, String, Option<String>)> =
        sqlx::query_as("SELECT id, state, source FROM platform.import_batch WHERE state IN ('checking', 'loading') AND updated_at <= now() - make_interval(secs => $1) ORDER BY updated_at")
            .bind(still.as_secs_f64())
            .fetch_all(&app.pool)
            .await?;
    for (id, state, source) in left {
        // One that cannot be begun must not keep the others waiting.
        if let Err(e) = take_up_one(app, id, &state, source.as_deref(), still).await {
            tracing::error!(error = ?e, batch = %id, "an import that stood still could not be begun again");
        }
    }
    Ok(())
}

async fn take_up_one(app: &App, id: Uuid, state: &str, source: Option<&str>, still: Duration) -> Result<()> {
    let loads = state == "loading";
    let key = if loads { load_key(source.unwrap_or_default()) } else { check_key(id) };
    let mut tx = app.pool.begin().await?;
    if !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_xact_lock($1)").bind(key).fetch_one(&mut *tx).await? {
        return Ok(());
    }
    let again: Option<bool> = sqlx::query_scalar(
        "UPDATE platform.import_batch SET taken_up = taken_up + 1, updated_at = now(), state = CASE WHEN taken_up + 1 < $4 THEN state ELSE 'failed' END,
           failure = CASE WHEN taken_up + 1 < $4 THEN failure ELSE $5 END
         WHERE id = $1 AND state = $2 AND updated_at <= now() - make_interval(secs => $3) RETURNING state <> 'failed'",
    )
    .bind(id)
    .bind(state)
    .bind(still.as_secs_f64())
    .bind(TRIES)
    .bind(if loads { LOAD_LOST } else { CHECK_LOST })
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::warn!(batch = %id, state, begun_again = ?again, "an import stood still");
    if again == Some(true) {
        app.start(if loads { Job::Load(id) } else { Job::Check(id) }).await?;
    }
    Ok(())
}

const CHECK_LOST: &str = "Harbor began to check these files three times and never came to the end. Nothing was changed. Press Check again. If it stops once more, ask whoever runs Harbor to look in its log.";
const LOAD_LOST: &str = "Harbor began this load three times and never came to the end. What was loaded so far is safe, and nobody is billed from it. Load it again to carry on from there.";

fn check_key(batch: Uuid) -> i64 {
    crate::db::lock_key(&format!("check import {batch}"))
}

fn load_key(source: &str) -> i64 {
    crate::db::lock_key(&format!("import {source}"))
}

async fn checking(db: &mut PgConnection, batch: Uuid) -> Result<bool> {
    Ok(sqlx::query("SELECT 1 FROM platform.import_batch WHERE id = $1 AND state = 'checking' FOR UPDATE").bind(batch).fetch_optional(db).await?.is_some())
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
    told: Vec<((String, u64), String, Option<String>)>,
    skipped: Vec<Skipped>,
}

impl Origin {
    /// The file and the line that was sent, for a line of one of Harbor's own files.
    fn sent(&self, file: &str, line: u64) -> (String, u64) {
        let own = (file.to_string(), line);
        self.places.get(&own).cloned().unwrap_or(own)
    }

    fn mark(&self, mut problem: Value) -> Value {
        let line = problem["line"].as_u64().unwrap_or_default();
        if let Some((file, line)) = self.places.get(&(problem["file"].as_str().unwrap_or_default().to_string(), line)) {
            problem["their_file"] = json!(file);
            problem["their_line"] = json!(line);
        }
        problem
    }
}

async fn read_and_check(app: &App, batch: Uuid) -> Result<Found> {
    let told = |e: check::Unreadable| Error::invalid("files", e.0);
    crate::connected::clubs::take_over(&app.pool, batch).await?;
    let folder = stored_folder(app, batch).await?;
    let (mut folder, bank) = tokio::task::spawn_blocking(move || {
        let bank = bring::bank_numbers(&folder);
        (folder, bank)
    })
    .await
    .map_err(|e| Error::Broken(e.into()))?;
    if let Some(why) = bank {
        let keys: Vec<String> = sqlx::query_scalar("SELECT object_key FROM platform.import_file WHERE batch_id = $1").bind(batch).fetch_all(&app.pool).await?;
        for key in keys {
            app.files.remove(&key).await?;
        }
        return Err(Error::invalid("files", why));
    }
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
            Ok(Converted { folder: own, places, left, skipped, differing }) => {
                let told =
                    left.into_iter().map(|(at, why)| (at, why, None)).chain(differing.into_iter().map(|(at, why, plain)| (at, why, Some(plain)))).collect();
                (folder, origin) = (own, Origin { places, told, skipped });
                folder.extend(beside);
            }
            Err(sketches) => return Ok(Found::Theirs(sketches)),
        }
    }
    let source = check::source_name(&folder).map_err(told)?;
    let mut db = app.pool.acquire().await?;
    let links = Links::read(&mut db, &source).await?;
    let mut known = links.known();
    let (whole, made): (bool, NaiveDate) = sqlx::query_as(MADE_ON).bind(batch).fetch_one(&mut *db).await?;
    billed::made_on(&mut known, made);
    if !whole {
        known.insert(shares::CHANGES.into(), HashSet::new());
    }
    // Reading a large folder is all processor work, so it is kept off the request threads.
    let checked = tokio::task::spawn_blocking(move || check::check(&folder, &known)).await.map_err(|e| Error::Broken(e.into()))?.map_err(told)?;
    Ok(Found::Rows(Box::new(checked), links, origin, sum))
}

async fn check_now(app: &App, batch: Uuid) -> Result<()> {
    if !checking(&mut *app.pool.acquire().await?, batch).await? {
        return Ok(());
    }
    let (checked, mut links, origin, files_sum) = match read_and_check(app, batch).await? {
        Found::Rows(checked, links, origin, sum) => (checked, links, origin, sum),
        Found::Theirs(sketches) => return crate::mapping::ask(app, batch, sketches).await,
    };
    let mut tx = app.pool.begin().await?;
    // A person may have begun something else with it since.
    if !checking(&mut tx, batch).await? {
        return Ok(());
    }
    let mut around = around(&mut tx, batch, &checked, &mut links).await?;
    // Finding rows that were typed in there since is part of a load, so here it is undone again.
    sqlx::query("SAVEPOINT look").execute(&mut *tx).await?;
    around.open.adopt(&mut tx, &checked, batch).await?;
    around.listed.renumber(&mut tx, &checked.source, batch, &mut links).await?;
    let (preview, twice) = Box::pin(preview(&mut tx, &checked, false, &around, &links)).await?;
    let by_itself: bool = sqlx::query_scalar("SELECT feed_id IS NOT NULL FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&mut *tx).await?;
    let other_currency = currency::look(&mut tx, &checked, &links, by_itself).await?;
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
        told.map(|((file, line), why, plain)| json!({ "severity": "warning", "file": file, "line": line, "message": why, "kind": plain, "their_file": file, "their_line": line })),
    );
    save_problems(&mut tx, batch, &problems).await?;
    let total: usize = checked.files.iter().map(|f| f.rows.len()).sum();
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'ready', source = $2, preview = $3, rows_total = $4, rows_done = 0, counts = '[]', reconcile = NULL,
           failure = NULL, shares = $5, never_billed = $6, files_sum = $7, more_refused = $8, other_currency = $9, taken_up = 0, updated_at = now() WHERE id = $1 AND state = 'checking'",
    )
    .bind(batch)
    .bind(&checked.source)
    .bind(json!(preview))
    .bind(total as i32)
    .bind(json!(checked.shares))
    .bind(json!(checked.never_billed))
    .bind(&files_sum)
    .bind(refused > MAX_REFUSED)
    .bind(json!(other_currency))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    feeds::arrived(app, batch).await
}

async fn around(db: &mut PgConnection, batch: Uuid, checked: &Checked, links: &mut Links) -> Result<Around> {
    let (whole, last_for, chosen, overwrite, taken): (bool, Option<Uuid>, Option<Value>, bool, DateTime<Utc>) =
        sqlx::query_as("SELECT whole, last_for, chosen, overwrite, coalesce(taken_at, created_at) FROM platform.import_batch WHERE id = $1")
            .bind(batch)
            .fetch_one(&mut *db)
            .await?;
    let chosen: Option<Chosen> = chosen.map(serde_json::from_value).transpose()?;
    // Leaving people out is not the same as their being gone.
    let whole = whole && chosen.as_ref().is_none_or(|c| c.is_empty() || c.is_by_club());
    let mut stands = Stands::read(db, checked, Some(batch), last_for, chosen.as_ref()).await?;
    let mut listed = Listed::read(db, checked).await?;
    listed.whole = whole;
    listed.leave_out(checked, &mut stands.reach, links);
    who_shares(db, &mut listed, checked, &stands, links, whole, overwrite).await?;
    Ok(Around { stands, open: Open::read(db, &checked.source).await?, whole, taken, listed, parts: NewParts::read(checked, whole) })
}

/// Every load takes this to write, and a preview of the month waits for it.
const WRITES: &str = "import writes";

pub const HALF_WRITTEN: &str =
    "An import into this club is not finished, so who pays for what may be incomplete. Finish the import, then work out the month again. Nothing was billed.";

/// Whether an import has begun and not ended at a club that Harbor bills. Nothing more is written until the caller's transaction ends.
pub async fn half_written(db: &mut PgConnection, club: Uuid) -> Result<bool> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)").bind(crate::db::lock_key(WRITES)).execute(&mut *db).await?;
    Ok(sqlx::query_scalar("SELECT platform.import_open($1)").bind(club).fetch_one(db).await?)
}

/// Loads what was checked. Returns false when time ran out and there is more to do.
/// Safe to run again after a stop: it carries on after the last chunk that was saved.
pub async fn load(app: &App, batch: Uuid, deadline: Option<Instant>) -> Result<bool> {
    match load_now(app, batch, deadline).await {
        Ok(done) => Ok(done),
        Err(e) if program::is_for_a_person(&e) => hold(app, batch, e).await.map(|()| true),
        Err(e) => fail(app, batch, "loading", e).await.map(|()| true),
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
    let row = sqlx::query("SELECT source, state FROM platform.import_batch WHERE id = $1")
        .bind(batch)
        .fetch_optional(&app.pool)
        .await?
        .ok_or_else(|| Error::not_found("import"))?;
    if row.get::<String, _>("state") != "loading" {
        return Ok(true);
    }
    let source: String = row.get("source");
    let key = load_key(&source);
    // Held by a connection, so it is freed even when this program is stopped half way.
    let Some(mut lock) = Held::take(&app.pool, key, deadline.map(|_| LOCK_WAIT)).await? else {
        // The holder may have been stopped and its connection not cleared yet. That is not the
        // same as done, so the job goes back in the queue. With no deadline there is no queue.
        tracing::warn!(%batch, "another load from this source is still running");
        return Ok(false);
    };
    let ended = load_held(app, batch, &source, deadline, &mut lock).await;
    // Freed before this turn ends, because the next one may start at once.
    lock.let_go().await;
    ended
}

/// Stops when the lock is lost, because another load of the same source may begin then. What is left is taken up again.
async fn load_held(app: &App, batch: Uuid, source: &str, deadline: Option<Instant>, lock: &mut Held) -> Result<bool> {
    // Read only now that nobody else is loading. It may have been finished in the meantime.
    let Some(row) =
        sqlx::query("SELECT overwrite, rows_done, counts, started_by, allowed_by, files_sum FROM platform.import_batch WHERE id = $1 AND state = 'loading'")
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
    let done: i32 = row.get("rows_done");
    let counts: Value = row.get("counts");
    let mut done = done as usize;
    let mut all: Vec<Counts> = serde_json::from_value(counts)?;

    let Found::Rows(checked, mut links, origin, sum) = read_and_check(app, batch).await? else {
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
        let clubs = program::Clubs::of(&counts);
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
            if !lock.still().await {
                return Ok(false);
            }
            let from = done - start;
            let chunk = &file.rows[from..(from + CHUNK).min(file.rows.len())];
            let writing = Writing { allowed, batch, source, spec: file.spec, actor: &actor };
            let mut tx = app.pool.begin().await?;
            follow(&mut tx).await?;
            sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(WRITES)).execute(&mut *tx).await?;
            if file.spec.name == "payment_methods" {
                sqlx::query("SELECT set_config('harbor.first_ways', platform.first_ways($1)::text, true)").bind(batch).execute(&mut *tx).await?;
            }
            // With the first rows and never again, or it would take away what these rows made.
            if from == 0 && file.spec.name == "membership_payers" {
                let asked = around.listed.shares_that_wait(&mut tx, source, Some(batch), &links).await?;
                save_problems(&mut tx, batch, &parts_wait(&checked, &asked)).await?;
                all[at].waiting.extend(asked);
                let stay = clear_parts(&mut tx, &checked, &around.stands, &links, around.whole, overwrite, &waits(&all)).await?;
                save_problems(&mut tx, batch, &parts_stay(&stay)).await?;
            }
            let waits = waits(&all);
            let (refused, told) = Box::pin(load_chunk(&mut tx, &writing, chunk, &mut links, &mut all[at], overwrite, &around, &waits)).await?;
            let told = told
                .into_iter()
                .map(|t| json!({ "severity": "warning", "file": file.spec.name, "line": t.line, "old_id": t.id, "message": t.message, "kind": t.kind }));
            let told: Vec<Value> = told.map(|p| origin.mark(p)).collect();
            save_problems(&mut tx, batch, &told).await?;
            let refused: Vec<Value> = refused
                .into_iter()
                .map(|r| json!({ "severity": "refused", "file": file.spec.name, "line": r.line, "old_id": r.id, "column": r.column, "message": r.message, "kind": r.kind, "value": r.kind.map(|_| &r.id) }))
                .map(|p| origin.mark(p))
                .collect();
            save_problems(&mut tx, batch, &refused).await?;
            done += chunk.len();
            sqlx::query("UPDATE platform.import_batch SET rows_done = $2, counts = $3, half_written = true, taken_up = 0, updated_at = now() WHERE id = $1")
                .bind(batch)
                .bind(done as i32)
                .bind(json!(all))
                .execute(&mut *tx)
                .await?;
            crate::billing::payments::stop_what_is_wrong(app, &mut tx, None).await?;
            tx.commit().await?;
        }
        start = end;
        // Before the bookings, so that whoever moved up finds the place free. A turn that goes on does it once more, which changes nothing.
        if file.spec.name == "class_sessions" {
            let mut tx = app.pool.begin().await?;
            follow(&mut tx).await?;
            if gone_from_classes(&mut tx, &checked, around.taken).await? {
                classes::gone(&mut tx, &classes::quiet(&actor), "class_bookings", source).await?;
            }
            tx.commit().await?;
        }
    }
    if !crate::moving_payments::settling::settle(app, source, deadline, lock).await? || !lock.still().await {
        return Ok(false);
    }

    let mut tx = app.pool.begin().await?;
    // A file whose rows were all refused had no first row above.
    if checked.files.iter().any(|f| f.spec.name == "membership_payers" && f.total > 0 && f.rows.is_empty()) {
        follow(&mut tx).await?;
        let asked = around.listed.shares_that_wait(&mut tx, source, Some(batch), &links).await?;
        save_problems(&mut tx, batch, &parts_wait(&checked, &asked)).await?;
        if let Some(c) = all.iter_mut().find(|c| c.file == "membership_payers") {
            c.waiting.extend(asked);
        }
        let stay = clear_parts(&mut tx, &checked, &around.stands, &links, around.whole, overwrite, &waits(&all)).await?;
        save_problems(&mut tx, batch, &parts_stay(&stay)).await?;
    }
    company_terms(&mut tx, &checked, &around.stands, &links).await?;
    if around.whole {
        if !allowed {
            sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
        }
        for file in &checked.files {
            let clubs = if allowed { program::Clubs::default() } else { program::gone(&mut tx, &checked, file.spec.name).await? };
            if !clubs.is_empty() {
                return Err(program::needs_person(&clubs));
            }
            let n = missing(&mut tx, &checked, file.spec.name, &file.rows, around.taken).await?;
            let mut stay = BTreeSet::new();
            if ["freezes", "price_changes"].contains(&file.spec.name) {
                let (keys, mut found) = around.listed.look_at_gone(&mut tx, &checked, Some(batch), &links, file.spec.name).await?;
                stay = keys;
                let mut told = gone_rows(file.spec.name, "refused", found.refused.into_iter().map(|(id, r)| (id, r.message, Some(r.kind))));
                told.extend(gone_rows(file.spec.name, "warning", found.told.into_iter().map(|(id, (message, kind))| (id, message, kind))));
                save_problems(&mut tx, batch, &told).await?;
                said_paid::differs_besides(&mut tx, source, &said_paid::besides(&found.waiting)).await?;
                if let Some(c) = all.iter_mut().find(|c| c.file == file.spec.name) {
                    c.waiting.append(&mut found.waiting);
                }
            }
            mark_gone(&mut tx, &checked, file.spec.name, &file.rows, around.taken, &stay).await?;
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
    // An answer was for this load. The next change is asked about again.
    sqlx::query("UPDATE platform.incoming_change SET settled_at = NULL WHERE source = $1 AND file = 'memberships' AND fingerprint = $2")
        .bind(source)
        .bind(twice::AGREED)
        .execute(&mut *tx)
        .await?;
    keep_payers(&mut tx, batch, &checked).await?;
    let left_out = left_out(&mut tx, batch, &checked, &origin).await?;
    let mut proof = reconcile(&mut tx, &checked, &around.stands).await?;
    keep_balances(&mut tx, batch, &checked, &origin, around.whole).await?;
    Box::pin(whose::note(&mut tx, batch, &checked)).await?;
    proof.out = Some(money_out(&mut tx, batch, &checked, &around.stands, &left_out).await?);
    // Everything there was makes up for a load of the same system that was given up before.
    sqlx::query("UPDATE platform.import_batch SET half_written = false WHERE half_written AND (id = $1 OR ($2 AND source = $3))")
        .bind(batch)
        .bind(around.whole)
        .bind(source)
        .execute(&mut *tx)
        .await?;
    let prices = crate::content::write_new_member_prices(&mut tx, &actor, batch).await?;
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'done', counts = $2, reconcile = $3, shares = shares || jsonb_build_object('unbilled', $4::jsonb, 'skipped', $5::jsonb), failure = NULL, finished_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(batch)
    .bind(json!(all))
    .bind(json!(proof))
    .bind(json!(left_out))
    .bind(json!(by_word(&origin.skipped)))
    .execute(&mut *tx)
    .await?;
    let sum = |f: fn(&Counts) -> i64| all.iter().map(f).sum::<i64>();
    let told = json!({
        "source": source, "created": sum(|c| c.created), "updated": sum(|c| c.updated), "same": sum(|c| c.same),
        "kept": sum(|c| c.kept), "refused": sum(|c| c.refused), "held": sum(|c| c.held), "reconciled": proof.agrees, "prices_to_look_at": prices,
    });
    moves::loaded(&mut tx, batch, source).await?;
    let brought: Vec<&str> = checked.files.iter().map(|f| f.spec.name).collect();
    crate::connected::apply::arrived(&mut tx, source, &brought, around.taken).await?;
    let mut said = told.clone();
    said["part_of"] = json!(batch);
    said["count"] = json!(prices);
    audit(&mut tx, &actor, "import.finished", ("import", batch), None, None, Some(said)).await?;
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
    /// `memberships` for prices, `balances` for what is owed, `invoices` and `payments` for what was before, and
    /// `membership_payers` for the next bill of everybody who pays.
    pub file: String,
    /// The one payer whose bill is not the same. Empty for a whole club.
    #[serde(default)]
    pub payer: Option<String>,
    pub club: String,
    pub currency: String,
    pub files_minor: i64,
    pub harbor_minor: i64,
}

/// The price of memberships that did not come in, by how often it is billed and by currency.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PriceOut {
    /// `once`, `monthly` or `yearly`. Nothing when their plan is not known.
    pub cadence: Option<String>,
    pub currency: String,
    pub amount_minor: i64,
    pub memberships: i64,
}

/// Money that is owed, and credit apart from it, by currency.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct OwedOut {
    pub currency: String,
    pub owed_minor: i64,
    pub credit_minor: i64,
}

/// What did not come in, and so is in no sum of `money`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MoneyOut {
    /// Memberships somebody pays for that did not come in. Harbor bills nobody for them.
    pub memberships: i64,
    pub prices: Vec<PriceOut>,
    /// How many of them have no price that can be read, or more than one. They are in none of `prices`.
    pub price_unknown: i64,
    /// What whoever pays for them owes at that club by the balances that did come in.
    pub owed: Vec<OwedOut>,
    /// How many of them name nobody who pays, or are of a load without balances. What is owed for them is not known.
    pub owed_unknown: i64,
    /// The clubs they are at, as far as that can be told.
    pub club_ids: Vec<Uuid>,
    /// For some of them it cannot be told.
    pub club_unknown: bool,
    /// Memberships that did not come in this time and that Harbor goes on billing as an earlier import left them.
    pub as_before: i64,
    /// Balances that did not come in, whoever owes them.
    pub balances: i64,
    pub balances_sum: Vec<OwedOut>,
    /// How many of those have no amount that can be read. They are not in the sum.
    pub balances_unknown: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Reconcile {
    /// Every row that came in is accounted for, and its money agrees. What did not come in is in `out`.
    pub agrees: bool,
    pub files: Vec<FileProof>,
    pub money: Vec<MoneyProof>,
    /// Nothing for an import from before this was worked out.
    pub out: Option<MoneyOut>,
}

/// Compares the files with what Harbor holds now, reading Harbor's own tables.
pub async fn reconcile(db: &mut PgConnection, checked: &Checked, stands: &Stands) -> Result<Reconcile> {
    let mut files = Vec::new();
    let mut money = Vec::new();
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
        let mut settled: Vec<(&Row, Uuid)> = Vec::new();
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
                if stands.of(name, row) != Stand::Take {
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
                            proof.loaded += 1;
                            if name == "memberships" && stands.payers(&row.id) == Stand::Take {
                                settled.push((row, h.target));
                            }
                        } else {
                            proof.kept += 1;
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
        if name == "memberships" {
            // Nobody bills these, so the money differs until somebody has said who pays.
            for u in checked.unsettled.iter().filter(|u| stands.reach.of(name, &u.id) == Stand::Take) {
                *expected.entry((u.club.clone(), u.currency.clone())).or_default() += u.amount_minor;
            }
            money.append(&mut payers_proof(db, checked, &settled).await?);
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
                "SELECT a.club_id, l.currency::text, sum(l.amount_minor)::bigint FROM billing.opening_balance o JOIN billing.account a ON a.id = o.account_id
                 JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable' WHERE o.id = ANY($1)
                   AND EXISTS (SELECT 1 FROM billing.ledger_entry s WHERE s.txn_id = l.txn_id AND s.ledger_code = 'opening') GROUP BY 1, 2"
            };
            let sums: Vec<(Uuid, String, i64)> = sqlx::query_as(sql).bind(&targets).fetch_all(&mut *db).await?;
            let held: HashMap<(Uuid, String), i64> = sums.into_iter().map(|(c, u, n)| ((c, u), n)).collect();
            let clubs: Vec<&str> = expected.keys().map(|k| k.0.as_str()).collect();
            let club_ids = here_ids(db, &checked.source, "clubs", &clubs).await?;
            let names: HashMap<Uuid, String> = sqlx::query_as("SELECT id, name FROM platform.club").fetch_all(&mut *db).await?.into_iter().collect();
            let mut lines: Vec<MoneyProof> = expected
                .into_iter()
                .map(|((club, currency), files_minor)| {
                    let id = club_ids.get(&club);
                    MoneyProof {
                        file: name.into(),
                        payer: None,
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
    let agrees = files.iter().all(|f| f.unaccounted == 0) && money.iter().all(|m| m.files_minor == m.harbor_minor);
    Ok(Reconcile { agrees, files, money, out: None })
}

fn owe(sums: &mut Vec<OwedOut>, currency: &str, amount_minor: i64) {
    let at = sums.iter().position(|s| s.currency == currency).unwrap_or_else(|| {
        sums.push(OwedOut { currency: currency.into(), ..OwedOut::default() });
        sums.len() - 1
    });
    let sum = if amount_minor < 0 { &mut sums[at].credit_minor } else { &mut sums[at].owed_minor };
    *sum = sum.saturating_add(amount_minor.saturating_abs());
}

/// The lines of a file that passed the check and that the database refused, with what is wrong with each.
async fn late_lines(db: &mut PgConnection, batch: Uuid, file: &str) -> Result<HashMap<u64, String>> {
    let late: Vec<(i64, String)> = sqlx::query_as(
        "SELECT line, message FROM platform.import_problem WHERE batch_id = $1 AND severity = 'refused' AND file = $2 AND line IS NOT NULL ORDER BY id DESC",
    )
    .bind(batch)
    .bind(file)
    .fetch_all(db)
    .await?;
    // The first thing wrong with a row comes last here, so it is the one that stays.
    Ok(late.into_iter().map(|(line, message)| (line as u64, message)).collect())
}

/// Keeps the balances of the files that this import could not bring, for a person to decide about each.
async fn keep_balances(db: &mut PgConnection, batch: Uuid, checked: &Checked, origin: &Origin, whole: bool) -> Result<()> {
    let late = late_lines(db, batch, "balances").await?;
    let mut said: HashMap<u64, &str> = HashMap::new();
    for p in checked.problems.iter().filter(|p| p.severity == Severity::Refused && p.file == "balances") {
        said.entry(p.line.unwrap_or_default()).or_insert(&p.message);
    }
    let rows = rows_of(checked, "balances");
    let refused = rows.iter().filter(|r| late.contains_key(&r.line)).filter_map(|r| {
        let currency = r.text("currency").unwrap_or_default().to_string();
        let amount_minor = r.values.get("amount").and_then(Value::as_i64).filter(|n| *n != 0)?;
        let payer = [("people", "person_id"), ("companies", "company_id")].into_iter().find_map(|(file, c)| Some((file, r.text(c)?)));
        Some(Owing {
            line: r.line,
            id: r.id.clone(),
            payer: payer.map(|(file, key)| shares::Listed { file: file.into(), key: key.into() }),
            club: r.text("club_id").unwrap_or_default().into(),
            amount: harbor_core::money::format(amount_minor, &currency),
            currency,
            amount_minor: Some(amount_minor),
        })
    });
    // A heading that cannot be used is the cause of every row under it.
    let heading = said.get(&1).copied();
    let lost: Vec<Lost> = checked
        .owing
        .iter()
        .cloned()
        .chain(refused)
        .map(|it| {
            let (file, line) = origin.sent("balances", it.line);
            let why = said.get(&it.line).copied().or(late.get(&it.line).map(String::as_str)).or(heading).unwrap_or("Harbor could not read it.").to_string();
            Lost { cause: in_common(&why), it, file, line, why }
        })
        .collect();
    let here: Vec<&str> = rows.iter().filter(|r| !late.contains_key(&r.line)).map(|r| r.id.as_str()).collect();
    // Files without any balances say nothing about those that wait.
    let sent = checked.files.iter().any(|f| f.spec.name == "balances");
    let out: Vec<&Lost> = balances::keep(db, batch, &checked.source, whole && sent, &lost, &here).await?.into_iter().map(|n| &lost[n]).collect();
    if out.is_empty() {
        return Ok(());
    }
    let told = balances::told(db, &checked.source, &out).await?;
    let rows = out.iter().zip(told).map(|(l, (message, kind))| {
        origin.mark(json!({ "severity": "refused", "file": "balances", "line": l.it.line, "old_id": l.it.id, "message": message, "kind": kind }))
    });
    save_problems(db, batch, &rows.collect::<Vec<_>>()).await
}

/// An opening balance that a person types in.
pub(crate) struct ByHand<'a> {
    pub club: Uuid,
    pub person: Option<Uuid>,
    pub company: Option<Uuid>,
    pub currency: &'a str,
    pub amount: i64,
    pub actor: &'a Value,
}

/// Enters an opening balance in place of the one Harbor has, as an import would. `from` is the system, the import and the number of
/// the row it stands for, so that the same row, once it is right, counts again.
pub(crate) async fn enter_balance(db: &mut PgConnection, b: ByHand<'_>, from: (&str, Uuid, &str)) -> Result<()> {
    let (source, batch, key) = from;
    let there: bool =
        sqlx::query_scalar("SELECT platform.runner($1, 'payments', $2) IS NOT DISTINCT FROM 'there'").bind(b.club).bind(b.person).fetch_one(&mut *db).await?;
    if there {
        follow(db).await?;
    }
    let had: Option<Uuid> = sqlx::query_scalar(
        "SELECT o.id FROM billing.opening_balance o JOIN billing.account a ON a.id = o.account_id WHERE a.club_id = $1 AND a.currency = $2 AND (a.person_id = $3 OR a.company_id = $4)",
    )
    .bind(b.club)
    .bind(b.currency)
    .bind(b.person)
    .bind(b.company)
    .fetch_optional(&mut *db)
    .await?;
    let id = had.unwrap_or_else(Uuid::now_v7);
    let data = json!([{ "id": id, "person_id": b.person, "company_id": b.company, "club_id": b.club, "currency": b.currency, "amount": b.amount,
        "as_of": crate::db::today(db, Some(b.club)).await?, "actor": b.actor }]);
    for sql in statements("balances") {
        sqlx::query(*sql).bind(&data).execute(&mut *db).await?;
    }
    if there {
        sqlx::query("SELECT set_config('harbor.follows', 'off', true)").execute(&mut *db).await?;
    }
    if had.is_none() && !key.is_empty() {
        sqlx::query(
            "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
             SELECT $1, 'balances', $2, '', id, version, $3 FROM billing.opening_balance WHERE id = $4
             ON CONFLICT (source, file, source_key) DO UPDATE SET fingerprint = '', target_id = excluded.target_id, target_version = excluded.target_version, batch_id = excluded.batch_id, updated_at = now()",
        )
        .bind(source)
        .bind(key)
        .bind(batch)
        .bind(id)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// The money that this import could not bring. What cannot be read is counted and never taken for nothing.
async fn money_out(db: &mut PgConnection, batch: Uuid, checked: &Checked, stands: &Stands, left: &[LeftOut]) -> Result<MoneyOut> {
    let mut out = MoneyOut::default();
    let keys: Vec<&str> = left.iter().map(|l| l.it.id.as_str()).collect();
    let still = still_billed(db, &checked.source, &keys).await?;
    let (before, left): (Vec<&LeftOut>, Vec<&LeftOut>) = left.iter().partition(|l| still.contains(&l.it.id));
    (out.as_before, out.memberships) = (before.len() as i64, left.len() as i64);

    let named: Vec<&str> = left.iter().map(|l| l.it.plan.as_str()).collect();
    let mut cadences: HashMap<String, String> = sqlx::query_as(
        "SELECT r.source_key, p.billing_cadence FROM platform.import_record r JOIN catalog.plan p ON p.id = r.target_id WHERE r.source = $1 AND r.file = 'plans' AND r.source_key = ANY($2)",
    )
    .bind(&checked.source)
    .bind(&named)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    cadences.extend(rows_of(checked, "plans").iter().filter_map(|r| Some((r.id.clone(), r.text("billing_cadence")?.to_string()))));

    let late = late_lines(db, batch, "balances").await?;
    let came: Vec<&Row> = rows_of(checked, "balances").iter().filter(|r| !late.contains_key(&r.line) && stands.of("balances", r) == Stand::Take).collect();
    let amount = |r: &Row| r.values.get("amount").and_then(Value::as_i64).unwrap_or_default();

    let sent = checked.files.iter().any(|f| f.spec.name == "balances");
    let mut counted: HashSet<&str> = HashSet::new();
    let mut clubs: HashSet<&str> = HashSet::new();
    for l in &left {
        let it = &l.it;
        // A price of nothing is one that changes later.
        match it.prices[..] {
            [amount_minor] if amount_minor != 0 && !it.currency.is_empty() => {
                let cadence = cadences.get(&it.plan);
                match out.prices.iter_mut().find(|p| p.cadence.as_ref() == cadence && p.currency == it.currency) {
                    Some(p) => (p.amount_minor, p.memberships) = (p.amount_minor.saturating_add(amount_minor), p.memberships + 1),
                    None => out.prices.push(PriceOut { cadence: cadence.cloned(), currency: it.currency.clone(), amount_minor, memberships: 1 }),
                }
            }
            _ => out.price_unknown += 1,
        }
        if !sent || it.payers.is_empty() {
            out.owed_unknown += 1;
        }
        clubs.insert(&it.club);
        for r in &came {
            let pays = it.payers.iter().any(|p| r.text(if p.file == "companies" { "company_id" } else { "person_id" }) == Some(p.key.as_str()));
            let there = it.club.is_empty() || r.text("club_id") == Some(it.club.as_str());
            if pays && there && amount(r) != 0 && counted.insert(&r.id) {
                owe(&mut out.owed, r.text("currency").unwrap_or_default(), amount(r));
            }
        }
    }
    let clubs: Vec<&str> = clubs.into_iter().collect();
    let known = here_ids(db, &checked.source, "clubs", &clubs).await?;
    out.club_unknown = known.len() < clubs.len();
    out.club_ids = known.into_values().collect();
    out.club_ids.sort();
    out.prices.sort_by(|a, b| (&a.cadence, &a.currency).cmp(&(&b.cadence, &b.currency)));

    let lost: Vec<(String, Option<i64>)> =
        sqlx::query_as("SELECT currency, amount_minor FROM platform.balance_out WHERE batch_id = $1 AND gone_at IS NULL").bind(batch).fetch_all(db).await?;
    for (currency, amount_minor) in lost {
        out.balances += 1;
        match amount_minor {
            Some(n) => owe(&mut out.balances_sum, &currency, n),
            None => out.balances_unknown += 1,
        }
    }
    out.owed.sort_by(|a, b| a.currency.cmp(&b.currency));
    out.balances_sum.sort_by(|a, b| a.currency.cmp(&b.currency));
    Ok(out)
}

/// Whether an import is complete, and the day its files are from.
const MADE_ON: &str = "SELECT whole, (coalesce(taken_at, created_at) AT TIME ZONE 'UTC')::date FROM platform.import_batch WHERE id = $1";

/// How many payers with another bill are listed by name.
const MOST_PAYERS: usize = 200;

#[derive(FromRow)]
struct HeldPart {
    membership_id: Uuid,
    payer: Uuid,
    share_ppm: Option<i32>,
    amount_minor: Option<i64>,
    rest: bool,
    agreed: bool,
    starts_on: chrono::NaiveDate,
    ends_on: Option<chrono::NaiveDate>,
}

/// Who pays a part of these memberships in Harbor, in the order a bill is divided.
pub(crate) async fn held_parts(db: &mut PgConnection, memberships: &[Uuid]) -> Result<HashMap<Uuid, Vec<Part<Uuid>>>> {
    let parts: Vec<HeldPart> = sqlx::query_as(
        "SELECT * FROM (SELECT s.membership_id, coalesce(a.person_id, a.company_id, a.id) AS payer, s.share_ppm, s.amount_minor, s.rest, false AS agreed, s.starts_on, s.ends_on, s.created_at, s.id
             FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE s.membership_id = ANY($1)
           UNION ALL SELECT s.membership_id, s.company_id, s.basis_points * 100, NULL, false, true, s.starts_on, s.ends_on, NULL, s.id FROM memberships.membership_share s WHERE s.membership_id = ANY($1)) x
         ORDER BY created_at NULLS FIRST, id",
    )
    .bind(memberships)
    .fetch_all(&mut *db)
    .await?;
    let mut held: HashMap<Uuid, Vec<Part<Uuid>>> = HashMap::new();
    for p in parts {
        let pays = match (p.rest, p.amount_minor, i64::from(p.share_ppm.unwrap_or(0))) {
            (true, ..) => Pays::Rest,
            (_, Some(n), _) => Pays::Amount(n),
            (_, _, ppm) if p.agreed => Pays::Agreement(ppm),
            (_, _, ppm) => Pays::Share(ppm),
        };
        held.entry(p.membership_id).or_default().push(Part { who: p.payer, pays, from: Some(p.starts_on), to: p.ends_on });
    }
    Ok(held)
}

/// The paid memberships of the files that this import could not bring, with the row that was sent and what is wrong with it.
async fn left_out(db: &mut PgConnection, batch: Uuid, checked: &Checked, origin: &Origin) -> Result<Vec<LeftOut>> {
    let mut said: HashMap<(String, u64), String> = HashMap::new();
    let mut whole = None;
    for p in checked.problems.iter().filter(|p| p.severity == Severity::Refused) {
        // The first thing wrong with a row is the cause of the others.
        said.entry(origin.sent(&p.file, p.line.unwrap_or_default())).or_insert_with(|| p.message.clone());
        if p.file == "memberships" && p.old_id.is_none() && p.line == Some(1) {
            whole.get_or_insert(&p.message);
        }
    }
    let late: Vec<(i64, String)> = sqlx::query_as(
        "SELECT line, message FROM platform.import_problem WHERE batch_id = $1 AND severity = 'refused' AND file = 'memberships' AND line IS NOT NULL ORDER BY id",
    )
    .bind(batch)
    .fetch_all(&mut *db)
    .await?;
    for (line, message) in &late {
        said.entry(origin.sent("memberships", *line as u64)).or_insert_with(|| message.clone());
    }
    let late: HashSet<u64> = late.iter().map(|l| l.0 as u64).collect();
    let all = checked.unbilled.iter().cloned().chain(shares::not_saved(&checked.files, &late));
    let mut out: Vec<LeftOut> = all
        .map(|mut it| {
            let rows: Vec<SentRow> = it.lines.iter().map(|l| origin.sent("memberships", *l)).map(|(file, line)| SentRow { file, line }).collect();
            let why = rows.iter().find_map(|r| said.get(&(r.file.clone(), r.line))).or(whole);
            let why = why.map_or("Harbor could not read it.", String::as_str).to_string();
            it.cause = Some(it.cause.take().unwrap_or_else(|| in_common(&why)));
            LeftOut { it, why, rows }
        })
        .collect();
    // Somebody chose to leave these out by a word, and may not have seen that they are paid for.
    let taken = checked.files.iter().find(|f| f.spec.name == "memberships").map(|f| f.rows.as_slice()).unwrap_or_default();
    let mut met: HashSet<String> = taken.iter().map(|r| r.id.clone()).chain(out.iter().map(|o| o.it.id.clone())).collect();
    for s in &origin.skipped {
        let Some(it) = s.paid.clone().filter(|it| it.id.is_empty() || met.insert(it.id.clone())) else { continue };
        let why = format!("Left out, because {} is \"{}\", and it has a price and no last day that has passed.", s.what, s.value);
        out.push(LeftOut { it: Unbilled { cause: Some(why.clone()), ..it }, why, rows: vec![SentRow { file: s.place.0.clone(), line: s.place.1 }] });
    }
    Ok(out)
}

/// How many rows were left out for each word, and what those with a price cost.
fn by_word(skipped: &[Skipped]) -> Vec<SkippedRows> {
    let mut all: Vec<SkippedRows> = Vec::new();
    for s in skipped {
        let n = all.iter().position(|w| w.what == s.what && w.value.eq_ignore_ascii_case(&s.value)).unwrap_or_else(|| {
            all.push(SkippedRows { what: s.what.clone(), value: s.value.clone(), rows: 0, priced: 0, sums: Vec::new() });
            all.len() - 1
        });
        let w = &mut all[n];
        w.rows += 1;
        let Some(price) = s.price.filter(|p| *p != 0) else { continue };
        w.priced += 1;
        match w.sums.iter_mut().find(|m| m.currency == s.currency) {
            Some(m) => m.amount_minor = m.amount_minor.saturating_add(price),
            None => w.sums.push(SkippedSum { amount_minor: price, currency: s.currency.clone() }),
        }
    }
    all.sort_by_key(|w| std::cmp::Reverse((w.priced, w.rows)));
    all
}

/// A refusal without the value and the line it names, which are others in every row.
fn in_common(message: &str) -> String {
    let words = message.split(' ').scan(false, |line, w| {
        let number = std::mem::replace(line, w.eq_ignore_ascii_case("line"));
        Some(if number && w.starts_with(|c: char| c.is_ascii_digit()) {
            format!("...{}", w.trim_start_matches(|c: char| c.is_ascii_digit()))
        } else {
            w.into()
        })
    });
    let message = words.collect::<Vec<_>>().join(" ");
    let parts: Vec<&str> = message.split('"').collect();
    if parts.len().is_multiple_of(2) {
        return message;
    }
    parts.iter().enumerate().map(|(n, p)| if n % 2 == 1 { "\"...\"" } else { p }).collect()
}

/// Keeps who pays for what by a complete import, so that it can be held against Harbor long after the files are gone.
async fn keep_payers(db: &mut PgConnection, batch: Uuid, checked: &Checked) -> Result<()> {
    let (whole, made): (bool, NaiveDate) = sqlx::query_as(MADE_ON).bind(batch).fetch_one(&mut *db).await?;
    if !whole {
        return Ok(());
    }
    let told = shares::paying(&checked.files, made);
    let keys: Vec<&str> = told.keys().copied().chain(checked.unsettled.iter().map(|u| u.id.as_str())).collect();
    sqlx::query("DELETE FROM platform.payers_told t WHERE source = $1 AND NOT EXISTS (SELECT 1 FROM unnest($2::text[]) k WHERE k = t.membership_key)")
        .bind(&checked.source)
        .bind(&keys)
        .execute(&mut *db)
        .await?;
    // Where the file with the parts did not come this time, the parts an earlier one named still stand. The rest is as it says now.
    let without_parts = |p: &shares::Paying| {
        let mut told = json!(p);
        told.as_object_mut().map(|t| t.remove("parts"));
        told
    };
    let still: Vec<Value> =
        told.iter().filter(|(id, _)| checked.as_is.contains(**id)).map(|(id, p)| json!({ "membership_key": id, "told": without_parts(p) })).collect();
    for chunk in still.chunks(5_000) {
        sqlx::query(
            "UPDATE platform.payers_told t SET told = t.told || r.told FROM jsonb_to_recordset($2) r(membership_key text, told jsonb)
             WHERE t.source = $1 AND t.membership_key = r.membership_key AND t.told IS NOT NULL AND t.told IS DISTINCT FROM t.told || r.told",
        )
        .bind(&checked.source)
        .bind(json!(chunk))
        .execute(&mut *db)
        .await?;
    }
    let clear = told.iter().filter(|(id, _)| !checked.as_is.contains(**id)).map(|(id, p)| json!({ "membership_key": id, "told": p }));
    let rows: Vec<Value> = clear.chain(checked.unsettled.iter().map(|u| json!({ "membership_key": u.id, "told": null }))).collect();
    for chunk in rows.chunks(5_000) {
        sqlx::query(
            "INSERT INTO platform.payers_told AS t (source, membership_key, told) SELECT $1, membership_key, nullif(told, 'null') FROM jsonb_to_recordset($2) r(membership_key text, told jsonb)
             ON CONFLICT (source, membership_key) DO UPDATE SET told = excluded.told WHERE t.told IS DISTINCT FROM excluded.told",
        )
        .bind(&checked.source)
        .bind(json!(chunk))
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// The next bill of every payer, from the files and from what Harbor holds. A club can agree in total and
/// still send the bills to the wrong people. Says nothing when nobody shares a bill on either side.
pub(crate) async fn payers_proof(db: &mut PgConnection, checked: &Checked, memberships: &[(&Row, Uuid)]) -> Result<Vec<MoneyProof>> {
    let targets: Vec<Uuid> = memberships.iter().map(|m| m.1).collect();
    let mut held = held_parts(db, &targets).await?;
    let sent: HashSet<&str> = rows_of(checked, "membership_payers").iter().filter_map(|r| r.text("membership_id")).collect();
    if held.is_empty() && sent.is_empty() {
        return Ok(Vec::new());
    }
    let own: Vec<(Uuid, Uuid, Uuid, String, i64)> = sqlx::query_as(
        "SELECT m.id, coalesce(a.person_id, a.company_id), m.club_id, a.currency::text, coalesce((SELECT amount_minor FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.reason = 'imported' LIMIT 1), 0)
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = ANY($1)",
    )
    .bind(&targets)
    .fetch_all(&mut *db)
    .await?;
    let own: HashMap<Uuid, (Uuid, Uuid, String, i64)> =
        own.into_iter().map(|(id, payer, club, currency, price)| (id, (payer, club, currency, price))).collect();
    let dated: Vec<(Uuid, chrono::NaiveDate, Option<chrono::NaiveDate>, i64)> =
        sqlx::query_as("SELECT membership_id, starts_on, ends_on, amount_minor FROM memberships.brought_price WHERE membership_id = ANY($1)")
            .bind(&targets)
            .fetch_all(&mut *db)
            .await?;
    let mut changes: HashMap<Uuid, Vec<(chrono::NaiveDate, Option<chrono::NaiveDate>, i64)>> = HashMap::new();
    for (id, from, to, minor) in dated {
        changes.entry(id).or_default().push((from, to, minor));
    }
    let (people, companies) = (keys(db, checked, "people").await?, keys(db, checked, "companies").await?);
    let bills = shares::first_bills(&checked.files);
    // By club, currency and payer: what the files say and what Harbor holds.
    let mut sums: HashMap<(Uuid, String), HashMap<Uuid, (i64, i64)>> = HashMap::new();
    for (row, id) in memberships {
        let (Some((payer, club, currency, usual)), Some(day)) = (own.get(id), shares::next_day(row)) else { continue };
        let parts = held.remove(id).unwrap_or_default();
        // The files say nothing about the parts this time, and they stay as they are.
        if checked.as_is.contains(&row.id) || checked.shared_here.contains(&row.id) {
            continue;
        }
        let sums = sums.entry((*club, currency.clone())).or_default();
        for (who, minor) in bills.get(row.id.as_str()).into_iter().flatten() {
            let who = match who {
                Payer::Person(p) => people.get(*p),
                Payer::Company(c) => companies.get(*c),
            };
            // Someone who is not in Harbor cannot get a bill, and is listed without a name.
            sums.entry(who.copied().unwrap_or_default()).or_default().0 += minor;
        }
        let price = Prices { usual: *usual, changes: changes.remove(id).unwrap_or_default() }.on(day);
        for (who, minor) in shares::share(price, *payer, &parts, day) {
            sums.entry(who).or_default().1 += minor;
        }
    }
    let names: HashMap<Uuid, String> = sqlx::query_as("SELECT id, name FROM platform.club").fetch_all(&mut *db).await?.into_iter().collect();
    let wrong: Vec<Uuid> = sums.values().flatten().filter(|(_, (a, b))| a != b).map(|(who, _)| *who).collect();
    let payers: HashMap<Uuid, String> = sqlx::query_as(
        "SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1) UNION ALL SELECT id, name FROM people.company WHERE id = ANY($1)",
    )
    .bind(wrong)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    let mut out = Vec::new();
    for ((club, currency), sums) in sums {
        let line = |payer: Option<String>, files_minor, harbor_minor| MoneyProof {
            file: "membership_payers".into(),
            payer,
            club: names.get(&club).cloned().unwrap_or_default(),
            currency: currency.clone(),
            files_minor,
            harbor_minor,
        };
        out.push(line(None, sums.values().map(|s| s.0).sum(), sums.values().map(|s| s.1).sum()));
        let differ = sums.iter().filter(|(_, (a, b))| a != b).take(MOST_PAYERS);
        out.extend(differ.map(|(who, (a, b))| line(Some(payers.get(who).cloned().unwrap_or("A payer who is not in Harbor".into())), *a, *b)));
    }
    out.sort_by(|a, b| (&a.club, &a.currency, &a.payer).cmp(&(&b.club, &b.currency, &b.payer)));
    Ok(out)
}

async fn here_ids(db: &mut PgConnection, source: &str, file: &str, keys: &[&str]) -> Result<HashMap<String, Uuid>> {
    Ok(here(db, source, file, keys, false).await?.into_iter().map(|(k, h)| (k, h.target)).collect())
}

/// Reconciles a folder that is not stored, for the command line.
pub async fn reconcile_folder(app: &App, folder: &Folder) -> Result<Reconcile> {
    let (checked, mut links) = check_folder(app, folder).await?;
    let mut db = app.pool.acquire().await?;
    let mut stands = Stands::read(&mut db, &checked, None, None, None).await?;
    Listed::read(&mut db, &checked).await?.leave_out(&checked, &mut stands.reach, &mut links);
    reconcile(&mut db, &checked, &stands).await
}

pub(crate) async fn check_folder(app: &App, folder: &Folder) -> Result<(Checked, Links)> {
    let told = |e: check::Unreadable| Error::invalid("files", e.0);
    let source = check::source_name(folder).map_err(told)?;
    let mut db = app.pool.acquire().await?;
    let links = Links::read(&mut db, &source).await?;
    let mut known = links.known();
    billed::made_on(&mut known, crate::db::today(&mut db, None).await?);
    Ok((check::check(folder, &known).map_err(told)?, links))
}

pub async fn preview_folder(app: &App, folder: &Folder, overwrite: bool) -> Result<(Checked, Vec<Counts>)> {
    let (checked, mut links) = check_folder(app, folder).await?;
    let mut db = app.pool.acquire().await?;
    let mut stands = Stands::read(&mut db, &checked, Some(Uuid::nil()), None, None).await?;
    let mut listed = Listed::read(&mut db, &checked).await?;
    listed.whole = true;
    listed.leave_out(&checked, &mut stands.reach, &mut links);
    who_shares(&mut db, &mut listed, &checked, &stands, &links, true, overwrite).await?;
    let around =
        Around { stands, open: Open::read(&mut db, &checked.source).await?, whole: true, taken: Utc::now(), listed, parts: NewParts::read(&checked, true) };
    let (counts, _) = Box::pin(preview(&mut db, &checked, overwrite, &around, &links)).await?;
    Ok((checked, counts))
}

/// Checks and loads a folder the way the back office does, waiting for the end.
pub async fn run_folder(app: &App, folder: &Folder, name: &str, overwrite: bool, actor: &Value) -> Result<Import> {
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
        begin_load(&mut *app.pool.acquire().await?, id, &LoadChoice { overwrite, ..Default::default() }, Some(actor)).await?;
        app.run(Job::Load(id), None).await?;
    }
    fetch(app, id).await
}

/// `by` is the person who loads it, or nobody when a program does.
pub(crate) async fn begin_load(db: &mut PgConnection, id: Uuid, choice: &LoadChoice, by: Option<&Value>) -> Result<()> {
    use sqlx::Connection;
    let mut tx = db.begin().await?;
    let row = sqlx::query("SELECT source, state, started_by, files_sum, preview FROM platform.import_batch WHERE id = $1 FOR UPDATE")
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
    let clubs = program::Clubs::of(&seen);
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
    currency::settle(&mut tx, id, choice.currencies_right, by.unwrap_or(&sent_by)).await?;
    moves::before_load(&mut tx, id, &source, choice.last_for).await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("start {source}"))).execute(&mut *tx).await?;
    let busy: Option<(String,)> =
        sqlx::query_as("SELECT name FROM platform.import_batch WHERE source = $1 AND state = 'loading' LIMIT 1").bind(&source).fetch_optional(&mut *tx).await?;
    if let Some((name,)) = busy {
        return Err(Error::conflict(format!("Another import from this source is loading now: {name}. Wait for it to finish.")));
    }
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'loading', overwrite = $2, last_for = coalesce($3, last_for), chosen = coalesce($4, chosen), held_why = '{}', failure = NULL,
           taken_up = 0, allowed_by = $5, updated_at = now() WHERE id = $1",
    )
        .bind(id)
        .bind(choice.overwrite)
        .bind(choice.last_for)
        .bind(choice.chosen.as_ref().map(|c| json!(c)))
        .bind(by)
        .execute(&mut *tx)
        .await?;
    if let Some(by) = by.filter(|_| program::is_program(&sent_by)) {
        let after = json!({ "source": source, "files_sum": files_sum, "clubs": clubs.names() });
        audit(&mut tx, by, "import.allowed", ("import", id), None, None, Some(after)).await?;
    }
    tx.commit().await?;
    Ok(())
}

// --------------------------------------------------------------------- routes

/// What the files say about bills that several people or companies share.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WhoShares {
    /// `file` when membership_payers.csv is there, `nothing` when there is no membership, `before` when the file came
    /// earlier and is missing now, `nobody` when no file says it, and `changes` when only what changed was sent.
    pub said: String,
    /// Memberships that payments or bills show with more payers than one. With any of these, nobody can say that no bill is shared.
    pub against: Vec<String>,
    /// Who said in writing that no bill of this system is shared, and when.
    pub nobody_shares: Option<NobodyShares>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NobodyShares {
    /// The name as it was typed.
    pub name: String,
    /// Who was signed in.
    pub signed_in: String,
    pub said_at: DateTime<Utc>,
}

/// A membership that nobody was ever billed for, by the files.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NeverBilled {
    /// Its number in the other system.
    pub id: String,
    /// Who pays, by name. Empty for a key.
    pub payer: String,
    pub starts_on: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
}

/// So many are read and answered at once.
const NEVER_BILLED_SHOWN: usize = 200;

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
    /// The files were in another system's shape, so there is a mapping to look at.
    pub mapped: bool,
    /// Set once the files were checked.
    pub shared_bills: Option<WhoShares>,
    /// Memberships that began long ago and were never billed, by the files. They are left out until a person says for
    /// each that it is so. At most 200 of them.
    pub never_billed: Vec<NeverBilled>,
    /// How many there are.
    pub never_billed_count: usize,
    /// Amounts in another currency than their club's. Nothing is loaded until a person says that they are right.
    pub other_currency: Vec<OtherCurrency>,
    /// Everything there was, or only what changed since the delivery before.
    pub whole: bool,
    /// When the export was made in the other system.
    pub taken_at: Option<DateTime<Utc>>,
    /// Why this waits for a person. Nothing of it was loaded.
    pub held_why: Vec<String>,
    /// A regular delivery that was checked and has not been looked at for anything odd yet. If nothing is, Harbor loads it.
    pub loads_itself: bool,
    /// Clubs where this changes what somebody pays, unless another system charges there. Only a person can load it.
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
    "SELECT b.*, b.feed_id IS NOT NULL AND b.state = 'ready' AND b.held_why = '{}' AS loads_itself, (SELECT count(*) FROM platform.import_problem WHERE batch_id = b.id AND severity = 'warning') AS warnings,
       (SELECT jsonb_build_object('name', n.name, 'signed_in', coalesce(n.actor ->> 'name', ''), 'said_at', n.said_at) FROM platform.nobody_shares n WHERE n.source = b.source ORDER BY n.said_at DESC, n.id DESC LIMIT 1) AS nobody,
       ARRAY(SELECT c.name FROM platform.import_record r JOIN platform.club c ON c.id = r.target_id JOIN platform.run_by p ON p.club_id = c.id AND p.area = 'payments' AND p.runner = 'there'
         WHERE r.file = 'clubs' AND r.source = b.source AND b.state = 'done' ORDER BY 1) AS charged_there
     FROM platform.import_batch b";

pub(crate) fn import(r: &sqlx::postgres::PgRow) -> Result<Import> {
    let counts: Value = r.get("counts");
    let nobody_shares: Option<NobodyShares> = r.get::<Option<Value>, _>("nobody").map(serde_json::from_value).transpose()?;
    let shared_bills = r.get::<Option<Value>, _>("shares").map(|told| {
        let told: shares::Told = serde_json::from_value(told)?;
        let said = json!(told.said).as_str().unwrap_or_default().into();
        Ok::<_, Error>(WhoShares { said, against: told.against, nobody_shares })
    });
    let mut never_billed: Vec<NeverBilled> = r.get::<Option<Value>, _>("never_billed").map(serde_json::from_value).transpose()?.unwrap_or_default();
    let never_billed_count = never_billed.len();
    never_billed.truncate(NEVER_BILLED_SHOWN);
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
        mapped: r.get::<Option<Value>, _>("sketch").is_some(),
        shared_bills: shared_bills.transpose()?,
        never_billed,
        never_billed_count,
        other_currency: r.get::<Option<Value>, _>("other_currency").map(serde_json::from_value).transpose()?.unwrap_or_default(),
        whole: r.get("whole"),
        taken_at: r.get("taken_at"),
        held_why: r.get("held_why"),
        loads_itself: r.get("loads_itself"),
        chosen: r.get::<Option<Value>, _>("chosen").map(serde_json::from_value).transpose()?,
        last_for: r.get("last_for"),
        charged_there: r.get("charged_there"),
        created_at: r.get("created_at"),
        finished_at: r.get("finished_at"),
    })
}

impl Import {
    /// Whoever moves the data in decides about people by name. A key gets their numbers.
    pub(crate) fn shown_to(mut self, caller: &Caller) -> Self {
        if caller.is_key() {
            self.preview.iter_mut().flatten().chain(&mut self.counts).flat_map(|c| &mut c.waiting).for_each(Arrival::without_names);
            self.never_billed.iter_mut().for_each(|n| n.payer.clear());
        }
        self
    }
}

pub(crate) async fn fetch(app: &App, id: Uuid) -> Result<Import> {
    one(&mut *app.pool.acquire().await?, id).await
}

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Import> {
    let row = sqlx::query(fixed(format!("{COLUMNS} WHERE b.id = $1"))).bind(id).fetch_optional(db).await?;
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
    Ok(Json(rows.iter().map(|r| Ok(import(r)?.shown_to(&caller))).collect::<Result<_>>()?))
}

#[utoipa::path(get, path = "/v1/imports/{id}", operation_id = "readImport", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Import), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Import>> {
    feeds::may_deliver(&app, &caller, None, Some(id)).await?;
    Ok(Json(fetch(&app, id).await?.shown_to(&caller)))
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
    /// The other system said itself that its data is from `taken_at`. Leave it out when that is only when it was read.
    #[serde(default)]
    pub refreshed: bool,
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
    caller.need_any(&["imports.run", "imports.deliver"])?;
    let Json(body) = body?;
    feeds::may_deliver(&app, &caller, body.delivery.as_ref().map(|d| d.source.as_str()), None).await?;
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

/// Takes a file on a local server.
pub async fn receive(State(app): State<App>, caller: Caller, Path((id, n)): Path<(Uuid, usize)>, bytes: Bytes) -> Result<StatusCode> {
    feeds::may_deliver(&app, &caller, None, Some(id)).await?;
    let key = format!("imports/{id}/{n}");
    let expected: Option<(i64,)> = sqlx::query_as(
        "SELECT f.size_bytes FROM platform.import_file f JOIN platform.import_batch b ON b.id = f.batch_id WHERE f.object_key = $1 AND b.state = 'receiving'",
    )
    .bind(&key)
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
    feeds::may_deliver(&app, &caller, None, Some(id)).await?;
    let moved = sqlx::query("UPDATE platform.import_batch SET state = 'checking', failure = NULL, taken_up = 0, updated_at = now() WHERE id = $1 AND state IN ('receiving', 'ready') OR id = $1 AND state = 'failed' AND rows_done = 0")
        .bind(id).execute(&app.pool).await?.rows_affected();
    let now = fetch(&app, id).await?.shown_to(&caller);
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
    /// Somebody looked at `other_currency` of the import, and it is right.
    #[serde(default)]
    pub currencies_right: bool,
    /// The `files_sum` of the import you looked at. Needed when a program sent the files and they change what members pay.
    pub files_sum: Option<String>,
}

/// Load what was checked. Read the import again until it is `done`. A key cannot load what changes what somebody pays at a club that Harbor charges, and never sends `overwrite`.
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
    // Which card is charged for whom is said by a person who has just signed in.
    if cards == Some(true) || body.currencies_right {
        caller.proved_person()?;
    }
    if one(&mut db, id).await?.loads_itself {
        return Err(Error::conflict("Harbor still has to look at this delivery. If nothing is odd about it, Harbor loads it by itself."));
    }
    let person = (!caller.is_key()).then(|| caller.actor());
    begin_load(&mut db, id, &body, person.as_ref()).await?;
    drop(db);
    app.start(Job::Load(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(fetch(&app, id).await?.shown_to(&caller))))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SayNobodyShares {
    /// The name of whoever says it, as a signature.
    pub name: String,
}

/// Say in writing that no bill of this system is shared, so everybody pays the whole price of their memberships.
///
/// It counts for every club that comes from the same system.
#[utoipa::path(post, path = "/v1/imports/{id}/nobody-shares", operation_id = "sayNobodyShares", tag = "Moving data", params(("id" = Uuid, Path)), request_body = SayNobodyShares,
    responses((status = 200, body = Import), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn nobody_shares(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SayNobodyShares>) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/imports/{id}/nobody-shares"));
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Write your name."));
    }
    let tx = &mut change.tx;
    let found: Option<(Option<String>, Option<Value>, bool)> = sqlx::query_as(
        "SELECT b.source, b.shares, b.whole AND b.state IN ('ready', 'loading', 'done') AND NOT EXISTS (SELECT 1 FROM platform.import_batch n
           WHERE n.source = b.source AND n.whole AND n.shares IS NOT NULL AND n.created_at > b.created_at) FROM platform.import_batch b WHERE b.id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (source, told, latest) = found.ok_or_else(|| Error::not_found("import"))?;
    let (Some(source), Some(told)) = (source, told) else {
        return Err(Error::conflict("Check these files first."));
    };
    if !latest {
        return Err(Error::conflict("There are newer files from this system, or these could not be read. Answer it for the newest ones."));
    }
    let told: shares::Told = serde_json::from_value(told)?;
    if !told.against.is_empty() {
        let some: Vec<&str> = told.against.iter().take(5).map(String::as_str).collect();
        return Err(Error::conflict(format!(
            "Payments or invoices show more than one payer for {} memberships, such as {}. Say who pays how much in membership_payers.csv.",
            told.against.len(),
            some.join(", ")
        )));
    }
    match told.said {
        shares::Said::Nobody => {}
        shares::Said::Before => return Err(Error::conflict("An earlier import had shared bills. Send membership_payers.csv again.")),
        _ => return Err(Error::conflict("The files already say who shares a bill.")),
    }
    let said = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.nobody_shares (id, source, batch_id, name, actor) VALUES ($1, $2, $3, $4, $5)")
        .bind(said)
        .bind(&source)
        .bind(id)
        .bind(name)
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    audit(tx, &caller.actor(), "import.nobody_shares", ("import", id), None, None, Some(json!({ "source": source, "name": name }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &one(tx, id).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SayNeverBilled {
    /// The name of whoever says it, as a signature.
    pub name: String,
    /// The memberships it is about, by their numbers in the other system.
    pub memberships: Vec<String>,
}

/// Say that nobody was ever billed for these memberships, although they began long ago.
///
/// Files that wait to be loaded are checked again. Files that were loaded have to be sent again for these to come in.
#[utoipa::path(post, path = "/v1/imports/{id}/never-billed", operation_id = "sayNeverBilled", tag = "Moving data", params(("id" = Uuid, Path)), request_body = SayNeverBilled,
    responses((status = 200, body = Import), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn never_billed(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SayNeverBilled>) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/imports/{id}/never-billed"));
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "Write your name."));
    }
    let tx = &mut change.tx;
    let found: Option<(Option<String>, Option<Value>, String)> =
        sqlx::query_as("SELECT source, never_billed, state FROM platform.import_batch WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    let (source, asked, state) = found.ok_or_else(|| Error::not_found("import"))?;
    let (Some(source), Some(asked), "ready" | "done") = (source, asked, state.as_str()) else {
        return Err(Error::conflict("Wait until these files are checked or loaded."));
    };
    let asked: HashMap<String, NeverBilled> = serde_json::from_value::<Vec<NeverBilled>>(asked)?.into_iter().map(|n| (n.id.clone(), n)).collect();
    let about: Vec<&NeverBilled> = body.memberships.iter().filter_map(|m| asked.get(m)).collect();
    if about.is_empty() || about.len() != body.memberships.len() {
        return Err(Error::invalid("memberships", "Choose memberships from the list of these files."));
    }
    sqlx::query(
        "INSERT INTO platform.never_billed (id, source, source_key, starts_on, batch_id, name, actor)
         SELECT gen_random_uuid(), $1, k.key, k.day, $2, $3, $4 FROM unnest($5::text[], $6::date[]) k(key, day) ON CONFLICT DO NOTHING",
    )
    .bind(&source)
    .bind(id)
    .bind(name)
    .bind(caller.actor())
    .bind(about.iter().map(|n| n.id.as_str()).collect::<Vec<_>>())
    .bind(about.iter().map(|n| n.starts_on).collect::<Vec<_>>())
    .execute(&mut **tx)
    .await?;
    let said = json!({ "source": source, "name": name, "memberships": about });
    audit(tx, &caller.actor(), "import.never_billed", ("import", id), None, None, Some(said)).await?;
    let again = state == "ready";
    sqlx::query(
        "UPDATE platform.import_batch b SET state = CASE WHEN $3 THEN 'checking' ELSE b.state END, updated_at = now(),
           never_billed = (SELECT coalesce(jsonb_agg(n), '[]') FROM jsonb_array_elements(b.never_billed) n WHERE n ->> 'id' <> ALL($2)) WHERE b.id = $1",
    )
    .bind(id)
    .bind(&body.memberships)
    .bind(again)
    .execute(&mut **tx)
    .await?;
    let answer = Answer::unversioned(StatusCode::OK, &one(tx, id).await?)?;
    let answer = change.finish(&app, answer).await?;
    if again {
        app.start(Job::Check(id)).await?;
    }
    Ok(answer)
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

/// A person reads who it is about. A key gets the sentence that names nobody, or the full one when all it adds is the number of a line.
fn problems_for(caller: &Caller) -> String {
    let message = if caller.is_key() {
        "CASE WHEN kind IS NULL OR value ~ '^[0-9]{1,6}$' AND value IS DISTINCT FROM source_key THEN message ELSE kind END AS message"
    } else {
        "message"
    };
    format!("SELECT id, severity, file, line, source_key AS old_id, column_name AS \"column\", {message}, their_file, their_line FROM platform.import_problem")
}

/// What was refused or is worth knowing, 100 at a time. For a key no reason names a person.
#[utoipa::path(get, path = "/v1/imports/{id}/problems", operation_id = "importProblems", tag = "Moving data", params(("id" = Uuid, Path), ProblemFind), responses((status = 200, body = [ImportProblem])))]
pub async fn problems(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ProblemFind>) -> Result<Json<Vec<ImportProblem>>> {
    caller.need("imports.run")?;
    let sql = format!("{} WHERE batch_id = $1 AND id > $2 AND ($3::text IS NULL OR file = $3) ORDER BY id LIMIT 100", problems_for(&caller));
    Ok(Json(sqlx::query_as(fixed(sql)).bind(id).bind(q.after.unwrap_or(0)).bind(q.file).fetch_all(&app.pool).await?))
}

/// The same list as a spreadsheet file. For a key no reason names a person.
#[utoipa::path(get, path = "/v1/imports/{id}/problems.csv", operation_id = "importProblemsFile", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn problems_file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need("imports.run")?;
    let all: Vec<ImportProblem> =
        sqlx::query_as(fixed(format!("{} WHERE batch_id = $1 ORDER BY file, line, id", problems_for(&caller)))).bind(id).fetch_all(&app.pool).await?;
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
