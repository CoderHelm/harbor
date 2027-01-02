//! `harbor bring`: run where the other system already lets you in. It reads there and hands the files to Harbor.

use std::fs::{self, File, TryLockError};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use chrono::Utc;
use clap::Args;
use harbor_core::connect::{Engine, Recipe};
use harbor_core::zone::Zone;
use reqwest::{Method, RequestBuilder, Response, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Ask, Connection, Reader, Secret, Taken, clear, own_folder};
use crate::error::Problem;
use crate::moves::feeds::Next;

/// How long to wait for Harbor to load what it was given.
const LOADING: Duration = Duration::from_secs(30 * 60);
const TRIES: u32 = 4;

/// The other system's database. What is left out is asked for.
#[derive(Args)]
struct There {
    /// The address of the other system's database.
    #[arg(long, env = "HARBOR_SOURCE_HOST")]
    host: Option<String>,
    #[arg(long, env = "HARBOR_SOURCE_PORT")]
    port: Option<u16>,
    #[arg(long, env = "HARBOR_SOURCE_DATABASE")]
    database: Option<String>,
    #[arg(long, env = "HARBOR_SOURCE_USER")]
    user: Option<String>,
    /// A file with the password. HARBOR_SOURCE_PASSWORD works too.
    #[arg(long, env = "HARBOR_SOURCE_PASSWORD_FILE")]
    password_file: Option<PathBuf>,
    /// Certificates to trust besides the public ones, as a PEM file.
    #[arg(long, env = "HARBOR_SOURCE_CERTIFICATES")]
    certificates: Option<PathBuf>,
}

#[derive(Args)]
pub struct Bring {
    /// The recipe for the other system.
    #[arg(long, env = "HARBOR_RECIPE")]
    recipe: PathBuf,
    #[command(flatten)]
    there: There,
    /// Where Harbor is, such as https://harbor.tidewater.example. The key goes in HARBOR_KEY.
    #[arg(long, env = "HARBOR_URL", required_unless_present = "write")]
    to: Option<Url>,
    /// Write the files to this new folder and send nothing.
    #[arg(long, conflicts_with = "every")]
    write: Option<PathBuf>,
    /// Keep running and bring what is new this often, such as 15m or 2h. Without it, bring once and stop.
    #[arg(long, value_parser = every)]
    every: Option<Duration>,
    /// Where files are kept while they are sent.
    #[arg(long, env = "HARBOR_BRING_FOLDER", default_value = "data/bring")]
    folder: PathBuf,
}

#[derive(Args)]
pub struct Look {
    /// The new file to write the recipe to.
    file: PathBuf,
    /// A short name for the system: small letters, digits and hyphens.
    #[arg(long)]
    source: String,
    /// postgres for PostgreSQL and what speaks its language, mysql for MySQL and MariaDB.
    #[arg(long, value_parser = engine)]
    engine: Engine,
    /// Where the club is, such as America/New_York. A day begins at midnight there.
    #[arg(long)]
    time_zone: Zone,
    #[command(flatten)]
    there: There,
}

fn engine(text: &str) -> Result<Engine, String> {
    match text {
        "postgres" => Ok(Engine::Postgres),
        "mysql" => Ok(Engine::Mysql),
        _ => Err("use postgres or mysql".into()),
    }
}

/// Writes a first recipe for a database nobody wrote one for. False when it did not work.
pub async fn look(args: Look) -> bool {
    last_line(propose(args).await)
}

async fn propose(args: Look) -> anyhow::Result<String> {
    let mut reader = Reader::open(args.engine, &args.there.connection(args.engine)?).await?;
    let found = reader.look(&args.source, args.engine, args.time_zone).await?;
    let text = found.context("No table there looks like members or memberships. The recipe has to be written by hand.")?;
    let mut file = File::create_new(&args.file).with_context(|| format!("{} could not be made", args.file.display()))?;
    file.write_all(text.as_bytes())?;
    Ok(format!("Read {} line by line, correct it, and try it with harbor bring --write.", args.file.display()))
}

fn every(text: &str) -> Result<Duration, String> {
    let (number, unit) = match (text.strip_suffix('m'), text.strip_suffix('h')) {
        (Some(minutes), _) => (minutes, 1),
        (_, Some(hours)) => (hours, 60),
        _ => ("", 0),
    };
    let minutes = number.parse::<u64>().map_err(|_| "write it like 15m or 2h")?.saturating_mul(unit);
    if !(5..=7 * 24 * 60).contains(&minutes) {
        return Err("choose from 5 minutes to 7 days".into());
    }
    Ok(Duration::from_secs(minutes * 60))
}

/// Brings once, or again and again. The last line says how it went. False when it did not work.
pub async fn run(args: Bring) -> bool {
    let work = match Work::prepare(args) {
        Ok(work) => work,
        Err(e) => return last_line(Err(e)),
    };
    let Some(pause) = work.args.every else { return last_line(work.once().await) };
    loop {
        last_line(work.once().await);
        tokio::time::sleep(pause).await;
    }
}

fn last_line(end: anyhow::Result<String>) -> bool {
    let now = Utc::now().format("%Y-%m-%d %H:%M UTC");
    match end {
        Ok(done) => {
            println!("{now}  Done. {done}");
            true
        }
        Err(e) => {
            eprintln!("{now}  Failed. {e:#}");
            false
        }
    }
}

struct Work {
    args: Bring,
    recipe: Recipe,
    from: Connection,
    harbor: Option<Harbor>,
}

fn ask(what: &str, given: Option<&str>) -> anyhow::Result<String> {
    if let Some(given) = given {
        return Ok(given.to_string());
    }
    if !std::io::stdin().is_terminal() {
        bail!("{what} is missing.");
    }
    eprint!("{what}: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn password(file: Option<&Path>) -> anyhow::Result<Secret> {
    let text = match (file, std::env::var("HARBOR_SOURCE_PASSWORD")) {
        (Some(file), _) => fs::read_to_string(file).with_context(|| format!("{} could not be read", file.display()))?,
        (None, Ok(text)) => text,
        (None, Err(_)) if std::io::stdin().is_terminal() => rpassword::prompt_password("Password: ")?,
        (None, Err(_)) => bail!("The password is missing. Put it in HARBOR_SOURCE_PASSWORD or in a file."),
    };
    Ok(Secret::new(text.trim_end_matches(['\r', '\n']).to_string()))
}

impl There {
    fn connection(&self, engine: Engine) -> anyhow::Result<Connection> {
        let trust = self.certificates.as_ref().map(|p| fs::read(p).with_context(|| format!("{} could not be read", p.display()))).transpose()?;
        Ok(Connection {
            host: ask("Address of the database", self.host.as_deref())?,
            port: self.port.unwrap_or(if engine == Engine::Postgres { 5432 } else { 3306 }),
            database: ask("Name of the database", self.database.as_deref())?,
            user: ask("User", self.user.as_deref())?,
            password: password(self.password_file.as_deref())?,
            trust,
            // Run by whoever is let in there, often on the same network.
            public_only: false,
        })
    }
}

impl Work {
    fn prepare(mut args: Bring) -> anyhow::Result<Self> {
        let text = fs::read_to_string(&args.recipe).with_context(|| format!("{} could not be read", args.recipe.display()))?;
        let recipe = Recipe::parse(&text).map_err(anyhow::Error::msg)?;
        let harbor = if args.write.is_some() { None } else { args.to.take().map(Harbor::at).transpose()? };
        let from = args.there.connection(recipe.engine)?;
        Ok(Self { args, recipe, from, harbor })
    }

    async fn once(&self) -> anyhow::Result<String> {
        if let Some(folder) = &self.args.write {
            own_folder(folder)?;
            if fs::read_dir(folder)?.next().is_some() {
                bail!("{} is not empty. Choose a new folder.", folder.display());
            }
            let mut reader = Reader::open(self.recipe.engine, &self.from).await?;
            let rights = match reader.may_write().await? {
                Some(true) => " This user could also change data there. Harbor only reads, but ask for a user who can do nothing else.",
                Some(false) => "",
                None => " Harbor could not tell whether this user can change data there. It only reads.",
            };
            let taken = reader.read(&self.recipe, Ask::Everything, None, folder).await?.context("There was nothing to read.")?;
            return Ok(format!("{} are in {}.{rights}", counted(&taken), folder.display()));
        }
        let harbor = self.harbor.as_ref().context("The address of Harbor is missing.")?;
        let source = &self.recipe.source;
        own_folder(&self.args.folder)?;
        // Let go by the system when this program ends, however it ends.
        let lock = File::create(self.args.folder.join(format!("{source}.lock")))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => bail!("Another harbor bring for {source} is still at work. Nothing was done."),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        let folder = self.args.folder.join(source);
        // What a stopped run left behind is never sent.
        clear(&folder)?;
        let end = self.bring(harbor, &folder).await;
        clear(&folder)?;
        end
    }

    async fn bring(&self, harbor: &Harbor, folder: &Path) -> anyhow::Result<String> {
        let source = &self.recipe.source;
        let next: Next = harbor.ask(Method::GET, &format!("/v1/feeds/{source}/next"), None).await?;
        let ask = match next.since {
            Some(since) if !next.whole => Ask::Since(since),
            _ => Ask::Everything,
        };
        own_folder(folder)?;
        let mut reader = Reader::open(self.recipe.engine, &self.from).await?;
        let Some(taken) = reader.read(&self.recipe, ask, next.seen, folder).await? else {
            return Ok("Nothing new there since the last time.".into());
        };
        drop(reader);
        harbor.hand_over(source, &taken, folder).await
    }
}

fn counted(taken: &Taken) -> String {
    for (file, rows) in &taken.rows {
        println!("{:<20}{rows:>10}", file.replace('_', " "));
    }
    let rows: u64 = taken.rows.iter().map(|r| r.1).sum();
    format!("{rows} rows from {}", taken.at.format("%Y-%m-%d %H:%M UTC"))
}

/// Harbor, seen from outside.
struct Harbor {
    at: Url,
    key: Secret,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct Receiving {
    id: Uuid,
    files: Vec<SendTo>,
}

#[derive(Deserialize)]
struct SendTo {
    name: String,
    url: String,
}

#[derive(Deserialize)]
struct Import {
    state: String,
    held_why: Vec<String>,
    failure: Option<String>,
}

impl Harbor {
    fn at(at: Url) -> anyhow::Result<Self> {
        let here = matches!(at.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if at.scheme() != "https" && !(here && at.scheme() == "http") {
            bail!("The address of Harbor has to start with https.");
        }
        let key = std::env::var("HARBOR_KEY").context("The key is missing. Make one under Settings, Move data, and put it in HARBOR_KEY.")?;
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(super::REACH).build()?;
        Ok(Self { at, key: Secret::new(key), http })
    }

    /// Sends a request again when the line fails or Harbor is busy. Each of them can be repeated safely.
    async fn send(&self, make: impl AsyncFn() -> anyhow::Result<RequestBuilder>) -> anyhow::Result<Response> {
        let mut tried = 0;
        loop {
            tried += 1;
            let why = match make().await?.send().await {
                Ok(answer) if answer.status().is_success() => return Ok(answer),
                Ok(answer) if answer.status().is_client_error() && answer.status() != 429 => {
                    let status = answer.status();
                    match answer.json::<Problem>().await {
                        Ok(problem) => bail!(problem.detail),
                        Err(_) => bail!("Harbor answered {status}."),
                    }
                }
                Ok(answer) => format!("Harbor answered {}.", answer.status()),
                // An address a file is sent to can hold a signature, so it is left out.
                Err(e) => format!("Harbor could not be reached. {}", e.without_url()),
            };
            if tried == TRIES {
                bail!(why);
            }
            tokio::time::sleep(Duration::from_secs(2 << tried)).await;
        }
    }

    fn request(&self, method: Method, path: &str) -> anyhow::Result<RequestBuilder> {
        Ok(self.http.request(method, self.at.join(path)?).header("x-api-key", self.key.open()))
    }

    async fn ask<T: DeserializeOwned>(&self, method: Method, path: &str, body: Option<&Value>) -> anyhow::Result<T> {
        let once = Uuid::now_v7().to_string();
        let answer = self
            .send(async || {
                let request = self.request(method.clone(), path)?.header("idempotency-key", &once).timeout(Duration::from_secs(60));
                Ok(match body {
                    Some(body) => request.json(body),
                    None => request,
                })
            })
            .await?;
        answer.json().await.context("Harbor gave an answer that could not be read")
    }

    async fn hand_over(&self, source: &str, taken: &Taken, folder: &Path) -> anyhow::Result<String> {
        let mut files = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            files.push(json!({ "name": entry.file_name().to_string_lossy(), "size": entry.metadata()?.len() }));
        }
        let delivery = json!({ "source": source, "whole": taken.whole, "taken_at": taken.at, "refreshed": taken.refreshed });
        let receiving: Receiving = self.ask(Method::POST, "/v1/imports", Some(&json!({ "files": files, "delivery": delivery }))).await?;
        for to in &receiving.files {
            self.file(to, &folder.join(&to.name)).await?;
        }
        let path = format!("/v1/imports/{}", receiving.id);
        let mut now: Import = match self.ask(Method::POST, &format!("{path}/check"), None).await {
            Ok(now) => now,
            // The first of two calls can have worked with only its answer lost.
            Err(e) => match self.ask::<Import>(Method::GET, &path, None).await {
                Ok(now) if now.state != "receiving" => now,
                _ => return Err(e),
            },
        };
        let started = std::time::Instant::now();
        let rows = counted(taken);
        loop {
            match now.state.as_str() {
                "done" => return Ok(format!("{rows} are in Harbor.")),
                "failed" => bail!(now.failure.unwrap_or_else(|| "Harbor could not load the files.".into())),
                "mapping" => bail!("Harbor has questions about the columns. Answer them under Settings, Move data."),
                "ready" if !now.held_why.is_empty() => {
                    bail!("Harbor did not load this and changed nothing. {} Look at it under Settings, Move data.", now.held_why.join(" "))
                }
                _ if started.elapsed() > LOADING => return Ok(format!("{rows} were sent. Harbor is still loading them.")),
                _ => tokio::time::sleep(Duration::from_secs(2)).await,
            }
            now = self.ask(Method::GET, &path, None).await?;
        }
    }

    async fn file(&self, to: &SendTo, path: &Path) -> anyhow::Result<()> {
        self.send(async || {
            let file = tokio::fs::File::open(path).await?;
            let size = file.metadata().await?.len();
            // The key is for Harbor alone, and a bucket is someone else.
            let request = if to.url.starts_with('/') { self.request(Method::PUT, &to.url)? } else { self.http.put(&to.url) };
            Ok(request.header(reqwest::header::CONTENT_LENGTH, size).body(file))
        })
        .await
        .with_context(|| format!("{} could not be sent", to.name))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_is_written_as_minutes_or_hours() {
        assert_eq!(every("15m"), Ok(Duration::from_secs(900)));
        assert_eq!(every("2h"), Ok(Duration::from_secs(7200)));
        for odd in ["", "15", "1m", "m", "15 m", "8000h", "é"] {
            assert!(every(odd).is_err(), "{odd}");
        }
    }
}
