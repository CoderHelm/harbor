//! Exports that arrive again and again. A delivery that looks odd waits for a person and changes nothing.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use harbor_core::bring;
use harbor_core::check::Folder;
use harbor_core::zone::day_of_import;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, Row as _};
use utoipa::ToSchema;
use uuid::Uuid;

use super::choose::Chosen;
use super::connections;
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, Secret, audit, begin_change, event, expected_version};
use crate::connectors;
use crate::db::{Held, lock_key};
use crate::error::{Error, Problem, Result, Sent};
use crate::files::Files;
use crate::imports::{self, Counts, Delivery, Import, LoadChoice};

/// Where a club's own programs put deliveries: `incoming/<source>/<any name>/`, with `ready.json` last.
const INCOMING: &str = "incoming/";
const READY: &str = "ready.json";

/// Marks an import as a delivery of a source that is followed.
pub async fn deliver(db: &mut PgConnection, batch: Uuid, d: &Delivery) -> Result<()> {
    if d.refreshed && d.taken_at.is_none() {
        return Err(Error::invalid("delivery", "Say in taken_at when the data was refreshed."));
    }
    let done = sqlx::query(
        "UPDATE platform.import_batch b SET feed_id = f.id, source = f.source, whole = $3, taken_at = $4, refreshed = $5, chosen = f.chosen
         FROM platform.feed f WHERE b.id = $1 AND f.source = $2 AND f.stopped_at IS NULL",
    )
    .bind(batch)
    .bind(&d.source)
    .bind(d.whole)
    .bind(d.taken_at)
    .bind(d.refreshed)
    .execute(db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::invalid("delivery", format!("Nobody set up regular updates from {} yet, or they were stopped.", d.source)));
    }
    Ok(())
}

/// Lets in everyone who may run imports, and the key that hands over for this one source or import.
pub async fn may_deliver(app: &App, caller: &Caller, source: Option<&str>, import: Option<Uuid>) -> Result<()> {
    let Err(refused) = caller.need("imports.run") else { return Ok(()) };
    if caller.need("imports.deliver").is_err() {
        return Err(refused);
    }
    let own: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.feed f WHERE f.key_id = $1
           AND (f.source = $2 OR EXISTS (SELECT 1 FROM platform.import_batch b WHERE b.id = $3 AND b.feed_id = f.id)))",
    )
    .bind(caller.id())
    .bind(source)
    .bind(import)
    .fetch_one(&app.pool)
    .await?;
    if own { Ok(()) } else { Err(Error::forbidden("This key hands over the files of another system.")) }
}

/// The columns a person matched last time, when they fit these files without any doubt.
pub async fn recipe(app: &App, batch: Uuid, folder: &Folder) -> Result<Option<bring::Recipe>> {
    let settled: Option<Value> = sqlx::query_scalar(
        "SELECT o.recipe FROM platform.import_batch b JOIN platform.import_batch o ON o.source = b.source AND o.state = 'done' AND o.recipe IS NOT NULL
         WHERE b.id = $1 AND b.feed_id IS NOT NULL ORDER BY o.finished_at DESC LIMIT 1",
    )
    .bind(batch)
    .fetch_optional(&app.pool)
    .await?;
    let Some(settled) = settled else { return Ok(None) };
    let settled: bring::Recipe = serde_json::from_value(settled)?;
    let tables = bring::read(folder).map_err(|e| Error::invalid("files", e.0))?;
    let sketches: Vec<bring::Sketch> = tables.iter().map(bring::sketch).collect();
    let Some(recipe) = bring::reuse(&settled, bring::guess(&sketches), &sketches) else { return Ok(None) };
    let review = bring::review(&sketches, &recipe, day_of_import(&recipe.defaults.time_zone, Utc::now()));
    // A heading or a word nobody has seen before is a question for a person.
    if review.needs.iter().any(|n| n.must) || !review.unknown.is_empty() {
        return Ok(None);
    }
    sqlx::query("UPDATE platform.import_batch SET recipe = $2 WHERE id = $1").bind(batch).bind(json!(recipe)).execute(&app.pool).await?;
    Ok(Some(recipe))
}

/// Rows of each file, by name.
fn sizes(counts: Option<Value>) -> Result<HashMap<String, i64>> {
    let counts: Vec<Counts> = counts.map(serde_json::from_value).transpose()?.unwrap_or_default();
    Ok(counts.into_iter().map(|c| (c.file, c.rows)).collect())
}

/// What is odd about a delivery that was just checked.
async fn odd(db: &mut PgConnection, batch: Uuid) -> Result<Vec<String>> {
    let row = sqlx::query(
        "SELECT b.source, b.whole, b.taken_at, b.preview, ARRAY(SELECT o ->> 'text' FROM jsonb_array_elements(b.other_currency) o) AS other_currency, f.source AS feed, f.shrink_percent,
           (SELECT max(o.taken_at) FROM platform.import_batch o WHERE o.source = f.source AND o.state IN ('loading', 'done') AND o.id <> b.id) AS newest,
           (SELECT o.preview FROM platform.import_batch o WHERE o.source = f.source AND o.state = 'done' AND o.whole AND o.id <> b.id ORDER BY o.finished_at DESC LIMIT 1) AS before
         FROM platform.import_batch b JOIN platform.feed f ON f.id = b.feed_id WHERE b.id = $1",
    )
    .bind(batch)
    .fetch_one(&mut *db)
    .await?;
    let (source, feed): (String, String) = (row.get("source"), row.get("feed"));
    let mut why = Vec::new();
    let found: Vec<Counts> = row.get::<Option<Value>, _>("preview").map(serde_json::from_value).transpose()?.unwrap_or_default();
    let clubs = imports::program::Clubs::of(&found);
    if !clubs.is_empty() {
        why.push(clubs.why());
    }
    if source != feed {
        why.push(format!("These files are from {source}, not from {feed}."));
    }
    why.append(&mut row.get("other_currency"));
    let (taken, newest): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) = (row.get("taken_at"), row.get("newest"));
    if let (Some(taken), Some(newest)) = (taken, newest)
        && taken <= newest
    {
        // Clubs in different time zones have no clock in common.
        let club: Option<Uuid> = sqlx::query_scalar(
            "SELECT min(c.id::text)::uuid FROM platform.import_record r JOIN platform.club c ON c.id = r.target_id WHERE r.source = $1 AND r.file = 'clubs'
             HAVING count(DISTINCT c.time_zone) = 1",
        )
        .bind(&source)
        .fetch_optional(&mut *db)
        .await?;
        let made = super::clock(db, club, taken).await?;
        why.push(format!("This export was made at {made}, and a newer or equal one is in Harbor already."));
    }
    let before: Option<Value> = row.get("before");
    if !row.get::<bool, _>("whole") {
        if before.is_none() {
            why.push("The first delivery has to hold everything, and this one holds only changes.".into());
        }
        return Ok(why);
    }
    let now = sizes(row.get("preview"))?;
    let percent = i64::from(row.get::<i32, _>("shrink_percent"));
    let mut before: Vec<_> = sizes(before)?.into_iter().collect();
    before.sort();
    for (file, was) in before {
        let is = now.get(&file).copied().unwrap_or(0);
        let named = file.replace('_', " ");
        if is == 0 && was > 0 {
            why.push(format!("There are no {named} in this delivery. The one before had {was}."));
        } else if (was - is) * 100 > was * percent {
            why.push(format!("There are {is} {named}. The delivery before had {was}, and you asked to be told when more than {percent}% are gone."));
        }
    }
    Ok(why)
}

/// Loads a delivery by itself once it was checked, unless something is odd about it.
pub async fn arrived(app: &App, batch: Uuid) -> Result<()> {
    let ready: Option<Value> =
        sqlx::query_scalar("SELECT started_by FROM platform.import_batch WHERE id = $1 AND feed_id IS NOT NULL AND state = 'ready' AND held_why = '{}'")
            .bind(batch)
            .fetch_optional(&app.pool)
            .await?;
    let Some(actor) = ready else { return Ok(()) };
    let mut tx = app.pool.begin().await?;
    let why = odd(&mut tx, batch).await?;
    if !why.is_empty() {
        sqlx::query("UPDATE platform.import_batch SET held_why = $2, updated_at = now() WHERE id = $1").bind(batch).bind(&why).execute(&mut *tx).await?;
        event(&mut tx, &actor, "import.held", ("import", batch), 1, json!({ "reasons": why.len() })).await?;
        tx.commit().await?;
        return Ok(());
    }
    tx.commit().await?;
    match imports::begin_load(&mut *app.pool.acquire().await?, batch, &LoadChoice::default(), None).await {
        Ok(()) => app.start(Job::Load(batch)).await,
        // Another load of this source is still running. The next look for deliveries tries again.
        Err(Error::Told(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Looks for new deliveries, picks up what had to wait, and says when one is overdue.
pub async fn look(app: &App) -> Result<()> {
    // No transaction stays open meanwhile, so the look also gets on when nobody else may have a connection.
    let Some(lock) = Held::take(&app.pool, lock_key("look for deliveries"), Some(Duration::ZERO)).await? else { return Ok(()) };
    let looked = look_held(app).await;
    lock.let_go().await;
    looked
}

async fn look_held(app: &App) -> Result<()> {
    imports::take_up(app, imports::STILL).await?;
    connections::settle(app).await?;
    connections::upkeep(app).await?;
    connectors::settle(app).await?;
    connectors::upkeep(app).await?;
    collect(app).await?;
    let waiting: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform.import_batch WHERE feed_id IS NOT NULL AND state = 'ready' AND held_why = '{}' AND updated_at < now() - interval '30 seconds' ORDER BY taken_at NULLS FIRST, created_at",
    )
    .fetch_all(&app.pool)
    .await?;
    for id in waiting {
        arrived(app, id).await?;
    }
    let mut tx = app.pool.begin().await?;
    let late: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE platform.feed f SET told_late_at = now() FROM (SELECT f.id, coalesce(max(b.finished_at), f.created_at) AS last FROM platform.feed f
           LEFT JOIN platform.import_batch b ON b.feed_id = f.id AND b.state = 'done' GROUP BY f.id) l
         WHERE l.id = f.id AND f.stopped_at IS NULL AND l.last < now() - make_interval(mins => f.every_minutes * 2) AND (f.told_late_at IS NULL OR f.told_late_at < l.last)
         RETURNING f.id, f.source",
    )
    .fetch_all(&mut *tx)
    .await?;
    let actor = json!({ "kind": "system", "name": "Harbor" });
    for (id, source) in late {
        let why = fetch(&mut tx, &source).await?.and_then(|f| f.late_why).unwrap_or_else(|| "none_came".into());
        event(&mut tx, &actor, "import.late", ("feed", id), 1, json!({ "source": source, "why": why })).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Says that a delivery is complete, and what it is.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ready {
    #[serde(default = "whole")]
    pub whole: bool,
    pub taken_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub refreshed: bool,
}

fn whole() -> bool {
    true
}

/// Where a file of a delivery goes.
pub fn key(source: &str, name: &str, file: &str) -> String {
    format!("{INCOMING}{source}/{name}/{file}")
}

/// Says that every file of a delivery is there. Only then is it taken.
pub async fn ready(files: &Files, source: &str, name: &str, ready: &Ready) -> anyhow::Result<String> {
    let key = key(source, name, READY);
    files.put(&key, serde_json::to_vec(ready)?).await?;
    Ok(key)
}

/// Puts a delivery where the next look finds it. When nobody says when it was made, that stays open. What says that it is complete goes last.
pub async fn put(app: &App, source: &str, files: &Folder, whole: bool, taken_at: Option<DateTime<Utc>>) -> Result<String> {
    let followed: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM platform.feed WHERE source = $1 AND stopped_at IS NULL").bind(source).fetch_optional(&app.pool).await?;
    if followed.is_none() {
        return Err(Error::invalid("source", format!("Nobody set up regular updates from {source} yet, or they were stopped.")));
    }
    let name = taken_at.unwrap_or_else(Utc::now).format("%Y%m%dT%H%M%S%3fZ").to_string();
    for (file, bytes) in files.iter().filter(|f| f.0 != READY) {
        app.files.put(&key(source, &name, file), bytes.clone()).await?;
    }
    ready(&app.files, source, &name, &Ready { whole, taken_at, refreshed: false }).await?;
    Ok(name)
}

async fn collect(app: &App) -> Result<()> {
    let mut folders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let there: Vec<String> = match &app.team {
        None => app.files.list(INCOMING).await?,
        // A team on a server with others has no such folder, and may not look through one. It has what the reader brought it.
        Some(_) => {
            sqlx::query_scalar("SELECT unnest(brought) FROM platform.connection UNION ALL SELECT unnest(brought) FROM platform.app_connection")
                .fetch_all(&app.pool)
                .await?
        }
    };
    for key in there {
        if let Some((folder, _)) = key.rsplit_once('/') {
            folders.entry(folder.into()).or_default().push(key);
        }
    }
    let mut not_taken: BTreeMap<String, String> = BTreeMap::new();
    for (folder, mut keys) in folders {
        let ready = format!("{folder}/{READY}");
        let mut parts = folder[INCOMING.len() - 1..].trim_start_matches('/').split('/');
        let (Some(source), Some(name), None) = (parts.next(), parts.next(), parts.next()) else { continue };
        if !keys.contains(&ready) {
            continue;
        }
        let Some(told) = app.files.get(&ready).await? else { continue };
        let told: Ready = match serde_json::from_slice(&told) {
            Ok(told) => told,
            Err(e) => {
                tracing::warn!(%folder, error = %e, "a delivery says something that cannot be read");
                not_taken.insert(source.into(), format!("The file {READY} in {name} cannot be read: {e}."));
                continue;
            }
        };
        keys.retain(|k| *k != ready);
        keys.sort();
        // The same files twice are one delivery, and other files under a name used before are a new one.
        let mut hash = Sha256::new();
        hash.update(&folder);
        let mut files = Vec::with_capacity(keys.len());
        for key in &keys {
            let Some(bytes) = app.files.get(key).await? else { continue };
            hash.update(key);
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(&bytes);
            files.push((key.rsplit('/').next().unwrap_or_default().to_string(), bytes));
        }
        let mut id = [0; 16];
        id.copy_from_slice(&hash.finalize()[..16]);
        let id = Uuid::new_v8(id);
        let delivery = Delivery { source: source.into(), whole: told.whole, taken_at: told.taken_at, refreshed: told.refreshed };
        match take(app, id, name, &delivery, files).await {
            Ok(true) => {
                app.start(Job::Check(id)).await?;
                continue;
            }
            // Nothing is removed before the import has come to an end or a person has to look at it.
            Ok(false) if at_work(app, id).await? => continue,
            Ok(false) => {}
            // Left where it is, so nothing is lost while nobody follows this source.
            Err(Error::Told(p)) => {
                tracing::warn!(%folder, why = %p.detail, "a delivery was not taken");
                not_taken.insert(source.into(), p.detail);
                continue;
            }
            Err(e) => return Err(e),
        }
        keys.push(ready);
        for key in &keys {
            app.files.remove(key).await?;
        }
        if app.team.is_some() {
            for table in ["connection", "app_connection"] {
                let sql = format!("UPDATE platform.{table} SET brought = ARRAY(SELECT k FROM unnest(brought) k WHERE k <> ALL($1)) WHERE brought && $1");
                sqlx::query(crate::db::fixed(sql)).bind(&keys).execute(&app.pool).await?;
            }
        }
    }
    sqlx::query("UPDATE platform.feed SET not_taken = $1 ->> source WHERE not_taken IS DISTINCT FROM ($1 ->> source)")
        .bind(json!(not_taken))
        .execute(&app.pool)
        .await?;
    Ok(())
}

async fn at_work(app: &App, batch: Uuid) -> Result<bool> {
    let open = "SELECT state IN ('checking', 'loading') OR state = 'ready' AND held_why = '{}' FROM platform.import_batch WHERE id = $1";
    Ok(sqlx::query_scalar(open).bind(batch).fetch_one(&app.pool).await?)
}

/// Stores a delivery as an import. False when it was taken before.
async fn take(app: &App, id: Uuid, name: &str, delivery: &Delivery, files: Vec<(String, Vec<u8>)>) -> Result<bool> {
    let actor = json!({ "kind": "system", "name": "Regular update" });
    let mut tx = app.pool.begin().await?;
    let new = sqlx::query(
        "INSERT INTO platform.import_batch (id, name, state, started_by, counts) VALUES ($1, $2, 'checking', $3, '[]') ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(name)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    if new.rows_affected() == 0 {
        return Ok(false);
    }
    deliver(&mut tx, id, delivery).await?;
    for (n, (file, bytes)) in files.into_iter().enumerate() {
        let key = format!("imports/{id}/{n}");
        sqlx::query("INSERT INTO platform.import_file (batch_id, name, object_key, size_bytes) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(file)
            .bind(&key)
            .bind(bytes.len() as i64)
            .execute(&mut *tx)
            .await?;
        app.files.put(&key, bytes).await?;
    }
    tx.commit().await?;
    Ok(true)
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FeedChoice {
    /// How often a delivery is expected. Harbor warns after twice this time without one.
    pub every_minutes: i32,
    /// How often one of them holds everything, which is the only way to see what was deleted there.
    pub full_every_days: i32,
    /// Hold a delivery when more than this share of any file is gone.
    pub shrink_percent: i32,
    /// Bring only these people, with everyone who has to come with them.
    pub chosen: Option<Chosen>,
    pub stopped: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Feed {
    pub id: Uuid,
    pub source: String,
    pub every_minutes: i32,
    pub full_every_days: i32,
    pub shrink_percent: i32,
    #[sqlx(json(nullable))]
    pub chosen: Option<Chosen>,
    pub stopped_at: Option<DateTime<Utc>>,
    /// When the newest data in Harbor was taken from the other system.
    pub data_from: Option<DateTime<Utc>>,
    /// The last delivery that held everything.
    pub last_whole: Option<DateTime<Utc>>,
    /// No delivery was loaded for more than twice the expected time.
    pub late: bool,
    /// Why it is late: `none_came`, `not_checked` when one came whose check or load did not come to its end, or `waits` when one
    /// waits for a person.
    pub late_why: Option<String>,
    /// Why a delivery that lies in the folder could not be taken.
    pub not_taken: Option<String>,
    /// A full comparison is overdue, so a deleted member may still be shown.
    pub full_late: bool,
    /// Deliveries that wait for a person.
    pub waiting: i64,
    pub version: i32,
}

const FEEDS: &str = "SELECT f.id, f.source, f.every_minutes, f.full_every_days, f.shrink_percent, f.chosen, f.stopped_at, f.version, l.data_from, l.last_whole,
      f.stopped_at IS NULL AND coalesce(l.loaded, f.created_at) < now() - make_interval(mins => f.every_minutes * 2) AS late,
      CASE WHEN f.stopped_at IS NULL AND coalesce(l.loaded, f.created_at) < now() - make_interval(mins => f.every_minutes * 2)
        THEN coalesce(n.why, CASE WHEN f.not_taken IS NOT NULL THEN 'not_checked' END, 'none_came') END AS late_why, f.not_taken,
      f.stopped_at IS NULL AND coalesce(l.last_whole, f.created_at) < now() - make_interval(days => f.full_every_days, mins => f.every_minutes) AS full_late,
      (SELECT count(*) FROM platform.import_batch w WHERE w.feed_id = f.id AND (w.state IN ('mapping', 'failed') OR w.state = 'ready' AND w.held_why <> '{}')
         AND w.created_at > coalesce(l.loaded, '-infinity')) AS waiting
    FROM platform.feed f LEFT JOIN LATERAL (SELECT max(b.finished_at) AS loaded, max(coalesce(b.taken_at, b.created_at)) AS data_from,
      max(coalesce(b.taken_at, b.created_at)) FILTER (WHERE b.whole) AS last_whole FROM platform.import_batch b WHERE b.source = f.source AND b.state = 'done') l ON true
    LEFT JOIN LATERAL (SELECT CASE WHEN w.state = 'mapping' OR w.state = 'ready' AND w.held_why <> '{}' THEN 'waits' ELSE 'not_checked' END AS why FROM platform.import_batch w
      WHERE w.feed_id = f.id AND w.state NOT IN ('receiving', 'done') AND w.created_at > coalesce(l.loaded, '-infinity') ORDER BY w.created_at DESC LIMIT 1) n ON true";

pub(crate) async fn fetch(db: &mut PgConnection, source: &str) -> Result<Option<Feed>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{FEEDS} WHERE f.source = $1"))).bind(source).fetch_optional(db).await?)
}

/// The systems Harbor follows, how old their data is, and what waits.
#[utoipa::path(get, path = "/v1/feeds", operation_id = "listFeeds", tag = "Moving data", responses((status = 200, body = [Feed])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Feed>>> {
    caller.need("imports.run")?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{FEEDS} ORDER BY f.source"))).fetch_all(&app.pool).await?))
}

/// The deliveries of a source, newest first, with what each changed.
#[utoipa::path(get, path = "/v1/feeds/{source}/deliveries", operation_id = "listDeliveries", tag = "Moving data", params(("source" = String, Path)), responses((status = 200, body = [Import])))]
pub async fn deliveries(State(app): State<App>, caller: Caller, Path(source): Path<String>) -> Result<Json<Vec<Import>>> {
    caller.need("imports.run")?;
    Ok(Json(imports::of_feed(&app, &source).await?.into_iter().map(|i| i.shown_to(&caller)).collect()))
}

pub(crate) fn named_well(source: &str) -> Result<()> {
    let sound =
        !source.is_empty() && source.len() <= 60 && source != "harbor" && source.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if sound { Ok(()) } else { Err(Error::invalid("source", "Use the short name of the system, as in its imports: small letters, digits and hyphens.")) }
}

/// Follow a system, or change how. Send If-Match once it exists.
#[utoipa::path(put, path = "/v1/feeds/{source}", operation_id = "saveFeed", tag = "Moving data", params(("source" = String, Path)), request_body = FeedChoice,
    responses((status = 200, body = Feed), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<FeedChoice>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    named_well(&source)?;
    for (field, value, least, most) in
        [("every_minutes", body.every_minutes, 5, 10_080), ("full_every_days", body.full_every_days, 1, 31), ("shrink_percent", body.shrink_percent, 1, 99)]
    {
        if !(least..=most).contains(&value) {
            return Err(Error::invalid(field, format!("Choose a number from {least} to {most}.")));
        }
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/feeds/{source}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("feed {source}"))).execute(&mut **tx).await?;
    let before = fetch(tx, &source).await?;
    if let Some(before) = &before
        && expected_version(&headers)? != before.version
    {
        return Err(Error::stale());
    }
    sqlx::query(
        "INSERT INTO platform.feed AS f (id, source, every_minutes, full_every_days, shrink_percent, chosen, stopped_at)
         VALUES ($1, $2, $3, $4, $5, $6, CASE WHEN $7 THEN now() END)
         ON CONFLICT (source) DO UPDATE SET every_minutes = excluded.every_minutes, full_every_days = excluded.full_every_days, shrink_percent = excluded.shrink_percent,
           chosen = excluded.chosen, stopped_at = CASE WHEN $7 THEN coalesce(f.stopped_at, now()) END, told_late_at = NULL, version = f.version + 1, updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(&source)
    .bind(body.every_minutes)
    .bind(body.full_every_days)
    .bind(body.shrink_percent)
    .bind(body.chosen.as_ref().filter(|c| !c.is_empty()).map(|c| json!(c)))
    .bind(body.stopped)
    .execute(&mut **tx)
    .await?;
    let after = fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    audit(tx, &caller.actor(), "feed.saved", ("feed", after.id), None, before.map(|b| json!(b)), Some(json!(after))).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = NextDelivery)]
pub struct Next {
    /// The next delivery has to hold everything.
    pub whole: bool,
    /// When the newest data in Harbor was taken. A delivery of changes starts before this.
    pub since: Option<DateTime<Utc>>,
    /// The newest delivery that arrived, loaded or not. The same one is not needed again.
    pub seen: Option<DateTime<Utc>>,
}

/// What the next delivery should hold. For the program that brings it.
#[utoipa::path(get, path = "/v1/feeds/{source}/next", operation_id = "nextDelivery", tag = "Moving data", params(("source" = String, Path)),
    responses((status = 200, body = Next), (status = 404, body = Problem)))]
pub async fn next(State(app): State<App>, caller: Caller, Path(source): Path<String>) -> Result<Json<Next>> {
    may_deliver(&app, &caller, Some(&source), None).await?;
    let mut db = app.pool.acquire().await?;
    let feed = fetch(&mut db, &source).await?.filter(|f| f.stopped_at.is_none());
    let feed = feed.ok_or_else(|| Error::conflict(format!("Harbor does not follow {source}. Turn it on under Settings, Move data, Keep current.")))?;
    Ok(Json(next_of(&mut db, &feed).await?))
}

pub(crate) async fn next_of(db: &mut PgConnection, feed: &Feed) -> Result<Next> {
    let seen: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT max(taken_at) FROM platform.import_batch WHERE feed_id = $1 AND state IN ('checking', 'mapping', 'ready', 'loading', 'done')",
    )
    .bind(feed.id)
    .fetch_one(db)
    .await?;
    let due = |last: DateTime<Utc>| Utc::now() - last >= chrono::Duration::days(feed.full_every_days.into());
    Ok(Next { whole: feed.last_whole.is_none_or(due), since: feed.data_from, seen })
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DeliveryKey {
    /// Only in the first answer. It can hand over files for this system and do nothing else.
    pub key: Option<Secret>,
}

/// Make a key for the program that hands over this system's files. The key made before stops working.
#[utoipa::path(post, path = "/v1/feeds/{source}/key", operation_id = "makeDeliveryKey", tag = "Moving data", params(("source" = String, Path)),
    responses((status = 201, body = DeliveryKey), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn new_key(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap) -> Result<Answer> {
    caller.need("imports.run")?;
    caller.proved_person()?;
    let mut change = begin_change!(app, caller, headers, source, &format!("POST /v1/feeds/{source}/key"));
    let tx = &mut change.tx;
    let feed = fetch(&mut *tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    sqlx::query("UPDATE platform.api_key SET revoked_at = now() WHERE revoked_at IS NULL AND id = (SELECT key_id FROM platform.feed WHERE id = $1 FOR UPDATE)")
        .bind(feed.id)
        .execute(&mut **tx)
        .await?;
    let may = ["imports.deliver".to_string()];
    let (id, key) = crate::auth::make_key(tx, &format!("Files from {source}"), &may, None, crate::auth::a_year_if_needed(&may), &caller.actor()).await?;
    sqlx::query("UPDATE platform.feed SET key_id = $2 WHERE id = $1").bind(feed.id).bind(id).execute(&mut **tx).await?;
    audit(tx, &caller.actor(), "feed.key_made", ("feed", feed.id), None, None, None).await?;
    let answer = Answer::unversioned(StatusCode::CREATED, &DeliveryKey { key: Some(Secret(key)) })?;
    change.finish(&app, answer).await
}
