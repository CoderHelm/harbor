//! A database for each place, and a place is one visitor's copy of the demo. `teams` does the
//! same for customers, and shares nothing with this but the idea.
//!
//! `Places::find` and `Places::of_job` are the only code that says which database something
//! belongs to. They read it from the main database, by the hash of a secret or by the name
//! this program gave a file. A caller cannot name a database.

pub mod front;
pub mod keeper;
mod member;
pub mod teams;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

use crate::app::{App, Work};
use crate::error::{Error, Result};
use crate::files::{Files, KINDS};
use crate::signin::{Install, PasswordPage};
use crate::{auth, db};

/// The most one import may hold in the demo, as sent and unpacked.
pub const IMPORT_BYTES: i64 = 5 * 1024 * 1024;
pub const UNPACKED_BYTES: usize = 25 * 1024 * 1024;
pub const IMAGE_BYTES: i64 = 5_000_000;
const IMPORT_FILES: usize = 10;
/// How many imports, copies and added images one place may hold. The one it is made with counts.
const EACH: i64 = 10;

#[derive(Debug, Clone)]
pub struct Limits {
    /// Copies in use at once.
    pub copies: i64,
    /// Copies in use at once from one address.
    pub from_one_address: i64,
    /// Copies kept ready, so a visitor does not wait for one to be made.
    pub ready: i64,
    pub lasts: chrono::Duration,
    /// About how many invented people are in each.
    pub people: usize,
    /// Half a year of billing behind the clubs. It takes minutes to make, so only the public demo has it without being asked.
    pub past: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self { copies: 40, from_one_address: 4, ready: 4, lasts: chrono::Duration::hours(3), people: 1200, past: false }
    }
}

impl Limits {
    /// The demo that is deployed for everybody.
    pub fn public() -> Self {
        Self { past: true, ..Self::default() }
    }
}

/// Whom a visitor can be, and nobody else: the word for the role in an address, and who has it.
/// The first is who comes in when no role is asked for.
pub const ROLES: &[(&str, &str)] = &[
    ("administrator", "grace.lin@tidewater.example.com"),
    ("regional-manager", "nora.whitfield@tidewater.example.com"),
    ("club-manager", "maya.lund@tidewater.example.com"),
    ("front-desk", "jo.ek@tidewater.example.com"),
    ("coach", "priya.santoro@tidewater.example.com"),
    ("billing", "ines.duarte@tidewater.example.com"),
];

/// One of them, in one copy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Staff {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub role: String,
}

#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub ends_at: DateTime<Utc>,
    pub staff: Vec<Staff>,
}

impl Place {
    /// Refuses an import that is larger than a demo needs.
    pub async fn allow_import(&self, tx: &mut PgConnection, files: usize, bytes: i64) -> Result<()> {
        if files > IMPORT_FILES || bytes > IMPORT_BYTES {
            return Err(Error::invalid("files", "The demo takes up to 10 files and 5 MB at a time. Your own Harbor takes 150 MB."));
        }
        self.allow_another(tx, "SELECT count(*) FROM platform.import_batch").await
    }

    pub async fn allow_export(&self, tx: &mut PgConnection) -> Result<()> {
        self.allow_another(tx, "SELECT count(*) FROM platform.export").await
    }

    pub async fn allow_list_export(&self, tx: &mut PgConnection) -> Result<()> {
        self.allow_another(tx, "SELECT count(*) FROM platform.long_job").await
    }

    pub async fn allow_image(&self, tx: &mut PgConnection) -> Result<()> {
        // The invented ones are part of the program and take no room.
        self.allow_another(tx, "SELECT count(*) FROM catalog.image WHERE id::text NOT LIKE '71de0000-%'").await
    }

    /// The same for a file that a billing run is compared with.
    pub async fn allow_comparison(&self, tx: &mut PgConnection, bytes: usize) -> Result<()> {
        if bytes as i64 > IMPORT_BYTES {
            return Err(Error::invalid("csv", "The demo takes up to 5 MB at a time. Your own Harbor takes 16 MB."));
        }
        self.allow_another(tx, "SELECT count(*) FROM billing.comparison").await
    }

    async fn allow_another(&self, tx: &mut PgConnection, count: &'static str) -> Result<()> {
        // One at a time, so many sent together cannot all see room for one more.
        sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(db::lock_key("demo limits")).execute(&mut *tx).await?;
        let (n,): (i64,) = sqlx::query_as(count).fetch_one(tx).await?;
        if n >= EACH {
            return Err(Error::conflict("This copy of the demo has had enough of these. Everything else still works."));
        }
        Ok(())
    }
}

/// A sign-in page that exists only in name, so the pages about signing in look as they do in a club.
fn shown() -> Install {
    let page = |path: &str| format!("https://sign-in.example.com/{path}");
    let password = PasswordPage { authorize_url: page("authorize"), sign_out_url: page("logout"), add_passkey_url: page("passkeys"), client_id: "demo".into() };
    Install { password: Some(password), ..Install::default() }
}

/// Opens places, a few at a time.
pub struct Places {
    main: App,
    /// Connections to each, and how many places stay open. The last used is at the end.
    connections: u32,
    most: usize,
    open: Mutex<Vec<(String, PgPool)>>,
}

const FIND: &str = "SELECT name, ends_at, staff FROM platform.place WHERE state = 'taken' AND ends_at > now()";

fn place(row: &sqlx::postgres::PgRow) -> Result<Place> {
    Ok(Place { name: row.get("name"), ends_at: row.get("ends_at"), staff: serde_json::from_value(row.get::<Value, _>("staff"))? })
}

impl Places {
    pub fn new(main: App, connections: u32, most: usize) -> Self {
        Self { main, connections, most, open: Mutex::default() }
    }

    /// The place this secret opens, until its time is up.
    pub async fn find(&self, secret: &str) -> Result<Option<Place>> {
        let row = sqlx::query(db::fixed(format!("{FIND} AND token_hash = $1"))).bind(auth::hash(secret)).fetch_optional(&self.main.pool).await?;
        row.as_ref().map(place).transpose()
    }

    /// The place a job is for: `jobs/<place>/<id>.json`. Only this program can write there.
    pub async fn of_job(&self, key: &str) -> Result<Option<Place>> {
        let Some(name) = key.split('/').nth(1).filter(|_| key.starts_with("jobs/") && key.matches('/').count() == 2) else { return Ok(None) };
        let row = sqlx::query(db::fixed(format!("{FIND} AND name = $1"))).bind(name).fetch_optional(&self.main.pool).await?;
        row.as_ref().map(place).transpose()
    }

    /// Harbor for one place: its own database, its own folder of files, and no directory to ask.
    pub fn app(&self, place: Place) -> App {
        let pool = self.pool(&place.name);
        let files = Files::Within { files: Box::new(self.main.files.clone()), place: place.name.clone(), kinds: KINDS };
        App { pool, files, sign_in: Arc::new(shown()), directory: None, reader: None, reads_from: None, place: Some(Arc::new(place)), ..self.main.clone() }
    }

    fn pool(&self, name: &str) -> PgPool {
        // Taken from the main one each time, because on AWS its password is replaced every few minutes.
        let options = self.main.pool.connect_options().as_ref().clone().database(name);
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = open.iter().position(|(known, _)| known == name) {
            let found = open.remove(n);
            found.1.set_connect_options(options);
            open.push(found);
        } else {
            if open.len() >= self.most {
                // Whoever still works with it keeps it until they are done.
                open.remove(0);
            }
            let pool = db::options(self.connections).idle_timeout(Duration::from_secs(60)).connect_lazy_with(options);
            open.push((name.into(), pool));
        }
        open[open.len() - 1].1.clone()
    }
}

/// Asks for spare copies to be made again and old ones thrown away.
pub(crate) async fn ask_keeper(main: &App, limits: &Limits) -> Result<()> {
    match main.work {
        Work::Caller => {}
        Work::Queue => main.files.put(&format!("hosted/{}.json", Uuid::now_v7()), b"{}".to_vec()).await?,
        Work::Here => {
            let (main, limits) = (main.clone(), limits.clone());
            tokio::spawn(async move {
                if let Err(e) = keeper::keep(&main, &limits, false).await {
                    tracing::error!(error = %e, "the demo could not be kept in order");
                }
            });
        }
    }
    Ok(())
}
