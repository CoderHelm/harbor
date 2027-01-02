//! Reads another system's database for a club that gave Harbor the connection.
//!
//! On AWS this runs in a function of its own, outside the database's network. The API and the
//! worker leave a question as a file, and the answer comes back as one. What was read goes where any
//! other delivery goes. A password is read here only, and what is sent of it is sealed for this place.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use harbor_core::connect::{Engine, Recipe};
use harbor_core::connectors::{self, Connector, Settings, Stop};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Ask, Connection, Failure, Reader, Secret, Taken, clear, own_folder};
use crate::connectors::read::{self, AppFound, Asked};
use crate::connectors::{PRETEND_CODE, PRETEND_KEY};
use crate::directory::{Keep, whose};
use crate::files::{Files, TEAM_KINDS};
use crate::moves::feeds::{self, Ready};
use crate::sealed;

/// Where the key that seals a password for this place is published.
const PUBLIC_KEY: &str = "reading/public.json";

/// Everything about a connection but its password.
#[derive(Serialize, Deserialize)]
pub struct Place {
    pub engine: Engine,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    /// Certificates to trust besides the public ones, as PEM.
    pub certificates: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Question {
    /// Make the sealing key if there is none.
    Ready,
    /// Try a connection, and keep its password when one is sent. What is read is counted and thrown away.
    Look { connection: Uuid, place: Place, password: Option<String>, source: String, time_zone: String, recipe: Option<String> },
    /// Read with the recipe and leave it as a delivery.
    Read {
        connection: Uuid,
        place: Place,
        recipe: String,
        /// Only what changed since then. Everything when it is missing.
        since: Option<DateTime<Utc>>,
        /// The newest data Harbor was given. The same is not brought twice.
        seen: Option<DateTime<Utc>>,
    },
    /// Read an app once, count what is there and throw it away. Keeps its key when one is sent.
    LookAtApp { connection: Uuid, connector: String, settings: Settings, key: Option<String>, go_on: bool },
    /// Read an app and leave what is there as a delivery.
    ReadApp { connection: Uuid, source: String, connector: String, settings: Settings, since: Option<DateTime<Utc>>, go_on: bool },
    /// Throw a password or a key away.
    Forget { connection: Uuid },
    /// Throw everything away that is kept for the team that asks.
    Close,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Answer {
    pub trouble: Option<Trouble>,
    /// Nothing when the data there is no newer than what Harbor has.
    pub found: Option<WhatWasRead>,
    /// A first recipe, when none was sent.
    pub proposed: Option<String>,
    /// What a read of an app found.
    #[serde(default)]
    pub in_app: Option<AppFound>,
    /// The time was over before the read of an app was. It goes on when it is asked again.
    #[serde(default)]
    pub more: bool,
    /// The user could change data there. Nothing when the server did not say.
    #[serde(default)]
    pub may_write: Option<bool>,
    /// The files a read left as a delivery. A team cannot look through its own folder, so it is told.
    #[serde(default)]
    pub left: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Trouble {
    /// For staff to read. Never holds the password.
    pub text: String,
    /// Trying again by itself would only lock the account there.
    pub pause: bool,
}

/// What a read found there.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct WhatWasRead {
    /// The moment the data is from.
    pub at: DateTime<Utc>,
    /// The other system said so itself. Otherwise `at` is only when it was read.
    pub refreshed: bool,
    pub whole: bool,
    pub files: Vec<FoundFile>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FoundFile {
    pub file: String,
    pub rows: u64,
}

impl From<Taken> for WhatWasRead {
    fn from(t: Taken) -> Self {
        Self { at: t.at, refreshed: t.refreshed, whole: t.whole, files: t.rows.into_iter().map(|(file, rows)| FoundFile { file, rows }).collect() }
    }
}

pub(super) type Told<T> = Result<T, Trouble>;

fn trouble(text: impl Into<String>) -> Trouble {
    Trouble { text: text.into(), pause: false }
}

impl From<anyhow::Error> for Trouble {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!(error = %format!("{e:#}"), "the reader could not do its part");
        trouble("Something went wrong in Harbor while it read. Nothing was taken. Try again.")
    }
}

/// A password, and the only place it may ever be sent to. A changed question cannot send it somewhere else.
#[derive(Serialize, Deserialize)]
struct Kept {
    place: String,
    password: String,
}

fn print_of(place: &Place) -> anyhow::Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(place)?)))
}

/// What a sealed password is, and whose. It can never be opened as anything else.
fn password_of(team: Option<Uuid>, connection: Uuid) -> String {
    whose(team, &format!("connection/{connection}/password"))
}

/// What a sealed key of an app is, and whose.
fn key_of(team: Option<Uuid>, connection: Uuid) -> String {
    whose(team, &format!("app/{connection}/reading/key"))
}

/// What the sealed sign-in of a member is: good for one connection, and for the address it is shown to.
fn sign_in_of(team: Option<Uuid>, connection: Uuid, address: &str) -> String {
    whose(team, &format!("app/{connection}/member/{address}"))
}

pub struct Outside {
    keep: Keep,
    /// Where files are written while they are read. Emptied after each read.
    work: PathBuf,
    /// The team everything here is for, on a server that holds many. Its key and its passwords are
    /// its own, and what is sealed names it.
    team: Option<Uuid>,
    /// Lets it reach a database on this machine or in its network. Never where strangers' questions could arrive.
    local: bool,
    /// Where the system of a test stands. A release has no such thing.
    #[cfg(debug_assertions)]
    pub(super) near: Vec<super::carry::Near>,
}

impl Outside {
    pub fn new(keep: Keep, work: PathBuf, local: bool) -> Self {
        Self {
            keep,
            work,
            team: None,
            local,
            #[cfg(debug_assertions)]
            near: Vec::new(),
        }
    }

    #[cfg(debug_assertions)]
    #[must_use]
    pub fn with_near(mut self, near: Vec<super::carry::Near>) -> Self {
        self.near = near;
        self
    }

    /// The same for one team, which reaches nothing of another.
    pub fn of_team(&self, team: Uuid) -> Self {
        Self {
            keep: self.keep.within(team),
            work: self.work.join(team.to_string()),
            team: Some(team),
            local: self.local,
            #[cfg(debug_assertions)]
            near: self.near.clone(),
        }
    }

    /// Removes what a read that was cut off left behind.
    pub fn clean(&self) -> std::io::Result<()> {
        clear(&self.work)
    }

    async fn ask(&self, files: &Files, question: Question, until: Option<Instant>) -> Told<Answer> {
        let mut answer = Answer::default();
        match question {
            Question::Ready => {
                let public = self.keep.key().await?.public()?;
                files.put(PUBLIC_KEY, serde_json::to_vec(&public).map_err(anyhow::Error::from)?).await?;
            }
            Question::Forget { connection } => {
                self.keep.remove(&connection.to_string()).await?;
                read::forget_part(files, connection).await?;
            }
            Question::Close => {
                let Some(team) = self.team else { return Err(trouble("Only a team can be thrown away.")) };
                tracing::info!(%team, "the passwords and keys of a team are thrown away");
                self.keep.clear().await?;
                self.clean().map_err(anyhow::Error::from)?;
            }
            Question::LookAtApp { connection, connector, settings, key, go_on } => {
                let (it, host, place) = app_of(&connector, &settings)?;
                let typed = match key {
                    Some(sealed) => Some(self.open(&key_of(self.team, connection), &sealed).await?),
                    None => None,
                };
                let key = self.key(connection, &place, typed.clone()).await?;
                let asked = Asked { connection, it: &*it, settings: &settings, place: place.clone(), since: None, go_on, until };
                let went = asked.answer(files, &key, None).await?;
                if let Some(password) = typed.filter(|_| went != Err(Stop::Key)) {
                    let kept = serde_json::to_string(&Kept { place, password }).map_err(anyhow::Error::from)?;
                    self.keep.put(&connection.to_string(), &kept, true).await?;
                }
                (answer.in_app, answer.more, answer.left) = went.map_err(|s| stopped(&s, &key))?;
                if let Some(found) = answer.in_app.as_mut().filter(|_| connector != PRETEND_CODE) {
                    found.lacks = self.lacks(&connector, &settings, host, &key).await;
                }
            }
            Question::ReadApp { connection, source, connector, settings, since, go_on } => {
                let (it, _, place) = app_of(&connector, &settings)?;
                let key = self.key(connection, &place, None).await?;
                let asked = Asked { connection, it: &*it, settings: &settings, place, since, go_on, until };
                (answer.in_app, answer.more, answer.left) = asked.answer(files, &key, Some(&source)).await?.map_err(|s| stopped(&s, &key))?;
            }
            Question::Look { connection, place, password, source, time_zone, recipe } => {
                let sent = match password {
                    Some(sealed) => Some(self.open(&password_of(self.team, connection), &sealed).await?),
                    None => None,
                };
                let to = self.connection(connection, &place, sent.clone()).await?;
                let recipe = recipe.map(|r| Recipe::parse(&r)).transpose().map_err(trouble)?;
                let opened = Reader::open(place.engine, &to).await;
                // Kept as well while the server does not answer: its owner may still have to let Harbor in.
                if let Some(password) = sent.filter(|_| !matches!(opened, Err(Failure::Password))) {
                    let kept = Kept { place: print_of(&place)?, password };
                    self.keep.put(&connection.to_string(), &serde_json::to_string(&kept).map_err(anyhow::Error::from)?, true).await?;
                }
                let mut reader = opened.map_err(|f| said(f, &to))?;
                answer.may_write = reader.may_write().await.map_err(|f| said(f, &to))?;
                match recipe {
                    Some(recipe) => {
                        let folder = self.folder(connection)?;
                        let read = reader.read(&recipe, Ask::Everything, None, folder.at()).await;
                        answer.found = read.map_err(|f| said(f, &to))?.map(Into::into);
                    }
                    None => {
                        let zone = time_zone.parse().map_err(|_| trouble("Harbor does not know this time zone."))?;
                        let proposed = reader.look(&source, place.engine, zone).await.map_err(|f| said(f, &to))?;
                        let none = "Harbor is let in, but no table there looks like members or memberships. The recipe has to be written by hand.";
                        answer.proposed = Some(proposed.ok_or_else(|| trouble(none))?);
                    }
                }
            }
            Question::Read { connection, place, recipe, since, seen } => {
                let to = self.connection(connection, &place, None).await?;
                let recipe = Recipe::parse(&recipe).map_err(trouble)?;
                let mut reader = Reader::open(place.engine, &to).await.map_err(|f| said(f, &to))?;
                let folder = self.folder(connection)?;
                let ask = since.map_or(Ask::Everything, Ask::Since);
                if let Some(taken) = reader.read(&recipe, ask, seen, folder.at()).await.map_err(|f| said(f, &to))? {
                    drop(reader);
                    answer.left = deliver(files, &recipe.source, &taken, folder.at()).await?;
                    answer.found = Some(taken.into());
                }
            }
        }
        Ok(answer)
    }

    async fn open(&self, what: &str, sealed: &str) -> Told<String> {
        let opened = self.keep.key().await?.open(what, sealed).and_then(|p| String::from_utf8(p).ok());
        opened.ok_or_else(|| trouble("What you typed could not be read. Type it again."))
    }

    async fn connection(&self, id: Uuid, place: &Place, typed: Option<String>) -> Told<Connection> {
        let password = match typed {
            Some(password) => password,
            None => {
                let kept = self.keep.get(&id.to_string()).await?.and_then(|k| serde_json::from_str::<Kept>(&k).ok());
                let print = print_of(place)?;
                let kept = kept.filter(|k| k.place == print);
                kept.ok_or_else(|| Trouble { text: "Harbor does not have the password for this database. Type it again.".into(), pause: true })?.password
            }
        };
        Ok(Connection {
            host: place.host.clone(),
            port: place.port,
            database: place.database.clone(),
            user: place.user.clone(),
            password: Secret::new(password),
            trust: place.certificates.clone().map(String::into_bytes),
            public_only: !self.local,
        })
    }

    /// The key of an app, typed a moment ago or kept for this very place.
    pub(super) async fn key(&self, id: Uuid, place: &str, typed: Option<String>) -> Told<Secret> {
        let key = match typed {
            Some(key) => Some(key),
            None => {
                let kept = self.keep.get(&id.to_string()).await?.and_then(|k| serde_json::from_str::<Kept>(&k).ok());
                kept.filter(|k| k.place == place).map(|k| k.password)
            }
        };
        key.map(Secret::new).ok_or_else(|| Trouble { text: "Harbor does not have the key for this app. Type it again.".into(), pause: true })
    }

    /// The name and the sign-in of a member in the other system, for this address alone. They are opened for one question and
    /// never kept.
    pub(super) async fn member_sign_in(&self, connection: Uuid, address: &str, sealed: &str) -> Told<(String, Secret)> {
        let both = self.open(&sign_in_of(self.team, connection, address), sealed).await?;
        let (name, token) = serde_json::from_str(&both).map_err(|_| trouble("The sign-in of a member cannot be read."))?;
        Ok((name, Secret::new(token)))
    }

    fn folder(&self, connection: Uuid) -> anyhow::Result<Work> {
        let work = Work(self.work.join(connection.to_string()));
        clear(work.at())?;
        own_folder(work.at())?;
        Ok(work)
    }

    /// Does what is asked and leaves the answer. `time` is what there is left to do it in.
    pub async fn act(&self, files: &Files, id: Uuid, question: Question, time: Option<Duration>) -> anyhow::Result<()> {
        let asked = self.ask(files, question, read::until(time));
        let answer = match time {
            None => asked.await,
            Some(time) => tokio::time::timeout(time, asked).await.unwrap_or_else(|_| {
                Err(trouble(
                    "There is more than Harbor can read in 14 minutes, so nothing was taken. For a database, run harbor bring on a computer near it instead.",
                ))
            }),
        };
        let answer = answer.unwrap_or_else(|t| Answer { trouble: Some(t), ..Answer::default() });
        files.put(&reply(id), serde_json::to_vec(&answer)?).await
    }

    /// Does what a question file asks. Queues may deliver a notice twice, and everything here can be done twice. On a
    /// server with many teams the file is `reading/requests/<team>/<id>.json`, and only the team itself can write there.
    pub async fn act_on_file(&self, files: &Files, key: &str, time: Duration) -> anyhow::Result<()> {
        if let Some((team, name)) = key.strip_prefix("reading/requests/").and_then(|k| k.split_once('/')) {
            let team: Uuid = team.parse()?;
            let its = Files::Within { files: Box::new(files.clone()), place: team.to_string(), kinds: TEAM_KINDS };
            return Box::pin(self.of_team(team).act_on_file(&its, &format!("reading/requests/{name}"), time)).await;
        }
        let id: Uuid = key.strip_prefix("reading/requests/").and_then(|k| k.strip_suffix(".json")).context("not a question")?.parse()?;
        let Some(file) = files.get(key).await? else { return Ok(()) };
        self.act(files, id, serde_json::from_slice(&file)?, Some(time)).await?;
        files.remove(key).await
    }
}

/// Reads the invented app for a visitor's copy of the demo. It answers from this program, so nothing is called and no
/// key is kept. Everything else is refused.
pub async fn act_in_the_demo(files: &Files, id: Uuid, question: Question) -> anyhow::Result<bool> {
    let (connection, connector, settings, since, source, key) = match question {
        Question::LookAtApp { connection, connector, settings, key, .. } => (connection, connector, settings, None, None, key),
        Question::ReadApp { connection, source, connector, settings, since, .. } => (connection, connector, settings, since, Some(source), None),
        _ => return Ok(false),
    };
    if connector != PRETEND_CODE {
        return Ok(false);
    }
    let key = Secret::new(key.unwrap_or_else(|| PRETEND_KEY.into()));
    let read = async {
        let (it, _, place) = app_of(&connector, &settings)?;
        let asked = Asked { connection, it: &*it, settings: &settings, place, since, go_on: false, until: None };
        let (in_app, more, left) = asked.answer(files, &key, source.as_deref()).await?.map_err(|s| stopped(&s, &key))?;
        Told::Ok(Answer { in_app, more, left, ..Answer::default() })
    };
    let answer = read.await.unwrap_or_else(|t| Answer { trouble: Some(t), ..Answer::default() });
    files.put(&reply(id), serde_json::to_vec(&answer)?).await?;
    Ok(true)
}

/// The address of an app, and a print of the only place its key may go to.
pub(super) fn app_at(code: &str, settings: &Settings) -> Told<(String, String)> {
    let (_, host, place) = app_of(code, settings)?;
    Ok((host, place))
}

fn app_of(code: &str, settings: &Settings) -> Told<(Arc<dyn Connector>, String, String)> {
    let it = connectors::find(code).ok_or_else(|| trouble("This copy of Harbor has no connector for that app any more."))?;
    let host = it.host(settings).map_err(|s| trouble(s.to_string()))?;
    let place = serde_json::to_vec(&(code, &host, settings)).map_err(anyhow::Error::from)?;
    Ok((it, host, hex::encode(Sha256::digest(place))))
}

/// Why a read of an app stopped. An app could send the key back in what it says.
fn stopped(stop: &Stop, key: &Secret) -> Trouble {
    let text = stop.to_string();
    Trouble { text: if key.open().is_empty() { text } else { text.replace(key.open(), "(hidden)") }, pause: stop.needs_a_person() }
}

/// A folder that is gone with everything in it once it is let go.
struct Work(PathBuf);

impl Work {
    fn at(&self) -> &Path {
        &self.0
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Err(e) = clear(&self.0) {
            tracing::error!(error = %e, "files that were read could not be removed");
        }
    }
}

/// What went wrong, in words. A server could send the password back in what it says.
fn said(failure: Failure, to: &Connection) -> Trouble {
    let (text, password) = (failure.to_string(), to.password.open());
    Trouble { text: if password.is_empty() { text } else { text.replace(password, "(hidden)") }, pause: matches!(failure, Failure::Password | Failure::SignIn) }
}

/// Leaves what was read as a delivery, and says which files it is.
async fn deliver(files: &Files, source: &str, taken: &Taken, folder: &Path) -> anyhow::Result<Vec<String>> {
    // Two reads of one moment must not write into each other's folder.
    let name = format!("{}-{}", taken.at.format("%Y%m%dT%H%M%S%3fZ"), Uuid::new_v4().simple());
    let mut left = Vec::new();
    let mut entries = tokio::fs::read_dir(folder).await?;
    while let Some(entry) = entries.next_entry().await? {
        let file = entry.file_name();
        let file = file.to_str().context("a file has an odd name")?;
        let key = feeds::key(source, &name, file);
        files.put(&key, tokio::fs::read(entry.path()).await?).await?;
        left.push(key);
    }
    left.push(feeds::ready(files, source, &name, &Ready { whole: taken.whole, taken_at: Some(taken.at), refreshed: taken.refreshed }).await?);
    Ok(left)
}

fn request(id: Uuid) -> String {
    format!("reading/requests/{id}.json")
}
fn reply(id: Uuid) -> String {
    format!("reading/answers/{id}.json")
}

/// Leaves a question for the function outside the network.
pub async fn send(files: &Files, id: Uuid, question: &Question) -> anyhow::Result<()> {
    files.put(&request(id), serde_json::to_vec(question)?).await
}

/// The answer to a question, or nothing while there is none.
pub async fn answer_to(files: &Files, id: Uuid) -> anyhow::Result<Option<Answer>> {
    Ok(files.get(&reply(id)).await?.map(|a| serde_json::from_slice(&a)).transpose()?)
}

pub async fn forget_answer(files: &Files, id: Uuid) -> anyhow::Result<()> {
    files.remove(&reply(id)).await
}

/// Seals the password of a connection for the reader. Nothing else can open it, this program included.
/// None when the install has not made its key yet.
pub async fn seal(files: &Files, team: Option<Uuid>, connection: Uuid, password: &str) -> anyhow::Result<Option<String>> {
    let Some(key) = files.get(PUBLIC_KEY).await? else { return Ok(None) };
    sealed::seal(&serde_json::from_slice::<String>(&key)?, &password_of(team, connection), password.as_bytes()).map(Some)
}

/// Seals the key of an app for the reader, in the same way.
pub async fn seal_key(files: &Files, team: Option<Uuid>, connection: Uuid, key: &str) -> anyhow::Result<Option<String>> {
    let Some(public) = files.get(PUBLIC_KEY).await? else { return Ok(None) };
    sealed::seal(&serde_json::from_slice::<String>(&public)?, &key_of(team, connection), key.as_bytes()).map(Some)
}

/// Seals the name and the sign-in of a member in the same way, for the one address they are shown to.
pub async fn seal_sign_in(files: &Files, team: Option<Uuid>, connection: Uuid, address: &str, (name, token): (&str, &str)) -> anyhow::Result<Option<String>> {
    let Some(public) = files.get(PUBLIC_KEY).await? else { return Ok(None) };
    sealed::seal(&serde_json::from_slice::<String>(&public)?, &sign_in_of(team, connection, address), &serde_json::to_vec(&(name, token))?).map(Some)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn to(password: &str) -> Connection {
        Connection {
            host: "db.tidewater.example".into(),
            port: 5432,
            database: "desk".into(),
            user: "reader".into(),
            password: Secret::new(password.into()),
            trust: None,
            public_only: true,
        }
    }

    #[test]
    fn a_server_that_repeats_the_password_does_not_get_it_shown() {
        let typed = Uuid::new_v4().to_string();
        let echo = Failure::Said { at: "Signing in".into(), said: format!("no user reader with {typed}") };
        let told = said(echo, &to(&typed));
        assert!(told.text.contains("(hidden)") && !told.text.contains(&typed), "{}", told.text);
        let mut without = to(&typed);
        without.password = Secret::new(String::new());
        assert!(!said(Failure::NoTime, &without).text.contains("(hidden)"));
    }

    #[tokio::test]
    async fn a_password_is_only_sent_where_it_was_typed_for() {
        let dir = std::env::temp_dir().join(format!("harbor-outside-{}", Uuid::new_v4()));
        let it = Outside::new(Keep::Folder(dir.join("keep")), dir.join("work"), false);
        let (id, mut place) = (
            Uuid::new_v4(),
            Place { engine: Engine::Postgres, host: "a.example".into(), port: 5432, database: "desk".into(), user: "reader".into(), certificates: None },
        );
        let kept = Kept { place: print_of(&place).unwrap(), password: Uuid::new_v4().to_string() };
        it.keep.put(&id.to_string(), &serde_json::to_string(&kept).unwrap(), true).await.unwrap();
        assert!(it.connection(id, &place, None).await.is_ok());
        place.host = "b.example".into();
        assert!(it.connection(id, &place, None).await.is_err_and(|t| t.pause));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn an_address_inside_a_private_network_is_not_called() {
        let mut to = to(&Uuid::new_v4().to_string());
        to.host = "127.0.0.1".into();
        assert!(matches!(super::super::reach(&to).await, Err(Failure::Private(_))));
    }
}
