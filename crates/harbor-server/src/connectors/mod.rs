//! The list of apps a club can bring its data from, and the ones Harbor reads. The key is never here: it goes
//! sealed to the function outside the network, and does not come back.

pub(crate) mod read;
pub(crate) mod wire;

use std::path::Path as FilePath;
use std::sync::Arc;

use anyhow::Context;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use harbor_core::connectors::{self, Asks, Described, Lacks, PRETEND, Report, Settings, Stop};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

pub use read::AppFound;

use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, etag, expected_version};
use crate::connected::area::{self, AreaCan};
use crate::db::lock_key;
use crate::error::{Error, Problem, Result, Sent};
use crate::moves::connections::{ConnectionAct, DoConnection, admin, hidden, password, unsaid};
use crate::moves::feeds;
use crate::providers::when_ready;
use crate::reader::outside::{self, Question};

pub(crate) const PRETEND_CODE: &str = "harbour-cloud";
/// The key of the invented app. Any other is refused, to try that as well.
pub const PRETEND_KEY: &str = "harbour-key";
/// Another one, which may read everything and may not freeze memberships.
pub const PRETEND_LESS_KEY: &str = "harbour-key-less";

/// Adds the invented app to the list, to try the whole way without a real one.
pub fn add_the_pretend_one() -> anyhow::Result<()> {
    if connectors::find(PRETEND_CODE).is_some() {
        return Ok(());
    }
    match connectors::add(Arc::new(Described::parse(PRETEND).map_err(anyhow::Error::msg)?)) {
        // Somebody else added it at the same moment.
        Err(_) if connectors::find(PRETEND_CODE).is_some() => Ok(()),
        done => done.map_err(anyhow::Error::msg),
    }
}

/// Adds every description in a folder to the list.
pub fn add_from(folder: &FilePath) -> anyhow::Result<()> {
    let mut paths = std::fs::read_dir(folder).context("the folder of connectors")?.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    for path in paths.iter().filter(|p| p.extension().is_some_and(|e| e == "toml")) {
        let wrong = |why: String| anyhow::anyhow!("{}: {why}", path.display());
        let it = Described::parse(&std::fs::read_to_string(path)?).map_err(wrong)?;
        connectors::add(Arc::new(it)).map_err(wrong)?;
    }
    Ok(())
}

/// An app in the list.
#[derive(Serialize, ToSchema)]
#[schema(as = Connector)]
pub struct Listed {
    pub code: String,
    /// The plain name of the app it reads from.
    pub name: String,
    /// It also passes on what people do in Harbor.
    pub acts: bool,
    /// `api` or `files`.
    pub by: String,
    /// The files of the import format it brings.
    pub gives: Vec<String>,
    /// What it cannot give, and why.
    pub lacks: Vec<Lacks>,
    /// What to type in besides the key.
    pub asks: Vec<Asks>,
    /// What the app calls its key.
    pub key: String,
    /// How to get the key or the exports, step by step.
    pub guide: Vec<String>,
    /// The reports to export, when the app is read from its files.
    pub reports: Vec<Report>,
    /// The month a real club was brought over with it. Nothing when it was tried with test data only.
    pub tried: Option<String>,
    /// The areas in which people can work in Harbor while this system still decides.
    pub passes_on: Vec<String>,
    /// What its key needs to be allowed for that, as the system calls it.
    pub rights: Vec<ConnectorRights>,
}

#[derive(Serialize, ToSchema)]
pub struct ConnectorRights {
    /// Such as `classes`.
    pub area: String,
    pub names: Vec<String>,
}

/// The apps Harbor knows how to read.
#[utoipa::path(get, path = "/v1/connectors", operation_id = "listConnectors", tag = "Moving data", responses((status = 200, body = [Listed])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Listed>>> {
    caller.need("imports.run")?;
    let shown = connectors::all().into_iter().filter(|c| allowed(&app, &c.about().code).is_ok());
    let listed = shown.map(|c| {
        let a = c.about();
        Listed {
            code: a.code.clone(),
            name: a.name.clone(),
            acts: a.acts,
            by: if a.paths.is_empty() { "files" } else { "api" }.into(),
            gives: a.gives.clone(),
            lacks: a.lacks.clone(),
            asks: a.asks.clone(),
            key: a.key.clone(),
            guide: a.guide.clone(),
            reports: a.reports.clone(),
            tried: a.tried.clone(),
            passes_on: area::passed_on(&a.code),
            rights: area::rights(&a.code),
        }
    });
    Ok(Json(listed.collect()))
}

/// A copy of the demo knows the invented app, and no other.
fn allowed(app: &App, code: &str) -> Result<()> {
    if app.place.is_some() && code != PRETEND_CODE { Err(Error::conflict("The demo reads no other system.")) } else { Ok(()) }
}

/// No key of value can be typed into the demo, so nobody has to sign in again there.
pub(crate) fn may_change(app: &App, caller: &Caller) -> Result<()> {
    if app.place.is_some() { caller.need("imports.run") } else { admin(app, caller) }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct AppConnection {
    /// The short name of the system.
    pub source: String,
    /// The code of its connector.
    pub connector: String,
    pub name: String,
    /// What was typed in besides the key.
    #[sqlx(json)]
    #[schema(value_type = BTreeMap<String, String>)]
    pub settings: Settings,
    /// What the last trial found. Nothing of it was kept.
    #[sqlx(json(nullable))]
    pub found: Option<AppFound>,
    /// What people can do in Harbor for each area, once somebody turns it on. Empty when this system is only read.
    #[sqlx(skip)]
    pub areas: Vec<AreaCan>,
    /// The desks and doors whose id in this system nobody has given yet, with their club. Harbor asks there without naming them.
    pub doors_without_id: Vec<String>,
    /// `trying`, `reading` or `quiet`.
    pub doing: String,
    /// Harbor reads there again and again by itself.
    pub keeps: bool,
    pub problem: Option<String>,
    pub read_at: Option<DateTime<Utc>>,
    pub next_at: Option<DateTime<Utc>>,
    pub version: i32,
}

const ROW: &str = "SELECT f.source, c.connector, c.connector AS name, c.settings, c.found,
      CASE WHEN c.asked IS NULL THEN 'quiet' WHEN c.trial THEN 'trying' ELSE 'reading' END AS doing, c.keeps, c.problem, c.read_at,
      CASE WHEN c.keeps AND f.stopped_at IS NULL THEN coalesce(c.read_at + make_interval(mins => f.every_minutes), now()) END AS next_at, c.version,
      ARRAY(SELECT b.name || ', ' || p.name FROM platform.move m JOIN platform.club b ON b.id = m.club_id JOIN access.point p ON p.club_id = b.id
            WHERE m.source = f.source AND m.state = 'preparing' AND p.closed_at IS NULL AND p.id_there IS NULL ORDER BY b.name, p.name LIMIT 100) AS doors_without_id
    FROM platform.app_connection c JOIN platform.feed f ON f.id = c.feed_id";

fn named(mut c: AppConnection) -> AppConnection {
    if let Some(it) = connectors::find(&c.connector) {
        c.name.clone_from(&it.about().name);
    }
    c.areas = area::all(&c.connector, c.found.as_ref());
    if !c.areas.iter().any(|a| a.area == "access" && !a.can.is_empty()) {
        c.doors_without_id.clear();
    }
    c
}

pub(crate) async fn one(db: &mut PgConnection, source: &str) -> Result<Option<AppConnection>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE f.source = $1"))).bind(source).fetch_optional(db).await?.map(named))
}

#[derive(FromRow)]
struct Kept {
    id: Uuid,
    connector: String,
    #[sqlx(json)]
    settings: Settings,
    version: i32,
    busy: bool,
    trying: bool,
}

impl Kept {
    async fn of(db: &mut PgConnection, source: &str) -> Result<Option<Self>> {
        Ok(sqlx::query_as(
            "SELECT c.id, c.connector, c.settings, c.version, c.asked IS NOT NULL AS busy, c.asked IS NOT NULL AND c.trial AS trying
             FROM platform.app_connection c JOIN platform.feed f ON f.id = c.feed_id WHERE f.source = $1 FOR UPDATE OF c",
        )
        .bind(source)
        .fetch_optional(db)
        .await?)
    }

    fn look(&self, key: Option<String>, go_on: bool) -> Question {
        Question::LookAtApp { connection: self.id, connector: self.connector.clone(), settings: self.settings.clone(), key, go_on }
    }
}

/// Writes down that a question is asked, so that no second one is asked before its answer.
async fn asks(db: &mut PgConnection, id: Uuid, trial: bool) -> Result<Uuid> {
    let asked = Uuid::now_v7();
    sqlx::query("UPDATE platform.app_connection SET asked = $2, asked_at = now(), trial = $3, problem = NULL WHERE id = $1")
        .bind(id)
        .bind(asked)
        .bind(trial)
        .execute(db)
        .await?;
    Ok(asked)
}

/// The next read of a source. None while another one runs, or when nobody follows it.
pub(crate) async fn read(db: &mut PgConnection, source: &str, go_on: bool) -> Result<Option<(Uuid, Question)>> {
    let Some(kept) = Kept::of(db, source).await?.filter(|k| !k.busy) else { return Ok(None) };
    let Some(feed) = feeds::fetch(db, source).await?.filter(|f| f.stopped_at.is_none()) else { return Ok(None) };
    let next = feeds::next_of(db, &feed).await?;
    let asked = asks(db, kept.id, false).await?;
    let since = next.since.filter(|_| !next.whole);
    let question = Question::ReadApp { connection: kept.id, source: source.into(), connector: kept.connector, settings: kept.settings, since, go_on };
    Ok(Some((asked, question)))
}

/// Reads the answers that have come in. True when one of them left a delivery.
pub async fn settle(app: &App) -> Result<bool> {
    let waiting: Vec<(Uuid, String, Uuid, bool)> = sqlx::query_as(
        "SELECT c.id, f.source, c.asked, c.asked_at < now() - interval '35 minutes' FROM platform.app_connection c JOIN platform.feed f ON f.id = c.feed_id WHERE c.asked IS NOT NULL",
    )
    .fetch_all(&app.pool)
    .await?;
    let mut arrived = false;
    for (id, source, asked, late) in waiting {
        let answer = match outside::answer_to(&app.files, asked).await? {
            Some(answer) => answer,
            None if late => outside::Answer {
                trouble: Some(outside::Trouble { text: "The reader did not finish, so nothing was taken. Try again.".into(), pause: false }),
                ..Default::default()
            },
            None => continue,
        };
        let more = answer.more && answer.trouble.is_none();
        let pause = answer.trouble.as_ref().is_some_and(|t| t.pause);
        let mut tx = app.pool.begin().await?;
        let was: Option<(bool, bool)> = sqlx::query_as(
            "UPDATE platform.app_connection SET asked = NULL, asked_at = NULL, problem = $3, keeps = keeps AND NOT $4,
               found = CASE WHEN trial AND NOT $6 THEN $5 ELSE found END, read_at = CASE WHEN trial OR $6 THEN read_at ELSE now() END,
               brought = CASE WHEN $8 THEN brought || $7 ELSE brought END
             WHERE id = $1 AND asked = $2 RETURNING trial, keeps",
        )
        .bind(id)
        .bind(asked)
        .bind(answer.trouble.map(|t| t.text))
        .bind(pause)
        .bind(answer.in_app.as_ref().map(|f| json!(f)))
        .bind(more)
        .bind(&answer.left)
        .bind(app.team.is_some())
        .fetch_optional(&mut *tx)
        .await?;
        let next = match was {
            Some((true, _)) if more => match Kept::of(&mut tx, &source).await? {
                Some(kept) => Some((asks(&mut tx, id, true).await?, kept.look(None, true))),
                None => None,
            },
            Some((false, true)) if more => read(&mut tx, &source, true).await?,
            _ => None,
        };
        tx.commit().await?;
        if more && next.is_none() {
            // Somebody stopped it half way, so what was read so far is thrown away.
            read::forget_part(&app.files, id).await?;
        }
        arrived |= was.is_some_and(|w| !w.0) && answer.in_app.is_some();
        outside::forget_answer(&app.files, asked).await?;
        if let Some((asked, question)) = next {
            app.read(asked, question).await?;
        }
    }
    Ok(arrived)
}

pub(crate) async fn catch_up(app: &App) -> Result<()> {
    if settle(app).await? {
        app.start(Job::Follow).await?;
    }
    Ok(())
}

/// Reads wherever it is time to, and forgets the key of a system that was stopped a month ago.
pub async fn upkeep(app: &App) -> Result<()> {
    if app.place.is_some() {
        return Ok(());
    }
    let due: Vec<String> = sqlx::query_scalar(
        "SELECT f.source FROM platform.app_connection c JOIN platform.feed f ON f.id = c.feed_id WHERE c.keeps AND c.asked IS NULL AND f.stopped_at IS NULL
           AND (c.read_at IS NULL OR c.read_at + make_interval(mins => f.every_minutes) <= now())",
    )
    .fetch_all(&app.pool)
    .await?;
    for source in due {
        let mut tx = app.pool.begin().await?;
        let Some((asked, question)) = read(&mut tx, &source, false).await? else { continue };
        tx.commit().await?;
        app.read(asked, question).await?;
    }
    let over: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT c.id, f.id, f.source FROM platform.app_connection c JOIN platform.feed f ON f.id = c.feed_id WHERE NOT c.acts AND f.stopped_at < now() - interval '30 days'",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, feed, source) in over {
        let mut tx = app.pool.begin().await?;
        forget(&mut tx, id, feed, &source, &json!({ "kind": "system", "name": "Harbor" })).await?;
        tx.commit().await?;
        app.read(Uuid::now_v7(), Question::Forget { connection: id }).await?;
    }
    Ok(())
}

async fn forget(db: &mut PgConnection, id: Uuid, feed: Uuid, source: &str, actor: &Value) -> Result<()> {
    sqlx::query("DELETE FROM platform.app_connection WHERE id = $1").bind(id).execute(&mut *db).await?;
    audit(db, actor, "app.forgotten", ("feed", feed), None, Some(json!({ "source": source })), None).await
}

/// The apps Harbor reads by itself.
#[utoipa::path(get, path = "/v1/connected-apps", operation_id = "listAppConnections", tag = "Moving data", responses((status = 200, body = [AppConnection])))]
pub async fn connected(State(app): State<App>, caller: Caller) -> Result<Json<Vec<AppConnection>>> {
    caller.need("imports.run")?;
    catch_up(&app).await?;
    let all: Vec<AppConnection> = sqlx::query_as(crate::db::fixed(format!("{ROW} ORDER BY f.source"))).fetch_all(&app.pool).await?;
    Ok(Json(all.into_iter().map(named).collect()))
}

/// One app Harbor reads, and what its last trial found.
#[utoipa::path(get, path = "/v1/feeds/{source}/app", operation_id = "readAppConnection", tag = "Moving data", params(("source" = String, Path)),
    responses((status = 200, body = AppConnection), (status = 404, body = Problem)))]
pub async fn get(State(app): State<App>, caller: Caller, Path(source): Path<String>) -> Result<Response> {
    caller.need("imports.run")?;
    catch_up(&app).await?;
    let it = one(&mut *app.pool.acquire().await?, &source).await?.ok_or_else(|| Error::not_found("app"))?;
    Ok(([(header::ETAG, etag(it.version)?)], Json(it)).into_response())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ConnectApp {
    /// The code in the list of connectors.
    pub connector: String,
    /// What the connector asks for besides the key.
    #[serde(default)]
    #[schema(value_type = BTreeMap<String, String>)]
    pub settings: Settings,
    /// Kept encrypted where only the reader can open it, and never shown again. Leave it out to keep the one there is.
    #[serde(default, serialize_with = "unsaid", deserialize_with = "hidden")]
    #[schema(write_only)]
    pub key: Option<String>,
}

/// Connect the app a club uses today, or change how. Harbor tries it at once and keeps nothing of what it reads.
#[utoipa::path(put, path = "/v1/feeds/{source}/app", operation_id = "saveAppConnection", tag = "Moving data", request_body = ConnectApp, params(("source" = String, Path)),
    responses((status = 200, body = AppConnection), (status = 403, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<ConnectApp>) -> Result<Answer> {
    may_change(&app, &caller)?;
    let Json(body) = body?;
    allowed(&app, &body.connector)?;
    feeds::named_well(&source)?;
    catch_up(&app).await?;
    let it = connectors::find(&body.connector).ok_or_else(|| Error::invalid("connector", "Harbor has no connector for this app."))?;
    if it.about().paths.is_empty() {
        return Err(Error::invalid("connector", "Harbor reads this app from the files it exports. Bring those instead."));
    }
    let field = |stop: Stop| match &stop {
        Stop::Setting { name, why } => Error::invalid(&format!("settings.{name}"), why.clone()),
        other => Error::invalid("settings", other.to_string()),
    };
    let settings = connectors::settle(it.about(), &body.settings).map_err(field)?;
    it.host(&settings).map_err(field)?;
    let was = Kept::of(&mut *app.pool.acquire().await?, &source).await?;
    if was.as_ref().is_some_and(|w| w.trying) {
        return Err(Error::conflict("Harbor is still trying this app. Wait until it is done."));
    }
    let typed = password(body.key.as_deref()).map_err(|_| Error::invalid("key", "That is too long for a key."))?;
    let same = was.as_ref().is_some_and(|w| w.connector == body.connector && w.settings == settings);
    if typed.is_none() && !same {
        return Err(Error::invalid("key", if was.is_some() { "Type the key again, because it would go to another place." } else { "Type the key." }));
    }
    let id = was.as_ref().map_or_else(Uuid::now_v7, |w| w.id);
    let sealed = match typed {
        // Nothing of a copy is kept outside of it, and its key goes nowhere.
        Some(key) if app.place.is_some() => Some(key.to_string()),
        Some(key) => Some(when_ready(|| outside::seal_key(&app.files, app.team_id(), id, key), || app.read(Uuid::now_v7(), Question::Ready)).await?),
        None => None,
    };
    let mut change = begin_change!(app, caller, headers, (&source, &body, sealed.is_some()), "saveAppConnection");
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
    let database: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.connection c JOIN platform.feed f ON f.id = c.feed_id WHERE f.source = $1)")
        .bind(&source)
        .fetch_one(&mut **tx)
        .await?;
    if database {
        return Err(Error::conflict(
            "Harbor already reads the database of this system. Remove that connection first, so that only one of them says who is a member.",
        ));
    }
    // Whoever connects an app wants to follow it. How often can be changed after.
    sqlx::query(
        "INSERT INTO platform.feed (id, source, every_minutes, full_every_days, shrink_percent) VALUES ($1, $2, 60, 1, 10) ON CONFLICT (source) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(&source)
    .execute(&mut **tx)
    .await?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    sqlx::query(
        "INSERT INTO platform.app_connection AS c (id, feed_id, connector, settings) VALUES ($1, $2, $3, $4)
         ON CONFLICT (feed_id) DO UPDATE SET connector = excluded.connector, settings = excluded.settings, found = NULL, version = c.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(feed.id)
    .bind(&body.connector)
    .bind(json!(settings))
    .execute(&mut **tx)
    .await?;
    let before = now.map(|n| json!({ "source": source, "connector": n.connector, "settings": n.settings }));
    let after = json!({ "source": source, "connector": body.connector, "settings": settings, "new_key": sealed.is_some() });
    audit(tx, &caller.actor(), "app.saved", ("feed", feed.id), None, before, Some(after)).await?;
    let asked = asks(tx, id, true).await?;
    let saved = one(tx, &source).await?.ok_or_else(|| Error::not_found("app"))?;
    let answer = Answer::new(StatusCode::OK, saved.version, &saved)?;
    let answer = change.finish(&app, answer).await?;
    app.read(asked, Question::LookAtApp { connection: id, connector: body.connector, settings, key: sealed, go_on: false }).await?;
    Ok(answer)
}

/// Try an app, start reading, or stop.
#[utoipa::path(post, path = "/v1/feeds/{source}/app", operation_id = "useAppConnection", tag = "Moving data", request_body = DoConnection, params(("source" = String, Path)),
    responses((status = 200, body = AppConnection), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn act(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<DoConnection>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    settle(&app).await?;
    let mut change = begin_change!(app, caller, headers, (&source, &body), "useAppConnection");
    let tx = &mut change.tx;
    let kept = Kept::of(tx, &source).await?.ok_or_else(|| Error::not_found("app"))?;
    allowed(&app, &kept.connector)?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    if kept.busy && body.act != ConnectionAct::Stop {
        return Err(Error::conflict("Harbor is still reading there. Wait until it is done."));
    }
    if feed.stopped_at.is_some() && body.act != ConnectionAct::Stop {
        return Err(Error::conflict("Regular updates from this system are stopped. Turn them on first."));
    }
    let question = match body.act {
        ConnectionAct::Try => Some((asks(tx, kept.id, true).await?, kept.look(None, false))),
        ConnectionAct::Keep | ConnectionAct::Stop => {
            let on = body.act == ConnectionAct::Keep;
            sqlx::query("UPDATE platform.app_connection SET keeps = $2 WHERE id = $1").bind(kept.id).bind(on).execute(&mut **tx).await?;
            let what = if on { "app.started" } else { "app.stopped" };
            audit(tx, &caller.actor(), what, ("feed", feed.id), None, None, Some(json!({ "source": source }))).await?;
            if on { read(tx, &source, false).await? } else { None }
        }
        ConnectionAct::Read if !one(tx, &source).await?.is_some_and(|c| c.keeps) => {
            return Err(Error::conflict("Harbor does not follow this app yet. Start reading first."));
        }
        ConnectionAct::Read => read(tx, &source, false).await?,
    };
    let now = one(tx, &source).await?.ok_or_else(|| Error::not_found("app"))?;
    let answer = Answer::new(StatusCode::OK, now.version, &now)?;
    let answer = change.finish(&app, answer).await?;
    if let Some((asked, question)) = question {
        app.read(asked, question).await?;
    }
    Ok(answer)
}

/// Take an app and its key away. What was brought stays.
#[utoipa::path(delete, path = "/v1/feeds/{source}/app", operation_id = "forgetAppConnection", tag = "Moving data", params(("source" = String, Path)),
    responses((status = 200), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn remove(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap) -> Result<Answer> {
    may_change(&app, &caller)?;
    catch_up(&app).await?;
    let mut change = begin_change!(app, caller, headers, &source, "forgetAppConnection");
    let tx = &mut change.tx;
    let kept = Kept::of(tx, &source).await?.ok_or_else(|| Error::not_found("app"))?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    if kept.trying {
        return Err(Error::conflict("Harbor is still trying this app. Wait until it is done."));
    }
    let acts: bool = sqlx::query_scalar("SELECT acts FROM platform.app_connection WHERE id = $1").bind(kept.id).fetch_one(&mut **tx).await?;
    if acts {
        return Err(Error::conflict("Harbor still passes on what people do to this app. Take the key for that away first."));
    }
    forget(tx, kept.id, feed.id, &source, &caller.actor()).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::OK, &json!({}))?).await?;
    if app.place.is_none() {
        app.read(Uuid::now_v7(), Question::Forget { connection: kept.id }).await?;
    }
    Ok(answer)
}
