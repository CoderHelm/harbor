//! A whole copy of a database: every row of every table, in the words PostgreSQL itself writes them
//! in. It goes into files or straight into another database. What was put back is read out again
//! and compared by hash, so a copy that is not whole is never mistaken for one that is.

use std::io::{Read, Write};

use anyhow::{Context, bail, ensure};
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

use crate::db::fixed;
use crate::files::Files;

/// How much of a table is held in memory at once.
const PIECE: usize = 16 * 1024 * 1024;
const FORMAT: u32 = 1;
const MANIFEST: &str = "manifest.json";

/// Makes both sides write a value in the same way, whatever they are set to.
const ALIKE: &str = "SET LOCAL TimeZone = 'UTC'; SET LOCAL DateStyle = 'ISO, YMD'; SET LOCAL IntervalStyle = 'iso_8601';
    SET LOCAL extra_float_digits = 1; SET LOCAL bytea_output = 'hex'; SET LOCAL synchronize_seqscans = off";

/// A table with its columns, both quoted where they need it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
}

impl Table {
    fn read(&self) -> String {
        format!("COPY {} ({}) TO STDOUT", self.name, self.columns.join(", "))
    }

    fn write(&self) -> String {
        format!("COPY {} ({}) FROM STDIN", self.name, self.columns.join(", "))
    }
}

/// What was read of one table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    #[serde(flatten)]
    pub table: Table,
    pub rows: i64,
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct InFiles {
    #[serde(flatten)]
    held: Held,
    pieces: u32,
}

/// Says what a copy holds. Written last, so a copy without one was cut off.
#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    format: u32,
    /// The database changes in it.
    pub changes: Vec<i64>,
    pub made_at: DateTime<Utc>,
    tables: Vec<InFiles>,
    sequences: Vec<(String, i64)>,
    pub bytes: i64,
}

impl Manifest {
    pub fn rows(&self) -> i64 {
        self.tables.iter().map(|t| t.held.rows).sum()
    }
}

/// Counts rows and adds their hashes up, so the order they lie in does not matter.
#[derive(Default)]
struct Count {
    rows: i64,
    sum: [u64; 4],
}

impl Count {
    /// PostgreSQL sends each row by itself.
    fn add(&mut self, row: &[u8]) {
        self.rows += 1;
        let hash: [u8; 32] = Sha256::digest(row).into();
        for (sum, part) in self.sum.iter_mut().zip(hash.as_chunks::<8>().0) {
            *sum = u64::from_be_bytes(*part).wrapping_add(*sum);
        }
    }

    fn of(self, table: &Table) -> Held {
        let sha256 = self.sum.iter().map(|n| format!("{n:016x}")).collect();
        Held { table: table.clone(), rows: self.rows, sha256 }
    }
}

/// Every table but the list of database changes, which the program writes itself. The columns are in the
/// order of their names, because two databases may have got them in another order.
pub async fn tables(db: &mut PgConnection) -> anyhow::Result<Vec<Table>> {
    const OURS: &str = "n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema'";
    let strange: Option<String> = sqlx::query_scalar(fixed(format!(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE {OURS} AND c.relkind IN ('p', 'm', 'f') LIMIT 1"
    )))
    .fetch_optional(&mut *db)
    .await?;
    if let Some(name) = strange {
        bail!("{name} is of a kind that a copy does not know");
    }
    let found: Vec<(String, Vec<String>)> = sqlx::query_as(fixed(format!(
        "SELECT format('%I.%I', n.nspname, c.relname), array_agg(quote_ident(a.attname) ORDER BY a.attname)
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
           JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = ''
         WHERE {OURS} AND c.relkind = 'r' AND c.relname <> '_sqlx_migrations' GROUP BY 1 ORDER BY 1"
    )))
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().map(|(name, columns)| Table { name, columns }).collect())
}

/// The changes a database has.
pub async fn changes(db: &mut PgConnection) -> anyhow::Result<Vec<i64>> {
    let changes: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY 1").fetch_all(db).await?;
    ensure!(!changes.is_empty(), "this is not a database of Harbor");
    Ok(changes)
}

fn piece(folder: &str, table: &str, n: u32) -> String {
    format!("{folder}/{}.{n}.zip", table.replace('"', ""))
}

fn pack(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("rows", zip::write::SimpleFileOptions::default())?;
    zip.write_all(bytes)?;
    Ok(zip.finish()?.into_inner())
}

fn unpack(bytes: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    zip::ZipArchive::new(std::io::Cursor::new(bytes))?.by_name("rows")?.read_to_end(&mut out)?;
    Ok(out)
}

/// Copies a whole database into a folder, as it was at one moment.
pub async fn write(from: &PgPool, files: &Files, folder: &str) -> anyhow::Result<Manifest> {
    let mut tx = from.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    sqlx::raw_sql(ALIKE).execute(&mut *tx).await?;
    let mut manifest = Manifest { format: FORMAT, changes: changes(&mut tx).await?, made_at: Utc::now(), tables: vec![], sequences: vec![], bytes: 0 };
    for table in tables(&mut tx).await? {
        let (mut count, mut held, mut pieces) = (Count::default(), Vec::new(), 0);
        let mut rows = tx.copy_out_raw(&table.read()).await?;
        loop {
            let next = rows.try_next().await?;
            if let Some(bytes) = &next {
                count.add(bytes);
                held.extend_from_slice(bytes);
            }
            if held.len() >= PIECE || (next.is_none() && !held.is_empty()) {
                let packed = pack(&std::mem::take(&mut held))?;
                manifest.bytes += packed.len() as i64;
                files.put(&piece(folder, &table.name, pieces), packed).await?;
                pieces += 1;
            }
            if next.is_none() {
                break;
            }
        }
        drop(rows);
        manifest.tables.push(InFiles { held: count.of(&table), pieces });
    }
    manifest.sequences = sequences(&mut tx).await?;
    tx.rollback().await?;
    files.put(&format!("{folder}/{MANIFEST}"), serde_json::to_vec(&manifest)?).await?;
    Ok(manifest)
}

pub async fn manifest(files: &Files, folder: &str) -> anyhow::Result<Manifest> {
    let bytes = files.get(&format!("{folder}/{MANIFEST}")).await?.context("that copy is not there, or was cut off")?;
    let manifest: Manifest = serde_json::from_slice(&bytes).context("what the copy says about itself could not be read")?;
    ensure!(manifest.format == FORMAT, "that copy was made by a newer Harbor");
    Ok(manifest)
}

async fn sequences(db: &mut PgConnection) -> anyhow::Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as("SELECT format('%I.%I', schemaname, sequencename), last_value FROM pg_sequences WHERE last_value IS NOT NULL ORDER BY 1")
        .fetch_all(db)
        .await?)
}

async fn count_on(db: &mut PgConnection, sequences: &[(String, i64)]) -> anyhow::Result<()> {
    for (name, last) in sequences {
        sqlx::query("SELECT setval($1::regclass, $2)").bind(name).bind(last).execute(&mut *db).await?;
    }
    Ok(())
}

/// Puts a copy from a folder in a database that has the same changes, in place of all that is there.
pub async fn read(files: &Files, folder: &str, manifest: &Manifest, into: &PgPool) -> anyhow::Result<()> {
    let mut tx = into.begin().await?;
    let whole: Vec<Table> = manifest.tables.iter().map(|t| t.held.table.clone()).collect();
    ensure!(changes(&mut tx).await? == manifest.changes && tables(&mut tx).await? == whole, "the copy does not fit the tables it should go in");
    let loose = Loose::begin(&mut tx, &whole).await?;
    for t in &manifest.tables {
        let mut rows = tx.copy_in_raw(&t.held.table.write()).await?;
        for n in 0..t.pieces {
            let packed =
                files.get(&piece(folder, &t.held.table.name, n)).await?.with_context(|| format!("a part of {} is missing in the copy", t.held.table.name))?;
            rows.send(unpack(packed)?).await?;
        }
        rows.finish().await?;
    }
    loose.end(&mut tx).await?;
    let held: Vec<Held> = manifest.tables.iter().map(|t| t.held.clone()).collect();
    prove(&mut tx, &held).await?;
    count_on(&mut tx, &manifest.sequences).await?;
    tx.commit().await?;
    Ok(())
}

/// Puts what stands in one database in another that has the same changes, in place of what is there. All of it, or
/// only the tables that are named. Whoever calls it saves the change.
pub async fn across(from: &PgPool, into: &mut PgConnection, only: Option<&[&str]>) -> anyhow::Result<()> {
    let mut source = from.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *source).await?;
    sqlx::raw_sql(ALIKE).execute(&mut *source).await?;
    let all = tables(&mut source).await?;
    ensure!(changes(&mut source).await? == changes(into).await? && all == tables(into).await?, "the two databases do not have the same tables");
    let wanted: Vec<Table> = all.into_iter().filter(|t| only.is_none_or(|o| o.contains(&t.name.as_str()))).collect();
    ensure!(only.is_none_or(|o| o.len() == wanted.len()), "a table that should be copied is not there");
    let loose = Loose::begin(into, &wanted).await?;
    let mut held = Vec::new();
    for table in &wanted {
        let mut count = Count::default();
        let mut rows = source.copy_out_raw(&table.read()).await?;
        let mut to = into.copy_in_raw(&table.write()).await?;
        while let Some(bytes) = rows.try_next().await? {
            count.add(&bytes);
            to.send(bytes).await?;
        }
        to.finish().await?;
        held.push(count.of(table));
    }
    loose.end(into).await?;
    prove(into, &held).await?;
    if only.is_none() {
        count_on(into, &sequences(&mut source).await?).await?;
    }
    source.rollback().await?;
    Ok(())
}

/// Reads everything out again and compares it.
async fn prove(db: &mut PgConnection, held: &[Held]) -> anyhow::Result<()> {
    sqlx::raw_sql(ALIKE).execute(&mut *db).await?;
    for one in held {
        let mut count = Count::default();
        let mut rows = db.copy_out_raw(&one.table.read()).await?;
        while let Some(bytes) = rows.try_next().await? {
            count.add(&bytes);
        }
        drop(rows);
        let there = count.of(&one.table);
        ensure!(there == *one, "{} is not what was copied: {} rows of {}", one.table.name, there.rows, one.rows);
    }
    Ok(())
}

/// Tables without their links to each other and without what happens at a change, while rows are put
/// back in any order. The links are checked again for every row when they come back.
struct Loose {
    tables: Vec<String>,
    links: Vec<(String, String, String)>,
}

impl Loose {
    async fn begin(db: &mut PgConnection, tables: &[Table]) -> anyhow::Result<Self> {
        let tables: Vec<String> = tables.iter().map(|t| t.name.clone()).collect();
        let (odd,): (i64,) = sqlx::query_as("SELECT count(*) FROM pg_trigger WHERE NOT tgisinternal AND tgenabled <> 'O'").fetch_one(&mut *db).await?;
        ensure!(odd == 0, "a trigger is switched off or always on, and that would be lost");
        let links: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT format('%I.%I', n.nspname, r.relname), quote_ident(c.conname), pg_get_constraintdef(c.oid)
             FROM pg_constraint c JOIN pg_class r ON r.oid = c.conrelid JOIN pg_namespace n ON n.oid = r.relnamespace
               JOIN pg_class t ON t.oid = c.confrelid JOIN pg_namespace m ON m.oid = t.relnamespace
             WHERE c.contype = 'f' AND (format('%I.%I', n.nspname, r.relname) = ANY($1) OR format('%I.%I', m.nspname, t.relname) = ANY($1)) ORDER BY 1, 2",
        )
        .bind(&tables)
        .fetch_all(&mut *db)
        .await?;
        for (table, name, _) in &links {
            sqlx::query(fixed(format!("ALTER TABLE {table} DROP CONSTRAINT {name}"))).execute(&mut *db).await?;
        }
        for table in &tables {
            sqlx::query(fixed(format!("ALTER TABLE {table} DISABLE TRIGGER USER"))).execute(&mut *db).await?;
        }
        sqlx::query(fixed(format!("TRUNCATE {}", tables.join(", ")))).execute(&mut *db).await?;
        Ok(Self { tables, links })
    }

    async fn end(self, db: &mut PgConnection) -> anyhow::Result<()> {
        for table in &self.tables {
            sqlx::query(fixed(format!("ALTER TABLE {table} ENABLE TRIGGER USER"))).execute(&mut *db).await?;
        }
        for (table, name, says) in &self.links {
            sqlx::query(fixed(format!("ALTER TABLE {table} ADD CONSTRAINT {name} {says}")))
                .execute(&mut *db)
                .await
                .with_context(|| format!("rows of {table} point at something that is not there"))?;
        }
        Ok(())
    }
}
