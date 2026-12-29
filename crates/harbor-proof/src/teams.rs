//! One Harbor that several clubs share without knowing of each other. Each is a team with a database
//! of its own, and is asked for by its host name.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{RequestBuilder, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::process::Child;
use tokio::sync::{Mutex, MutexGuard};

use crate::person::AT_THE_DESK;
use crate::world::{Clock, LANE, Member, World, begun, empty_database, program, setting, string};

/// What a server keeps for each of its teams by itself, beside the seals of the audit log.
const KINDS: [&str; 18] = [
    "imports",
    "exports",
    "jobs",
    "moves",
    "photos",
    "images",
    "documents",
    "outbox",
    "events",
    "outgoing",
    "sent",
    "directory/requests",
    "directory/answers",
    "directory/public",
    "reading/requests",
    "reading/answers",
    "reading/public",
    "incoming",
];

pub(crate) struct House {
    /// The database with the list of teams.
    database: String,
    /// The same one after a power cut, so that the teams stay where they are.
    listen: String,
    base: String,
    files: tempfile::TempDir,
    clock: PathBuf,
    server: Mutex<Option<Child>>,
    http: reqwest::Client,
    _lane: MutexGuard<'static, ()>,
}

async fn done(asked: RequestBuilder) -> Result<Response> {
    let said = asked.header("x-harbor-request", "1").send().await?;
    let (status, to) = (said.status(), said.url().path().to_string());
    if status.is_success() {
        return Ok(said);
    }
    anyhow::bail!("{to} was answered {status}: {}", said.text().await?)
}

impl House {
    async fn begin() -> Result<Self> {
        let lane = LANE.lock().await;
        let clock = Clock::open()?;
        clock.story_begins()?;
        let database = empty_database(&format!("proof_{}", uuid::Uuid::new_v4().simple())).await?;
        let listen = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let house = Self {
            database,
            listen: listen.to_string(),
            base: format!("teams.localhost:{}", listen.port()),
            files: tempfile::tempdir()?,
            clock: clock.path,
            server: Mutex::default(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(90)).build()?,
            _lane: lane,
        };
        house.open().await?;
        Ok(house)
    }

    pub(crate) fn door(&self) -> String {
        format!("http://{}", self.listen)
    }

    /// Starts the server, unless it runs.
    pub(crate) async fn open(&self) -> Result<()> {
        let mut server = self.server.lock().await;
        if server.is_none() {
            let mut harbor = program(Path::new(&setting("PROOF_HARBOR")?), &self.clock)?;
            harbor.args(["serve", "--teams", &self.base, "--sign-up", "https://example.com/terms"]).env("NO_COLOR", "1");
            harbor.env("DATABASE_URL", &self.database).env("HARBOR_FILES", self.files.path()).env("HARBOR_LISTEN", &self.listen);
            *server = Some(begun(&mut harbor, "Teams come in at ").await?.0);
        }
        Ok(())
    }

    /// The power goes, for all the teams at once.
    pub(crate) async fn shut(&self) -> Result<()> {
        if let Some(mut server) = self.server.lock().await.take() {
            server.kill().await?;
        }
        Ok(())
    }

    /// At the address where people find their team.
    fn front(&self, method: &str, path: &str, cookie: &str) -> Result<RequestBuilder> {
        Ok(self.http.request(method.parse()?, format!("{}{path}", self.door())).header("host", &self.base).header("cookie", cookie))
    }

    /// Somebody proves their email with the link they were sent. Gives their session.
    async fn comes_in(&self, email: &str) -> Result<String> {
        done(self.front("POST", "/v1/hosting/links", "")?.json(&json!({ "email": email }))).await?;
        let mut token = None;
        for entry in std::fs::read_dir(self.files.path().join("mail/requests")).context("no email was sent")? {
            let mail: Value = serde_json::from_slice(&std::fs::read(entry?.path())?)?;
            if mail["to"] == email {
                token = string(&mail, "/text").split_once("/#").and_then(|(_, t)| t.split_whitespace().next().map(String::from));
            }
        }
        let token = token.context("the email has no link")?;
        let said = done(self.front("POST", "/v1/hosting/session", "")?.json(&json!({ "token": token }))).await?;
        let cookie = said.headers().get("set-cookie").context("there was no session")?.to_str()?;
        Ok(cookie.split(';').next().unwrap_or_default().to_string())
    }

    /// Makes a team as its owner would, and gives its id and the name of its database.
    async fn team(&self, address: &str, owner: &str, cookie: &str) -> Result<(String, String)> {
        let what = json!({ "name": address, "country": "US", "address": address, "your_name": owner, "agreed": true });
        let mut team: Value = done(self.front("POST", "/v1/hosting/teams", cookie)?.json(&what)).await?.json().await?;
        let id = string(&team, "/id");
        for _ in 0..600 {
            if team["state"] == "open" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            team = done(self.front("GET", &format!("/v1/hosting/teams/{id}"), cookie)?).await?.json().await?;
        }
        ensure!(team["state"] == "open", "the team {address} was not open after two minutes: {team}");
        let main = PgPool::connect(&self.database).await?;
        let database = sqlx::query_scalar("SELECT database FROM platform.team WHERE id = $1::uuid").bind(&id).fetch_one(&main).await?;
        main.close().await;
        Ok((id, database))
    }

    /// The commands that a story runs for one team work in the part of the files that the server keeps for it.
    fn shares_its_files(&self, team: &str, with: &Path) -> Result<()> {
        let links = KINDS.iter().map(|kind| (*kind, format!("{kind}/{team}"))).chain([("seals", format!("kept/{team}/seals"))]);
        for (name, there) in links {
            let (from, to) = (with.join(name), self.files.path().join(there));
            std::fs::create_dir_all(&to)?;
            std::fs::create_dir_all(from.parent().context("a file stands in a folder")?)?;
            std::os::unix::fs::symlink(&to, &from).with_context(|| format!("leading {} to {}", from.display(), to.display()))?;
        }
        Ok(())
    }
}

impl World {
    /// Clubs that do not know each other on one server, in the order in which it goes through them.
    /// None of them can use a provider there.
    pub async fn open_as_teams(clubs: Vec<(&str, Vec<Member>)>) -> Result<Vec<Self>> {
        let house = Arc::new(House::begin().await.context("starting a Harbor for several teams")?);
        let (name, email) = AT_THE_DESK[0];
        let cookie = house.comes_in(email).await.context("proving an email at the front door")?;
        let (server, _) = house.database.rsplit_once('/').context("the database has no name")?;
        let mut worlds = Vec::new();
        for (address, members) in clubs {
            let (id, database) = house.team(address, name, &cookie).await.with_context(|| format!("making the team {address}"))?;
            let mut w = Self::at(format!("{server}/{database}"), Clock::open()?, members).await?;
            house.shares_its_files(&id, &w.files.path().join("files"))?;
            w.host = Some(format!("{address}.{}", house.base));
            w.house = Some(house.clone());
            w.settle_in().await.with_context(|| format!("bringing the team {address} in"))?;
            worlds.push(w);
        }
        Ok(worlds)
    }
}
