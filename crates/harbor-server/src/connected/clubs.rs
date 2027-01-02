//! Which club of the current system is which club in Harbor, and the button that connects them all.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use harbor_core::moving::Size;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, etag, expected_version};
use crate::connectors::{self, AppConnection};
use crate::db::lock_key;
use crate::error::{Error, Problem, Result, Sent};
use crate::moves::{self, MoveChoice, alone, choose::Chosen, feeds};

/// From this many members on, a move has the steps of a large club.
const LARGE: u64 = 3000;

/// The clubs of the current system next to those in Harbor.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClubMatches {
    pub clubs: Vec<ClubMatch>,
    /// Send it in `If-Match` to save them.
    pub version: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ClubMatch {
    /// Its id in the current system.
    pub id: String,
    pub name: String,
    pub time_zone: String,
    /// The same club in Harbor.
    pub club_id: Option<Uuid>,
    /// Why Harbor takes it for the same club. Null when somebody has to choose.
    pub because: Option<String>,
    /// Harbor makes a new club for it.
    pub new: bool,
    /// Nothing of it comes to Harbor.
    pub left_out: bool,
    /// It is connected already, and this cannot change any more.
    pub connected: bool,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClubChoices {
    /// One for every club that the test found.
    pub clubs: Vec<ClubChoice>,
}

/// Exactly one of the three.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ClubChoice {
    /// Its id in the current system.
    pub id: String,
    /// The same club in Harbor.
    pub club_id: Option<Uuid>,
    /// Make a new club for it.
    #[serde(default)]
    pub new: bool,
    /// Bring nothing of it.
    #[serde(default)]
    pub left_out: bool,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ConnectClubs {
    /// The day you plan to switch to Harbor. It can be changed for each club.
    pub switch_on: NaiveDate,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ClubsConnected {
    /// How many clubs were connected now.
    pub clubs: i64,
    /// How many of them Harbor makes when the first data comes.
    pub new: i64,
}

#[derive(FromRow)]
struct Saved {
    key: String,
    club_id: Option<Uuid>,
    left_out: bool,
    move_id: Option<Uuid>,
}

/// The connection, what was found there, and what was saved about its clubs. Held until the end of the transaction.
async fn saved(db: &mut PgConnection, source: &str) -> Result<(Uuid, i32, AppConnection, HashMap<String, Saved>)> {
    let row: Option<(Uuid, i32)> =
        sqlx::query_as("SELECT a.id, a.matches FROM platform.app_connection a JOIN platform.feed f ON f.id = a.feed_id WHERE f.source = $1 FOR UPDATE OF a")
            .bind(source)
            .fetch_optional(&mut *db)
            .await?;
    let (id, version) = row.ok_or_else(|| Error::not_found("app"))?;
    let connection = connectors::one(db, source).await?.ok_or_else(|| Error::not_found("app"))?;
    let all: Vec<Saved> =
        sqlx::query_as("SELECT key, club_id, left_out, move_id FROM platform.connected_match WHERE connection_id = $1").bind(id).fetch_all(db).await?;
    Ok((id, version, connection, all.into_iter().map(|s| (s.key.clone(), s)).collect()))
}

/// Names are compared by their letters and digits only.
fn plain(name: &str) -> String {
    name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

async fn matches(db: &mut PgConnection, source: &str) -> Result<ClubMatches> {
    let (_, version, connection, saved) = saved(&mut *db, source).await?;
    let found = connection.found.ok_or_else(|| Error::conflict("Test the connection first. Harbor learns the clubs from it."))?;
    let brought: HashMap<String, Uuid> =
        sqlx::query_as::<_, (String, Uuid)>("SELECT source_key, target_id FROM platform.import_record WHERE source = $1 AND file = 'clubs'")
            .bind(source)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let ours: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM platform.club WHERE state <> 'closed'").fetch_all(db).await?;
    let taken: HashSet<Uuid> = brought.values().copied().chain(saved.values().filter_map(|s| s.club_id)).collect();
    let mut free: HashMap<String, Vec<Uuid>> = HashMap::new();
    for (id, name) in ours.iter().filter(|(id, _)| !taken.contains(id)) {
        free.entry(plain(name)).or_default().push(*id);
    }
    let mut named: HashMap<String, usize> = HashMap::new();
    for c in &found.clubs {
        *named.entry(plain(&c.name)).or_default() += 1;
    }
    let none_free = free.is_empty();
    let clubs = found.clubs.into_iter().map(|c| {
        let before = saved.get(&c.id);
        let name = plain(&c.name);
        // Two with one name are for a person to tell apart.
        let same = free.get(&name).filter(|all| all.len() == 1 && named[&name] == 1).map(|all| all[0]);
        let (club_id, because, new, left_out) = match (brought.get(&c.id), before) {
            (Some(club), _) => (Some(*club), Some("Its data is in Harbor already"), false, false),
            (None, Some(s)) if s.left_out => (None, None, false, true),
            (None, Some(Saved { club_id: Some(club), .. })) => (Some(*club), Some("Chosen before"), false, false),
            (None, Some(_)) => (None, None, true, false),
            (None, None) => (same, same.map(|_| "Same name"), same.is_none() && none_free, false),
        };
        ClubMatch {
            connected: before.is_some_and(|s| s.move_id.is_some()),
            because: because.map(Into::into),
            id: c.id,
            name: c.name,
            time_zone: c.time_zone,
            club_id,
            new,
            left_out,
        }
    });
    Ok(ClubMatches { clubs: clubs.collect(), version })
}

/// The clubs of the current system, and which one each is in Harbor.
#[utoipa::path(get, path = "/v1/feeds/{source}/clubs", operation_id = "listClubMatches", tag = "Connected systems", params(("source" = String, Path)),
    responses((status = 200, body = ClubMatches), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(source): Path<String>) -> Result<Response> {
    caller.need("imports.run")?;
    connectors::catch_up(&app).await?;
    let mut tx = app.pool.begin().await?;
    let it = matches(&mut tx, &source).await?;
    Ok(([(header::ETAG, etag(it.version)?)], Json(it)).into_response())
}

/// Say which club is which. Nothing is imported by this.
#[utoipa::path(put, path = "/v1/feeds/{source}/clubs", operation_id = "saveClubMatches", tag = "Connected systems", params(("source" = String, Path), ("If-Match" = String, Header)),
    request_body = ClubChoices, responses((status = 200, body = ClubMatches), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<ClubChoices>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/feeds/{source}/clubs"));
    let tx = &mut change.tx;
    let (id, version, ..) = saved(tx, &source).await?;
    if version != expected {
        return Err(Error::stale());
    }
    let there = matches(tx, &source).await?.clubs;
    let bad = |words: String| Err(Error::invalid("clubs", words));
    let said: HashMap<&str, &ClubChoice> = body.clubs.iter().map(|c| (c.id.as_str(), c)).collect();
    if said.len() != body.clubs.len() {
        return bad("One club is in the list twice.".into());
    }
    if let Some(unknown) = said.keys().find(|id| there.iter().all(|t| t.id != **id)) {
        return bad(format!("There is no club {unknown} in the current system."));
    }
    let mut taken = HashSet::new();
    for t in &there {
        let Some(c) = said.get(t.id.as_str()) else { return bad(format!("{} is missing. Choose its club, make a new one, or leave it out.", t.name)) };
        if usize::from(c.club_id.is_some()) + usize::from(c.new) + usize::from(c.left_out) != 1 {
            return bad(format!("Choose the club for {}, make a new one, or leave it out.", t.name));
        }
        // What came in already belongs to that club.
        let fixed = t.connected || t.because.as_deref() == Some("Its data is in Harbor already");
        if fixed && (c.club_id, c.new, c.left_out) != (t.club_id, t.new, t.left_out) {
            return bad(format!("{} is connected already, so its club stays.", t.name));
        }
        if c.club_id.is_some_and(|club| !taken.insert(club)) {
            return bad(format!("{} has the same club in Harbor as another one.", t.name));
        }
    }
    let asked: Vec<Uuid> = taken.iter().copied().collect();
    let known: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM platform.club WHERE id = ANY($1) AND state <> 'closed'").bind(&asked).fetch_all(&mut **tx).await?;
    if known.len() != asked.len() {
        return bad("One of these clubs is not in Harbor any more.".into());
    }
    let elsewhere: Option<String> = sqlx::query_scalar(
        "SELECT c.name FROM platform.club c WHERE c.id = ANY($1) AND (EXISTS (SELECT 1 FROM platform.move m WHERE m.club_id = c.id AND m.state IN ('preparing', 'switched') AND m.source IS DISTINCT FROM $2)
           OR EXISTS (SELECT 1 FROM platform.connected_match x WHERE x.club_id = c.id AND x.connection_id <> $3)) ORDER BY 1 LIMIT 1",
    )
    .bind(&asked)
    .bind(&source)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(name) = elsewhere {
        return bad(format!("{name} moves to Harbor from another system."));
    }
    // Two of them may change places, so all are taken away from their clubs first.
    sqlx::query("UPDATE platform.connected_match SET club_id = NULL WHERE connection_id = $1").bind(id).execute(&mut **tx).await?;
    sqlx::query(
        "INSERT INTO platform.connected_match (connection_id, key, club_id, left_out) SELECT $1, x.key, x.club_id, x.left_out FROM unnest($2::text[], $3::uuid[], $4::bool[]) x (key, club_id, left_out)
         ON CONFLICT (connection_id, key) DO UPDATE SET club_id = excluded.club_id, left_out = excluded.left_out",
    )
    .bind(id)
    .bind(body.clubs.iter().map(|c| c.id.as_str()).collect::<Vec<_>>())
    .bind(body.clubs.iter().map(|c| c.club_id).collect::<Vec<_>>())
    .bind(body.clubs.iter().map(|c| c.left_out).collect::<Vec<_>>())
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE platform.app_connection SET matches = matches + 1 WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let count = |which: fn(&ClubChoice) -> bool| body.clubs.iter().filter(|c| which(c)).count();
    let counts = json!({ "source": source, "matched": count(|c| c.club_id.is_some()), "new": count(|c| c.new), "left_out": count(|c| c.left_out) });
    audit(tx, &caller.actor(), "app.clubs_matched", ("app_connection", id), None, None, Some(counts)).await?;
    let after = matches(tx, &source).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Connect every club that has a match. Harbor begins to read, and nothing is sent to the current system.
#[utoipa::path(post, path = "/v1/feeds/{source}/connect", operation_id = "connectClubs", tag = "Connected systems", params(("source" = String, Path)), request_body = ConnectClubs,
    responses((status = 200, body = ClubsConnected), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn connect(State(app): State<App>, caller: Caller, Path(source): Path<String>, headers: HeaderMap, body: Sent<ConnectClubs>) -> Result<Answer> {
    connectors::may_change(&app, &caller)?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/feeds/{source}/connect"));
    let tx = &mut change.tx;
    alone(tx, false).await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("feed {source}"))).execute(&mut **tx).await?;
    let (id, _, connection, saved) = saved(tx, &source).await?;
    if connection.doing != "quiet" {
        return Err(Error::conflict("Harbor is still reading there. Wait until it is done."));
    }
    let found = connection.found.ok_or_else(|| Error::conflict("Test the connection first."))?;
    let feed = feeds::fetch(tx, &source).await?.ok_or_else(|| Error::not_found("source"))?;
    if feed.stopped_at.is_some() {
        return Err(Error::conflict("Regular updates from this system are stopped. Turn them on first."));
    }
    if let Some(open) = found.clubs.iter().find(|c| !saved.contains_key(&c.id)) {
        return Err(Error::conflict(format!("Nobody has said yet which club {} is in Harbor.", open.name)));
    }
    let theirs: Vec<_> = found.clubs.iter().filter(|c| !saved[&c.id].left_out).collect();
    if theirs.is_empty() {
        return Err(Error::conflict("Every club is left out, so there is nothing to connect."));
    }
    let begins: Vec<_> = theirs.iter().filter(|c| saved[&c.id].move_id.is_none()).collect();
    // Each club has a day of its own. One that is not in Harbor yet goes by the time zone it has there.
    let early: bool = sqlx::query_scalar(
        "SELECT coalesce(bool_or($3 <= CASE WHEN x.club IS NULL AND z.name IS NOT NULL THEN platform.local(now(), z.moments, z.offsets)::date ELSE platform.today(x.club) END), false)
         FROM unnest($1::uuid[], $2::text[]) x (club, zone) LEFT JOIN platform.zone z ON z.name = x.zone",
    )
    .bind(begins.iter().map(|c| saved[&c.id].club_id).collect::<Vec<_>>())
    .bind(begins.iter().map(|c| c.time_zone.clone()).collect::<Vec<_>>())
    .bind(body.switch_on)
    .fetch_one(&mut **tx)
    .await?;
    if early {
        return Err(Error::invalid("switch_on", "Choose a day after today."));
    }
    let members = found.files.iter().find(|f| f.file == "people").map_or(0, |f| f.rows);
    let size = if members / theirs.len() as u64 >= LARGE { Size::Large } else { Size::Small };
    let actor = caller.actor();
    let lead = actor["name"].as_str().unwrap_or_default().to_string();
    let (mut connected, mut new) = (0, 0);
    for c in &theirs {
        let s = &saved[&c.id];
        if s.move_id.is_some() {
            continue;
        }
        let running: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM platform.move WHERE club_id = $1 AND source = $2 AND state IN ('preparing', 'switched')")
                .bind(s.club_id)
                .bind(&source)
                .fetch_optional(&mut **tx)
                .await?;
        let its = match running {
            Some(its) => its,
            None => {
                let its = Uuid::now_v7();
                let choice = MoveChoice {
                    name: c.name.clone(),
                    club_id: s.club_id,
                    source: Some(source.clone()),
                    size,
                    switch_on: body.switch_on,
                    billing_day: 1,
                    lead: lead.clone(),
                    sample: None,
                    keep_files: false,
                };
                moves::begin_move(tx, &actor, its, &choice).await?;
                its
            }
        };
        sqlx::query("UPDATE platform.connected_match SET move_id = $3 WHERE connection_id = $1 AND key = $2")
            .bind(id)
            .bind(&c.id)
            .bind(its)
            .execute(&mut **tx)
            .await?;
        connected += 1;
        new += i64::from(s.club_id.is_none());
    }
    // Leaving a club out means that nothing of it is imported.
    let chosen = (theirs.len() < found.clubs.len()).then(|| Chosen { clubs: theirs.iter().map(|c| c.id.clone()).collect(), ..Chosen::default() });
    sqlx::query("UPDATE platform.feed SET chosen = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(feed.id)
        .bind(chosen.map(|c| json!(c)))
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE platform.app_connection SET keeps = true WHERE id = $1").bind(id).execute(&mut **tx).await?;
    audit(tx, &actor, "app.connected", ("app_connection", id), None, None, Some(json!({ "source": source, "count": connected, "new": new }))).await?;
    let question = connectors::read(tx, &source, false).await?;
    let answer = Answer::unversioned(StatusCode::OK, &ClubsConnected { clubs: connected, new })?;
    let answer = change.finish(&app, answer).await?;
    if let Some((asked, question)) = question {
        app.read(asked, question).await?;
    }
    Ok(answer)
}

/// Before the first import, a club that somebody matched gets its record, so that no second one is made for it. What
/// was typed into Harbor about the club stays.
pub async fn take_over(pool: &PgPool, batch: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
         SELECT b.source, 'clubs', x.key, '', x.club_id, 0, b.id FROM platform.import_batch b JOIN platform.feed f ON f.source = b.source JOIN platform.app_connection a ON a.feed_id = f.id
         JOIN platform.connected_match x ON x.connection_id = a.id WHERE b.id = $1 AND x.club_id IS NOT NULL AND x.move_id IS NOT NULL ON CONFLICT DO NOTHING",
    )
    .bind(batch)
    .execute(pool)
    .await?;
    Ok(())
}
