//! One server that holds many teams. A team is a customer with its own staff, settings and
//! clubs, and it has a database, a database user, a part of the file store, secrets and
//! password accounts that are its own.
//!
//! `Teams::at` and `Teams::of_job` are the only code that says which team something belongs
//! to: by the host name the edge wrote down, or by the place this program gave a file. What
//! they find is turned into an `App` by `Teams::app`, and no handler gets anything else. The
//! database with the list of teams never leaves this module.
//!
//! docs/hosted-doors.md lists every way in and the test that tries it.

pub mod address;
pub mod allowance;
pub mod copies;
pub mod ending;
pub mod front;
pub mod help;
pub mod jobs;
pub mod keeper;
pub mod making;
pub mod operator;
pub mod own;
#[cfg(feature = "aws")]
pub mod pools;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sqlx::postgres::PgConnectOptions;
use sqlx::{PgConnection, PgPool};
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

use self::address::{Base, Host};
use crate::app::App;
use crate::directory::Directory;
use crate::error::Result;
use crate::files::{Files, TEAM_KINDS};
use crate::signin::Install;
use crate::{auth, db};

/// A way into a database works for 15 minutes on AWS. It is renewed well before.
const PASS_LASTS: Duration = Duration::from_secs(600);

/// What everything in Harbor may know about the team it is working for.
#[derive(Debug, Clone)]
pub struct Team {
    pub id: Uuid,
    pub name: String,
    /// The part of its host name before the first dot.
    pub address: String,
    /// Where it is open, such as https://tidewater.app.example.com
    pub origin: String,
    /// The name of its database, and of the only user that can enter it.
    database: String,
    sign_in: Install,
    /// Only while Harbor fills a new database with invented people, before the team has it.
    invents: bool,
}

impl Team {
    pub(crate) fn invents(&self) -> bool {
        self.invents
    }
}

pub type Later<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// How a database user proves who it is.
#[derive(Clone)]
pub enum Login {
    /// With a password worked out from a secret of this server. For a copy on a person's own machine.
    Secret(String),
    /// With a pass from AWS for this user, so there is no password anywhere.
    Pass(Arc<dyn Fn(String) -> Later<PgConnectOptions> + Send + Sync>),
}

impl Login {
    fn password(secret: &str, user: &str) -> String {
        auth::hash(&format!("{secret}\n{user}"))
    }

    async fn options(&self, main: &PgPool, user: &str) -> anyhow::Result<PgConnectOptions> {
        Ok(match self {
            Login::Secret(secret) => main.connect_options().as_ref().clone().username(user).password(&Self::password(secret, user)),
            Login::Pass(ask) => ask(user.into()).await?,
        }
        .database(user))
    }
}

/// The part of the file store one team can reach. On AWS its credentials reach no further either.
pub type FilesOf = Arc<dyn Fn(Uuid) -> Later<Files> + Send + Sync>;

/// The same store for all, kept apart by this program alone.
pub fn one_store(files: Files) -> FilesOf {
    Arc::new(move |_| {
        let files = files.clone();
        Box::pin(async move { Ok(files) })
    })
}

pub type OtherServer = Arc<dyn Fn(String, String) -> Later<PgConnectOptions> + Send + Sync>;

/// What `Teams` is made of. The parts that differ between AWS and a person's own machine are here.
#[derive(Clone)]
pub struct Parts {
    /// Harbor over the main database. Only its settings are handed on.
    pub main: App,
    pub base: Base,
    pub login: Login,
    pub files_of: FilesOf,
    /// The directory all teams share a program with. None where a function outside the network does it.
    pub directory: Option<Arc<Directory>>,
    /// Connections to each team, and how many teams stay open.
    pub connections: u32,
    pub most: usize,
    /// The way into a database on another server of the same account, given its address. None where there is no such thing.
    pub other_server: Option<OtherServer>,
    /// Whether it runs jobs, which may take longer than a page.
    pub jobs: bool,
    /// Whether anybody can make a team. Otherwise only who was invited can.
    pub sign_up: bool,
    /// Where the terms are that somebody who makes a team agrees to.
    pub terms: Option<String>,
}

struct Open {
    team: Uuid,
    database: String,
    pool: PgPool,
    files: Files,
    renewed: Instant,
    /// Set once it is known that nobody is in it again who was erased.
    looked: Arc<OnceCell<()>>,
}

/// Every team, opened a few at a time.
pub struct Teams {
    parts: Parts,
    open: Mutex<Vec<Open>>,
    /// Somebody asked the keeper beside this server to come now.
    asked: tokio::sync::Notify,
}

/// What is at a host name.
pub enum Found {
    Team(Arc<Team>),
    /// There is a team, and it cannot be used now: `making`, `closed` or `updating`.
    Not(&'static str),
    Nothing,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    address: String,
    state: String,
    database: Option<String>,
    version: Option<i64>,
    sign_in: Option<sqlx::types::Json<Install>>,
}

const ROW: &str =
    "SELECT t.id, t.name, t.address, t.state, t.database, d.version, t.sign_in FROM platform.team t LEFT JOIN platform.team_database d ON d.name = t.database";

/// How many database changes this program knows. It works with a database that has more, and not with
/// one that has fewer. The highest number would not tell: a change may come with a lower one.
pub(crate) fn newest() -> i64 {
    db::MIGRATIONS.iter().count() as i64
}

impl Teams {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new(Self { parts, open: Mutex::default(), asked: Default::default() })
    }

    pub fn base(&self) -> &Base {
        &self.parts.base
    }

    fn main(&self) -> &PgPool {
        &self.parts.main.pool
    }

    /// What is at this host name. The name is only ever a value in a question to the main database.
    pub async fn at(&self, host: &str) -> Result<Found> {
        let Host::Team(address) = self.parts.base.read(host) else { return Ok(Found::Nothing) };
        let row: Option<Row> = sqlx::query_as(db::fixed(format!("{ROW} WHERE t.address = $1"))).bind(address).fetch_optional(self.main()).await?;
        Ok(match row {
            None => Found::Nothing,
            Some(row) => match row.state.as_str() {
                "open" if row.version < Some(newest()) => Found::Not("updating"),
                "open" => self.team(row)?.map_or(Found::Not("making"), Found::Team),
                "closed" | "ending" => Found::Not("closed"),
                _ => Found::Not("making"),
            },
        })
    }

    /// The team a job is for, from the place of its file: `jobs/<team>/<id>.json`. A team can write only there.
    pub async fn of_job(&self, key: &str) -> Result<Option<Arc<Team>>> {
        let Some((team, _)) = key.strip_prefix("jobs/").and_then(|k| k.split_once('/')) else { return Ok(None) };
        let Ok(id) = Uuid::parse_str(team) else { return Ok(None) };
        self.open(id).await
    }

    /// A team that is open and whose database this program can work with.
    pub(crate) async fn open(&self, id: Uuid) -> Result<Option<Arc<Team>>> {
        match self.known(id).await? {
            Some(row) if row.state == "open" && row.version >= Some(newest()) => self.team(row),
            _ => Ok(None),
        }
    }

    async fn known(&self, id: Uuid) -> Result<Option<Row>> {
        Ok(sqlx::query_as(db::fixed(format!("{ROW} WHERE t.id = $1"))).bind(id).fetch_optional(self.main()).await?)
    }

    /// Nothing while it has no database.
    fn team(&self, row: Row) -> Result<Option<Arc<Team>>> {
        let Some(database) = row.database else { return Ok(None) };
        let origin = self.parts.base.of(&row.address);
        let sign_in = row.sign_in.map(|s| s.0).unwrap_or_default();
        Ok(Some(Arc::new(Team { id: row.id, name: row.name, address: row.address, origin, database, sign_in, invents: false })))
    }

    /// Harbor for one team: its database, its files, its sign-in, its secrets.
    pub async fn app(&self, team: Arc<Team>) -> Result<App> {
        let (pool, files, looked) = self.pool(&team).await?;
        let directory = self.parts.directory.as_ref().map(|d| Arc::new(d.of_team(team.id)));
        let app = App {
            pool,
            files,
            sign_in: Arc::new(team.sign_in.clone()),
            directory,
            address: Some(team.origin.as_str().into()),
            place: None,
            team: Some(team),
            ..self.parts.main.clone()
        };
        // A whole server can be put back to an earlier time. Whoever was erased since goes before anything is answered.
        looked.get_or_try_init(|| async { crate::privacy::erase::again(&app).await.map(drop) }).await?;
        Ok(app)
    }

    async fn pool(&self, team: &Team) -> Result<(PgPool, Files, Arc<OnceCell<()>>)> {
        let mut open = self.open.lock().await;
        // A team that was put back has another database than before.
        open.retain(|o| o.team != team.id || o.database == team.database);
        if let Some(n) = open.iter().position(|o| o.team == team.id) {
            let mut found = open.remove(n);
            if found.renewed.elapsed() > PASS_LASTS {
                found.pool.set_connect_options(self.options(team).await?);
                found.renewed = Instant::now();
            }
            let it = (found.pool.clone(), found.files.clone(), found.looked.clone());
            open.push(found);
            return Ok(it);
        }
        if open.len() >= self.parts.most {
            // Whoever still works with it keeps it until they are done.
            open.remove(0);
        }
        let pool = checked(db::options(self.parts.connections), &team.database).connect_lazy_with(self.options(team).await?);
        let files = Files::Within { files: Box::new((self.parts.files_of)(team.id).await?), place: team.id.to_string(), kinds: TEAM_KINDS };
        let looked = Arc::<OnceCell<()>>::default();
        open.push(Open {
            team: team.id,
            database: team.database.clone(),
            pool: pool.clone(),
            files: files.clone(),
            renewed: Instant::now(),
            looked: looked.clone(),
        });
        Ok((pool, files, looked))
    }

    async fn options(&self, team: &Team) -> anyhow::Result<PgConnectOptions> {
        let allowance = allowance::of(team);
        let seconds = if self.parts.jobs { allowance.job_seconds } else { allowance.page_seconds };
        // A function put to sleep between requests cannot close its connections, so the database does.
        let quiet = if self.parts.jobs { "20min" } else { "60s" };
        let options = self.parts.login.options(self.main(), &team.database).await?;
        Ok(options
            .options([("statement_timeout", format!("{seconds}s")), ("idle_session_timeout", quiet.into())])
            .options(crate::db::FOR_LISTS)
            .application_name("harbor"))
    }

    /// Writes down who can go to this team, so that the front door can show it to them. Kept as hashes.
    pub(crate) async fn note_people(&self, app: &App) -> Result<()> {
        let Some(team) = &app.team else { return Ok(()) };
        let emails: Vec<String> =
            sqlx::query_scalar("SELECT lower(email) FROM platform.staff_user WHERE disabled_at IS NULL AND NOT support").fetch_all(&app.pool).await?;
        let hashes: Vec<String> = emails.iter().map(|e| person(e)).collect();
        let mut tx = self.main().begin().await?;
        sqlx::query("DELETE FROM platform.team_person WHERE team_id = $1 AND email_hash <> ALL($2)").bind(team.id).bind(&hashes).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO platform.team_person (team_id, email_hash) SELECT $1, unnest($2::text[]) ON CONFLICT DO NOTHING")
            .bind(team.id)
            .bind(&hashes)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn used(&self, team: Uuid) -> Result<()> {
        sqlx::query("UPDATE platform.team SET last_used_at = now() WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '10 minutes')")
            .bind(team)
            .execute(self.main())
            .await?;
        Ok(())
    }
}

/// An email as the front door keeps it.
pub(crate) fn person(email: &str) -> String {
    auth::hash(&format!("team person {}", email.trim().to_lowercase()))
}

/// Connections that are looked at each time one is handed out: the database and the user have to
/// be the ones of the team the request is for. One that is not is closed, whatever led to it.
fn checked(options: sqlx::postgres::PgPoolOptions, database: &str) -> sqlx::postgres::PgPoolOptions {
    let (first, each) = (database.to_string(), database.to_string());
    options
        .idle_timeout(Duration::from_secs(50))
        // The look below is also the sign of life.
        .test_before_acquire(false)
        .after_connect(move |connection, _| {
            let database = first.clone();
            Box::pin(async move {
                if is_its_own(connection, &database).await? {
                    crate::zones::take_newer(connection).await;
                    return Ok(());
                }
                tracing::error!(alarm = "wrong_database", "a connection led to the wrong database and was closed");
                Err(sqlx::Error::Protocol("the wrong database answered".into()))
            })
        })
        .before_acquire(move |connection, about| {
            let (database, young) = (each.clone(), crate::db::young_enough(&about));
            Box::pin(async move {
                if !young {
                    return Ok(false);
                }
                let good = is_its_own(connection, &database).await?;
                if !good {
                    tracing::error!(alarm = "wrong_database", "a connection changed hands and was closed");
                }
                Ok(good)
            })
        })
}

async fn is_its_own(connection: &mut PgConnection, database: &str) -> Result<bool, sqlx::Error> {
    let (now, user): (String, String) = sqlx::query_as("SELECT current_database()::text, current_user::text").fetch_one(connection).await?;
    Ok(now == database && user == database)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::db::MIGRATIONS")]
    async fn a_connection_to_another_database_is_never_handed_out(pool: PgPool) {
        let (own,): (String,) = sqlx::query_as("SELECT current_database()::text").fetch_one(&pool).await.unwrap();
        let options = pool.connect_options().as_ref().clone();
        let patience = Duration::from_millis(500);
        let wrong = checked(sqlx::postgres::PgPoolOptions::new().acquire_timeout(patience), "harbor_team_0000000000000000").connect_lazy_with(options.clone());
        assert!(wrong.acquire().await.is_err());

        // One that was right when it was made, and is not any more.
        sqlx::query(db::fixed(format!("DROP ROLE IF EXISTS \"{own}\""))).execute(&pool).await.unwrap();
        sqlx::query(db::fixed(format!("CREATE ROLE \"{own}\" SUPERUSER"))).execute(&pool).await.unwrap();
        let right = checked(sqlx::postgres::PgPoolOptions::new().max_connections(1).acquire_timeout(patience), &own)
            .connect_lazy_with(options.options([("role", own.as_str())]));
        let mut connection = right.acquire().await.unwrap();
        sqlx::query("SET ROLE NONE").execute(&mut *connection).await.unwrap();
        let (before,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()").fetch_one(&mut *connection).await.unwrap();
        drop(connection);
        let mut connection = right.acquire().await.unwrap();
        let (after,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()").fetch_one(&mut *connection).await.unwrap();
        assert_ne!(before, after);
        drop(connection);
        right.close().await;
        sqlx::query(db::fixed(format!("DROP ROLE \"{own}\""))).execute(&pool).await.unwrap();
    }
}
