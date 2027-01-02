//! Where a club's current system keeps its data, and how Harbor reads it by itself. The password is
//! never here: it goes sealed to the reader outside the network, and does not come back.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use harbor_core::connect::{Engine, Recipe};
use harbor_core::zone::Zone;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::feeds;
use crate::app::{App, Job, Work};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, expected_version};
use crate::db::lock_key;
use crate::error::{Error, Problem, Result, Sent};
use crate::providers::when_ready;
use crate::reader::outside::{self, Place, Question, WhatWasRead};

/// Written by the updater function.
const STATUS: &str = "updates/status.json";

#[derive(Serialize, FromRow, ToSchema)]
#[schema(as = SourceConnection)]
pub struct Connection {
    /// The short name of the system.
    pub source: String,
    /// `postgres` or `mysql`.
    pub engine: String,
    pub host: String,
    pub port: i32,
    pub database: String,
    pub user: String,
    /// It has certificates of its own to trust.
    pub certificates: bool,
    pub recipe: Option<String>,
    /// A first recipe Harbor wrote from the tables there, for a person to correct and save.
    pub proposed: Option<String>,
    /// What the last trial found. Nothing of it was kept.
    #[sqlx(json(nullable))]
    pub found: Option<WhatWasRead>,
    /// The user could change data there, though Harbor only reads. Null when Harbor could not tell.
    pub may_write: Option<bool>,
    /// `trying`, `reading` or `quiet`.
    pub doing: String,
    /// Harbor reads there again and again by itself.
    pub keeps: bool,
    pub problem: Option<String>,
    pub read_at: Option<DateTime<Utc>>,
    pub next_at: Option<DateTime<Utc>>,
    pub version: i32,
}

const ROW: &str = "SELECT f.source, c.engine, c.host, c.port, c.database_name AS database, c.user_name AS \"user\", c.certificates IS NOT NULL AS certificates, c.recipe, c.proposed, c.found, c.may_write,
      CASE WHEN c.asked IS NULL THEN 'quiet' WHEN c.trial THEN 'trying' ELSE 'reading' END AS doing, c.keeps, c.problem, c.read_at,
      CASE WHEN c.keeps AND f.stopped_at IS NULL THEN coalesce(c.read_at + make_interval(mins => f.every_minutes), now()) END AS next_at, c.version
    FROM platform.connection c JOIN platform.feed f ON f.id = c.feed_id";

async fn one(db: &mut PgConnection, source: &str) -> Result<Option<Connection>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE f.source = $1"))).bind(source).fetch_optional(db).await?)
}

/// What is kept of a connection, for a question to the reader.
#[derive(FromRow)]
struct Kept {
    id: Uuid,
    engine: String,
    host: String,
    port: i32,
    database_name: String,
    user_name: String,
    certificates: Option<String>,
    recipe: Option<String>,
    version: i32,
    busy: bool,
    trying: bool,
}

impl Kept {
    async fn of(db: &mut PgConnection, source: &str) -> Result<Option<Self>> {
        Ok(sqlx::query_as(
            "SELECT c.id, c.engine, c.host, c.port, c.database_name, c.user_name, c.certificates, c.recipe, c.version, c.asked IS NOT NULL AS busy, c.asked IS NOT NULL AND c.trial AS trying
             FROM platform.connection c JOIN platform.feed f ON f.id = c.feed_id WHERE f.source = $1 FOR UPDATE OF c",
        )
        .bind(source)
        .fetch_optional(db)
        .await?)
    }

    fn place(self) -> Result<Place> {
        Ok(Place {
            engine: serde_json::from_value(Value::String(self.engine))?,
            host: self.host,
            port: u16::try_from(self.port).map_err(anyhow::Error::from)?,
            database: self.database_name,
            user: self.user_name,
            certificates: self.certificates,
        })
    }

    fn is_at(&self, place: &Place) -> bool {
        json!(place.engine) == self.engine
            && place.host == self.host
            && i32::from(place.port) == self.port
            && place.database == self.database_name
            && place.user == self.user_name
            && place.certificates == self.certificates
    }
}

/// Reads the answers that have come in. True when one of them left a delivery.
pub async fn settle(app: &App) -> Result<bool> {
    let waiting: Vec<(Uuid, Uuid, bool)> =
        sqlx::query_as("SELECT id, asked, asked_at < now() - interval '35 minutes' FROM platform.connection WHERE asked IS NOT NULL")
            .fetch_all(&app.pool)
            .await?;
    let mut arrived = false;
    for (id, asked, late) in waiting {
        let answer = match outside::answer_to(&app.files, asked).await? {
            Some(answer) => answer,
            None if late => outside::Answer {
                trouble: Some(outside::Trouble { text: "The reader did not finish, so nothing was taken. Try again.".into(), pause: false }),
                ..Default::default()
            },
            None => continue,
        };
        let pause = answer.trouble.as_ref().is_some_and(|t| t.pause);
        let trial: Option<bool> = sqlx::query_scalar(
            "UPDATE platform.connection SET asked = NULL, asked_at = NULL, problem = $3, keeps = keeps AND NOT $4, proposed = coalesce($5, proposed),
               found = CASE WHEN trial THEN $6 ELSE found END, read_at = CASE WHEN trial THEN read_at ELSE now() END,
               may_write = CASE WHEN trial AND $3::text IS NULL THEN $7 ELSE coalesce($7, may_write) END,
               brought = CASE WHEN $9 THEN brought || $8 ELSE brought END WHERE id = $1 AND asked = $2 RETURNING trial",
        )
        .bind(id)
        .bind(asked)
        .bind(answer.trouble.map(|t| t.text))
        .bind(pause)
        .bind(answer.proposed)
        .bind(answer.found.as_ref().map(|f| json!(f)))
        .bind(answer.may_write)
        .bind(&answer.left)
        .bind(app.team.is_some())
        .fetch_optional(&app.pool)
        .await?;
        arrived |= trial == Some(false) && answer.found.is_some();
        outside::forget_answer(&app.files, asked).await?;
    }
    Ok(arrived)
}

async fn catch_up(app: &App) -> Result<()> {
    if settle(app).await? {
        app.start(Job::Follow).await?;
    }
    Ok(())
}

/// Reads wherever it is time to, and forgets what nobody needs any more.
pub async fn upkeep(app: &App) -> Result<()> {
    if app.place.is_some() {
        return Ok(());
    }
    let due: Vec<String> = sqlx::query_scalar(
        "SELECT f.source FROM platform.connection c JOIN platform.feed f ON f.id = c.feed_id WHERE c.keeps AND c.asked IS NULL AND f.stopped_at IS NULL
           AND (c.read_at IS NULL OR c.read_at + make_interval(mins => f.every_minutes) <= now())",
    )
    .fetch_all(&app.pool)
    .await?;
    for source in due {
        let mut tx = app.pool.begin().await?;
        let Some(question) = read(&mut tx, &source).await? else { continue };
        tx.commit().await?;
        app.read(question.0, question.1).await?;
    }
    // A month is long enough to go back to the other system and need it again.
    let over: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT c.id, f.id, f.source FROM platform.connection c JOIN platform.feed f ON f.id = c.feed_id WHERE f.stopped_at < now() - interval '30 days'",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, feed, source) in over {
        let mut tx = app.pool.begin().await?;
        let actor = json!({ "kind": "system", "name": "Harbor" });
        forget(&mut tx, id, feed, &source, &actor).await?;
        tx.commit().await?;
        app.read(Uuid::now_v7(), Question::Forget { connection: id }).await?;
    }
    release_address(app).await
}

/// What the updater wrote down about the reader's address. Only it can change the install.
#[derive(Default, Deserialize)]
struct Asked {
    /// `on` or `off`.
    want: String,
    #[serde(default)]
    detail: String,
    asked_at: Option<DateTime<Utc>>,
}

async fn asked(app: &App) -> Result<Asked> {
    #[derive(Default, Deserialize)]
    struct Status {
        reader_address: Option<Asked>,
    }
    let status = app.files.get(STATUS).await?.map(|s| serde_json::from_slice::<Status>(&s)).transpose()?;
    Ok(status.unwrap_or_default().reader_address.unwrap_or_default())
}

async fn want_address(app: &App, on: bool, by: &Value) -> Result<()> {
    let ask = json!({ "reader_address": if on { "on" } else { "off" }, "by": by["name"] });
    Ok(app.files.put(&format!("updates/requests/{}.json", Uuid::now_v7()), serde_json::to_vec(&ask)?).await?)
}

/// The address costs money every hour, so it goes when no connection has used it for two weeks.
async fn release_address(app: &App) -> Result<()> {
    // Many teams share the address of their server, and whoever runs it decides.
    if app.reads_from.is_none() || app.team.is_some() {
        return Ok(());
    }
    let needed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.connection c JOIN platform.feed f ON f.id = c.feed_id WHERE f.stopped_at IS NULL)
           OR EXISTS (SELECT 1 FROM platform.audit_log WHERE action IN ('reader_address.on', 'connection.forgotten') AND occurred_at > now() - interval '14 days')
           OR EXISTS (SELECT 1 FROM platform.feed WHERE stopped_at > now() - interval '14 days')",
    )
    .fetch_one(&app.pool)
    .await?;
    let last = asked(app).await?;
    let just_asked = last.want == "off" && last.asked_at.is_some_and(|at| at > Utc::now() - chrono::Duration::days(1));
    if needed || just_asked { Ok(()) } else { want_address(app, false, &json!({ "name": "Harbor" })).await }
}

async fn forget(db: &mut PgConnection, id: Uuid, feed: Uuid, source: &str, actor: &Value) -> Result<()> {
    sqlx::query("DELETE FROM platform.connection WHERE id = $1").bind(id).execute(&mut *db).await?;
    audit(db, actor, "connection.forgotten", ("feed", feed), None, Some(json!({ "source": source })), None).await
}

/// Writes down that a question is asked, so that no second one is asked before its answer.
async fn asks(db: &mut PgConnection, id: Uuid, trial: bool) -> Result<Uuid> {
    let asked = Uuid::now_v7();
    sqlx::query("UPDATE platform.connection SET asked = $2, asked_at = now(), trial = $3, problem = NULL WHERE id = $1")
        .bind(id)
        .bind(asked)
        .bind(trial)
        .execute(db)
        .await?;
    Ok(asked)
}

/// The next read of a source. None while another one runs, or when nobody follows it.
async fn read(db: &mut PgConnection, source: &str) -> Result<Option<(Uuid, Question)>> {
    let Some(kept) = Kept::of(db, source).await?.filter(|k| !k.busy) else { return Ok(None) };
    let Some(feed) = feeds::fetch(db, source).await?.filter(|f| f.stopped_at.is_none()) else { return Ok(None) };
    let Some(recipe) = kept.recipe.clone() else { return Ok(None) };
    let next = feeds::next_of(db, &feed).await?;
    let (id, asked) = (kept.id, asks(db, kept.id, false).await?);
    let since = next.since.filter(|_| !next.whole);
    Ok(Some((asked, Question::Read { connection: id, place: kept.place()?, recipe, since, seen: next.seen })))
}

fn look(id: Uuid, place: Place, password: Option<String>, source: &str, zone: Option<String>, recipe: Option<String>) -> Question {
    Question::Look { connection: id, place, password, source: source.into(), time_zone: zone.unwrap_or_else(|| "UTC".into()), recipe }
}

/// How Harbor reaches the systems it reads by itself.
#[utoipa::path(get, path = "/v1/connections", operation_id = "listConnections", tag = "Moving data", responses((status = 200, body = [Connection])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Connection>>> {
    caller.need("imports.run")?;
    catch_up(&app).await?;
    Ok(Json(sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY f.source"))).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ConnectTo {
    pub engine: Engine,
    /// Only the name of the server, such as reports.example.com.
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    /// Kept encrypted where only the reader can open it, and never shown again. Leave it out to keep the one there is.
    #[serde(default, serialize_with = "unsaid", deserialize_with = "hidden")]
    #[schema(write_only)]
    pub password: Option<String>,
    /// Certificates to trust besides the public ones, as PEM. Leave it out to keep them, and send nothing in it to remove them.
    pub certificates: Option<String>,
    /// What to read there. Without one Harbor looks at the tables and writes a first one.
    pub recipe: Option<String>,
    /// Where the club is. A day begins at midnight there. For the first recipe.
    pub time_zone: Option<String>,
}

/// What is kept of a request to know a repeat by never holds the password.
pub(crate) fn unsaid<S: Serializer>(_: &Option<String>, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.serialize_none()
}

/// The usual refusal of a value of another kind repeats the value.
pub(crate) fn hidden<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Option<String>, D::Error> {
    match Value::deserialize(from)? {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        _ => Err(serde::de::Error::custom("the password has to be text")),
    }
}

fn word(field: &str, text: &str, what: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 200 || text.chars().any(char::is_control) { Err(Error::invalid(field, what)) } else { Ok(text.into()) }
}

fn host(text: &str) -> Result<String> {
    let text = text.trim().trim_end_matches('.').to_lowercase();
    let good = !text.is_empty() && text.len() <= 253 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b));
    // Never repeated, because people paste a whole connection with the password in it.
    if good {
        Ok(text)
    } else {
        Err(Error::invalid("host", "Type only the name of the server, such as reports.example.com, without a user, a password or a slash."))
    }
}

pub(crate) fn password(text: Option<&str>) -> Result<Option<&str>> {
    match text.filter(|t| !t.is_empty()) {
        Some(t) if t.len() > 1000 || t.contains('\0') => Err(Error::invalid("password", "That is too long for a password.")),
        given => Ok(given),
    }
}

pub(crate) fn admin(app: &App, caller: &Caller) -> Result<()> {
    caller.need("imports.run")?;
    not_the_demo(app)?;
    caller.proved_person()
}

pub(crate) fn not_the_demo(app: &App) -> Result<()> {
    if app.place.is_some() { Err(Error::conflict("The demo reads no other system.")) } else { Ok(()) }
}

/// A trial may be about to keep a password. Nothing else may touch it until that is over.
fn not_trying(kept: Option<&Kept>) -> Result<()> {
    if kept.is_some_and(|k| k.trying) { Err(Error::conflict("Harbor is still trying this connection. Wait until it is done.")) } else { Ok(()) }
}

/// Connect a system's database, or change how. Harbor tries it at once and keeps nothing of what it reads.
#[utoipa::path(put, path = "/v1/feeds/{source}/connection", operation_id = "saveConnection", tag = "Moving data", request_body = ConnectTo, params(("source" = String, Path)),
    responses((status = 200, body = Connection), (status = 403, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<ConnectTo>) -> Result<Answer> {
    admin(&app, &caller)?;
    let Json(body) = body?;
    feeds::named_well(&source)?;
    catch_up(&app).await?;
    let was = Kept::of(&mut *app.pool.acquire().await?, &source).await?;
    not_trying(was.as_ref())?;
    let certificates = match body.certificates.as_deref().map(str::trim) {
        None => was.as_ref().and_then(|w| w.certificates.clone()),
        Some("") => None,
        Some(pem) if pem.len() > 200_000 || !pem.contains("BEGIN CERTIFICATE") => {
            return Err(Error::invalid("certificates", "This holds no certificates. The file begins with BEGIN CERTIFICATE."));
        }
        Some(pem) => Some(pem.to_string()),
    };
    let place = Place {
        engine: body.engine,
        host: host(&body.host)?,
        port: if body.port == 0 { return Err(Error::invalid("port", "Give the port, such as 5432.")) } else { body.port },
        database: word("database", &body.database, "Give the name of the database.")?,
        user: word("user", &body.user, "Give the name of the reader.")?,
        certificates,
    };
    let typed = password(body.password.as_deref())?;
    let same = was.as_ref().is_some_and(|w| w.is_at(&place));
    if typed.is_none() && !same {
        let why = if was.is_some() { "Type the password again, because it would go to another place." } else { "Type the password." };
        return Err(Error::invalid("password", why));
    }
    let recipe = body.recipe.as_deref().map(str::trim).filter(|r| !r.is_empty());
    if let Some(text) = recipe {
        let read = Recipe::parse(text).map_err(|why| Error::invalid("recipe", why))?;
        if read.source != source {
            return Err(Error::invalid("recipe", format!("This recipe is for {}. Write source = \"{source}\" in it.", read.source)));
        }
        if read.engine != place.engine {
            return Err(Error::invalid("recipe", "This recipe is for another kind of database."));
        }
    }
    if body.time_zone.as_ref().is_some_and(|z| z.parse::<Zone>().is_err()) {
        return Err(Error::invalid("time_zone", "Use the name of a time zone, such as America/New_York."));
    }
    let id = was.as_ref().map_or_else(Uuid::now_v7, |w| w.id);
    let sealed = match typed {
        Some(password) => Some(when_ready(|| outside::seal(&app.files, app.team_id(), id, password), || app.read(Uuid::now_v7(), Question::Ready)).await?),
        None => None,
    };
    // The password is not part of what is compared for a repeat, not even as a fingerprint.
    let mut change = begin_change!(app, caller, headers, (&source, &body, sealed.is_some()), "saveConnection");
    let tx = &mut change.tx;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("feed {source}"))).execute(&mut **tx).await?;
    let now = Kept::of(tx, &source).await?;
    if now.as_ref().map(|n| (n.id, n.version)) != was.as_ref().map(|w| (w.id, w.version)) {
        return Err(Error::stale());
    }
    if let Some(now) = &now
        && expected_version(&headers)? != now.version
    {
        return Err(Error::stale());
    }
    let by_app: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.app_connection c JOIN platform.feed f ON f.id = c.feed_id WHERE f.source = $1)")
            .bind(&source)
            .fetch_one(&mut **tx)
            .await?;
    if by_app {
        return Err(Error::conflict(
            "Harbor already reads this system over the web. Remove that connection first, so that only one of them says who is a member.",
        ));
    }
    // Whoever connects a system wants to follow it. How often can be changed after.
    sqlx::query(
        "INSERT INTO platform.feed (id, source, every_minutes, full_every_days, shrink_percent) VALUES ($1, $2, 60, 1, 10) ON CONFLICT (source) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(&source)
    .execute(&mut **tx)
    .await?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    let Value::String(engine) = json!(place.engine) else { return Err(anyhow::anyhow!("an engine has no name").into()) };
    sqlx::query(
        "INSERT INTO platform.connection AS c (id, feed_id, engine, host, port, database_name, user_name, certificates, recipe) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (feed_id) DO UPDATE SET engine = excluded.engine, host = excluded.host, port = excluded.port, database_name = excluded.database_name, user_name = excluded.user_name,
           certificates = excluded.certificates, recipe = excluded.recipe, keeps = c.keeps AND excluded.recipe IS NOT NULL, found = NULL, may_write = NULL, version = c.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(feed.id)
    .bind(&engine)
    .bind(&place.host)
    .bind(i32::from(place.port))
    .bind(&place.database)
    .bind(&place.user)
    .bind(&place.certificates)
    .bind(recipe)
    .execute(&mut **tx)
    .await?;
    let facts =
        |engine: &str, p: (&str, i32, &str, &str)| json!({ "source": source, "engine": engine, "host": p.0, "port": p.1, "database": p.2, "user": p.3 });
    let before = now.map(|n| facts(&n.engine, (&n.host, n.port, &n.database_name, &n.user_name)));
    let mut after = facts(&engine, (&place.host, i32::from(place.port), &place.database, &place.user));
    after["new_password"] = sealed.is_some().into();
    audit(tx, &caller.actor(), "connection.saved", ("feed", feed.id), None, before, Some(after)).await?;
    let asked = asks(tx, id, true).await?;
    let saved = one(tx, &source).await?.ok_or_else(|| Error::not_found("connection"))?;
    let answer = Answer::new(StatusCode::OK, saved.version, &saved)?;
    let question = look(id, place, sealed, &source, body.time_zone.clone(), recipe.map(Into::into));
    let answer = change.finish(&app, answer).await?;
    app.read(asked, question).await?;
    Ok(answer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionAct {
    /// Read everything once, count it and keep nothing.
    Try,
    /// Bring what is new now, and again and again after that.
    Keep,
    /// Bring what is new now.
    Read,
    /// Stop reading by itself.
    Stop,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DoConnection {
    #[serde(rename = "do")]
    pub act: ConnectionAct,
}

/// Try a connection, start reading, or stop.
#[utoipa::path(post, path = "/v1/feeds/{source}/connection", operation_id = "useConnection", tag = "Moving data", request_body = DoConnection, params(("source" = String, Path)),
    responses((status = 200, body = Connection), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn act(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<DoConnection>) -> Result<Answer> {
    caller.need("imports.run")?;
    not_the_demo(&app)?;
    let Json(body) = body?;
    settle(&app).await?;
    let mut change = begin_change!(app, caller, headers, (&source, &body), "useConnection");
    let tx = &mut change.tx;
    let kept = Kept::of(tx, &source).await?.ok_or_else(|| Error::not_found("connection"))?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    if kept.busy && body.act != ConnectionAct::Stop {
        return Err(Error::conflict("Harbor is still reading there. Wait until it is done."));
    }
    if kept.recipe.is_none() && matches!(body.act, ConnectionAct::Keep | ConnectionAct::Read) {
        return Err(Error::conflict("Harbor does not know yet what to read there. Save a recipe first."));
    }
    if feed.stopped_at.is_some() && body.act != ConnectionAct::Stop {
        return Err(Error::conflict("Regular updates from this system are stopped. Turn them on first."));
    }
    let question = match body.act {
        ConnectionAct::Try => {
            let (id, recipe) = (kept.id, kept.recipe.clone());
            let asked = asks(tx, id, true).await?;
            Some((asked, look(id, kept.place()?, None, &source, None, recipe)))
        }
        ConnectionAct::Keep | ConnectionAct::Stop => {
            let on = body.act == ConnectionAct::Keep;
            sqlx::query("UPDATE platform.connection SET keeps = $2 WHERE id = $1").bind(kept.id).bind(on).execute(&mut **tx).await?;
            let what = if on { "connection.started" } else { "connection.stopped" };
            audit(tx, &caller.actor(), what, ("feed", feed.id), None, None, Some(json!({ "source": source }))).await?;
            if on { read(tx, &source).await? } else { None }
        }
        ConnectionAct::Read => read(tx, &source).await?,
    };
    let now = one(tx, &source).await?.ok_or_else(|| Error::not_found("connection"))?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    let answer = change.finish(&app, answer).await?;
    if let Some((asked, question)) = question {
        app.read(asked, question).await?;
    }
    Ok(answer)
}

/// Take a connection and its password away. What was brought stays.
#[utoipa::path(delete, path = "/v1/feeds/{source}/connection", operation_id = "forgetConnection", tag = "Moving data", params(("source" = String, Path)),
    responses((status = 200), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap) -> Result<Answer> {
    admin(&app, &caller)?;
    catch_up(&app).await?;
    let mut change = begin_change!(app, caller, headers, &source, "forgetConnection");
    let tx = &mut change.tx;
    let kept = Kept::of(tx, &source).await?.ok_or_else(|| Error::not_found("connection"))?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    not_trying(Some(&kept))?;
    forget(tx, kept.id, feed.id, &source, &caller.actor()).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await?;
    app.read(Uuid::now_v7(), Question::Forget { connection: kept.id }).await?;
    Ok(answer)
}

/// Where the reader calls from.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ReaderAddress {
    /// Only an install on AWS for one organization can have an address that never changes.
    pub can: bool,
    /// The address to let in. Nothing while it is another one each time.
    pub address: Option<String>,
    /// AWS is still making it or taking it away.
    pub changing: bool,
    pub problem: Option<String>,
}

async fn address_now(app: &App) -> Result<ReaderAddress> {
    let can = app.work == Work::Queue && app.place.is_none() && app.team.is_none();
    if !can {
        return Ok(ReaderAddress { can, address: app.reads_from.clone(), changing: false, problem: None });
    }
    let last = asked(app).await?;
    let differs = !last.want.is_empty() && (last.want == "on") != app.reads_from.is_some();
    let problem = Some(last.detail).filter(|d| differs && !d.is_empty());
    Ok(ReaderAddress { can, address: app.reads_from.clone(), changing: differs && problem.is_none(), problem })
}

/// The address to let through a firewall, when there is one that never changes.
#[utoipa::path(get, path = "/v1/connections/address", operation_id = "readReaderAddress", tag = "Moving data", responses((status = 200, body = ReaderAddress)))]
pub async fn address(State(app): State<App>, caller: Caller) -> Result<Json<ReaderAddress>> {
    caller.need("imports.run")?;
    Ok(Json(address_now(&app).await?))
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FixAddress {
    pub on: bool,
}

/// Give the reader an address that never changes, or take it away. It costs money for as long as it is there.
#[utoipa::path(put, path = "/v1/connections/address", operation_id = "fixReaderAddress", tag = "Moving data", request_body = FixAddress,
    responses((status = 202, body = ReaderAddress), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn fix_address(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<FixAddress>) -> Result<Answer> {
    caller.need("settings.manage")?;
    not_the_demo(&app)?;
    caller.proved_person()?;
    let Json(body) = body?;
    let now = address_now(&app).await?;
    if app.team.is_some() {
        return Err(Error::conflict("One team cannot change the address that all teams on this server are read from."));
    }
    if !now.can {
        return Err(Error::conflict("This copy of Harbor is not installed on AWS, so it reads from the address of the computer it runs on."));
    }
    if now.changing {
        return Err(Error::conflict("AWS is still changing the address. It takes up to half an hour."));
    }
    let mut change = begin_change!(app, caller, headers, &body, "fixReaderAddress");
    let what = if body.on { "reader_address.on" } else { "reader_address.off" };
    audit(&mut change.tx, &caller.actor(), what, ("install", Uuid::nil()), None, None, None).await?;
    let answer = Answer::unversioned(StatusCode::ACCEPTED, &ReaderAddress { changing: body.on != now.address.is_some(), problem: None, ..now })?;
    let answer = change.finish(&app, answer).await?;
    want_address(&app, body.on, &caller.actor()).await?;
    Ok(answer)
}
